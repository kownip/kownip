//! The OpenID Connect sign-in flow over HTTP: `/oidc/authorize`, which
//! apps send the browser to, and the interaction routes the web app calls to
//! finish a sign-in. All of them answer 404 when the provider is off.

use std::sync::Arc;

use axum::body::Body;
use axum::extract::Request;
use axum::response::Response;
use http::{header, HeaderValue, StatusCode};
use serde::{Deserialize, Serialize};

use super::{add, path_param, Deps, Level};
use crate::accounts::oidc::flow::{self, AuthError, CompleteError, Completed, Outcome};
use crate::accounts::oidc::Provider;
use crate::accounts::signin::SignIn;
use crate::accounts::{access, auth, users};
use crate::platform::api::{self, Failure};

/// What the flow routes need.
#[derive(Clone)]
struct Ctx {
    signin: Arc<SignIn>,
    auth: Arc<auth::Service>,
    access: Option<Arc<access::Service>>,
}

/// Mounts the flow routes.
pub(super) fn routes(mux: &mut api::Mux, deps: &Deps) {
    let ctx = Ctx {
        signin: Arc::clone(&deps.signin),
        auth: Arc::clone(&deps.auth),
        access: deps.access.clone(),
    };
    for pattern in ["GET /oidc/authorize", "POST /oidc/authorize"] {
        let ctx = ctx.clone();
        add(mux, pattern, Level::Public, move |request| {
            let ctx = ctx.clone();
            async move { authorize(&ctx, request).await }
        });
    }
    let get_ctx = ctx.clone();
    add(
        mux,
        "GET /api/v1/oidc/interactions/{id}",
        Level::Public,
        move |request| {
            let ctx = get_ctx.clone();
            async move { api::finish(get_interaction(&ctx, request).await) }
        },
    );
    add(
        mux,
        "POST /api/v1/oidc/interactions/{id}/complete",
        Level::User,
        move |request| {
            let ctx = ctx.clone();
            async move { api::finish(complete_interaction(&ctx, request).await) }
        },
    );
}

fn provider_off() -> Failure {
    api::not_found("oidc", "", "this server is not an OpenID Connect provider").into()
}

impl Ctx {
    /// The signed-in user and session the request carries. A missing or
    /// invalid token is "not signed in", not an error.
    async fn session(
        &self,
        headers: &http::HeaderMap,
    ) -> Option<(users::User, users::AuthSession)> {
        let (token, _) = auth::token_from(headers);
        if token.is_empty() {
            return None;
        }
        let found = self.auth.authenticate(&token).await.ok()?;
        Some((found.user, found.session))
    }

    async fn role_ids(&self, user: &users::User) -> Result<Vec<String>, Failure> {
        match &self.access {
            Some(access) => access.user_roles(&user.id).await.map_err(Failure::internal),
            None => Ok(Vec::new()),
        }
    }
}

/// Marks a response as not cacheable.
pub(super) fn no_store(mut response: Response) -> Response {
    response
        .headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    response
}

fn found(location: &str) -> Response {
    let mut response = Response::new(Body::empty());
    *response.status_mut() = StatusCode::FOUND;
    if let Ok(value) = HeaderValue::from_str(location) {
        response.headers_mut().insert(header::LOCATION, value);
    }
    response
}

/// Percent-encodes `text` for a query value.
fn encode(text: &str) -> String {
    percent_encoding::utf8_percent_encode(text, percent_encoding::NON_ALPHANUMERIC).to_string()
}

/// The page that tells the user the request cannot go back to the app.
pub(super) fn error_page(issuer: &str, description: &str) -> Response {
    found(&error_location(issuer, description))
}

/// The same page for a sign-out request: `during=logout` makes kow title it as one.
pub(super) fn logout_error_page(issuer: &str, description: &str) -> Response {
    found(&format!(
        "{}&during=logout",
        error_location(issuer, description)
    ))
}

fn error_location(issuer: &str, description: &str) -> String {
    format!(
        "{issuer}/app/#/authorize-error?error=invalid_request&error_description={}",
        encode(description)
    )
}

async fn authorize(ctx: &Ctx, request: Request) -> Response {
    let Some(provider) = ctx.signin.oidc() else {
        return no_store(api::write_error(provider_off()));
    };
    no_store(match authorize_inner(ctx, &provider, request).await {
        Ok(response) => response,
        Err(failure) => api::write_error(failure),
    })
}

/// Reads the query (GET) or the form body (POST) as decoded pairs.
pub(super) async fn read_pairs(request: Request) -> Result<Vec<(String, String)>, &'static str> {
    if request.method() == http::Method::POST {
        let is_form = request
            .headers()
            .get(header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .is_some_and(|v| {
                v.split(';').next().is_some_and(|t| {
                    t.trim()
                        .eq_ignore_ascii_case("application/x-www-form-urlencoded")
                })
            });
        if !is_form {
            return Err("the body must be application/x-www-form-urlencoded");
        }
        let bytes = axum::body::to_bytes(request.into_body(), 64 * 1024)
            .await
            .map_err(|_| "the request body is too large")?;
        Ok(url::form_urlencoded::parse(&bytes).into_owned().collect())
    } else {
        let query = request.uri().query().unwrap_or("");
        Ok(url::form_urlencoded::parse(query.as_bytes())
            .into_owned()
            .collect())
    }
}

async fn authorize_inner(
    ctx: &Ctx,
    provider: &Provider,
    request: Request,
) -> Result<Response, Failure> {
    let issuer = provider.issuer();
    let flow = provider.flow();
    let session = ctx.session(request.headers()).await;
    let pairs = match read_pairs(request).await {
        Ok(pairs) => pairs,
        Err(why) => return Ok(error_page(issuer, why)),
    };
    let req = match flow::parse_request(&pairs) {
        Ok(req) => req,
        Err(e) => return Ok(error_page(issuer, &e.to_string())),
    };
    let client = match flow.trust(&req).await {
        Ok(client) => client,
        Err(flow::Untrusted::Db(e)) => return Err(Failure::internal(e)),
        Err(e) => return Ok(error_page(issuer, &e.to_string())),
    };
    let to_app = |completed: Completed| send_to_app(completed);
    let error_to_app = |e: &AuthError| {
        to_app(flow.error_redirect(&req.redirect_uri, req.error_mode(), e, req.error_state()))
    };
    let checked = match flow::Flow::check(&client, &req) {
        Ok(checked) => checked,
        Err(e) => return Ok(error_to_app(&e)),
    };
    let role_ids = match &session {
        Some((user, _)) => ctx.role_ids(user).await?,
        None => Vec::new(),
    };
    let outcome = flow
        .decide(&client, &checked, session, &role_ids)
        .await
        .map_err(Failure::internal)?;
    Ok(match outcome {
        Outcome::Error(e) => to_app(flow.error_redirect(
            &req.redirect_uri,
            &checked.response_mode,
            &e,
            checked.state.as_deref(),
        )),
        Outcome::Code(code) => to_app(flow.code_redirect(
            &req.redirect_uri,
            &checked.response_mode,
            &code,
            checked.state.as_deref(),
        )),
        Outcome::Interaction(id) => found(&format!("{issuer}/app/#/authorize/{id}")),
    })
}

/// Escapes text for HTML text and attribute values.
fn escape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            c => out.push(c),
        }
    }
    out
}

/// The script that submits the form_post page.
const SUBMIT_SCRIPT: &str = "document.forms[0].submit()";

/// The `Content-Security-Policy` of the form_post page: no source but the
/// one inline script, named by its hash.
static FORM_POST_CSP: std::sync::LazyLock<String> = std::sync::LazyLock::new(|| {
    use base64::Engine as _;
    use sha2::Digest as _;
    let hash = sha2::Sha256::digest(SUBMIT_SCRIPT.as_bytes());
    format!(
        "default-src 'none'; script-src 'sha256-{}'",
        base64::engine::general_purpose::STANDARD.encode(hash)
    )
});

/// Sends the browser to the app: a redirect, or a page that POSTs the
/// parameters.
fn send_to_app(completed: Completed) -> Response {
    if completed.response_mode != "form_post" {
        return found(&completed.redirect_to);
    }
    let mut html = format!(
        "<!doctype html><html><head><meta charset=\"utf-8\"><title>Signing in\u{2026}</title></head>\
         <body><form method=\"post\" action=\"{}\">",
        escape(&completed.redirect_to)
    );
    for (name, value) in &completed.params {
        html.push_str(&format!(
            "<input type=\"hidden\" name=\"{}\" value=\"{}\">",
            escape(name),
            escape(value)
        ));
    }
    html.push_str("<noscript><button type=\"submit\">Continue</button></noscript></form>");
    html.push_str(&format!("<script>{SUBMIT_SCRIPT}</script></body></html>"));
    let mut response = Response::new(Body::from(html));
    let headers = response.headers_mut();
    headers.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("text/html; charset=utf-8"),
    );
    if let Ok(value) = HeaderValue::from_str(&FORM_POST_CSP) {
        headers.insert(header::CONTENT_SECURITY_POLICY, value);
    }
    response
}

#[derive(Serialize)]
struct InteractionBody {
    client_id: String,
    client_name: String,
    scopes: Vec<String>,
    force_login: bool,
    consent_required: bool,
}

async fn get_interaction(ctx: &Ctx, request: Request) -> Result<Response, Failure> {
    let provider = ctx.signin.oidc().ok_or_else(provider_off)?;
    let id = path_param(&request, "id");
    let user = ctx.session(request.headers()).await.map(|(user, _)| user);
    let view = provider
        .flow()
        .get_interaction(&id, user.as_ref())
        .await
        .map_err(Failure::internal)?
        .ok_or_else(|| api::not_found("oidc_interaction", &id, "no such sign-in request"))?;
    Ok(api::write_json(
        StatusCode::OK,
        &InteractionBody {
            client_id: view.client_id,
            client_name: view.client_name,
            scopes: view.scopes,
            force_login: view.force_login,
            consent_required: view.consent_required,
        },
    ))
}

#[derive(Deserialize)]
struct CompleteRequest {
    approve: bool,
}

#[derive(Serialize)]
struct Param {
    name: String,
    value: String,
}

#[derive(Serialize)]
struct CompletedBody {
    redirect_to: String,
    response_mode: String,
    params: Vec<Param>,
}

async fn complete_interaction(ctx: &Ctx, request: Request) -> Result<Response, Failure> {
    let provider = ctx.signin.oidc().ok_or_else(provider_off)?;
    let id = path_param(&request, "id");
    let Some((user, session)) = ctx.session(request.headers()).await else {
        return Err(api::error(api::ErrorCode::Unauthenticated, "sign in required").into());
    };
    let body: CompleteRequest = api::decode_json(request).await?;
    let role_ids = ctx.role_ids(&user).await?;
    match provider
        .flow()
        .complete(&id, &user, &session, &role_ids, body.approve)
        .await
    {
        Ok(done) => Ok(api::write_json(
            StatusCode::OK,
            &CompletedBody {
                redirect_to: done.redirect_to,
                response_mode: done.response_mode,
                params: done
                    .params
                    .into_iter()
                    .map(|(name, value)| Param { name, value })
                    .collect(),
            },
        )),
        Err(CompleteError::NotFound) => {
            Err(api::not_found("oidc_interaction", &id, "no such sign-in request").into())
        }
        Err(CompleteError::ReauthenticationRequired) => Err(api::conflict(
            api::ErrorCode::ReauthenticationRequired,
            "the app asked the user to sign in again; sign in and retry",
        )
        .into()),
        Err(CompleteError::Db(e)) => Err(Failure::internal(e)),
    }
}
