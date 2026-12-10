//! The routes of signing in with an outside provider: the admin's provider
//! and approval routes, the start of a sign-in, and the provider's callback.
//! Design: `docs/external-sign-in.md` (local note).
//!
//! The callback is a top-level GET from the provider, not under `/api/`, so
//! the same-origin check does not apply to it; the flow's browser binding
//! cookie stands in for it. It always answers 303 to kow: `/app/#<next>`
//! after a sign-in, `/app/#/login?signin_error=<code>` after a refusal,
//! `/app/#/account?linked=<provider id>` or `?link_error=<code>` after a
//! link.

use std::sync::Arc;

use axum::extract::{Path, Request, State};
use axum::response::Response;
use http::StatusCode;
use serde::{Deserialize, Serialize};
use serde_json::json;

use super::Deps;
use crate::accounts::auth;
use crate::accounts::external::admin::{Input, TestResult, View};
use crate::accounts::external::callback::{Kind, Params, Refusal};
use crate::accounts::external::flow;
use crate::accounts::external::resolve::{Done, Pending};
use crate::accounts::external::{Error, Service};
use crate::platform::api::{self, ErrorCode, Failure, Level};
use crate::platform::http::client_addr;
use crate::platform::ratelimit;
use crate::platform::secrets::Secret;
use crate::timestamp::Timestamp;

/// What the routes need.
#[derive(Clone)]
struct Ctx {
    external: Arc<Service>,
    auth: Arc<auth::Service>,
}

/// Mounts the routes.
pub(super) fn routes(mux: &mut api::Mux, deps: &Deps) {
    let ctx = Ctx {
        external: Arc::clone(&deps.external),
        auth: Arc::clone(&deps.auth),
    };
    api::routes(mux, ctx)
        .add(
            "POST /api/v1/auth/external/{id}/start",
            Level::Public,
            start_sign_in,
        )
        .add(
            "GET /auth/external/{provider}/callback",
            Level::Public,
            callback,
        )
        .add(
            "GET /api/v1/admin/sign-in-approvals",
            Level::Admin,
            list_pending,
        )
        .add(
            "POST /api/v1/admin/sign-in-approvals/{user_id}/approve",
            Level::Admin,
            approve,
        )
        .add(
            "DELETE /api/v1/admin/sign-in-approvals/{user_id}",
            Level::Admin,
            refuse,
        )
        .add(
            "GET /api/v1/admin/sign-in-providers",
            Level::Admin,
            list_providers,
        )
        .add(
            "POST /api/v1/admin/sign-in-providers",
            Level::Admin,
            create_provider,
        )
        .add(
            "GET /api/v1/admin/sign-in-providers/{id}",
            Level::Admin,
            get_provider,
        )
        .add(
            "PUT /api/v1/admin/sign-in-providers/{id}",
            Level::Admin,
            replace_provider,
        )
        .add(
            "DELETE /api/v1/admin/sign-in-providers/{id}",
            Level::Admin,
            delete_provider,
        )
        .add(
            "POST /api/v1/admin/sign-in-providers/{id}/test",
            Level::Admin,
            test_provider,
        );
}

#[derive(Serialize)]
struct StatusBody {
    checked_at: Option<Timestamp>,
    error: Option<String>,
}

/// The wire shape of a provider. The client secret is never in it.
#[derive(Serialize)]
struct ProviderBody {
    id: String,
    label: String,
    enabled: bool,
    issuer: String,
    client_id: String,
    client_secret_set: bool,
    scopes: String,
    unknown_users: &'static str,
    role_ids: Vec<String>,
    allow_http: bool,
    ca_cert: Option<String>,
    redirect_uri: Option<String>,
    link_count: i64,
    pending_count: i64,
    status: StatusBody,
    position: i64,
    created_at: Timestamp,
    updated_at: Timestamp,
}

impl From<View> for ProviderBody {
    fn from(v: View) -> ProviderBody {
        let p = v.provider;
        ProviderBody {
            id: p.id,
            label: p.label,
            enabled: p.enabled,
            issuer: p.issuer,
            client_id: p.client_id,
            client_secret_set: p.secret.is_set(),
            scopes: p.scopes,
            unknown_users: p.unknown_users.as_str(),
            role_ids: p.role_ids,
            allow_http: p.allow_http,
            ca_cert: p.ca_cert,
            redirect_uri: v.redirect_uri,
            link_count: v.link_count,
            pending_count: v.pending_count,
            status: StatusBody {
                checked_at: v.status.checked_at,
                error: v.status.error.map(|e| e.class()),
            },
            position: p.position,
            created_at: p.created_at,
            updated_at: p.updated_at,
        }
    }
}

/// The create and replace body.
#[derive(Deserialize, Default)]
#[serde(default)]
struct ProviderRequest {
    label: String,
    enabled: bool,
    issuer: String,
    client_id: String,
    client_secret: Option<String>,
    scopes: Option<String>,
    unknown_users: Option<String>,
    role_ids: Vec<String>,
    allow_http: bool,
    ca_cert: Option<String>,
    position: Option<i64>,
}

impl From<ProviderRequest> for Input {
    fn from(r: ProviderRequest) -> Input {
        Input {
            label: r.label,
            enabled: r.enabled,
            issuer: r.issuer,
            client_id: r.client_id,
            client_secret: r.client_secret.map(Secret::new),
            scopes: r.scopes,
            unknown_users: r.unknown_users,
            role_ids: r.role_ids,
            allow_http: r.allow_http,
            ca_cert: r.ca_cert,
            position: r.position,
        }
    }
}

#[derive(Serialize)]
struct TestBody {
    issuer: String,
    authorization_endpoint: String,
    token_endpoint: String,
    userinfo_endpoint: Option<String>,
    signing_keys: usize,
}

impl From<TestResult> for TestBody {
    fn from(t: TestResult) -> TestBody {
        TestBody {
            issuer: t.issuer,
            authorization_endpoint: t.authorization_endpoint,
            token_endpoint: t.token_endpoint,
            userinfo_endpoint: t.userinfo_endpoint,
            signing_keys: t.signing_keys,
        }
    }
}

/// The API failure of `error`; `id` is the provider the request named.
pub(super) fn failure(error: Error, id: &str) -> Failure {
    let e = match error {
        Error::NotFound => api::not_found("sign_in_provider", id, "no such sign-in provider"),
        Error::Invalid { field, message } => {
            let expected = match field {
                "role_ids" => api::Expected::List,
                "position" => api::Expected::Integer,
                _ => api::Expected::String,
            };
            api::Invalid::new(field, expected, api::Got::Invalid)
                .error(ErrorCode::InvalidProviderField, message)
        }
        Error::LabelTaken => api::conflict(
            ErrorCode::ProviderLabelTaken,
            "another sign-in provider has this label",
        ),
        Error::IssuerTaken => api::conflict(
            ErrorCode::IssuerTaken,
            "another sign-in provider uses this issuer",
        ),
        Error::IssuerHasLinks => api::conflict(
            ErrorCode::IssuerHasLinks,
            "people have linked accounts from this issuer; delete the provider and add a new one to change the issuer",
        ),
        Error::HasDependents(count) => api::conflict(
            ErrorCode::ProviderHasDependents,
            format!("{count} people can only sign in with this provider; retry with ?dependents=remove"),
        )
        .with_details(json!({ "count": count })),
        Error::PublicUrlRequired => api::conflict(
            ErrorCode::PublicUrlRequired,
            "set KOWNIP_SERVER_PUBLIC_URL first: a provider sends people back to it",
        ),
        Error::Unreachable(e) => api::error(
            ErrorCode::SigninProviderUnreachable,
            format!("the provider could not be used: {}", e.class()),
        )
        .with_details(json!({ "class": e.class() })),
        Error::LastSignInMethod => api::conflict(
            ErrorCode::LastSignInMethod,
            "the change would leave the account with no way to sign in",
        ),
        Error::ProviderOff => api::conflict(
            ErrorCode::SigninProviderOff,
            "the sign-in provider is turned off",
        ),
        Error::PublicUrlMismatch(public_url) => api::error(
            ErrorCode::PublicUrlMismatch,
            format!("start the sign-in from a page on {public_url}"),
        )
        .with_details(json!({ "public_url": public_url })),
        Error::RateLimited(wait) => api::error(
            ErrorCode::RateLimited,
            "too many sign-ins started; try again later",
        )
        .with_retry_after(ratelimit::retry_after_secs(wait)),
        Error::TooManyFlows => api::error(
            ErrorCode::SigninBusy,
            "too many sign-ins are in progress; try again in a minute",
        ),
        other => return Failure::internal(other),
    };
    e.into()
}

async fn list_providers(State(ctx): State<Ctx>) -> Result<Response, Failure> {
    let items: Vec<ProviderBody> = ctx
        .external
        .list()
        .await
        .map_err(|e| failure(e, ""))?
        .into_iter()
        .map(ProviderBody::from)
        .collect();
    Ok(api::write_json(StatusCode::OK, &json!({ "items": items })))
}

async fn create_provider(State(ctx): State<Ctx>, request: Request) -> Result<Response, Failure> {
    let body: ProviderRequest = api::decode_json(request).await?;
    let made = ctx
        .external
        .create(body.into())
        .await
        .map_err(|e| failure(e, ""))?;
    Ok(api::write_json(
        StatusCode::CREATED,
        &ProviderBody::from(made),
    ))
}

async fn get_provider(State(ctx): State<Ctx>, Path(id): Path<String>) -> Result<Response, Failure> {
    let view = ctx.external.get(&id).await.map_err(|e| failure(e, &id))?;
    Ok(api::write_json(StatusCode::OK, &ProviderBody::from(view)))
}

async fn replace_provider(
    State(ctx): State<Ctx>,
    Path(id): Path<String>,
    request: Request,
) -> Result<Response, Failure> {
    let body: ProviderRequest = api::decode_json(request).await?;
    let view = ctx
        .external
        .replace(&id, body.into())
        .await
        .map_err(|e| failure(e, &id))?;
    Ok(api::write_json(StatusCode::OK, &ProviderBody::from(view)))
}

async fn delete_provider(
    State(ctx): State<Ctx>,
    Path(id): Path<String>,
    request: Request,
) -> Result<Response, Failure> {
    let query = api::Query::parse(request.uri().query().unwrap_or_default())?;
    let remove = match query.get("dependents") {
        None => false,
        Some("remove") => true,
        Some(_) => {
            return Err(
                api::Invalid::new("dependents", api::Expected::OneOf, api::Got::Unknown)
                    .allowed(["remove"])
                    .error(ErrorCode::InvalidDependents, "dependents must be remove")
                    .into(),
            )
        }
    };
    ctx.external
        .delete(&id, remove)
        .await
        .map_err(|e| failure(e, &id))?;
    Ok(auth::no_content())
}

async fn test_provider(
    State(ctx): State<Ctx>,
    Path(id): Path<String>,
) -> Result<Response, Failure> {
    let found = ctx.external.test(&id).await.map_err(|e| failure(e, &id))?;
    Ok(api::write_json(StatusCode::OK, &TestBody::from(found)))
}

// --- signing in ---------------------------------------------------------

#[derive(Deserialize, Default)]
#[serde(default)]
struct StartRequest {
    next: Option<String>,
}

/// `POST /api/v1/auth/external/{id}/start`: answers `{redirect_to}`, the
/// provider's authorization URL, and sets the flow's binding cookie.
async fn start_sign_in(
    State(ctx): State<Ctx>,
    Path(id): Path<String>,
    request: Request,
) -> Result<Response, Failure> {
    let client = client_addr::client_addr(&request);
    let origin = request
        .headers()
        .get(http::header::ORIGIN)
        .and_then(|v| v.to_str().ok())
        .map(str::to_string);
    let body: StartRequest = api::decode_json(request).await?;
    let started = ctx
        .external
        .start_sign_in(&id, origin.as_deref(), client, body.next.as_deref())
        .await
        .map_err(|e| failure(e, &id))?;
    Ok(auth::with_set_cookie(
        api::write_json(
            StatusCode::OK,
            &json!({ "redirect_to": started.redirect_to }),
        ),
        &ctx.external.flow_cookie(&started.binding),
    ))
}

/// Where kow shows the end of a flow, under the public URL.
fn kow_url(ctx: &Ctx, route: &str) -> String {
    format!("{}/app/#{route}", ctx.external.public_base())
}

fn refusal_route(kind: &Kind, refusal: Refusal) -> String {
    match kind {
        Kind::SignIn => format!("/login?signin_error={}", refusal.code()),
        Kind::Link => format!("/account?link_error={}", refusal.code()),
    }
}

/// `GET /auth/external/{id}/callback`: the provider sends the browser back
/// here. Always a 303 to kow, clearing the binding cookie.
async fn callback(
    State(ctx): State<Ctx>,
    Path(id): Path<String>,
    request: Request,
) -> Result<Response, Failure> {
    let params: Params = request
        .uri()
        .query()
        .and_then(callback_params)
        .unwrap_or_default();
    let binding = flow::binding_from(request.headers());
    let cookie = ctx.auth.cookie(request.extensions());
    let (kind, checked) = ctx
        .external
        .check_callback(&id, &params, binding.as_deref())
        .await;
    let route = match checked {
        Err(refusal) => Err(refusal),
        Ok(checked) => match ctx.external.finish(checked).await {
            Ok(done) => done,
            Err(e) => {
                tracing::error!(error = %e, "sign-in callback failed");
                Err(Refusal::ProviderError)
            }
        },
    };
    let response = match route {
        Ok(Done::SignedIn { user, next }) => match ctx.auth.issue_session(&user).await {
            Ok(result) => auth::with_set_cookie(
                redirect(&kow_url(&ctx, &next)),
                &cookie.set(&result.token, result.expires_at),
            ),
            Err(e) => {
                tracing::error!(error = %e, "sign-in callback: issuing the session");
                redirect(&kow_url(
                    &ctx,
                    &refusal_route(&kind, Refusal::ProviderError),
                ))
            }
        },
        Ok(Done::Linked { provider_id }) => {
            redirect(&kow_url(&ctx, &format!("/account?linked={provider_id}")))
        }
        Err(refusal) => redirect(&kow_url(&ctx, &refusal_route(&kind, refusal))),
    };
    Ok(auth::with_set_cookie(
        response,
        &ctx.external.clear_flow_cookie(),
    ))
}

/// The callback query; a malformed one is an empty one, which fails as an
/// unknown state.
fn callback_params(query: &str) -> Option<Params> {
    let mut params = Params::default();
    for (key, value) in url::form_urlencoded::parse(query.as_bytes()) {
        let slot = match key.as_ref() {
            "code" => &mut params.code,
            "state" => &mut params.state,
            "iss" => &mut params.iss,
            "error" => &mut params.error,
            "error_description" => &mut params.error_description,
            _ => continue,
        };
        // A repeated parameter is malformed (RFC 6749 3.1).
        if slot.is_some() {
            return None;
        }
        *slot = Some(value.into_owned());
    }
    Some(params)
}

/// A 303 to `location`, never cached.
pub(super) fn redirect(location: &str) -> Response {
    let mut response = Response::new(axum::body::Body::empty());
    *response.status_mut() = StatusCode::SEE_OTHER;
    if let Ok(value) = http::HeaderValue::from_str(location) {
        response.headers_mut().insert(http::header::LOCATION, value);
    }
    response.headers_mut().insert(
        http::header::CACHE_CONTROL,
        http::HeaderValue::from_static("no-store"),
    );
    response
}

// --- the approval queue -------------------------------------------------

#[derive(Serialize)]
struct PendingBody {
    user_id: String,
    username: String,
    display_name: String,
    email: Option<String>,
    provider_id: String,
    provider_label: String,
    requested_at: Timestamp,
}

impl From<Pending> for PendingBody {
    fn from(p: Pending) -> PendingBody {
        PendingBody {
            user_id: p.user_id,
            username: p.username,
            display_name: p.display_name,
            email: p.email,
            provider_id: p.provider_id,
            provider_label: p.provider_label,
            requested_at: p.requested_at,
        }
    }
}

async fn list_pending(State(ctx): State<Ctx>) -> Result<Response, Failure> {
    let items: Vec<PendingBody> = ctx
        .external
        .pending()
        .await
        .map_err(|e| failure(e, ""))?
        .into_iter()
        .map(PendingBody::from)
        .collect();
    Ok(api::write_json(StatusCode::OK, &json!({ "items": items })))
}

fn pending_failure(error: Error, user_id: &str) -> Failure {
    match error {
        Error::NotFound => {
            api::not_found("sign_in_approval", user_id, "no account waits with this id").into()
        }
        e => failure(e, user_id),
    }
}

async fn approve(State(ctx): State<Ctx>, Path(user_id): Path<String>) -> Result<Response, Failure> {
    ctx.external
        .approve(&user_id)
        .await
        .map_err(|e| pending_failure(e, &user_id))?;
    Ok(auth::no_content())
}

async fn refuse(State(ctx): State<Ctx>, Path(user_id): Path<String>) -> Result<Response, Failure> {
    ctx.external
        .refuse_pending(&user_id)
        .await
        .map_err(|e| pending_failure(e, &user_id))?;
    Ok(auth::no_content())
}
