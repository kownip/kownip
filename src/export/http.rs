//! The access-key admin routes:
//!
//! - `GET /api/v1/admin/access-keys`: every key, newest first, without
//!   secrets.
//! - `POST /api/v1/admin/access-keys`: makes a key for a user; the answer
//!   carries the secret, once.
//! - `DELETE /api/v1/admin/access-keys/{id}`: revokes a key. The key is kept
//!   and refused from then on.

use std::sync::Arc;

use axum::extract::{Path, Request, State};
use axum::response::Response;
use http::StatusCode;
use serde::{Deserialize, Serialize};

use super::keys::{AccessKey, CreateError, Keys};
use crate::platform::api::{self, ErrorCode, Expected, Failure, Got, Invalid};
use crate::platform::db;
use crate::platform::identity;
use crate::server::{self, Level};
use crate::timestamp::Timestamp;

/// The longest key name, in characters.
pub const MAX_NAME: usize = 200;

/// Serves the access-key admin routes.
pub struct Handler {
    keys: Keys,
    now: Arc<dyn Fn() -> Timestamp + Send + Sync>,
}

impl Handler {
    /// A handler over `keys`.
    pub fn new(keys: Keys, now: Arc<dyn Fn() -> Timestamp + Send + Sync>) -> Handler {
        Handler { keys, now }
    }

    /// Registers the routes, admins only.
    pub fn routes(self, mux: &mut api::Mux) {
        server::routes(mux, Arc::new(self))
            .add("GET /api/v1/admin/access-keys", Level::Admin, list)
            .add("POST /api/v1/admin/access-keys", Level::Admin, create)
            .add(
                "DELETE /api/v1/admin/access-keys/{id}",
                Level::Admin,
                revoke,
            );
    }
}

async fn list(State(h): State<Arc<Handler>>) -> Result<Response, Failure> {
    let items = h.keys.list().await.map_err(db_failure)?;
    Ok(api::write_json(StatusCode::OK, &KeyList { items }))
}

async fn create(State(h): State<Arc<Handler>>, request: Request) -> Result<Response, Failure> {
    // A key reads a user's files until revoked, so a stolen session must not
    // make one.
    identity::require_recent_sign_in(request.extensions(), "creating an access key")?;
    let body: CreateBody = api::decode_json(request).await?;
    let name = body.name.trim();
    if name.is_empty() {
        return Err(Invalid::new("name", Expected::String, Got::Missing)
            .range(1, MAX_NAME as i64)
            .error(ErrorCode::InvalidName, "name is empty")
            .into());
    }
    if name.chars().count() > MAX_NAME {
        return Err(Invalid::new("name", Expected::String, Got::TooLong)
            .range(1, MAX_NAME as i64)
            .error(
                ErrorCode::InvalidName,
                format!("name is longer than {MAX_NAME} characters"),
            )
            .into());
    }
    let (key, secret) = match h.keys.create(name, &body.user_id, (h.now)()).await {
        Ok(created) => created,
        Err(CreateError::UnknownUser) => {
            return Err(Invalid::new("user_id", Expected::String, Got::Unknown)
                .error(ErrorCode::InvalidUser, "no user has this id")
                .into())
        }
        Err(CreateError::Db(e)) => return Err(db_failure(e)),
    };
    Ok(api::write_json(
        StatusCode::CREATED,
        &Created {
            key,
            secret: secret.reveal().to_string(),
        },
    ))
}

async fn revoke(
    State(h): State<Arc<Handler>>,
    Path(id): Path<String>,
) -> Result<Response, Failure> {
    if h.keys
        .revoke(&id, (h.now)())
        .await
        .map_err(db_failure)?
        .is_none()
    {
        return Err(api::not_found("access_key", &id, "access key not found").into());
    }
    let mut response = Response::new(axum::body::Body::empty());
    *response.status_mut() = StatusCode::NO_CONTENT;
    Ok(response)
}

/// A database failure, as a 500.
fn db_failure(error: db::Error) -> Failure {
    Failure::internal(error)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CreateBody {
    name: String,
    user_id: String,
}

#[derive(Serialize)]
struct KeyList {
    items: Vec<AccessKey>,
}

/// A new key with its secret, answered once.
#[derive(Serialize)]
struct Created {
    #[serde(flatten)]
    key: AccessKey,
    secret: String,
}
