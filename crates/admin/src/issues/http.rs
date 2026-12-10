//! The issue routes:
//!
//! - `POST /api/v1/issues`: any signed-in user sends an error to the admin.
//! - `GET /api/v1/admin/issues`, `.../summary`, `.../{id}`, `PATCH` and
//!   `DELETE .../{id}`: admins read, resolve and delete issues.

use std::sync::Arc;

use axum::extract::{Path, Request, State};
use axum::response::Response;
use http::StatusCode;
use serde::{Deserialize, Serialize};

use moss_platform::api::{self, Expected, Failure, Got, Invalid, Level, Query};
use moss_platform::identity::CurrentUser;
use moss_platform::timestamp::Timestamp;

use super::{Issue, SendBody, Service, Status};

/// The default page size of the issue list.
pub const DEFAULT_LIMIT: i64 = 50;
/// The largest page of the issue list.
pub const MAX_LIMIT: i64 = 200;

/// Serves the issue routes.
pub struct Handler {
    svc: Arc<Service>,
}

impl Handler {
    /// A handler over `svc`.
    pub fn new(svc: Arc<Service>) -> Handler {
        Handler { svc }
    }

    /// Registers the routes: sending for signed-in users, the rest for admins.
    pub fn routes(self, mux: &mut api::Mux) {
        api::routes(mux, Arc::new(self))
            .add("POST /api/v1/issues", Level::User, send)
            .add("GET /api/v1/admin/issues", Level::Admin, list)
            .add("GET /api/v1/admin/issues/summary", Level::Admin, summary)
            .add("GET /api/v1/admin/issues/{id}", Level::Admin, get)
            .add("PATCH /api/v1/admin/issues/{id}", Level::Admin, patch)
            .add("DELETE /api/v1/admin/issues/{id}", Level::Admin, delete);
    }

    async fn load(&self, id: &str) -> Result<Issue, Failure> {
        self.svc
            .store()
            .get(id)
            .await?
            .ok_or_else(|| api::not_found("issue", id, "issue not found").into())
    }
}

async fn send(
    State(h): State<Arc<Handler>>,
    CurrentUser(user): CurrentUser,
    request: Request,
) -> Result<Response, Failure> {
    let body: SendBody = api::decode_json(request).await?;
    let sent = h.svc.send(&user, body).await?;
    let status = if sent.updated {
        StatusCode::OK
    } else {
        StatusCode::CREATED
    };
    Ok(api::write_json(status, &sent))
}

async fn list(State(h): State<Arc<Handler>>, request: Request) -> Result<Response, Failure> {
    let query = Query::parse(request.uri().query().unwrap_or_default())?;
    let status = match query.get("status").filter(|v| !v.is_empty()) {
        None | Some("open") => Some(Status::Open),
        Some("resolved") => Some(Status::Resolved),
        Some("all") => None,
        Some(_) => {
            return Err(Invalid::new("status", Expected::OneOf, Got::Unknown)
                .allowed(["open", "resolved", "all"])
                .error(
                    moss_acquisition::codes::INVALID_STATE,
                    "status is not open, resolved or all",
                )
                .into())
        }
    };
    let cursor = match query.get("cursor").filter(|v| !v.is_empty()) {
        None => None,
        Some(raw) if raw.len() <= 64 && raw.bytes().all(|b| b.is_ascii_hexdigit()) => {
            Some(raw.to_string())
        }
        Some(_) => return Err(api::invalid_cursor().into()),
    };
    let limit = match query.get("limit").filter(|v| !v.is_empty()) {
        None => DEFAULT_LIMIT,
        Some(raw) => match raw.trim().parse::<i64>() {
            Ok(n) if (1..=MAX_LIMIT).contains(&n) => n,
            _ => {
                return Err(
                    Invalid::new("limit", Expected::Integer, Got::of_integer(raw))
                        .range(1, MAX_LIMIT)
                        .error(
                            api::codes::INVALID_LIMIT,
                            format!("limit must be between 1 and {MAX_LIMIT}"),
                        )
                        .into(),
                )
            }
        },
    };
    let items = h.svc.store().list(status, cursor.as_deref(), limit).await?;
    let next_cursor = if items.len() as i64 == limit {
        items.last().map(|i| i.id.clone())
    } else {
        None
    };
    Ok(api::write_json(
        StatusCode::OK,
        &IssuePage { items, next_cursor },
    ))
}

async fn summary(State(h): State<Arc<Handler>>) -> Result<Response, Failure> {
    let store = h.svc.store();
    Ok(api::write_json(
        StatusCode::OK,
        &Summary {
            open: store.count(Some(Status::Open)).await?,
            total: store.count(None).await?,
        },
    ))
}

async fn get(State(h): State<Arc<Handler>>, Path(id): Path<String>) -> Result<Response, Failure> {
    Ok(api::write_json(StatusCode::OK, &h.load(&id).await?))
}

async fn patch(
    State(h): State<Arc<Handler>>,
    CurrentUser(user): CurrentUser,
    Path(id): Path<String>,
    request: Request,
) -> Result<Response, Failure> {
    let body: Patch = api::decode_json(request).await?;
    let status = Status::parse(&body.status).ok_or_else(|| {
        Failure::from(
            Invalid::new("status", Expected::OneOf, Got::Unknown)
                .allowed(["open", "resolved"])
                .error(
                    moss_acquisition::codes::INVALID_STATE,
                    "status is not open or resolved",
                ),
        )
    })?;
    if !h
        .svc
        .store()
        .set_status(&id, status, &user.id, Timestamp::now())
        .await?
    {
        return Err(api::not_found("issue", &id, "issue not found").into());
    }
    Ok(api::write_json(StatusCode::OK, &h.load(&id).await?))
}

async fn delete(
    State(h): State<Arc<Handler>>,
    Path(id): Path<String>,
) -> Result<Response, Failure> {
    if !h.svc.store().delete(&id).await? {
        return Err(api::not_found("issue", &id, "issue not found").into());
    }
    let mut response = Response::new(axum::body::Body::empty());
    *response.status_mut() = StatusCode::NO_CONTENT;
    Ok(response)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Patch {
    status: String,
}

#[derive(Serialize)]
struct IssuePage {
    items: Vec<Issue>,
    next_cursor: Option<String>,
}

#[derive(Serialize)]
struct Summary {
    open: i64,
    total: i64,
}
