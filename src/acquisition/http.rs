//! The request routes.
//!
//! Signed-in users:
//! - `POST /api/v1/requests`: ask for a film or for episodes of a season.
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

use super::requests::{Actor, NewRequest, RequestError, RequestRecord, Requests};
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
}

impl Handler {
    /// A handler over `requests`.
    pub fn new(requests: Arc<Requests>) -> Handler {
        Handler { requests }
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
        let library_id = body.library_id.trim().to_string();
        if library_id.is_empty() {
            return Err(invalid(
                "library_id",
                Got::Missing,
                "library_id is required",
            ));
        }
        if body.episodes.len() > 1000 {
            return Err(invalid("episodes", Got::TooLong, "at most 1000 episodes"));
        }
        if !body.episodes.is_empty() && body.season.is_none() {
            return Err(invalid(
                "season",
                Got::Missing,
                "episodes need their season",
            ));
        }
        let new = NewRequest {
            metadata_id,
            library_id,
            profile_id: body
                .profile_id
                .map(|p| p.trim().to_string())
                .filter(|p| !p.is_empty()),
            season: body.season,
            episodes: body.episodes,
        };
        let record = self
            .requests
            .create(&actor, new)
            .await
            .map_err(map_error(""))?;
        self.one(StatusCode::CREATED, &record).await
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
