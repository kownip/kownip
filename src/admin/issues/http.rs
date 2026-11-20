//! The issue routes:
//!
//! - `POST /api/v1/issues`: any signed-in user sends an error to the admin.
//! - `GET /api/v1/admin/issues`, `.../summary`, `.../{id}`, `PATCH` and
//!   `DELETE .../{id}`: admins read, resolve and delete issues.

use std::sync::Arc;

use axum::extract::Request;
use axum::response::Response;
use http::StatusCode;
use serde::{Deserialize, Serialize};

use crate::platform::api::{self, ErrorCode, Expected, Failure, Got, Invalid, Query};
use crate::platform::identity;
use crate::server::{add, Level};
use crate::timestamp::Timestamp;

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
        let h = Arc::new(self);
        macro_rules! route {
            ($pattern:literal, $level:expr, $method:ident) => {{
                let h = Arc::clone(&h);
                add(mux, $pattern, $level, move |request| {
                    let h = Arc::clone(&h);
                    async move { api::finish(h.$method(request).await) }
                });
            }};
        }
        route!("POST /api/v1/issues", Level::User, send);
        route!("GET /api/v1/admin/issues", Level::Admin, list);
        route!("GET /api/v1/admin/issues/summary", Level::Admin, summary);
        route!("GET /api/v1/admin/issues/{id}", Level::Admin, get);
        route!("PATCH /api/v1/admin/issues/{id}", Level::Admin, patch);
        route!("DELETE /api/v1/admin/issues/{id}", Level::Admin, delete);
    }

    async fn send(&self, request: Request) -> Result<Response, Failure> {
        let Some(user) = identity::user_from(request.extensions()).cloned() else {
            return Err(api::error(ErrorCode::Unauthenticated, "sign in required").into());
        };
        let body: SendBody = api::decode_json(request).await?;
        let sent = self.svc.send(&user, body).await?;
        let status = if sent.updated {
            StatusCode::OK
        } else {
            StatusCode::CREATED
        };
        Ok(api::write_json(status, &sent))
    }

    async fn list(&self, request: Request) -> Result<Response, Failure> {
        let query = Query::parse(request.uri().query().unwrap_or_default())?;
        let status = match query.get("status").filter(|v| !v.is_empty()) {
            None | Some("open") => Some(Status::Open),
            Some("resolved") => Some(Status::Resolved),
            Some("all") => None,
            Some(_) => {
                return Err(Invalid::new("status", Expected::OneOf, Got::Unknown)
                    .allowed(["open", "resolved", "all"])
                    .error(
                        ErrorCode::InvalidState,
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
                                ErrorCode::InvalidLimit,
                                format!("limit must be between 1 and {MAX_LIMIT}"),
                            )
                            .into(),
                    )
                }
            },
        };
        let items = self
            .svc
            .store()
            .list(status, cursor.as_deref(), limit)
            .await?;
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

    async fn summary(&self, _request: Request) -> Result<Response, Failure> {
        let store = self.svc.store();
        Ok(api::write_json(
            StatusCode::OK,
            &Summary {
                open: store.count(Some(Status::Open)).await?,
                total: store.count(None).await?,
            },
        ))
    }

    async fn get(&self, request: Request) -> Result<Response, Failure> {
        let id = path_id(&request);
        Ok(api::write_json(StatusCode::OK, &self.load(&id).await?))
    }

    async fn patch(&self, request: Request) -> Result<Response, Failure> {
        let id = path_id(&request);
        let by = identity::user_from(request.extensions())
            .map(|u| u.id.clone())
            .unwrap_or_default();
        let body: Patch = api::decode_json(request).await?;
        let status = Status::parse(&body.status).ok_or_else(|| {
            Failure::from(
                Invalid::new("status", Expected::OneOf, Got::Unknown)
                    .allowed(["open", "resolved"])
                    .error(ErrorCode::InvalidState, "status is not open or resolved"),
            )
        })?;
        if !self
            .svc
            .store()
            .set_status(&id, status, &by, Timestamp::now())
            .await?
        {
            return Err(api::not_found("issue", &id, "issue not found").into());
        }
        Ok(api::write_json(StatusCode::OK, &self.load(&id).await?))
    }

    async fn delete(&self, request: Request) -> Result<Response, Failure> {
        let id = path_id(&request);
        if !self.svc.store().delete(&id).await? {
            return Err(api::not_found("issue", &id, "issue not found").into());
        }
        let mut response = Response::new(axum::body::Body::empty());
        *response.status_mut() = StatusCode::NO_CONTENT;
        Ok(response)
    }

    async fn load(&self, id: &str) -> Result<Issue, Failure> {
        self.svc
            .store()
            .get(id)
            .await?
            .ok_or_else(|| api::not_found("issue", id, "issue not found").into())
    }
}

fn path_id(request: &Request) -> String {
    crate::http::path_value(request.extensions(), "id")
        .unwrap_or_default()
        .to_string()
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
