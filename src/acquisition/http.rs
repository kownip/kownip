//! The request routes.
//!
//! Signed-in users:
//! - `POST /api/v1/requests`: ask for a film or for seasons or episodes of
//!   a show.
//! - `GET /api/v1/requests/options?metadata_id=`: what the caller may pick
//!   when requesting a title, with the defaults.
//! - `GET /api/v1/requests`: my requests (`?all=true`: everyone's, for an
//!   administrator).
//! - `GET /api/v1/requests/{id}`, `DELETE /api/v1/requests/{id}` (cancel).
//!
//! Administrators:
//! - `POST /api/v1/admin/requests/{id}/approve`, `.../decline`,
//!   `.../search`.

use std::sync::Arc;

use axum::extract::Request;
use axum::response::Response;
use http::StatusCode;
use serde::{Deserialize, Serialize};
use serde_json::json;

use super::requests::{
    Actor, NewRequest, RequestError, RequestRecord, Requests, TitleOptions, MINIMUM_AVAILABILITY,
    MONITOR_NEW_SEASONS, MONITOR_VALUES, SERIES_TYPES,
};
use crate::accounts::permissions::{self, REQUEST_ADVANCED};
use crate::platform::api::{self, ErrorCode, Expected, Failure, Got, Invalid};
use crate::platform::identity::user_from;
use crate::server::{add, Level};
use crate::timestamp::Timestamp;

/// The body of a new request.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct NewBody {
    #[serde(default)]
    metadata_id: String,
    #[serde(default)]
    library_id: String,
    #[serde(default)]
    profile_id: Option<String>,
    #[serde(default)]
    season: Option<u32>,
    #[serde(default)]
    episodes: Vec<u32>,
    #[serde(default)]
    seasons: Vec<u32>,
    // The advanced fields: they need the `request_advanced` permission.
    #[serde(default)]
    client_id: Option<String>,
    #[serde(default)]
    tags: Option<Vec<String>>,
    #[serde(default)]
    folder: Option<String>,
    #[serde(default)]
    search: Option<bool>,
    #[serde(default)]
    monitor: Option<String>,
    #[serde(default)]
    monitor_new_seasons: Option<String>,
    #[serde(default)]
    series_type: Option<String>,
    #[serde(default)]
    minimum_availability: Option<String>,
}

impl NewBody {
    /// The first advanced field the body sets, if any.
    fn advanced_field(&self) -> Option<&'static str> {
        [
            ("profile_id", self.profile_id.is_some()),
            ("client_id", self.client_id.is_some()),
            ("tags", self.tags.is_some()),
            ("folder", self.folder.is_some()),
            ("search", self.search.is_some()),
            ("monitor", self.monitor.is_some()),
            ("monitor_new_seasons", self.monitor_new_seasons.is_some()),
            ("series_type", self.series_type.is_some()),
            ("minimum_availability", self.minimum_availability.is_some()),
        ]
        .into_iter()
        .find(|(_, set)| *set)
        .map(|(field, _)| field)
    }
}

/// `value` when it is one of `allowed`, else a 400 on `field`.
fn one_of(
    field: &'static str,
    value: Option<String>,
    allowed: &'static [&'static str],
) -> Result<Option<String>, Failure> {
    match value {
        None => Ok(None),
        Some(v) if allowed.contains(&v.as_str()) => Ok(Some(v)),
        Some(v) => Err(Invalid::new(field, Expected::OneOf, Got::Unknown)
            .allowed(allowed.iter().copied())
            .error(
                ErrorCode::InvalidRequest,
                format!("{field} {v:?} is not one of {}", allowed.join(", ")),
            )
            .into()),
    }
}

/// The body of a decline.
#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct DeclineBody {
    #[serde(default)]
    reason: Option<String>,
}

/// A request as the routes show it.
#[derive(Serialize)]
struct RequestView<'a> {
    id: &'a str,
    user_id: &'a str,
    /// The requester's display name; `None` when the user is gone.
    requested_by: Option<String>,
    metadata_id: &'a str,
    /// The title's name and year; `None` when the title is gone.
    title: Option<String>,
    year: Option<u16>,
    kind: &'a str,
    library_id: &'a str,
    profile_id: &'a str,
    season: Option<u32>,
    episodes: &'a [u32],
    state: &'a str,
    reason: Option<&'a str>,
    grab_id: Option<&'a str>,
    approved_by: Option<&'a str>,
    searched_at: Option<Timestamp>,
    created_at: Timestamp,
    updated_at: Timestamp,
    /// The options the request was made with.
    options: &'a TitleOptions,
}

/// Names to show with requests: titles by metadata id, users by id.
#[derive(Default)]
struct Names {
    titles: std::collections::HashMap<String, (String, Option<u16>)>,
    users: std::collections::HashMap<String, String>,
}

fn view<'a>(r: &'a RequestRecord, names: &Names) -> RequestView<'a> {
    let title = names.titles.get(&r.metadata_id);
    RequestView {
        id: &r.id,
        user_id: &r.user_id,
        requested_by: names.users.get(&r.user_id).cloned(),
        metadata_id: &r.metadata_id,
        title: title.map(|t| t.0.clone()),
        year: title.and_then(|t| t.1),
        kind: &r.kind,
        library_id: &r.library_id,
        profile_id: &r.profile_id,
        season: r.season,
        episodes: &r.episodes,
        state: &r.state,
        reason: r.reason.as_deref(),
        grab_id: r.grab_id.as_deref(),
        approved_by: r.approved_by.as_deref(),
        searched_at: r.searched_at,
        created_at: r.created_at,
        updated_at: r.updated_at,
        options: &r.options,
    }
}

fn invalid(field: &'static str, got: Got, message: impl Into<String>) -> Failure {
    Invalid::new(field, Expected::String, got)
        .error(ErrorCode::InvalidRequest, message)
        .into()
}

fn map_error(id: &str) -> impl Fn(RequestError) -> Failure + '_ {
    move |e| match e {
        RequestError::NoTitle => invalid("metadata_id", Got::Unknown, "no such title"),
        RequestError::NoLibrary => invalid("library_id", Got::Unknown, "no such library"),
        RequestError::NoProfile => invalid("profile_id", Got::Unknown, "no such quality profile"),
        RequestError::Mismatch(m) => invalid("metadata_id", Got::Mismatch, m),
        RequestError::NotFound => api::not_found("request", id, "request not found").into(),
        RequestError::WrongState(s) => {
            api::conflict(ErrorCode::RequestState, format!("the request is {s}"))
                .with_details(json!({ "state": s }))
                .into()
        }
        RequestError::Invalid(field, m) => invalid(field, Got::Invalid, m),
        RequestError::FolderTaken(folder) => api::conflict(
            ErrorCode::FolderTaken,
            format!("the library already holds a folder {folder:?} with other files"),
        )
        .with_details(json!({ "path": folder }))
        .into(),
        RequestError::Store(_) => Failure::internal(e),
    }
}

fn actor(request: &Request) -> Actor {
    match user_from(request.extensions()) {
        Some(u) => Actor {
            id: u.id.clone(),
            is_admin: u.is_admin,
        },
        None => Actor {
            id: String::new(),
            is_admin: false,
        },
    }
}

fn id_param(request: &Request) -> String {
    crate::http::path_value(request.extensions(), "id")
        .unwrap_or_default()
        .to_string()
}

/// Serves the request routes.
pub struct Handler {
    requests: Arc<Requests>,
    permissions: Option<permissions::Store>,
}

impl Handler {
    /// A handler over `requests`. Without [`Self::with_permissions`] only
    /// administrators have `request_advanced`.
    pub fn new(requests: Arc<Requests>) -> Handler {
        Handler {
            requests,
            permissions: None,
        }
    }

    /// Reads users' permissions from `store`.
    pub fn with_permissions(mut self, store: permissions::Store) -> Handler {
        self.permissions = Some(store);
        self
    }

    /// Whether `actor` has `request_advanced`.
    async fn advanced(&self, actor: &Actor) -> Result<bool, Failure> {
        if actor.is_admin {
            return Ok(true);
        }
        match &self.permissions {
            Some(store) => store
                .has(&actor.id, false, REQUEST_ADVANCED)
                .await
                .map_err(Failure::internal),
            None => Ok(false),
        }
    }

    /// The names shown with `records`.
    async fn names(&self, records: &[RequestRecord]) -> Result<Names, Failure> {
        let ids: Vec<&str> = records.iter().map(|r| r.metadata_id.as_str()).collect();
        Ok(Names {
            titles: self.requests.title_names(&ids).await,
            users: self
                .requests
                .store()
                .user_names()
                .await
                .map_err(Failure::internal)?,
        })
    }

    /// One request as the routes show it.
    async fn one(&self, status: StatusCode, r: &RequestRecord) -> Result<Response, Failure> {
        let names = self.names(std::slice::from_ref(r)).await?;
        Ok(api::write_json(status, &view(r, &names)))
    }

    /// Registers the routes on `mux`.
    pub fn routes(self, mux: &mut api::Mux) {
        let handler = Arc::new(self);
        macro_rules! route {
            ($pattern:literal, $level:expr, $method:ident) => {{
                let h = Arc::clone(&handler);
                add(mux, $pattern, $level, move |request| {
                    let h = Arc::clone(&h);
                    async move { api::finish(h.$method(request).await) }
                });
            }};
        }
        route!("POST /api/v1/requests", Level::User, create);
        route!("GET /api/v1/requests/options", Level::User, options);
        route!("GET /api/v1/requests", Level::User, list);
        route!("GET /api/v1/requests/{id}", Level::User, get);
        route!("DELETE /api/v1/requests/{id}", Level::User, cancel);
        route!(
            "POST /api/v1/admin/requests/{id}/approve",
            Level::Admin,
            approve
        );
        route!(
            "POST /api/v1/admin/requests/{id}/decline",
            Level::Admin,
            decline
        );
        route!(
            "POST /api/v1/admin/requests/{id}/search",
            Level::Admin,
            search
        );
    }

    async fn create(&self, request: Request) -> Result<Response, Failure> {
        let actor = actor(&request);
        let body: NewBody = api::decode_json(request).await?;
        let metadata_id = body.metadata_id.trim().to_string();
        if metadata_id.is_empty() {
            return Err(invalid(
                "metadata_id",
                Got::Missing,
                "metadata_id is required",
            ));
        }
        if let Some(field) = body.advanced_field() {
            if !self.advanced(&actor).await? {
                return Err(api::error(
                    ErrorCode::MissingPermission,
                    format!("{field} needs the {REQUEST_ADVANCED} permission"),
                )
                .with_details(json!({ "permission": REQUEST_ADVANCED, "field": field }))
                .into());
            }
        }
        let library_id = body.library_id.trim().to_string();
        if body.episodes.len() > 1000 {
            return Err(invalid("episodes", Got::TooLong, "at most 1000 episodes"));
        }
        if body.seasons.len() > 1000 {
            return Err(invalid("seasons", Got::TooLong, "at most 1000 seasons"));
        }
        if !body.episodes.is_empty() && body.season.is_none() {
            return Err(invalid(
                "season",
                Got::Missing,
                "episodes need their season",
            ));
        }
        let folder = match body.folder {
            None => None,
            Some(folder) => {
                if let Some(problem) = crate::admin::titles::moving::folder_name_problem(&folder) {
                    let got = if folder.is_empty() {
                        Got::Missing
                    } else if folder.len() > crate::admin::titles::moving::MAX_FOLDER_NAME {
                        Got::TooLong
                    } else {
                        Got::Malformed
                    };
                    return Err(Invalid::new("folder", Expected::String, got)
                        .range(1, crate::admin::titles::moving::MAX_FOLDER_NAME)
                        .error(ErrorCode::InvalidRequest, format!("folder: {problem}"))
                        .into());
                }
                Some(folder)
            }
        };
        let tags = match body.tags {
            None => Vec::new(),
            Some(tags) => super::tags::check(ErrorCode::InvalidRequest, "tags", &tags)?,
        };
        let options = TitleOptions {
            client_id: body
                .client_id
                .map(|c| c.trim().to_string())
                .filter(|c| !c.is_empty()),
            tags,
            folder,
            monitor: one_of("monitor", body.monitor, MONITOR_VALUES)?,
            monitor_new_seasons: one_of(
                "monitor_new_seasons",
                body.monitor_new_seasons,
                MONITOR_NEW_SEASONS,
            )?,
            series_type: one_of("series_type", body.series_type, SERIES_TYPES)?,
            minimum_availability: one_of(
                "minimum_availability",
                body.minimum_availability,
                MINIMUM_AVAILABILITY,
            )?,
            search: body.search.unwrap_or(true),
            applied: false,
        };
        let new = NewRequest {
            metadata_id,
            library_id,
            profile_id: body
                .profile_id
                .map(|p| p.trim().to_string())
                .filter(|p| !p.is_empty()),
            season: body.season,
            episodes: body.episodes,
            seasons: body.seasons,
            options,
        };
        let records = self
            .requests
            .create_all(&actor, new)
            .await
            .map_err(map_error(""))?;
        let names = self.names(&records).await?;
        let first = &records[0];
        let mut out = serde_json::to_value(view(first, &names)).map_err(Failure::internal)?;
        if records.len() > 1 {
            let also: Vec<RequestView> = records[1..].iter().map(|r| view(r, &names)).collect();
            out["also_created"] = serde_json::to_value(also).map_err(Failure::internal)?;
        }
        Ok(api::write_json(StatusCode::CREATED, &out))
    }

    async fn options(&self, request: Request) -> Result<Response, Failure> {
        let actor = actor(&request);
        let metadata_id = crate::admin::jobsapi::query_param(&request, "metadata_id")?
            .map(|m| m.trim().to_string())
            .unwrap_or_default();
        if metadata_id.is_empty() {
            return Err(invalid(
                "metadata_id",
                Got::Missing,
                "metadata_id is required",
            ));
        }
        let advanced = self.advanced(&actor).await?;
        let options = self
            .requests
            .options(&actor, advanced, &metadata_id)
            .await
            .map_err(map_error(""))?;
        Ok(api::write_json(StatusCode::OK, &options))
    }

    async fn list(&self, request: Request) -> Result<Response, Failure> {
        let actor = actor(&request);
        let all = request
            .uri()
            .query()
            .is_some_and(|q| q.split('&').any(|p| p == "all=true"));
        let user = if all && actor.is_admin {
            None
        } else {
            Some(actor.id.as_str())
        };
        let records = self
            .requests
            .store()
            .list(user)
            .await
            .map_err(Failure::internal)?;
        let names = self.names(&records).await?;
        let items: Vec<RequestView> = records.iter().map(|r| view(r, &names)).collect();
        Ok(api::write_json(StatusCode::OK, &json!({ "items": items })))
    }

    async fn get(&self, request: Request) -> Result<Response, Failure> {
        let actor = actor(&request);
        let id = id_param(&request);
        let r = self
            .requests
            .get_for(&actor, &id)
            .await
            .map_err(map_error(&id))?;
        self.one(StatusCode::OK, &r).await
    }

    async fn cancel(&self, request: Request) -> Result<Response, Failure> {
        let actor = actor(&request);
        let id = id_param(&request);
        let r = self
            .requests
            .cancel(&actor, &id)
            .await
            .map_err(map_error(&id))?;
        self.one(StatusCode::OK, &r).await
    }

    async fn approve(&self, request: Request) -> Result<Response, Failure> {
        let actor = actor(&request);
        let id = id_param(&request);
        let r = self
            .requests
            .approve(&actor, &id)
            .await
            .map_err(map_error(&id))?;
        self.one(StatusCode::OK, &r).await
    }

    async fn decline(&self, request: Request) -> Result<Response, Failure> {
        let id = id_param(&request);
        let body: DeclineBody = if request
            .headers()
            .get(http::header::CONTENT_LENGTH)
            .is_some_and(|v| v != "0")
        {
            api::decode_json(request).await?
        } else {
            DeclineBody::default()
        };
        let reason = body
            .reason
            .map(|r| r.trim().to_string())
            .filter(|r| !r.is_empty());
        if reason.as_ref().is_some_and(|r| r.chars().count() > 500) {
            return Err(invalid(
                "reason",
                Got::TooLong,
                "reason has at most 500 characters",
            ));
        }
        let r = self
            .requests
            .decline(&id, reason)
            .await
            .map_err(map_error(&id))?;
        self.one(StatusCode::OK, &r).await
    }

    async fn search(&self, request: Request) -> Result<Response, Failure> {
        let id = id_param(&request);
        let r = self
            .requests
            .search_now(&id)
            .await
            .map_err(map_error(&id))?;
        self.one(StatusCode::OK, &r).await
    }
}
