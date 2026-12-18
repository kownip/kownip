//! The SABnzbd API (`/sabnzbd/api`) over the built-in Usenet downloaders, for
//! Sonarr, Radarr and other apps that send NZBs to SABnzbd.
//!
//! Set such an app up with kownip's address, the URL base `/sabnzbd` and the
//! secret of an access key as the API key. The key's user must be an
//! administrator.
//!
//! - Off unless `KOWNIP_EXPORT_SABNZBD_ENABLED` is `true` (live). Off, a request
//!   is the router's own 404.
//! - The modes are `version`, `status`, `fullstatus`, `get_cats`, `get_config`,
//!   `addfile`, `addurl`, `queue` and `history` (each with `name=delete`). Any
//!   other mode or action is SABnzbd's "not implemented".
//! - Answers are JSON as SABnzbd writes them (its numbers with a fraction are
//!   text). A failure is `{"status": false, "error": ...}` with status 200: from
//!   any other status Sonarr reads the code alone and cannot say that the key is
//!   wrong.
//! - The apps import from a folder on disk, so jobs go to clients in download mode, and
//!   an on-demand job (one put in the share) is not listed.
//! - A job that is not over is in the queue, one that completed or failed in the
//!   history. kownip's own downloads are in neither (`crate::jobs`).
//! - The engine has no priorities and no post-processing choices, so `priority`,
//!   `pp` and `script` are taken and do nothing.
//!
//! The password of a post is the `password` parameter or the `{{password}}` of its
//! name, as in SABnzbd. No answer has it: the queue's `password` stays empty.
//!
//! The API key is in the query. Nothing here logs a query, a header or a body;
//! the request log takes `/api/` paths only, without the query; and the log
//! scrubber hides every query value.

use std::collections::HashMap;
use std::sync::Arc;

use axum::body::Body;
use axum::extract::Request;
use axum::response::Response;
use http::{header, HeaderValue, Method, StatusCode};
use serde_json::{json, Value as Json};

use moss_files::keys::{Holder, Keys};
use moss_files::serve::dav::Switch;
use moss_platform::timestamp::Timestamp;

use crate::jobs::{AddError, Jobs, Way};

mod answers;
mod form;

use answers::Filter;

/// The path of the API. SABnzbd's own URL base is `/sabnzbd`.
pub const PATH: &str = "/sabnzbd/api";

/// The SABnzbd version kownip says it is. The apps choose what to ask by it.
pub const VERSION: &str = "4.5.1";

/// The request's parameters, from the query and the form.
type Params = HashMap<String, String>;

/// An error of the API, as the app shows it.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Refused(String);

impl Refused {
    fn new(text: impl Into<String>) -> Refused {
        Refused(text.into())
    }

    /// kownip failed: the cause goes to the log, and not to the app.
    fn internal(what: &str, error: &(dyn std::error::Error + 'static)) -> Refused {
        tracing::error!(error = %error, "sabnzbd api: {what}");
        Refused::new("kownip failed; its log has the reason")
    }
}

impl From<crate::jobs::Error> for Refused {
    fn from(e: crate::jobs::Error) -> Refused {
        Refused::internal("read the downloads", e.as_ref())
    }
}

/// The API.
pub struct Sabnzbd {
    switch: Arc<Switch>,
    keys: Keys,
    jobs: Arc<Jobs>,
}

impl Sabnzbd {
    /// The API over `jobs`, on while `switch` is on, for the holders of `keys`.
    pub fn new(switch: Arc<Switch>, keys: Keys, jobs: Arc<Jobs>) -> Sabnzbd {
        Sabnzbd { switch, keys, jobs }
    }

    /// Registers [`PATH`], outside the session gate: it has its own credential.
    pub fn routes(self: &Arc<Self>, mux: &mut moss_platform::api::Mux) {
        let api = Arc::clone(self);
        mux.handle(PATH, move |request: Request| {
            let api = Arc::clone(&api);
            async move { api.handle(request).await }
        });
    }

    /// Serves one request.
    pub async fn handle(&self, request: Request) -> Response {
        if !self.switch.on() {
            return moss_platform::http::pages::not_found();
        }
        if request.method() != Method::GET && request.method() != Method::POST {
            return moss_platform::http::pages::method_not_allowed();
        }
        match self.answer(request).await {
            Ok(answer) => page(&answer),
            Err(Refused(error)) => refusal(&error),
        }
    }

    async fn answer(&self, request: Request) -> Result<Json, Refused> {
        let (parts, body) = request.into_parts();
        let mut params = form::query(parts.uri.query().unwrap_or_default());
        // As in SABnzbd, no key is needed for the version.
        let is_version = |params: &Params| params.get("mode").is_some_and(|m| m == "version");
        let version = || Ok(json!({"version": VERSION}));
        if is_version(&params) {
            return version();
        }
        let mut form = form::Form::of(&parts.headers, body)?;
        // A key in the query is checked before anything of the body is read, one in the
        // form as soon as the form had it.
        let in_query = key_in(&params).is_some();
        if in_query {
            self.authenticate(&params).await?;
            form.trust();
        }
        form.read_fields(&mut params).await?;
        if is_version(&params) {
            return version();
        }
        if !in_query {
            self.authenticate(&params).await?;
            form.trust();
        }
        let mode = params.get("mode").cloned().unwrap_or_default();
        let name = params.get("name").map_or("", String::as_str);
        let filter = Filter::of(&params);
        match (mode.as_str(), name) {
            ("status" | "fullstatus", "") => answers::status(&self.jobs).await,
            ("get_cats", _) => answers::categories(&self.jobs).await,
            ("get_config", _) => answers::config(&self.jobs, &params).await,
            ("addfile", _) => self.add_file(form, params).await,
            ("addurl", url) => self.add_url(url, &params).await,
            ("queue", "") => answers::queue(&self.jobs, &filter).await,
            ("queue", "delete") => answers::delete_queued(&self.jobs, &params, &filter).await,
            ("history", "") => answers::history(&self.jobs, &filter).await,
            ("history", "delete") => answers::delete_finished(&self.jobs, &params, &filter).await,
            _ => Err(Refused::new("not implemented")),
        }
    }

    /// Finds the administrator whose key the request has.
    async fn authenticate(&self, params: &Params) -> Result<Holder, Refused> {
        let Some(secret) = key_in(params) else {
            return Err(Refused::new("API Key Required"));
        };
        let found = self.keys.holder_by_secret(secret).await;
        let Some(holder) = found.map_err(|e| Refused::internal("look the key up", &e))? else {
            tracing::info!("sabnzbd api: refused a key");
            return Err(Refused::new("API Key Incorrect"));
        };
        if !holder.user.is_admin {
            tracing::info!(key = %holder.credential.id, "sabnzbd api: refused the key of a user who is not an administrator");
            return Err(Refused::new(
                "API Key Incorrect: the key's user is not an administrator",
            ));
        }
        if let Err(e) = self.keys.touch(&holder, Timestamp::now()).await {
            // Last-used is a hint for the admin; the request goes on.
            tracing::warn!(error = %e, key = %holder.credential.id, "sabnzbd api: record key use");
        }
        Ok(holder)
    }

    /// `addfile`: the NZB is the form's file.
    async fn add_file(&self, mut form: form::Form, mut params: Params) -> Result<Json, Refused> {
        let file = form.read_file(&mut params).await?;
        let file = file.ok_or_else(|| Refused::new("expects one parameter"))?;
        self.add(file.bytes, &file.name, &params).await
    }

    /// `addurl`: kownip fetches the NZB, by the rules of its own grabs.
    async fn add_url(&self, url: &str, params: &Params) -> Result<Json, Refused> {
        if url.is_empty() {
            return Err(Refused::new("expects one parameter"));
        }
        let fetched = self.jobs.fetch(url).await.map_err(|e| {
            let text = e.to_string();
            Refused::new(text.strip_prefix("grab: ").unwrap_or(&text))
        })?;
        let name = fetched.name.unwrap_or_else(|| form::name_in_url(url));
        self.add(fetched.bytes, &name, params).await
    }

    /// Adds `nzb`, named by `nzbname` or else after its file.
    async fn add(&self, nzb: Vec<u8>, file: &str, params: &Params) -> Result<Json, Refused> {
        let given = params.get("nzbname").map(|name| name.trim());
        let name = given.filter(|name| !name.is_empty()).unwrap_or(file);
        let category = answers::engine_category(&self.jobs, params.get("cat")).await?;
        let password = params.get("password").map(String::as_str);
        let added = self
            .jobs
            .add(nzb, name, password, &category, Way::Sabnzbd)
            .await;
        match added {
            Ok(id) => Ok(json!({"status": true, "nzo_ids": [id]})),
            Err(AddError::Failed(e)) => Err(Refused::internal("add a download", e.as_ref())),
            Err(e) => Err(Refused::new(e.to_string())),
        }
    }
}

/// The key in `params`: `apikey` or, from an app set up with a user name and a
/// password, the password.
fn key_in(params: &Params) -> Option<&String> {
    let sent = |name: &str| params.get(name).filter(|key| !key.is_empty());
    sent("apikey").or_else(|| sent("ma_password"))
}

/// The answer of a request that failed with `error`.
pub fn refusal(error: &str) -> Response {
    page(&json!({"status": false, "error": error, "nzo_ids": []}))
}

/// The answer `body`.
fn page(body: &Json) -> Response {
    let mut response = Response::new(Body::from(body.to_string()));
    *response.status_mut() = StatusCode::OK;
    let headers = response.headers_mut();
    for (name, value) in [
        (header::CONTENT_TYPE, "application/json; charset=utf-8"),
        (header::CACHE_CONTROL, "no-store"),
        (header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
    ] {
        headers.insert(name, HeaderValue::from_static(value));
    }
    response
}
