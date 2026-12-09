//! The passkey routes: registering, signing in with, listing, renaming and
//! deleting passkeys, removing the password, and the admin view of a user's
//! passkeys.

use std::sync::Arc;

use axum::extract::{Path, Request, State};
use axum::response::Response;
use http::StatusCode;
use serde::{Deserialize, Serialize};

use super::{invalid_string, signed_in, Deps, Level};
use crate::accounts::passkeys::{self, Info};
use crate::accounts::{auth, users};
use crate::platform::api::{self, Failure};
use crate::platform::http::client_addr;
use crate::platform::identity::{self, CurrentUser};
use crate::platform::ratelimit;
use crate::timestamp::{Timestamp, MINUTE};

/// What the passkey routes need.
#[derive(Clone)]
struct Ctx {
    passkeys: Arc<passkeys::Service>,
    auth: Arc<auth::Service>,
    users: Arc<users::Service>,
    signin: Arc<crate::accounts::signin::SignIn>,
}

/// Mounts the passkey routes.
pub(super) fn routes(mux: &mut api::Mux, deps: &Deps) {
    let ctx = Ctx {
        passkeys: Arc::clone(&deps.passkeys),
        auth: Arc::clone(&deps.auth),
        users: Arc::clone(&deps.users),
        signin: Arc::clone(&deps.signin),
    };
    super::routes(mux, ctx)
        .add(
            "POST /api/v1/auth/passkeys/register/start",
            Level::User,
            register_start,
        )
        .add(
            "POST /api/v1/auth/passkeys/register/finish",
            Level::User,
            register_finish,
        )
        .add(
            "POST /api/v1/auth/passkey/start",
            Level::Public,
            login_start,
        )
        .add(
            "POST /api/v1/auth/passkey/finish",
            Level::Public,
            login_finish,
        )
        .add(
            "POST /api/v1/auth/reauthenticate",
            Level::User,
            reauthenticate,
        )
        .add("GET /api/v1/me/passkeys", Level::User, list_mine)
        .add("PATCH /api/v1/me/passkeys/{id}", Level::User, rename_mine)
        .add("DELETE /api/v1/me/passkeys/{id}", Level::User, delete_mine)
        .add("DELETE /api/v1/auth/password", Level::User, remove_password)
        .add(
            "GET /api/v1/admin/users/{id}/passkeys",
            Level::Admin,
            list_for_user,
        )
        .add(
            "DELETE /api/v1/admin/users/{id}/passkeys/{passkey_id}",
            Level::Admin,
            delete_for_user,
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

/// A fresh sign-in on the current session: the password, or the answer to a
/// passkey sign-in ceremony (`POST /api/v1/auth/passkey/start`).
#[derive(Deserialize)]
struct ReauthRequest {
    password: Option<String>,
    ceremony_id: Option<String>,
    credential: Option<serde_json::Value>,
}

#[derive(Deserialize)]
struct RenameRequest {
    name: String,
}

/// The signed-in user, loaded from the users service.
async fn load_user(ctx: &Ctx, id: &str) -> Result<users::User, Failure> {
    ctx.users.by_id(id).await.map_err(|e| match e {
        users::Error::NotFound => identity::sign_in_required(),
        e => Failure::internal(e),
    })
}

/// The answer for the errors every passkey route can raise.
fn failure(e: passkeys::Error, passkey_id: &str) -> Failure {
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
            return auth::too_many_attempts(
                MINUTE,
                "too many passkey sign-ins in progress; try again later",
            )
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
        e => return Failure::internal(e),
    };
    error.into()
}

/// Registration finish: a bad ceremony or response is a 400.
fn registration_failure(e: passkeys::Error) -> Failure {
    match e {
        passkeys::Error::UnknownCeremony | passkeys::Error::Rejected(_) => {
            api::error(api::ErrorCode::PasskeyRejected, e.to_string()).into()
        }
        e => failure(e, ""),
    }
}

/// Sign-in finish: every refusal is the same 401, and the reason only goes to
/// the log.
fn login_failure(e: passkeys::Error) -> Failure {
    match e {
        passkeys::Error::UnknownCeremony
        | passkeys::Error::Rejected(_)
        | passkeys::Error::Users(users::Error::NotFound) => {
            tracing::info!(reason = %e, "passkey sign-in refused");
            api::error(api::ErrorCode::InvalidCredentials, "passkey sign-in failed").into()
        }
        e => failure(e, ""),
    }
}

fn ceremony_response(
    started: passkeys::Result<(String, serde_json::Value)>,
) -> Result<Response, Failure> {
    let (ceremony_id, options) = started.map_err(|e| failure(e, ""))?;
    Ok(api::write_json(
        StatusCode::OK,
        &CeremonyBody {
            ceremony_id,
            options,
        },
    ))
}

/// Fails with 403 `recent_sign_in_required` unless the session's user signed
/// in (or re-authenticated) in the last ten minutes. A new passkey is a
/// lasting way in, so a stolen session must not be able to add one.
fn require_recent_sign_in(ctx: &Ctx, request: &Request) -> Result<(), Failure> {
    let recent = identity::signed_in_at_from(request.extensions())
        .is_some_and(|at| ctx.auth.signed_in_recently(at));
    if recent {
        return Ok(());
    }
    Err(api::error(
        api::ErrorCode::RecentSignInRequired,
        "adding a passkey needs a sign-in in the last 10 minutes; confirm with POST /api/v1/auth/reauthenticate",
    )
    .into())
}

async fn register_start(
    State(ctx): State<Ctx>,
    CurrentUser(user): CurrentUser,
    request: Request,
) -> Result<Response, Failure> {
    require_recent_sign_in(&ctx, &request)?;
    let user = load_user(&ctx, &user.id).await?;
    ceremony_response(ctx.passkeys.start_registration(&user).await)
}

async fn register_finish(
    State(ctx): State<Ctx>,
    CurrentUser(user): CurrentUser,
    request: Request,
) -> Result<Response, Failure> {
    require_recent_sign_in(&ctx, &request)?;
    let user = load_user(&ctx, &user.id).await?;
    let body: FinishRegistration = api::decode_json(request).await?;
    let info = ctx
        .passkeys
        .finish_registration(&user, &body.ceremony_id, &body.name, body.credential)
        .await
        .map_err(registration_failure)?;
    Ok(api::write_json(StatusCode::CREATED, &body_of(info)))
}

async fn login_start(State(ctx): State<Ctx>, request: Request) -> Result<Response, Failure> {
    let client = client_addr::client_addr(&request);
    ceremony_response(ctx.passkeys.start_login(client).await)
}

async fn login_finish(State(ctx): State<Ctx>, request: Request) -> Result<Response, Failure> {
    let cookie = ctx.auth.cookie(request.extensions());
    let body: FinishLogin = api::decode_json(request).await?;
    let user = ctx
        .passkeys
        .finish_login(&body.ceremony_id, body.credential)
        .await
        .map_err(login_failure)?;
    let result = ctx
        .auth
        .issue_session(&user)
        .await
        .map_err(Failure::internal)?;
    Ok(signed_in(cookie, result))
}

/// `POST /api/v1/auth/reauthenticate`: proves again who the signed-in user
/// is, with the password or a passkey, and records it as a fresh sign-in on
/// the current session. Answers 204.
async fn reauthenticate(
    State(ctx): State<Ctx>,
    CurrentUser(user): CurrentUser,
    request: Request,
) -> Result<Response, Failure> {
    let Some(session_id) = identity::session_from(request.extensions()).map(str::to_string) else {
        return Err(identity::sign_in_required());
    };
    let body: ReauthRequest = api::decode_json(request).await?;
    match body {
        ReauthRequest {
            password: Some(password),
            ceremony_id: None,
            credential: None,
        } => {
            if !ctx.signin.password_allowed() {
                return Err(api::error(
                    api::ErrorCode::PasswordSigninOff,
                    "password sign-in is off; confirm with a passkey",
                )
                .into());
            }
            ctx.auth
                .confirm_password(&session_id, &user.username, &password)
                .await
                .map_err(|e| match e {
                    auth::Error::TooManyAttempts(wait) => {
                        auth::too_many_attempts(wait, "too many failed attempts; try again later")
                    }
                    auth::Error::Users(users::Error::InvalidCredentials) => {
                        api::error(api::ErrorCode::InvalidCredentials, "the password is wrong")
                            .into()
                    }
                    auth::Error::Users(users::Error::NotFound) => identity::sign_in_required(),
                    e => Failure::internal(e),
                })?;
        }
        ReauthRequest {
            password: None,
            ceremony_id: Some(ceremony_id),
            credential: Some(credential),
        } => {
            let signed = ctx
                .passkeys
                .finish_login(&ceremony_id, credential)
                .await
                .map_err(login_failure)?;
            if signed.id != user.id {
                tracing::info!("passkey re-authentication with another user's passkey refused");
                return Err(api::error(
                    api::ErrorCode::InvalidCredentials,
                    "passkey sign-in failed",
                )
                .into());
            }
            ctx.users
                .confirm_sign_in(&session_id)
                .await
                .map_err(|e| match e {
                    users::Error::NotFound => identity::sign_in_required(),
                    e => Failure::internal(e),
                })?;
        }
        _ => {
            return Err(
                api::malformed_body("send either password, or ceremony_id and credential").into(),
            )
        }
    }
    Ok(auth::no_content())
}

async fn list_mine(
    State(ctx): State<Ctx>,
    CurrentUser(user): CurrentUser,
) -> Result<Response, Failure> {
    let has_password = ctx
        .passkeys
        .has_password(&user.id)
        .await
        .map_err(|e| failure(e, ""))?;
    let items = ctx
        .passkeys
        .list(&user.id)
        .await
        .map_err(|e| failure(e, ""))?;
    Ok(list_response(items, Some(has_password)))
}

async fn rename_mine(
    State(ctx): State<Ctx>,
    CurrentUser(user): CurrentUser,
    Path(id): Path<String>,
    request: Request,
) -> Result<Response, Failure> {
    let body: RenameRequest = api::decode_json(request).await?;
    let info = ctx
        .passkeys
        .rename(&user.id, &id, &body.name)
        .await
        .map_err(|e| failure(e, &id))?;
    Ok(api::write_json(StatusCode::OK, &body_of(info)))
}

async fn delete_mine(
    State(ctx): State<Ctx>,
    CurrentUser(user): CurrentUser,
    Path(id): Path<String>,
) -> Result<Response, Failure> {
    ctx.passkeys
        .delete(&user.id, &id)
        .await
        .map_err(|e| failure(e, &id))?;
    Ok(auth::no_content())
}

async fn remove_password(
    State(ctx): State<Ctx>,
    CurrentUser(user): CurrentUser,
) -> Result<Response, Failure> {
    ctx.passkeys
        .remove_password(&user.id)
        .await
        .map_err(|e| failure(e, ""))?;
    Ok(auth::no_content())
}

/// Fails with 404 `not_found` (resource `user`) unless the user exists.
async fn require_user(ctx: &Ctx, id: &str) -> Result<(), Failure> {
    match ctx.users.by_id(id).await {
        Ok(_) => Ok(()),
        Err(users::Error::NotFound) => Err(api::not_found("user", id, "user not found").into()),
        Err(e) => Err(Failure::internal(e)),
    }
}

async fn list_for_user(
    State(ctx): State<Ctx>,
    Path(id): Path<String>,
) -> Result<Response, Failure> {
    require_user(&ctx, &id).await?;
    let items = ctx.passkeys.list(&id).await.map_err(|e| failure(e, ""))?;
    Ok(list_response(items, None))
}

#[derive(Deserialize)]
struct UserPasskey {
    id: String,
    passkey_id: String,
}

async fn delete_for_user(
    State(ctx): State<Ctx>,
    Path(UserPasskey { id, passkey_id }): Path<UserPasskey>,
) -> Result<Response, Failure> {
    require_user(&ctx, &id).await?;
    ctx.passkeys
        .admin_delete(&id, &passkey_id)
        .await
        .map_err(|e| failure(e, &passkey_id))?;
    Ok(auth::no_content())
}
