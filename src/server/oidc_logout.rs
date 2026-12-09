//! OpenID Connect logout and connected apps: RP-Initiated Logout
//! (`/oidc/end-session`), the confirmation the web app shows when the app did
//! not prove who it means, and the list of apps a user has signed in to. All
//! of them answer 404 when the provider is off.

use std::sync::Arc;

use axum::body::Body;
use axum::extract::{Path, Request, State};
use axum::response::Response;
use http::{header, HeaderValue, StatusCode};
use serde::{Deserialize, Serialize};

use super::oidc::provider_off;
use super::oidc_flow::{logout_error_page, no_store, read_pairs};
use super::{Deps, Level};
use crate::accounts::oidc::clients::{ClientError, Clients};
use crate::accounts::oidc::logout::{LogoutError, Pending};
use crate::accounts::oidc::tokens;
use crate::accounts::signin::SignIn;
use crate::accounts::{auth, users};
use crate::platform::api::{self, Failure};
use crate::platform::identity::CurrentUser;
use crate::timestamp::Timestamp;

/// What the logout and apps routes need.
#[derive(Clone)]
struct Ctx {
    signin: Arc<SignIn>,
    auth: Arc<auth::Service>,
    clients: Arc<Clients>,
}

/// Mounts the logout and connected apps routes.
pub(super) fn routes(mux: &mut api::Mux, deps: &Deps) {
    let ctx = Ctx {
        signin: Arc::clone(&deps.signin),
        auth: Arc::clone(&deps.auth),
        clients: Arc::clone(&deps.oidc_clients),
    };
    super::routes(mux, ctx)
        .add("GET /oidc/end-session", Level::Public, end_session)
        .add("POST /oidc/end-session", Level::Public, end_session)
        .add("GET /api/v1/oidc/logouts/{id}", Level::User, get_logout)
        .add(
            "POST /api/v1/oidc/logouts/{id}/complete",
            Level::User,
            complete_logout,
        )
        .add("GET /api/v1/me/oidc/apps", Level::User, list_apps)
        .add(
            "DELETE /api/v1/me/oidc/apps/{client_id}",
            Level::User,
            delete_app,
        );
}

/// A redirect that the browser follows with GET, whatever the method was.
fn see_other(location: &str) -> Response {
    let mut response = Response::new(Body::empty());
    *response.status_mut() = StatusCode::SEE_OTHER;
    if let Ok(value) = HeaderValue::from_str(location) {
        response.headers_mut().insert(header::LOCATION, value);
    }
    response
}

/// The error page of kow, as a 303.
fn failed(issuer: &str, description: &str) -> Response {
    let mut response = logout_error_page(issuer, description);
    *response.status_mut() = StatusCode::SEE_OTHER;
    response
}

impl Ctx {
    /// Ends the session of `token` and expires its `cookie`.
    async fn end_session(
        &self,
        cookie: auth::SessionCookie,
        token: &str,
        response: Response,
    ) -> Response {
        if !token.is_empty() {
            if let Err(e) = self.auth.logout(token).await {
                if !matches!(e, auth::Error::Users(users::Error::NotFound)) {
                    return api::finish(Err(Failure::internal(e)));
                }
            }
        }
        auth::with_set_cookie(response, &cookie.clear())
    }
}

async fn end_session(State(ctx): State<Ctx>, request: Request) -> Response {
    no_store(api::finish(end_session_inner(&ctx, request).await))
}

/// `destination` with `state` appended to its query.
fn with_state(destination: &str, state: Option<&str>) -> String {
    let Some(state) = state else {
        return destination.to_string();
    };
    match url::Url::parse(destination) {
        Ok(mut url) => {
            url.query_pairs_mut().append_pair("state", state);
            url.to_string()
        }
        Err(_) => destination.to_string(),
    }
}

async fn end_session_inner(ctx: &Ctx, request: Request) -> Result<Response, Failure> {
    let provider = ctx.signin.oidc().ok_or_else(provider_off)?;
    let issuer = provider.issuer();
    let cookie = ctx.auth.cookie(request.extensions());
    let (token, _) = cookie.token_from(request.headers());
    let pairs = match read_pairs(request).await {
        Ok(pairs) => pairs,
        Err(why) => return Ok(failed(issuer, why)),
    };
    let param = |name: &str| {
        pairs
            .iter()
            .find(|(n, _)| n == name)
            .map(|(_, v)| v.as_str())
            .filter(|v| !v.is_empty())
    };
    // An invalid hint counts as absent.
    let hint = param("id_token_hint").and_then(|token| {
        tokens::check_id_token_hint(&provider.keys().published(), issuer, token).ok()
    });
    let client_id = match (param("client_id"), &hint) {
        (Some(given), Some(hint)) if given != hint.aud => {
            return Ok(failed(issuer, "client_id does not match id_token_hint"))
        }
        (_, Some(hint)) => Some(hint.aud.clone()),
        (given, None) => given.map(str::to_string),
    };
    let client = match &client_id {
        Some(id) => match ctx.clients.get(id).await {
            Ok(client) => Some(client),
            Err(ClientError::NotFound) => None,
            Err(e) => return Err(Failure::internal(e)),
        },
        None => None,
    };
    let signed_out = format!("{issuer}/app/#/signed-out");
    let destination = match param("post_logout_redirect_uri") {
        None => signed_out,
        Some(uri) => match &client {
            Some(client) if client.post_logout_redirect_uris.iter().any(|u| u == uri) => {
                with_state(uri, param("state"))
            }
            Some(_) => {
                return Ok(failed(
                    issuer,
                    "post_logout_redirect_uri is not registered for the app",
                ))
            }
            None => {
                return Ok(failed(
                    issuer,
                    "post_logout_redirect_uri needs a known client",
                ))
            }
        },
    };

    let session = if token.is_empty() {
        None
    } else {
        ctx.auth.authenticate(&token).await.ok()
    };
    let Some(session) = session else {
        return Ok(see_other(&destination));
    };
    if hint.is_some_and(|hint| hint.sub == session.user.id) {
        return Ok(ctx
            .end_session(cookie, &token, see_other(&destination))
            .await);
    }
    let id = match provider.logouts().create(Pending {
        user_id: session.user.id.clone(),
        client_id: client.map(|c| c.id),
        destination,
    }) {
        Ok(id) => id,
        Err(LogoutError::Full) => {
            return Ok(failed(
                issuer,
                "too many sign-out requests; try again later",
            ))
        }
    };
    Ok(see_other(&format!("{issuer}/app/#/logout/{id}")))
}

#[derive(Serialize)]
struct LogoutBody {
    client_name: Option<String>,
}

fn logout_not_found(id: &str) -> Failure {
    api::not_found("oidc_logout", id, "no such sign-out request").into()
}

async fn get_logout(
    State(ctx): State<Ctx>,
    CurrentUser(user): CurrentUser,
    Path(id): Path<String>,
) -> Response {
    no_store(api::finish(get_logout_inner(&ctx, &user.id, &id).await))
}

async fn get_logout_inner(ctx: &Ctx, user_id: &str, id: &str) -> Result<Response, Failure> {
    let provider = ctx.signin.oidc().ok_or_else(provider_off)?;
    let pending = provider
        .logouts()
        .get(id, user_id)
        .ok_or_else(|| logout_not_found(id))?;
    let client_name = match &pending.client_id {
        Some(client_id) => match ctx.clients.get(client_id).await {
            Ok(client) => Some(client.name),
            Err(ClientError::NotFound) => None,
            Err(e) => return Err(Failure::internal(e)),
        },
        None => None,
    };
    Ok(api::write_json(StatusCode::OK, &LogoutBody { client_name }))
}

#[derive(Deserialize)]
struct CompleteRequest {
    confirm: bool,
}

#[derive(Serialize)]
struct RedirectBody {
    redirect_to: String,
}

async fn complete_logout(
    State(ctx): State<Ctx>,
    CurrentUser(user): CurrentUser,
    Path(id): Path<String>,
    request: Request,
) -> Response {
    no_store(api::finish(
        complete_logout_inner(&ctx, &user.id, &id, request).await,
    ))
}

async fn complete_logout_inner(
    ctx: &Ctx,
    user_id: &str,
    id: &str,
    request: Request,
) -> Result<Response, Failure> {
    let provider = ctx.signin.oidc().ok_or_else(provider_off)?;
    let cookie = ctx.auth.cookie(request.extensions());
    let (token, _) = cookie.token_from(request.headers());
    let body: CompleteRequest = api::decode_json(request).await?;
    let pending = provider
        .logouts()
        .take(id, user_id)
        .ok_or_else(|| logout_not_found(id))?;
    let redirect = |redirect_to| api::write_json(StatusCode::OK, &RedirectBody { redirect_to });
    if !body.confirm {
        return Ok(redirect(format!("{}/app/#/", provider.issuer())));
    }
    // The session ends only after the caller confirmed.
    Ok(ctx
        .end_session(cookie, &token, redirect(pending.destination))
        .await)
}

#[derive(Serialize)]
struct AppBody {
    client_id: String,
    name: String,
    scope: String,
    granted_at: Timestamp,
    last_used_at: Timestamp,
}

#[derive(Serialize)]
struct AppsBody {
    apps: Vec<AppBody>,
}

async fn list_apps(
    State(ctx): State<Ctx>,
    CurrentUser(user): CurrentUser,
) -> Result<Response, Failure> {
    let provider = ctx.signin.oidc().ok_or_else(provider_off)?;
    let apps = provider
        .apps()
        .list(&user.id)
        .await
        .map_err(Failure::internal)?;
    Ok(no_store(api::write_json(
        StatusCode::OK,
        &AppsBody {
            apps: apps
                .into_iter()
                .map(|app| AppBody {
                    client_id: app.client_id,
                    name: app.name,
                    scope: app.scope,
                    granted_at: Timestamp(app.granted_at),
                    last_used_at: Timestamp(app.last_used_at),
                })
                .collect(),
        },
    )))
}

async fn delete_app(
    State(ctx): State<Ctx>,
    CurrentUser(user): CurrentUser,
    Path(client_id): Path<String>,
) -> Result<Response, Failure> {
    let provider = ctx.signin.oidc().ok_or_else(provider_off)?;
    if !provider
        .apps()
        .remove(&user.id, &client_id)
        .await
        .map_err(Failure::internal)?
    {
        return Err(api::not_found("oidc_app", &client_id, "no such connected app").into());
    }
    Ok(auth::no_content())
}
