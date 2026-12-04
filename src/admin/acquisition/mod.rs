//! The acquisition settings API: indexers, download clients and remote path
//! mappings, each with a test action. Design: `docs/downloaders.md`.
//!
//! Routes (all administrator only):
//! - `GET`, `POST /api/v1/admin/indexers`; `GET`, `PUT`, `DELETE
//!   /api/v1/admin/indexers/{id}`.
//! - `POST /api/v1/admin/indexer-tests`: asks the indexer for its caps.
//! - `GET`, `POST /api/v1/admin/download-clients`; `GET`, `PUT`, `DELETE
//!   /api/v1/admin/download-clients/{id}`.
//! - `GET /api/v1/admin/download-clients/{id}/items`: the client's items in
//!   moss's category.
//! - `GET /api/v1/admin/download-clients/{id}/dependents`: the library files
//!   that stream from the client and would lose their source if it went.
//!   `DELETE` and a `PUT` that moves a built-in client to another provider
//!   answer 409 `client_has_dependents` while there are any, unless
//!   `?dependents=keep` (the files stay and fail to play) or
//!   `?dependents=redownload` (a background job removes them and searches
//!   their monitored titles again) is set.
//! - `GET`, `DELETE /api/v1/admin/download-clients/{id}/fast-start`: the
//!   fast start store of a built-in Usenet client, and clearing it (see
//!   `fast_start.rs`). Deleting the last client of a provider deletes it.
//! - `POST /api/v1/admin/download-client-tests`: version and output folders.
//! - `GET`, `POST /api/v1/admin/grabs`: the newest grabs; send a release to
//!   a client (see [`grabs`]).
//! - `GET`, `DELETE /api/v1/admin/grabs/{id}`, `POST .../pause`, `POST .../resume`,
//!   `GET /api/v1/admin/download-queue` (see `queue.rs`).
//! - `GET /api/v1/admin/blocklist`, `DELETE /api/v1/admin/blocklist/{id}`.
//! - `POST /api/v1/admin/release-searches`: search every enabled indexer and
//!   judge the releases with a quality profile (see [`searches`]).
//! - `GET`, `POST /api/v1/admin/remote-path-mappings`; `PUT`, `DELETE
//!   /api/v1/admin/remote-path-mappings/{id}`.
//!
//! Secrets are write-only: a response says only whether one is set. A test
//! that reaches the outside answers 200 with `ok: false` and the reason when
//! the indexer or client fails; only a bad request body is a 4xx.

mod blocked;
mod fast_start;
mod grabs;
pub mod model;
mod queue;
mod searches;
pub mod store;

pub(crate) use grabs::{grab_failure, grab_view, GrabView};
pub(crate) use searches::release_search_response;

use std::sync::Arc;

use axum::extract::Request;
use axum::response::Response;
use http::StatusCode;
use serde::Serialize;
use serde_json::json;

use self::model::{ClientInput, ClientSettings, IndexerInput, IndexerSettings, MappingSettings};
use self::store::{Error, Store, Stored, StoredIndexer, StoredMapping};
use crate::acquisition::stream_sources;
use crate::download::{self, map_path, DownloadItem, ItemStatus, RemotePathMapping};
use crate::indexer::{self, Caps, FetchError};
use crate::platform::api::{self, ErrorCode, Failure};
use crate::platform::secrets::Secret;
use crate::release::Protocol;
use crate::server::{add, Level};
use crate::timestamp::Timestamp;

pub(crate) fn protocol_key(p: Protocol) -> &'static str {
    match p {
        Protocol::Usenet => "usenet",
        Protocol::Torrent => "torrent",
    }
}

/// An indexer as the routes show it.
#[derive(Serialize)]
struct IndexerBody<'a> {
    id: &'a str,
    #[serde(flatten)]
    settings: &'a IndexerSettings,
    protocol: &'static str,
    api_key_set: bool,
    caps: Option<&'a Caps>,
    status: StatusBody,
    created_at: Timestamp,
    updated_at: Timestamp,
}

/// How an indexer is doing, as the routes show it.
#[derive(Serialize)]
struct StatusBody {
    /// `ok`, `failing` (paused after failures), `limited` (it said its
    /// request limit is reached), `query_limit` or `grab_limit` (a limit set
    /// on it is used up) or `grabs_limited` (it said its download limit is
    /// reached).
    state: &'static str,
    /// Searches skip it until then (`failing`, `limited`, `query_limit`).
    paused_until: Option<Timestamp>,
    /// Grabs skip it until then.
    grabs_paused_until: Option<Timestamp>,
    failures: u32,
    last_error: Option<String>,
    last_failure_at: Option<Timestamp>,
    /// Requests in the current window, and when the oldest leaves it.
    queries_used: u32,
    queries_free_at: Option<Timestamp>,
    /// Files fetched in the current window, and when the oldest leaves it.
    grabs_used: u32,
    grabs_free_at: Option<Timestamp>,
}

fn indexer_body(s: &StoredIndexer, status: StatusBody) -> IndexerBody<'_> {
    IndexerBody {
        id: &s.row.id,
        settings: &s.row.settings,
        protocol: protocol_key(s.row.settings.indexer_kind().protocol()),
        api_key_set: s.row.secret.is_set(),
        caps: s.caps.as_ref(),
        status,
        created_at: s.row.created_at,
        updated_at: s.row.updated_at,
    }
}

/// A download client as the routes show it.
#[derive(Serialize)]
struct ClientBody<'a> {
    id: &'a str,
    #[serde(flatten)]
    settings: ClientSettings,
    protocol: &'static str,
    secret_set: bool,
    created_at: Timestamp,
    updated_at: Timestamp,
}

fn client_body(s: &Stored<ClientSettings>) -> ClientBody<'_> {
    let mut settings = s.settings.clone();
    // A client saved before `on_import_failure` works as `wait`.
    settings.on_import_failure = Some(settings.on_import_failure.unwrap_or_default());
    // A client saved before `redownload_failed` works as `true`.
    settings.redownload_failed = Some(settings.redownload_failed.unwrap_or(true));
    // A Usenet client saved before `verify`, `on_unhealthy` or `repair`
    // existed works as `full`, `research` and `on`.
    if settings.client_kind() == crate::download::ClientKind::BuiltinUsenet {
        settings.verify = Some(settings.verify.unwrap_or_default());
        settings.on_unhealthy = Some(settings.on_unhealthy.unwrap_or_default());
        settings.repair = Some(settings.repair.unwrap_or_default());
        settings.fast_start = model::FastStartFields::of(&settings.fast_start_settings());
    }
    ClientBody {
        id: &s.id,
        settings,
        protocol: protocol_key(s.settings.client_kind().protocol()),
        secret_set: s.secret.is_set(),
        created_at: s.created_at,
        updated_at: s.updated_at,
    }
}

/// A mapping as the routes show it.
#[derive(Serialize)]
struct MappingBody<'a> {
    id: &'a str,
    #[serde(flatten)]
    mapping: &'a MappingSettings,
    created_at: Timestamp,
    updated_at: Timestamp,
}

fn mapping_body(s: &StoredMapping) -> MappingBody<'_> {
    MappingBody {
        id: &s.id,
        mapping: &s.mapping,
        created_at: s.created_at,
        updated_at: s.updated_at,
    }
}

/// One client item as the items route shows it.
#[derive(Serialize)]
struct ItemBody<'a> {
    id: &'a str,
    title: &'a str,
    category: &'a str,
    status: ItemStatus,
    total_bytes: Option<u64>,
    remaining_bytes: Option<u64>,
    eta_seconds: Option<u64>,
    output_path: Option<&'a str>,
    /// The output path as moss sees it, through the mappings.
    local_path: Option<String>,
    message: Option<&'a str>,
    seeding: bool,
    /// While `checking`: the step the engine is on, as a label.
    step: Option<&'a str>,
    /// While `checking`: how far the check got, 0 to 100.
    step_percent: Option<u8>,
}

/// The failure of an outside call, as a test result shows it.
#[derive(Serialize)]
pub(super) struct Problem {
    /// `connect`, `auth`, `http`, `limited`, `bad_answer`, `refused`,
    /// `too_large` or `unsupported`.
    code: &'static str,
    message: String,
}

pub(super) fn client_problem(e: &download::Error) -> Problem {
    let code = match e {
        download::Error::Connect(_) => "connect",
        download::Error::Auth => "auth",
        download::Error::Http(_) => "http",
        download::Error::Answer(_) => "bad_answer",
        download::Error::Refused(_) => "refused",
        download::Error::Unsupported(_) => "unsupported",
    };
    Problem {
        code,
        message: e.to_string(),
    }
}

pub(super) fn indexer_problem(e: &FetchError) -> Problem {
    let code = match e {
        FetchError::Url(_) => "unsupported",
        FetchError::Connect(_) => "connect",
        FetchError::Auth => "auth",
        FetchError::Http(_) => "http",
        FetchError::Limited { .. } => "limited",
        FetchError::TooLarge => "too_large",
        FetchError::Parse(_) => "bad_answer",
    };
    Problem {
        code,
        message: e.to_string(),
    }
}

fn map_error(taken: (ErrorCode, &'static str)) -> impl Fn(Error) -> Failure {
    move |error| {
        match error {
        Error::Taken => api::conflict(taken.0, taken.1)
            .with_details(json!({ "field": if taken.0 == ErrorCode::PathMappingTaken { "remote_path" } else { "name" } }))
            .into(),
        other => Failure::internal(other),
    }
    }
}

const INDEXER_TAKEN: (ErrorCode, &str) = (
    ErrorCode::IndexerNameTaken,
    "another indexer already has that name",
);
const CLIENT_TAKEN: (ErrorCode, &str) = (
    ErrorCode::DownloadClientNameTaken,
    "another download client already has that name",
);
const MAPPING_TAKEN: (ErrorCode, &str) = (
    ErrorCode::PathMappingTaken,
    "another mapping already has that host and remote folder",
);

/// [`map_error`] for a lookup of `resource` `id`: a miss is a 404.
fn lookup_error<'a>(
    resource: &'static str,
    id: &'a str,
    taken: (ErrorCode, &'static str),
) -> impl Fn(Error) -> Failure + 'a {
    move |error| match error {
        Error::NotFound => api::not_found(resource, id, format!("{resource} not found")).into(),
        other => map_error(taken)(other),
    }
}

/// Serves the acquisition routes.
pub struct Handler {
    store: Store,
    events: Option<Arc<dyn crate::acquisition::poll::GrabEvents>>,
    health: crate::acquisition::health::Health,
    searcher: crate::acquisition::search::Searcher,
    grabber: crate::acquisition::grab::Grabber,
    grab_store: crate::acquisition::grab::GrabStore,
    blocklist: crate::acquisition::blocklist::Blocklist,
    indexer_http: reqwest::Client,
    client_http: reqwest::Client,
    scheduler: Option<Arc<crate::platform::tasks::Scheduler>>,
    clients_changed: Option<Arc<dyn Fn() + Send + Sync>>,
}

/// What `?dependents=` asks for the files of a client's gone source.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Dependents {
    /// The files stay.
    Keep,
    /// A job removes the files and searches their titles again.
    Redownload,
}

impl Dependents {
    const ALLOWED: [&'static str; 2] = ["keep", "redownload"];

    /// The `dependents` query value of `request`, if set.
    fn of(request: &Request) -> Result<Option<Dependents>, Failure> {
        let query = api::Query::parse(request.uri().query().unwrap_or_default())?;
        match query.get("dependents") {
            None => Ok(None),
            Some("keep") => Ok(Some(Dependents::Keep)),
            Some("redownload") => Ok(Some(Dependents::Redownload)),
            Some(_) => {
                Err(
                    api::Invalid::new("dependents", api::Expected::OneOf, api::Got::Unknown)
                        .allowed(Self::ALLOWED)
                        .error(
                            ErrorCode::InvalidDependents,
                            "dependents must be keep or redownload",
                        )
                        .into(),
                )
            }
        }
    }
}

impl Handler {
    /// A handler over `store`, judging releases with the profiles and formats
    /// in `quality`.
    pub fn new(
        store: Store,
        quality: crate::admin::quality::store::Store,
        waker: crate::acquisition::poll::PollWaker,
    ) -> Handler {
        let indexer_http = indexer::client::http_client();
        let grab_store = crate::acquisition::grab::GrabStore::new(store.db());
        Handler {
            events: None,
            health: crate::acquisition::health::Health::new(store.db()),
            grabber: crate::acquisition::grab::Grabber::new(
                store.clone(),
                grab_store.clone(),
                waker,
            ),
            grab_store,
            blocklist: crate::acquisition::blocklist::Blocklist::new(store.db()),
            searcher: crate::acquisition::search::Searcher::new(
                store.clone(),
                quality,
                indexer_http.clone(),
            ),
            store,
            indexer_http,
            client_http: download::http_client(),
            scheduler: None,
            clients_changed: None,
        }
    }

    /// Starts `dependents=redownload` jobs on `scheduler`; without one such
    /// a request with files to remove fails.
    pub fn with_scheduler(mut self, scheduler: Arc<crate::platform::tasks::Scheduler>) -> Handler {
        self.scheduler = Some(scheduler);
        self
    }

    /// Calls `changed` after a download client is created or updated (the
    /// scanner then forgets its remembered probe failures).
    pub fn with_clients_changed(mut self, changed: Arc<dyn Fn() + Send + Sync>) -> Handler {
        self.clients_changed = Some(changed);
        self
    }

    /// Tells `events` when an administrator removes a grab (requests follow
    /// their grab).
    pub fn with_events(mut self, events: Arc<dyn crate::acquisition::poll::GrabEvents>) -> Handler {
        self.events = Some(events);
        self
    }

    /// Registers the routes on `mux`.
    pub fn routes(self, mux: &mut api::Mux) {
        let handler = Arc::new(self);
        macro_rules! route {
            ($pattern:literal, $method:ident) => {{
                let h = Arc::clone(&handler);
                add(mux, $pattern, Level::Admin, move |request| {
                    let h = Arc::clone(&h);
                    async move { api::finish(h.$method(request).await) }
                });
            }};
        }
        route!("GET /api/v1/admin/indexers", list_indexers);
        route!("POST /api/v1/admin/indexers", create_indexer);
        route!("GET /api/v1/admin/indexers/{id}", get_indexer);
        route!("PUT /api/v1/admin/indexers/{id}", put_indexer);
        route!("DELETE /api/v1/admin/indexers/{id}", delete_indexer);
        route!("POST /api/v1/admin/indexers/{id}/resume", resume_indexer);
        route!("POST /api/v1/admin/indexer-tests", test_indexer);
        route!("GET /api/v1/admin/download-clients", list_clients);
        route!("POST /api/v1/admin/download-clients", create_client);
        route!("GET /api/v1/admin/download-clients/{id}", get_client);
        route!("PUT /api/v1/admin/download-clients/{id}", put_client);
        route!("DELETE /api/v1/admin/download-clients/{id}", delete_client);
        route!(
            "GET /api/v1/admin/download-clients/{id}/dependents",
            client_dependents
        );
        route!(
            "GET /api/v1/admin/download-clients/{id}/items",
            client_items
        );
        route!(
            "GET /api/v1/admin/download-clients/{id}/fast-start",
            get_fast_start
        );
        route!(
            "DELETE /api/v1/admin/download-clients/{id}/fast-start",
            clear_fast_start
        );
        route!("POST /api/v1/admin/download-client-tests", test_client);
        route!("GET /api/v1/admin/remote-path-mappings", list_mappings);
        route!("POST /api/v1/admin/remote-path-mappings", create_mapping);
        route!("PUT /api/v1/admin/remote-path-mappings/{id}", put_mapping);
        route!(
            "DELETE /api/v1/admin/remote-path-mappings/{id}",
            delete_mapping
        );
        route!("POST /api/v1/admin/release-searches", release_search);
        route!("GET /api/v1/admin/grabs", list_grabs);
        route!("POST /api/v1/admin/grabs", create_grab);
        route!("GET /api/v1/admin/grabs/{id}", get_grab);
        route!("DELETE /api/v1/admin/grabs/{id}", delete_grab);
        route!("POST /api/v1/admin/grabs/{id}/pause", pause_grab);
        route!("POST /api/v1/admin/grabs/{id}/resume", resume_grab);
        route!("POST /api/v1/admin/grabs/{id}/import", retry_grab_import);
        route!("GET /api/v1/admin/download-queue", queue);
        route!("GET /api/v1/admin/library-profiles", list_library_profiles);
        route!(
            "GET /api/v1/admin/libraries/{id}/quality-profile",
            get_library_profile
        );
        route!(
            "PUT /api/v1/admin/libraries/{id}/quality-profile",
            put_library_profile
        );
        route!(
            "DELETE /api/v1/admin/libraries/{id}/quality-profile",
            delete_library_profile
        );
        route!("GET /api/v1/admin/blocklist", list_blocklist);
        route!("DELETE /api/v1/admin/blocklist/{id}", delete_blocked);
    }

    // --- indexers -----------------------------------------------------

    /// The state shown with an indexer: its pauses and its use of the
    /// current limit window.
    async fn status_of(
        &self,
        s: &StoredIndexer,
        status: Option<crate::acquisition::health::Status>,
    ) -> Result<StatusBody, Failure> {
        use crate::acquisition::health::{HitKind, PauseReason};
        let id = s.row.id.as_str();
        let settings = &s.row.settings;
        let now = Timestamp::now();
        let status = match status {
            Some(status) => status,
            None => self.health.status(id).await.map_err(Failure::internal)?,
        };
        let window = settings.limit_period.duration();
        let queries = self
            .health
            .usage(id, HitKind::Query, window, now)
            .await
            .map_err(Failure::internal)?;
        let grabs = self
            .health
            .usage(id, HitKind::Grab, window, now)
            .await
            .map_err(Failure::internal)?;
        let query_full = queries.left(settings.query_limit) == Some(0);
        let grab_full = grabs.left(settings.grab_limit) == Some(0);
        let (state, paused_until) = match status.paused(now) {
            Some((PauseReason::Failing, until)) => ("failing", Some(until)),
            Some((PauseReason::Limit, until)) => ("limited", Some(until)),
            None if query_full => ("query_limit", queries.frees_at),
            None => (
                if status.grabs_paused(now).is_some() {
                    "grabs_limited"
                } else if grab_full {
                    "grab_limit"
                } else {
                    "ok"
                },
                None,
            ),
        };
        let grabs_paused_until =
            status
                .grabs_paused(now)
                .or(if grab_full { grabs.frees_at } else { None });
        Ok(StatusBody {
            state,
            paused_until,
            grabs_paused_until,
            failures: status.failures,
            last_error: status.last_error,
            last_failure_at: status.last_failure_at,
            queries_used: queries.used,
            queries_free_at: queries.frees_at,
            grabs_used: grabs.used,
            grabs_free_at: grabs.frees_at,
        })
    }

    async fn indexer_response(
        &self,
        code: StatusCode,
        s: &StoredIndexer,
    ) -> Result<Response, Failure> {
        let status = self.status_of(s, None).await?;
        Ok(api::write_json(code, &indexer_body(s, status)))
    }

    /// Refuses a `download_client_id` that names no client, or a client of
    /// the other protocol.
    async fn check_pinned_client(&self, settings: &IndexerSettings) -> Result<(), Failure> {
        let Some(client_id) = settings.download_client_id.as_deref() else {
            return Ok(());
        };
        let refuse = |message: String| -> Failure {
            api::Invalid::new(
                "download_client_id",
                api::Expected::String,
                api::Got::Invalid,
            )
            .error(ErrorCode::InvalidIndexer, message)
            .into()
        };
        match self.store.get_client(client_id).await {
            Ok(client) => {
                let wanted = settings.indexer_kind().protocol();
                if client.settings.client_kind().protocol() != wanted {
                    return Err(refuse(format!(
                        "{} does not take {} releases",
                        client.settings.name,
                        protocol_key(wanted)
                    )));
                }
                Ok(())
            }
            Err(Error::NotFound) => Err(refuse("no download client has that id".into())),
            Err(e) => Err(Failure::internal(e)),
        }
    }

    async fn list_indexers(&self, _request: Request) -> Result<Response, Failure> {
        let stored = self
            .store
            .list_indexers()
            .await
            .map_err(map_error(INDEXER_TAKEN))?;
        let mut statuses = self.health.statuses().await.map_err(Failure::internal)?;
        let mut bodies = Vec::with_capacity(stored.len());
        for s in &stored {
            let status = statuses.remove(&s.row.id).unwrap_or_default();
            bodies.push(self.status_of(s, Some(status)).await?);
        }
        let items: Vec<IndexerBody> = stored
            .iter()
            .zip(bodies)
            .map(|(s, status)| indexer_body(s, status))
            .collect();
        Ok(api::write_json(StatusCode::OK, &json!({ "items": items })))
    }

    async fn get_indexer(&self, request: Request) -> Result<Response, Failure> {
        let id = id_param(&request);
        let stored = self.store.get_indexer(&id).await.map_err(lookup_error(
            "indexer",
            &id,
            INDEXER_TAKEN,
        ))?;
        self.indexer_response(StatusCode::OK, &stored).await
    }

    async fn create_indexer(&self, request: Request) -> Result<Response, Failure> {
        let input: IndexerInput = api::decode_json(request).await?;
        let (settings, secret) = input.check()?;
        self.check_pinned_client(&settings).await?;
        let stored = self
            .store
            .create_indexer(
                &crate::catalog::new_id(),
                &settings,
                &secret.unwrap_or_default(),
                Timestamp::now(),
            )
            .await
            .map_err(map_error(INDEXER_TAKEN))?;
        self.indexer_response(StatusCode::CREATED, &stored).await
    }

    async fn put_indexer(&self, request: Request) -> Result<Response, Failure> {
        let id = id_param(&request);
        let input: IndexerInput = api::decode_json(request).await?;
        let (settings, secret) = input.check()?;
        self.check_pinned_client(&settings).await?;
        let stored = self
            .store
            .update_indexer(&id, &settings, secret.as_ref(), Timestamp::now())
            .await
            .map_err(lookup_error("indexer", &id, INDEXER_TAKEN))?;
        self.indexer_response(StatusCode::OK, &stored).await
    }

    /// Clears the indexer's pauses and failure count, and its cached
    /// results, so the next search asks it.
    async fn resume_indexer(&self, request: Request) -> Result<Response, Failure> {
        let id = id_param(&request);
        let stored = self.store.get_indexer(&id).await.map_err(lookup_error(
            "indexer",
            &id,
            INDEXER_TAKEN,
        ))?;
        self.health.resume(&id).await.map_err(Failure::internal)?;
        self.health
            .clear_cache(&id)
            .await
            .map_err(Failure::internal)?;
        self.indexer_response(StatusCode::OK, &stored).await
    }

    async fn delete_indexer(&self, request: Request) -> Result<Response, Failure> {
        let id = id_param(&request);
        self.store.delete_indexer(&id).await.map_err(lookup_error(
            "indexer",
            &id,
            INDEXER_TAKEN,
        ))?;
        Ok(no_content())
    }

    async fn test_indexer(&self, request: Request) -> Result<Response, Failure> {
        let input: IndexerInput = api::decode_json(request).await?;
        let (settings, secret) = input.check()?;
        let saved = match input.id.as_deref() {
            Some(id) => Some(self.store.get_indexer(id).await.map_err(lookup_error(
                "indexer",
                id,
                INDEXER_TAKEN,
            ))?),
            None => None,
        };
        let secret = secret
            .or_else(|| saved.as_ref().map(|s| s.row.secret.clone()))
            .unwrap_or_default();
        match indexer::fetch_caps(&self.indexer_http, &settings.feed(&secret)).await {
            Ok(caps) => {
                // Keep the caps when they belong to the saved indexer as it
                // is stored (same server and key).
                if let Some(saved) = &saved {
                    let s = &saved.row.settings;
                    if s.base_url == settings.base_url
                        && s.api_path == settings.api_path
                        && s.kind == settings.kind
                        && saved.row.secret == secret
                    {
                        self.store
                            .set_caps(&saved.row.id, &caps)
                            .await
                            .map_err(map_error(INDEXER_TAKEN))?;
                        // It answered: it is not failing or limited now.
                        self.health
                            .resume(&saved.row.id)
                            .await
                            .map_err(Failure::internal)?;
                    }
                }
                Ok(api::write_json(
                    StatusCode::OK,
                    &json!({ "ok": true, "caps": caps }),
                ))
            }
            Err(e) => Ok(api::write_json(
                StatusCode::OK,
                &json!({ "ok": false, "error": indexer_problem(&e) }),
            )),
        }
    }

    // --- download clients ---------------------------------------------

    async fn list_clients(&self, _request: Request) -> Result<Response, Failure> {
        let stored = self
            .store
            .list_clients()
            .await
            .map_err(map_error(CLIENT_TAKEN))?;
        let items: Vec<ClientBody> = stored.iter().map(client_body).collect();
        Ok(api::write_json(StatusCode::OK, &json!({ "items": items })))
    }

    async fn get_client(&self, request: Request) -> Result<Response, Failure> {
        let id = id_param(&request);
        let stored = self.store.get_client(&id).await.map_err(lookup_error(
            "download client",
            &id,
            CLIENT_TAKEN,
        ))?;
        Ok(api::write_json(StatusCode::OK, &client_body(&stored)))
    }

    async fn create_client(&self, request: Request) -> Result<Response, Failure> {
        let input: ClientInput = api::decode_json(request).await?;
        let (settings, secret) = input.check()?;
        let stored = self
            .store
            .create_client(
                &crate::catalog::new_id(),
                &settings,
                &secret.unwrap_or_default(),
                Timestamp::now(),
            )
            .await
            .map_err(map_error(CLIENT_TAKEN))?;
        self.notify_clients_changed();
        Ok(api::write_json(StatusCode::CREATED, &client_body(&stored)))
    }

    async fn put_client(&self, request: Request) -> Result<Response, Failure> {
        let id = id_param(&request);
        let choice = Dependents::of(&request)?;
        let created_by = created_by(&request);
        let input: ClientInput = api::decode_json(request).await?;
        let (settings, secret) = input.check()?;
        let clients = self
            .store
            .list_clients()
            .await
            .map_err(map_error(CLIENT_TAKEN))?;
        let before = clients.iter().find(|c| c.id == id).cloned();
        let gone = before.as_ref().and_then(|b| {
            let after = Stored {
                settings: settings.clone(),
                secret: secret.clone().unwrap_or_else(|| b.secret.clone()),
                ..b.clone()
            };
            stream_sources::gone_on_update(&clients, &id, &after)
        });
        let plan = self.dependents_plan(&id, gone.as_ref(), choice).await?;
        let stored = self
            .store
            .update_client(&id, &settings, secret.as_ref(), Timestamp::now())
            .await
            .map_err(lookup_error("download client", &id, CLIENT_TAKEN))?;
        self.source_gone(&id, gone, plan, &created_by).await;
        self.notify_clients_changed();
        // A new Usenet provider: suspect and inconclusive files start over.
        let moved = before.is_some_and(|b| {
            let (old, new) = (&b.settings, &stored.settings);
            new.client_kind() == download::ClientKind::BuiltinUsenet
                && (old.host != new.host || old.port != new.port || old.username != new.username)
        });
        if moved {
            let db = self.store.db();
            if let Err(e) =
                crate::acquisition::usenet_health::provider_changed(&db, Timestamp::now().0).await
            {
                tracing::warn!(error = %e, "usenet health: cannot reset after a provider change");
            }
        }
        Ok(api::write_json(StatusCode::OK, &client_body(&stored)))
    }

    async fn delete_client(&self, request: Request) -> Result<Response, Failure> {
        let id = id_param(&request);
        let choice = Dependents::of(&request)?;
        let created_by = created_by(&request);
        let clients = self
            .store
            .list_clients()
            .await
            .map_err(map_error(CLIENT_TAKEN))?;
        let gone = stream_sources::gone_on_delete(&clients, &id);
        let plan = self.dependents_plan(&id, gone.as_ref(), choice).await?;
        self.store.delete_client(&id).await.map_err(lookup_error(
            "download client",
            &id,
            CLIENT_TAKEN,
        ))?;
        self.source_gone(&id, gone, plan, &created_by).await;
        Ok(no_content())
    }

    async fn client_dependents(&self, request: Request) -> Result<Response, Failure> {
        let id = id_param(&request);
        let clients = self
            .store
            .list_clients()
            .await
            .map_err(map_error(CLIENT_TAKEN))?;
        if !clients.iter().any(|c| c.id == id) {
            return Err(lookup_error("download client", &id, CLIENT_TAKEN)(
                Error::NotFound,
            ));
        }
        let gone = stream_sources::gone_on_delete(&clients, &id);
        let counts =
            stream_sources::dependents(&self.store.db(), &id, gone.as_ref(), Timestamp::now().0)
                .await
                .map_err(Failure::internal)?;
        Ok(api::write_json(StatusCode::OK, &counts))
    }

    /// Before client `id` loses source `gone`: 409 `client_has_dependents`
    /// when something depends on it and `choice` is not set; for
    /// `redownload`, the files to remove (listed now, before the change).
    async fn dependents_plan(
        &self,
        id: &str,
        gone: Option<&stream_sources::Source>,
        choice: Option<Dependents>,
    ) -> Result<Option<crate::acquisition::client_redownload::Plan>, Failure> {
        let db = self.store.db();
        let now = Timestamp::now().0;
        let counts = stream_sources::dependents(&db, id, gone, now)
            .await
            .map_err(Failure::internal)?;
        if !counts.any() {
            return Ok(None);
        }
        match choice {
            None => Err(api::conflict(
                ErrorCode::ClientHasDependents,
                format!(
                    "{} library files stream from this download client; \
                     set dependents to keep or redownload",
                    counts.files
                ),
            )
            .with_details(counts)
            .into()),
            Some(Dependents::Keep) => Ok(None),
            Some(Dependents::Redownload) => {
                let Some(gone) = gone else { return Ok(None) };
                let files = stream_sources::files(&db, gone, now)
                    .await
                    .map_err(Failure::internal)?;
                if files.is_empty() {
                    return Ok(None);
                }
                if self.scheduler.is_none() {
                    return Err(Failure::internal(std::io::Error::other(
                        "no scheduler runs the redownload job",
                    )));
                }
                Ok(Some(crate::acquisition::client_redownload::Plan {
                    client_id: id.to_string(),
                    files,
                }))
            }
        }
    }

    /// After client `id` lost source `gone`: stops the Usenet engine of a
    /// provider no client has now, and starts the redownload job of `plan`.
    /// The torrent engine serves the whole process and keeps running. The
    /// client change is saved by now, so a failure here is logged.
    async fn source_gone(
        &self,
        id: &str,
        gone: Option<stream_sources::Source>,
        plan: Option<crate::acquisition::client_redownload::Plan>,
        created_by: &str,
    ) {
        match &gone {
            Some(stream_sources::Source::Usenet(key)) => {
                crate::download::engine_usenet::stop(key).await;
            }
            Some(stream_sources::Source::Torrent) => {
                tracing::info!(client = %id, "the last built-in torrent client is gone; the torrent engine keeps running until restart");
            }
            None => {}
        }
        if let (Some(plan), Some(scheduler)) = (plan, &self.scheduler) {
            if let Err(e) =
                crate::acquisition::client_redownload::start(scheduler, &plan, created_by).await
            {
                tracing::warn!(client = %id, error = %e, "cannot start the redownload of a removed source");
            }
        }
    }

    fn notify_clients_changed(&self) {
        if let Some(changed) = &self.clients_changed {
            changed();
        }
    }

    async fn mappings(&self) -> Result<Vec<RemotePathMapping>, Failure> {
        Ok(self
            .store
            .list_mappings()
            .await
            .map_err(map_error(MAPPING_TAKEN))?
            .into_iter()
            .map(|m| RemotePathMapping {
                host: m.mapping.host,
                remote_path: m.mapping.remote_path,
                local_path: m.mapping.local_path,
            })
            .collect())
    }

    async fn client_items(&self, request: Request) -> Result<Response, Failure> {
        let id = id_param(&request);
        let stored = self.store.get_client(&id).await.map_err(lookup_error(
            "download client",
            &id,
            CLIENT_TAKEN,
        ))?;
        let client = download::build(
            stored.settings.client_kind(),
            stored.settings.connection(&stored.secret),
            self.client_http.clone(),
        );
        let items: Vec<DownloadItem> = client.items().await.map_err(|e| {
            let problem = client_problem(&e);
            Failure::from(
                api::Error::new(ErrorCode::DownloadClientError, problem.message.clone())
                    .with_details(json!({ "reason": problem.code })),
            )
        })?;
        let mappings = self.mappings().await?;
        let host = stored.settings.host.as_str();
        let body: Vec<ItemBody> = items
            .iter()
            .map(|i| ItemBody {
                id: &i.id,
                title: &i.title,
                category: &i.category,
                status: i.status,
                total_bytes: i.total_bytes,
                remaining_bytes: i.remaining_bytes,
                eta_seconds: i.eta.map(|d| d.as_secs()),
                output_path: i.output_path.as_deref(),
                local_path: i
                    .output_path
                    .as_deref()
                    .map(|p| map_path(&mappings, host, p)),
                message: i.message.as_deref(),
                seeding: i.seeding,
                step: i.step.as_deref(),
                step_percent: i.step_percent,
            })
            .collect();
        Ok(api::write_json(StatusCode::OK, &json!({ "items": body })))
    }

    async fn test_client(&self, request: Request) -> Result<Response, Failure> {
        let input: ClientInput = api::decode_json(request).await?;
        let (settings, secret) = input.check()?;
        let saved_secret: Option<Secret> = match input.id.as_deref() {
            Some(id) => Some(
                self.store
                    .get_client(id)
                    .await
                    .map_err(lookup_error("download client", id, CLIENT_TAKEN))?
                    .secret,
            ),
            None => None,
        };
        let secret = secret.or(saved_secret).unwrap_or_default();
        let client = download::build(
            settings.client_kind(),
            settings.connection(&secret),
            self.client_http.clone(),
        );
        let status = match client.test().await {
            Ok(status) => status,
            Err(e) => {
                return Ok(api::write_json(
                    StatusCode::OK,
                    &json!({ "ok": false, "error": client_problem(&e) }),
                ))
            }
        };
        let mappings = self.mappings().await?;
        let mut dirs = Vec::new();
        for remote in &status.output_dirs {
            let local = map_path(&mappings, &settings.host, remote);
            let readable = readable_dir(&local).await;
            dirs.push(json!({ "remote": remote, "local": local, "readable": readable }));
        }
        Ok(api::write_json(
            StatusCode::OK,
            &json!({ "ok": true, "version": status.version, "output_dirs": dirs }),
        ))
    }

    // --- library default profiles -------------------------------------

    async fn list_library_profiles(&self, _request: Request) -> Result<Response, Failure> {
        let items: Vec<serde_json::Value> = self
            .store
            .library_profiles()
            .await
            .map_err(map_error(MAPPING_TAKEN))?
            .into_iter()
            .map(|(library_id, profile_id)| json!({ "library_id": library_id, "profile_id": profile_id }))
            .collect();
        Ok(api::write_json(StatusCode::OK, &json!({ "items": items })))
    }

    async fn get_library_profile(&self, request: Request) -> Result<Response, Failure> {
        let id = id_param(&request);
        let profile = self
            .store
            .library_profile(&id)
            .await
            .map_err(map_error(MAPPING_TAKEN))?;
        Ok(api::write_json(
            StatusCode::OK,
            &json!({ "profile_id": profile }),
        ))
    }

    async fn put_library_profile(&self, request: Request) -> Result<Response, Failure> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Body {
            #[serde(default)]
            profile_id: String,
        }
        let id = id_param(&request);
        let body: Body = api::decode_json(request).await?;
        let profile = body.profile_id.trim().to_string();
        if profile.is_empty() {
            return Err(
                api::Invalid::new("profile_id", api::Expected::String, api::Got::Missing)
                    .error(ErrorCode::InvalidRequest, "profile_id is required")
                    .into(),
            );
        }
        self.store
            .set_library_profile(&id, &profile)
            .await
            .map_err(|e| match e {
                Error::NotFound => Failure::from(api::not_found(
                    "library or profile",
                    &id,
                    "no such library or profile",
                )),
                other => Failure::internal(other),
            })?;
        Ok(api::write_json(
            StatusCode::OK,
            &json!({ "profile_id": profile }),
        ))
    }

    async fn delete_library_profile(&self, request: Request) -> Result<Response, Failure> {
        let id = id_param(&request);
        self.store
            .clear_library_profile(&id)
            .await
            .map_err(map_error(MAPPING_TAKEN))?;
        Ok(no_content())
    }

    // --- remote path mappings -----------------------------------------

    async fn list_mappings(&self, _request: Request) -> Result<Response, Failure> {
        let stored = self
            .store
            .list_mappings()
            .await
            .map_err(map_error(MAPPING_TAKEN))?;
        let items: Vec<MappingBody> = stored.iter().map(mapping_body).collect();
        Ok(api::write_json(StatusCode::OK, &json!({ "items": items })))
    }

    async fn create_mapping(&self, request: Request) -> Result<Response, Failure> {
        let input: MappingSettings = api::decode_json(request).await?;
        let mapping = input.check()?;
        let stored = self
            .store
            .create_mapping(&crate::catalog::new_id(), &mapping, Timestamp::now())
            .await
            .map_err(map_error(MAPPING_TAKEN))?;
        Ok(api::write_json(StatusCode::CREATED, &mapping_body(&stored)))
    }

    async fn put_mapping(&self, request: Request) -> Result<Response, Failure> {
        let id = id_param(&request);
        let input: MappingSettings = api::decode_json(request).await?;
        let mapping = input.check()?;
        let stored = self
            .store
            .update_mapping(&id, &mapping, Timestamp::now())
            .await
            .map_err(lookup_error("remote path mapping", &id, MAPPING_TAKEN))?;
        Ok(api::write_json(StatusCode::OK, &mapping_body(&stored)))
    }

    async fn delete_mapping(&self, request: Request) -> Result<Response, Failure> {
        let id = id_param(&request);
        self.store.delete_mapping(&id).await.map_err(lookup_error(
            "remote path mapping",
            &id,
            MAPPING_TAKEN,
        ))?;
        Ok(no_content())
    }
}

/// Whether moss can list `path` as a folder.
async fn readable_dir(path: &str) -> bool {
    tokio::fs::read_dir(path).await.is_ok()
}

/// The id of the user who sent `request`; empty when unknown.
fn created_by(request: &Request) -> String {
    crate::platform::identity::user_from(request.extensions())
        .map(|u| u.id.clone())
        .unwrap_or_default()
}

pub(super) fn no_content() -> Response {
    let mut response = Response::new(axum::body::Body::empty());
    *response.status_mut() = StatusCode::NO_CONTENT;
    response
}

pub(super) fn id_param(request: &Request) -> String {
    crate::http::path_value(request.extensions(), "id")
        .unwrap_or_default()
        .to_string()
}

#[cfg(test)]
mod fast_start_tests;
#[cfg(test)]
mod tests;
