//! OpenID Connect logout and connected apps: RP-Initiated Logout
//! (`/oidc/end-session`), the confirmation the web app shows when the app did
//! not prove who it means, and the list of apps a user has signed in to. All
//! of them answer 404 when the provider is off.

use std::sync::Arc;

use axum::body::Body;
use axum::extract::Request;
use axum::response::Response;
use http::{header, HeaderValue, StatusCode};
use serde::{Deserialize, Serialize};

use super::oidc_flow::{logout_error_page, no_store, read_pairs};
use super::{add, path_param, Deps, Level};
use crate::accounts::oidc::clients::{ClientError, Clients};
use crate::accounts::oidc::logout::{LogoutError, Pending};
use crate::accounts::oidc::{tokens, Provider};
use crate::accounts::signin::SignIn;
use crate::accounts::{auth, users};
use crate::platform::api::{self, Failure};
use crate::platform::identity;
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
    for pattern in ["GET /oidc/end-session", "POST /oidc/end-session"] {
        let ctx = ctx.clone();
        add(mux, pattern, Level::Public, move |request| {
            let ctx = ctx.clone();
            async move { end_session(&ctx, request).await }
        });
    }
    let c = ctx.clone();
    add(
        mux,
        "GET /api/v1/oidc/logouts/{id}",
        Level::User,
        move |request| {
            let ctx = c.clone();
            async move { no_store(api::finish(get_logout(&ctx, request).await)) }
        },
    );
    let c = ctx.clone();
    add(
        mux,
        "POST /api/v1/oidc/logouts/{id}/complete",
        Level::User,
        move |request| {
            let ctx = c.clone();
            async move { complete_response(&ctx, request).await }
        },
    );
    let c = ctx.clone();
    add(
        mux,
        "GET /api/v1/me/oidc/apps",
        Level::User,
        move |request| {
            let ctx = c.clone();
            async move { api::finish(list_apps(&ctx, request).await) }
        },
    );
    add(
        mux,
        "DELETE /api/v1/me/oidc/apps/{client_id}",
        Level::User,
        move |request| {
            let ctx = ctx.clone();
            async move { api::finish(delete_app(&ctx, request).await) }
        },
    );
}

fn provider_off() -> Failure {
    api::not_found("oidc", "", "this server is not an OpenID Connect provider").into()
}

fn user_id(request: &Request) -> Result<String, Failure> {
    identity::user_from(request.extensions())
        .map(|u| u.id.clone())
        .ok_or_else(|| api::error(api::ErrorCode::Unauthenticated, "sign in required").into())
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
    /// Ends the session `headers` carry and expires its cookie.
    async fn end_session(&self, headers: &http::HeaderMap, response: Response) -> Response {
        let (token, _) = auth::token_from(headers);
        if !token.is_empty() {
            if let Err(e) = self.auth.logout(&token).await {
                if !matches!(e, auth::Error::Users(users::Error::NotFound)) {
                    return api::finish(Err(Failure::internal(e)));
                }
            }
        }
        let cookie = auth::clear_session_cookie(self.auth.config().cookie_secure);
        auth::with_set_cookie(response, &cookie)
    }
}

async fn end_session(ctx: &Ctx, request: Request) -> Response {
    let Some(provider) = ctx.signin.oidc() else {
        return no_store(api::write_error(provider_off()));
    };
    no_store(match end_session_inner(ctx, &provider, request).await {
        Ok(response) => response,
        Err(failure) => api::write_error(failure),
    })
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

async fn end_session_inner(
    ctx: &Ctx,
    provider: &Provider,
    request: Request,
) -> Result<Response, Failure> {
    let issuer = provider.issuer();
    let headers = request.headers().clone();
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

    let (token, _) = auth::token_from(&headers);
    let session = if token.is_empty() {
        None
    } else {
        ctx.auth.authenticate(&token).await.ok()
    };
    let Some(session) = session else {
        return Ok(see_other(&destination));
    };
    if hint.is_some_and(|hint| hint.sub == session.user.id) {
        return Ok(ctx.end_session(&headers, see_other(&destination)).await);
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
        Err(e) => return Err(Failure::internal(e)),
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

async fn get_logout(ctx: &Ctx, request: Request) -> Result<Response, Failure> {
    let provider = ctx.signin.oidc().ok_or_else(provider_off)?;
    let user = user_id(&request)?;
    let id = path_param(&request, "id");
    let pending = provider
        .logouts()
        .get(&id, &user)
        .ok_or_else(|| logout_not_found(&id))?;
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

async fn complete_response(ctx: &Ctx, request: Request) -> Response {
    let headers = request.headers().clone();
    let result = complete_logout(ctx, request).await;
    match result {
        // The session ends only after the caller confirmed.
        Ok((body, true)) => no_store(
            ctx.end_session(&headers, api::write_json(StatusCode::OK, &body))
                .await,
        ),
        Ok((body, false)) => no_store(api::write_json(StatusCode::OK, &body)),
        Err(failure) => no_store(api::write_error(failure)),
    }
}

async fn complete_logout(ctx: &Ctx, request: Request) -> Result<(RedirectBody, bool), Failure> {
    let provider = ctx.signin.oidc().ok_or_else(provider_off)?;
    let user = user_id(&request)?;
    let id = path_param(&request, "id");
    let body: CompleteRequest = api::decode_json(request).await?;
    let pending = provider
        .logouts()
        .take(&id, &user)
        .ok_or_else(|| logout_not_found(&id))?;
    if body.confirm {
        Ok((
            RedirectBody {
                redirect_to: pending.destination,
            },
            true,
        ))
    } else {
        Ok((
            RedirectBody {
                redirect_to: format!("{}/app/#/", provider.issuer()),
            },
            false,
        ))
    }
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

async fn list_apps(ctx: &Ctx, request: Request) -> Result<Response, Failure> {
    let provider = ctx.signin.oidc().ok_or_else(provider_off)?;
    let user = user_id(&request)?;
    let apps = provider
        .apps()
        .list(&user)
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

async fn delete_app(ctx: &Ctx, request: Request) -> Result<Response, Failure> {
    let provider = ctx.signin.oidc().ok_or_else(provider_off)?;
    let user = user_id(&request)?;
    let client_id = path_param(&request, "client_id");
    if !provider
        .apps()
        .remove(&user, &client_id)
        .await
        .map_err(Failure::internal)?
    {
        return Err(api::not_found("oidc_app", &client_id, "no such connected app").into());
    }
    Ok(auth::no_content())
}
