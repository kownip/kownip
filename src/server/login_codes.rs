//! The one-time login code routes: an administrator creates a code for a
//! user, and anyone holding a code redeems it once for a session.

use std::sync::Arc;

use axum::body::Body;
use axum::extract::{Path, Request, State};
use axum::response::Response;
use http::StatusCode;
use serde::{Deserialize, Serialize};

use super::{signed_in, Deps, Level};
use crate::accounts::auth;
use crate::accounts::logincodes::{self, Error};
use crate::accounts::users;
use crate::platform::api::{self, Failure};
use crate::platform::identity::CurrentUser;
use crate::timestamp::Timestamp;

/// What the login code routes need.
#[derive(Clone)]
struct Ctx {
    codes: Arc<logincodes::Service>,
    auth: Arc<auth::Service>,
    signin: Arc<crate::accounts::signin::SignIn>,
}

/// Mounts the login code routes.
pub(super) fn routes(mux: &mut api::Mux, deps: &Deps) {
    let ctx = Ctx {
        codes: Arc::clone(&deps.login_codes),
        auth: Arc::clone(&deps.auth),
        signin: Arc::clone(&deps.signin),
    };
    super::routes(mux, ctx)
        .add(
            "POST /api/v1/admin/users/{id}/login-codes",
            Level::Admin,
            create,
        )
        .add("POST /api/v1/auth/login-code", Level::Public, redeem);
}

#[derive(Deserialize)]
struct CreateRequest {
    ttl_minutes: Option<i64>,
}

#[derive(Serialize)]
struct CreatedBody {
    code: String,
    url: Option<String>,
    expires_at: Timestamp,
}

#[derive(Deserialize)]
struct RedeemRequest {
    code: String,
}

/// Reads the optional create body. An empty body means the defaults;
/// `decode_json` would reject it.
async fn create_request(request: Request) -> Result<CreateRequest, Failure> {
    let (parts, body) = request.into_parts();
    let bytes = axum::body::to_bytes(body, api::MAX_BODY_BYTES)
        .await
        .map_err(|_| {
            Failure::Api(api::error(
                api::ErrorCode::BodyTooLarge,
                "request body is too large",
            ))
        })?;
    if bytes.iter().all(u8::is_ascii_whitespace) {
        return Ok(CreateRequest { ttl_minutes: None });
    }
    api::decode_json(Request::from_parts(parts, Body::from(bytes))).await
}

async fn create(
    State(ctx): State<Ctx>,
    Path(user_id): Path<String>,
    CurrentUser(admin): CurrentUser,
    request: Request,
) -> Result<Response, Failure> {
    let body = create_request(request).await?;
    let created = ctx
        .codes
        .create(&user_id, &admin.id, body.ttl_minutes)
        .await
        .map_err(|e| match e {
            Error::InvalidTtl => {
                api::error(api::ErrorCode::InvalidTtl, "ttl_minutes must be 1 to 10080").into()
            }
            Error::Users(users::Error::NotFound) => {
                api::not_found("user", &user_id, "user not found").into()
            }
            e => Failure::internal(e),
        })?;
    let url = ctx
        .signin
        .public_url()
        .map(|base| format!("{}/app/#/login/code/{}", base.as_str(), created.code));
    Ok(api::write_json(
        StatusCode::CREATED,
        &CreatedBody {
            code: created.code,
            url,
            expires_at: created.expires_at,
        },
    ))
}

async fn redeem(State(ctx): State<Ctx>, request: Request) -> Result<Response, Failure> {
    let body: RedeemRequest = api::decode_json(request).await?;
    let user = ctx.codes.redeem(&body.code).await.map_err(|e| match e {
        Error::Invalid => {
            tracing::info!("login code refused");
            api::error(
                api::ErrorCode::InvalidLoginCode,
                "invalid, used or expired login code",
            )
            .into()
        }
        e => Failure::internal(e),
    })?;
    let result = ctx
        .auth
        .issue_session(&user)
        .await
        .map_err(Failure::internal)?;
    Ok(signed_in(&ctx.auth, result))
}
