//! The one-time login code routes: an administrator creates a code for a
//! user, and anyone holding a code redeems it once for a session.

use std::sync::Arc;

use axum::extract::{Path, Request, State};
use axum::response::Response;
use http::StatusCode;
use serde::{Deserialize, Serialize};

use super::{session_refused, signed_in, Deps};
use moss_accounts::auth;
use moss_accounts::logincodes::{self, Error};
use moss_accounts::users;
use moss_platform::api::{self, Failure, Level};
use moss_platform::identity::{self, CurrentUser};
use moss_platform::timestamp::Timestamp;

/// What the login code routes need.
#[derive(Clone)]
struct Ctx {
    codes: Arc<logincodes::Service>,
    auth: Arc<auth::Service>,
    signin: Arc<moss_accounts::signin::SignIn>,
}

/// Mounts the login code routes.
pub(super) fn routes(mux: &mut api::Mux, deps: &Deps) {
    let ctx = Ctx {
        codes: Arc::clone(&deps.login_codes),
        auth: Arc::clone(&deps.auth),
        signin: Arc::clone(&deps.signin),
    };
    api::routes(mux, ctx)
        .add(
            "POST /api/v1/admin/users/{id}/login-codes",
            Level::Admin,
            create,
        )
        .add("POST /api/v1/auth/login-code", Level::Public, redeem);
}

#[derive(Default, Deserialize)]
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

async fn create(
    State(ctx): State<Ctx>,
    Path(user_id): Path<String>,
    CurrentUser(admin): CurrentUser,
    request: Request,
) -> Result<Response, Failure> {
    // A login code signs its holder in as the user, so a stolen session must
    // not make one.
    identity::require_recent_sign_in(request.extensions(), "creating a login code")?;
    let body: CreateRequest = api::decode_optional_json(request).await?;
    let created = ctx
        .codes
        .create(&user_id, &admin.id, body.ttl_minutes)
        .await
        .map_err(|e| match e {
            Error::InvalidTtl => {
                api::error(crate::codes::INVALID_TTL, "ttl_minutes must be 1 to 10080").into()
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
    let cookie = ctx.auth.cookie(request.extensions());
    let body: RedeemRequest = api::decode_json(request).await?;
    let user = ctx.codes.redeem(&body.code).await.map_err(|e| match e {
        Error::Invalid => {
            tracing::info!("login code refused");
            api::error(
                crate::codes::INVALID_LOGIN_CODE,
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
        .map_err(session_refused)?;
    Ok(signed_in(cookie, result))
}
