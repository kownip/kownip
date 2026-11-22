//! The one-time login code routes: an administrator creates a code for a
//! user, and anyone holding a code redeems it once for a session.

use std::sync::Arc;

use axum::body::Body;
use axum::extract::Request;
use axum::response::Response;
use http::StatusCode;
use serde::{Deserialize, Serialize};

use super::{add, login_response, path_param, Deps, Level};
use crate::accounts::auth;
use crate::accounts::logincodes::{self, Error};
use crate::accounts::users;
use crate::platform::api::{self, Failure};
use crate::platform::config::publicurl::PublicUrl;
use crate::platform::identity;
use crate::timestamp::Timestamp;

/// What the login code routes need.
#[derive(Clone)]
struct Ctx {
    codes: Arc<logincodes::Service>,
    auth: Arc<auth::Service>,
    public_url: Option<PublicUrl>,
}

/// Mounts the login code routes.
pub(super) fn routes(mux: &mut api::Mux, deps: &Deps) {
    let ctx = Ctx {
        codes: Arc::clone(&deps.login_codes),
        auth: Arc::clone(&deps.auth),
        public_url: deps.public_url.clone(),
    };
    let create_ctx = ctx.clone();
    add(
        mux,
        "POST /api/v1/admin/users/{id}/login-codes",
        Level::Admin,
        move |request| {
            let ctx = create_ctx.clone();
            async move { create(&ctx, request).await }
        },
    );
    add(
        mux,
        "POST /api/v1/auth/login-code",
        Level::Public,
        move |request| {
            let ctx = ctx.clone();
            async move { redeem(&ctx, request).await }
        },
    );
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

async fn create(ctx: &Ctx, request: Request) -> Response {
    let user_id = path_param(&request, "id");
    let Some(admin) = identity::user_from(request.extensions()).map(|u| u.id.clone()) else {
        return api::write_error(
            api::error(api::ErrorCode::Unauthenticated, "sign in required").into(),
        );
    };
    let body = match create_request(request).await {
        Ok(body) => body,
        Err(f) => return api::write_error(f),
    };
    match ctx.codes.create(&user_id, &admin, body.ttl_minutes).await {
        Ok(created) => {
            let url = ctx
                .public_url
                .as_ref()
                .map(|base| format!("{}/app/#/login/code/{}", base.as_str(), created.code));
            api::write_json(
                StatusCode::CREATED,
                &CreatedBody {
                    code: created.code,
                    url,
                    expires_at: created.expires_at,
                },
            )
        }
        Err(Error::InvalidTtl) => api::write_error(
            api::error(api::ErrorCode::InvalidTtl, "ttl_minutes must be 1 to 10080").into(),
        ),
        Err(Error::Users(users::Error::NotFound)) => {
            api::write_error(api::not_found("user", &user_id, "user not found").into())
        }
        Err(e) => api::finish(Err(Failure::internal(e))),
    }
}

async fn redeem(ctx: &Ctx, request: Request) -> Response {
    let body: RedeemRequest = match api::decode_json(request).await {
        Ok(body) => body,
        Err(f) => return api::write_error(f),
    };
    let user = match ctx.codes.redeem(&body.code).await {
        Ok(user) => user,
        Err(Error::Invalid) => {
            tracing::info!("login code refused");
            return api::write_error(
                api::error(
                    api::ErrorCode::InvalidLoginCode,
                    "invalid, used or expired login code",
                )
                .into(),
            );
        }
        Err(e) => return api::finish(Err(Failure::internal(e))),
    };
    match ctx.auth.issue_session(&user).await {
        Ok(result) => {
            let cookie = auth::session_cookie(
                ctx.auth.config().cookie_secure,
                &result.token,
                result.expires_at,
            );
            auth::with_set_cookie(
                api::write_json(StatusCode::OK, &login_response(result)),
                &cookie,
            )
        }
        Err(e) => api::finish(Err(Failure::internal(e))),
    }
}
