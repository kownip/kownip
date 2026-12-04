//! The passkey routes: registering, signing in with, listing, renaming and
//! deleting passkeys, removing the password, and the admin view of a user's
//! passkeys.

use std::sync::Arc;

use axum::extract::Request;
use axum::response::Response;
use http::StatusCode;
use serde::{Deserialize, Serialize};

use super::{add, invalid_string, login_response, path_param, Deps, Level};
use crate::accounts::passkeys::{self, Info};
use crate::accounts::{auth, users};
use crate::platform::api::{self, Failure};
use crate::platform::http::client_addr;
use crate::platform::identity;
use crate::platform::ratelimit;
use crate::timestamp::{Timestamp, MINUTE};

/// What the passkey routes need.
#[derive(Clone)]
struct Ctx {
    passkeys: Arc<passkeys::Service>,
    auth: Arc<auth::Service>,
    users: Arc<users::Service>,
}

/// Mounts the passkey routes.
pub(super) fn routes(mux: &mut api::Mux, deps: &Deps) {
    let ctx = Ctx {
        passkeys: Arc::clone(&deps.passkeys),
        auth: Arc::clone(&deps.auth),
        users: Arc::clone(&deps.users),
    };
    macro_rules! route {
        ($pattern:literal, $level:expr, $handler:ident) => {{
            let ctx = ctx.clone();
            add(mux, $pattern, $level, move |request| {
                let ctx = ctx.clone();
                async move { $handler(&ctx, request).await }
            });
        }};
    }
    route!(
        "POST /api/v1/auth/passkeys/register/start",
        Level::User,
        register_start
    );
    route!(
        "POST /api/v1/auth/passkeys/register/finish",
        Level::User,
        register_finish
    );
    route!(
        "POST /api/v1/auth/passkey/start",
        Level::Public,
        login_start
    );
    route!(
        "POST /api/v1/auth/passkey/finish",
        Level::Public,
        login_finish
    );
    route!("GET /api/v1/me/passkeys", Level::User, list_mine);
    route!("PATCH /api/v1/me/passkeys/{id}", Level::User, rename_mine);
    route!("DELETE /api/v1/me/passkeys/{id}", Level::User, delete_mine);
    route!("DELETE /api/v1/auth/password", Level::User, remove_password);
    route!(
        "GET /api/v1/admin/users/{id}/passkeys",
        Level::Admin,
        list_for_user
    );
    route!(
        "DELETE /api/v1/admin/users/{id}/passkeys/{passkey_id}",
        Level::Admin,
        delete_for_user
    );
}

#[derive(Serialize)]
struct PasskeyBody {
    id: String,
    name: String,
    created_at: Timestamp,
    last_used_at: Option<Timestamp>,
    backup_eligible: bool,
    backup_state: bool,
}

fn body_of(info: Info) -> PasskeyBody {
    PasskeyBody {
        id: info.id,
        name: info.name,
        created_at: info.created_at,
        last_used_at: info.last_used_at,
        backup_eligible: info.backup_eligible,
        backup_state: info.backup_state,
    }
}

#[derive(Serialize)]
struct ListBody {
    items: Vec<PasskeyBody>,
    /// Only on the caller's own list: whether they still have a password.
    #[serde(skip_serializing_if = "Option::is_none")]
    has_password: Option<bool>,
}

fn list_response(items: Vec<Info>, has_password: Option<bool>) -> Response {
    api::write_json(
        StatusCode::OK,
        &ListBody {
            items: items.into_iter().map(body_of).collect(),
            has_password,
        },
    )
}

#[derive(Serialize)]
struct CeremonyBody {
    ceremony_id: String,
    options: serde_json::Value,
}

#[derive(Deserialize)]
struct FinishRegistration {
    ceremony_id: String,
    name: String,
    credential: serde_json::Value,
}

#[derive(Deserialize)]
struct FinishLogin {
    ceremony_id: String,
    credential: serde_json::Value,
}

#[derive(Deserialize)]
struct RenameRequest {
    name: String,
}

fn unauthenticated() -> Response {
    api::write_error(api::error(api::ErrorCode::Unauthenticated, "sign in required").into())
}

/// The signed-in user's id.
fn user_id(request: &Request) -> Option<String> {
    identity::user_from(request.extensions()).map(|u| u.id.clone())
}

/// The signed-in user, loaded from the users service.
async fn current_user(ctx: &Ctx, id: Option<String>) -> Result<users::User, Box<Response>> {
    let Some(id) = id else {
        return Err(Box::new(unauthenticated()));
    };
    match ctx.users.by_id(&id).await {
        Ok(user) => Ok(user),
        Err(users::Error::NotFound) => Err(Box::new(unauthenticated())),
        Err(e) => Err(Box::new(api::finish(Err(Failure::internal(e))))),
    }
}

/// The answer for the errors every passkey route can raise.
fn failure(e: passkeys::Error, passkey_id: &str) -> Response {
    let error = match e {
        passkeys::Error::Unavailable => api::error(
            api::ErrorCode::PasskeysUnavailable,
            "passkeys are off: they need the Passkeys setting on and a public URL with a host name (https, or localhost)",
        ),
        passkeys::Error::InvalidName => invalid_string(
            "name",
            api::ErrorCode::InvalidPasskeyName,
            "the passkey name must be 1 to 64 characters".to_string(),
        ),
        passkeys::Error::Busy => {
            return api::write_error(auth::too_many_attempts(
                MINUTE,
                "too many passkey sign-ins in progress; try again later",
            ))
        }
        passkeys::Error::RateLimited(wait) => api::error(
            api::ErrorCode::RateLimited,
            "too many passkey sign-ins from this address; try again later",
        )
        .with_retry_after(ratelimit::retry_after_secs(wait)),
        passkeys::Error::Exists => api::error(
            api::ErrorCode::PasskeyExists,
            "the passkey is already registered",
        ),
        passkeys::Error::LastSignInMethod => api::error(
            api::ErrorCode::LastSignInMethod,
            "the change would leave the account with no way to sign in",
        ),
        passkeys::Error::NotFound => api::not_found("passkey", passkey_id, "passkey not found"),
        e => return api::finish(Err(Failure::internal(e))),
    };
    api::write_error(error.into())
}

/// Registration finish: a bad ceremony or response is a 400.
fn registration_failure(e: passkeys::Error) -> Response {
    match e {
        passkeys::Error::UnknownCeremony | passkeys::Error::Rejected(_) => {
            api::write_error(api::error(api::ErrorCode::PasskeyRejected, e.to_string()).into())
        }
        e => failure(e, ""),
    }
}

/// Sign-in finish: every refusal is the same 401, and the reason only goes to
/// the log.
fn login_failure(e: passkeys::Error) -> Response {
    match e {
        passkeys::Error::UnknownCeremony
        | passkeys::Error::Rejected(_)
        | passkeys::Error::Users(users::Error::NotFound) => {
            tracing::info!(reason = %e, "passkey sign-in refused");
            api::write_error(
                api::error(api::ErrorCode::InvalidCredentials, "passkey sign-in failed").into(),
            )
        }
        e => failure(e, ""),
    }
}

fn ceremony_response(started: passkeys::Result<(String, serde_json::Value)>) -> Response {
    match started {
        Ok((ceremony_id, options)) => api::write_json(
            StatusCode::OK,
            &CeremonyBody {
                ceremony_id,
                options,
            },
        ),
        Err(e) => failure(e, ""),
    }
}

async fn register_start(ctx: &Ctx, request: Request) -> Response {
    let user = match current_user(ctx, user_id(&request)).await {
        Ok(user) => user,
        Err(response) => return *response,
    };
    ceremony_response(ctx.passkeys.start_registration(&user).await)
}

async fn register_finish(ctx: &Ctx, request: Request) -> Response {
    let user = match current_user(ctx, user_id(&request)).await {
        Ok(user) => user,
        Err(response) => return *response,
    };
    let body: FinishRegistration = match api::decode_json(request).await {
        Ok(body) => body,
        Err(f) => return api::write_error(f),
    };
    match ctx
        .passkeys
        .finish_registration(&user, &body.ceremony_id, &body.name, body.credential)
        .await
    {
        Ok(info) => api::write_json(StatusCode::CREATED, &body_of(info)),
        Err(e) => registration_failure(e),
    }
}

async fn login_start(ctx: &Ctx, request: Request) -> Response {
    let client = client_addr::client_addr(&request);
    ceremony_response(ctx.passkeys.start_login(client).await)
}

async fn login_finish(ctx: &Ctx, request: Request) -> Response {
    let body: FinishLogin = match api::decode_json(request).await {
        Ok(body) => body,
        Err(f) => return api::write_error(f),
    };
    let user = match ctx
        .passkeys
        .finish_login(&body.ceremony_id, body.credential)
        .await
    {
        Ok(user) => user,
        Err(e) => return login_failure(e),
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

async fn list_mine(ctx: &Ctx, request: Request) -> Response {
    let Some(id) = user_id(&request) else {
        return unauthenticated();
    };
    let has_password = match ctx.passkeys.has_password(&id).await {
        Ok(has) => has,
        Err(e) => return failure(e, ""),
    };
    match ctx.passkeys.list(&id).await {
        Ok(items) => list_response(items, Some(has_password)),
        Err(e) => failure(e, ""),
    }
}

async fn rename_mine(ctx: &Ctx, request: Request) -> Response {
    let Some(id) = user_id(&request) else {
        return unauthenticated();
    };
    let passkey_id = path_param(&request, "id");
    let body: RenameRequest = match api::decode_json(request).await {
        Ok(body) => body,
        Err(f) => return api::write_error(f),
    };
    match ctx.passkeys.rename(&id, &passkey_id, &body.name).await {
        Ok(info) => api::write_json(StatusCode::OK, &body_of(info)),
        Err(e) => failure(e, &passkey_id),
    }
}

async fn delete_mine(ctx: &Ctx, request: Request) -> Response {
    let Some(id) = user_id(&request) else {
        return unauthenticated();
    };
    let passkey_id = path_param(&request, "id");
    match ctx.passkeys.delete(&id, &passkey_id).await {
        Ok(()) => auth::no_content(),
        Err(e) => failure(e, &passkey_id),
    }
}

async fn remove_password(ctx: &Ctx, request: Request) -> Response {
    let Some(id) = user_id(&request) else {
        return unauthenticated();
    };
    match ctx.passkeys.remove_password(&id).await {
        Ok(()) => auth::no_content(),
        Err(e) => failure(e, ""),
    }
}

/// Answers 404 `not_found` (resource `user`) unless the user exists.
async fn require_user(ctx: &Ctx, id: &str) -> Result<(), Box<Response>> {
    match ctx.users.by_id(id).await {
        Ok(_) => Ok(()),
        Err(users::Error::NotFound) => Err(Box::new(api::write_error(
            api::not_found("user", id, "user not found").into(),
        ))),
        Err(e) => Err(Box::new(api::finish(Err(Failure::internal(e))))),
    }
}

async fn list_for_user(ctx: &Ctx, request: Request) -> Response {
    let id = path_param(&request, "id");
    if let Err(response) = require_user(ctx, &id).await {
        return *response;
    }
    match ctx.passkeys.list(&id).await {
        Ok(items) => list_response(items, None),
        Err(e) => failure(e, ""),
    }
}

async fn delete_for_user(ctx: &Ctx, request: Request) -> Response {
    let id = path_param(&request, "id");
    let passkey_id = path_param(&request, "passkey_id");
    if let Err(response) = require_user(ctx, &id).await {
        return *response;
    }
    match ctx.passkeys.admin_delete(&id, &passkey_id).await {
        Ok(()) => auth::no_content(),
        Err(e) => failure(e, &passkey_id),
    }
}
