//! The OpenID Connect provider routes: the discovery document, the JWKS, and
//! the admin signing key rotation, which answer only when the provider is on;
//! and the client administration routes, which are always served.

use std::sync::Arc;

use axum::extract::{Path, Request, State};
use axum::response::Response;
use http::{header, HeaderValue, StatusCode};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use super::{Deps, Level};
use crate::accounts::oidc::claims::{self, Scope};
use crate::accounts::oidc::clients::{Client, ClientError, Clients, Input, SecretInfo};
use crate::accounts::oidc::Provider;
use crate::accounts::signin::SignIn;
use crate::accounts::{access, auth, users};
use crate::platform::api::{self, Failure};
use crate::platform::identity;
use crate::timestamp::Timestamp;

/// How long a client may reuse the discovery document and the JWKS.
const CACHE: &str = "public, max-age=300";

/// Mounts the OIDC routes.
pub(super) fn routes(mux: &mut api::Mux, deps: &Deps) {
    super::routes(mux, Arc::clone(&deps.signin))
        .add(
            "GET /.well-known/openid-configuration",
            Level::Public,
            discovery,
        )
        .add(
            "GET /.well-known/oauth-authorization-server",
            Level::Public,
            discovery,
        )
        .add("GET /.well-known/jwks.json", Level::Public, jwks)
        .add("POST /api/v1/admin/oidc/keys/rotate", Level::Admin, rotate);
    client_routes(mux, deps);
    super::oidc_flow::routes(mux, deps);
    super::oidc_token::routes(mux, deps);
    super::oidc_logout::routes(mux, deps);
}

/// What the client routes need.
#[derive(Clone)]
struct Ctx {
    clients: Arc<Clients>,
    users: Arc<users::Service>,
    access: Option<Arc<access::Service>>,
    signin: Arc<SignIn>,
}

/// Mounts the administrator's client routes.
fn client_routes(mux: &mut api::Mux, deps: &Deps) {
    let ctx = Ctx {
        clients: Arc::clone(&deps.oidc_clients),
        users: Arc::clone(&deps.users),
        access: deps.access.clone(),
        signin: Arc::clone(&deps.signin),
    };
    super::routes(mux, ctx)
        .add("GET /api/v1/admin/oidc/clients", Level::Admin, list_clients)
        .add(
            "POST /api/v1/admin/oidc/clients",
            Level::Admin,
            create_client,
        )
        .add(
            "GET /api/v1/admin/oidc/clients/{id}",
            Level::Admin,
            get_client,
        )
        .add(
            "PUT /api/v1/admin/oidc/clients/{id}",
            Level::Admin,
            replace_client,
        )
        .add(
            "DELETE /api/v1/admin/oidc/clients/{id}",
            Level::Admin,
            delete_client,
        )
        .add(
            "GET /api/v1/admin/oidc/clients/{id}/secrets",
            Level::Admin,
            list_secrets,
        )
        .add(
            "POST /api/v1/admin/oidc/clients/{id}/secrets",
            Level::Admin,
            create_secret,
        )
        .add(
            "DELETE /api/v1/admin/oidc/clients/{id}/secrets/{secret_id}",
            Level::Admin,
            delete_secret,
        )
        .add(
            "GET /api/v1/admin/oidc/clients/{id}/preview/{user_id}",
            Level::Admin,
            preview,
        );
}

/// The wire shape of a client.
#[derive(Serialize)]
struct ClientBody {
    id: String,
    name: String,
    redirect_uris: Vec<String>,
    post_logout_redirect_uris: Vec<String>,
    is_public: bool,
    require_pkce: bool,
    skip_consent: bool,
    allow_http_redirects: bool,
    access_token_ttl_s: i64,
    refresh_token_ttl_s: i64,
    role_ids: Vec<String>,
    created_at: Timestamp,
    updated_at: Timestamp,
}

impl From<Client> for ClientBody {
    fn from(c: Client) -> ClientBody {
        ClientBody {
            id: c.id,
            name: c.name,
            redirect_uris: c.redirect_uris,
            post_logout_redirect_uris: c.post_logout_redirect_uris,
            is_public: c.is_public,
            require_pkce: c.require_pkce,
            skip_consent: c.skip_consent,
            allow_http_redirects: c.allow_http_redirects,
            access_token_ttl_s: c.access_token_ttl_s,
            refresh_token_ttl_s: c.refresh_token_ttl_s,
            role_ids: c.role_ids,
            created_at: c.created_at,
            updated_at: c.updated_at,
        }
    }
}

/// The wire shape of a secret that is listed.
#[derive(Serialize)]
struct SecretBody {
    id: String,
    prefix: String,
    created_at: Timestamp,
    last_used_at: Option<Timestamp>,
}

impl From<SecretInfo> for SecretBody {
    fn from(s: SecretInfo) -> SecretBody {
        SecretBody {
            id: s.id,
            prefix: s.prefix,
            created_at: s.created_at,
            last_used_at: s.last_used_at,
        }
    }
}

/// A secret just created, with its text.
#[derive(Serialize)]
struct NewSecretBody {
    #[serde(flatten)]
    info: SecretBody,
    secret: String,
}

/// The create and replace request body.
#[derive(Deserialize, Default)]
#[serde(default)]
struct ClientRequest {
    name: String,
    redirect_uris: Vec<String>,
    post_logout_redirect_uris: Vec<String>,
    is_public: bool,
    require_pkce: bool,
    skip_consent: bool,
    allow_http_redirects: bool,
    access_token_ttl_s: Option<i64>,
    refresh_token_ttl_s: Option<i64>,
    role_ids: Vec<String>,
}

impl From<ClientRequest> for Input {
    fn from(r: ClientRequest) -> Input {
        Input {
            name: r.name,
            redirect_uris: r.redirect_uris,
            post_logout_redirect_uris: r.post_logout_redirect_uris,
            is_public: r.is_public,
            require_pkce: r.require_pkce,
            skip_consent: r.skip_consent,
            allow_http_redirects: r.allow_http_redirects,
            access_token_ttl_s: r.access_token_ttl_s,
            refresh_token_ttl_s: r.refresh_token_ttl_s,
            role_ids: r.role_ids,
        }
    }
}

/// Turns a client error into its API failure. `id` is the client the
/// request named.
fn client_failure(error: ClientError, id: &str) -> Failure {
    match error {
        ClientError::Invalid { field, message } => {
            let expected = match field {
                "redirect_uris" | "post_logout_redirect_uris" | "role_ids" => api::Expected::List,
                "access_token_ttl_s" | "refresh_token_ttl_s" => api::Expected::Integer,
                _ => api::Expected::String,
            };
            api::Invalid::new(field, expected, api::Got::Invalid)
                .error(api::ErrorCode::InvalidClientField, message)
                .into()
        }
        ClientError::NotFound => api::not_found("oidc_client", id, "no such client").into(),
        ClientError::SecretNotFound => {
            api::not_found("oidc_client_secret", "", "no such client secret").into()
        }
        ClientError::PublicClient => api::conflict(
            api::ErrorCode::ClientIsPublic,
            "a public client has no secrets",
        )
        .into(),
        ClientError::TooManySecrets => api::conflict(
            api::ErrorCode::TooManySecrets,
            "the client already has the most secrets allowed",
        )
        .into(),
        other => Failure::internal(other),
    }
}

async fn list_clients(State(ctx): State<Ctx>) -> Result<Response, Failure> {
    let items: Vec<ClientBody> = ctx
        .clients
        .list()
        .await
        .map_err(|e| client_failure(e, ""))?
        .into_iter()
        .map(ClientBody::from)
        .collect();
    Ok(api::write_json(StatusCode::OK, &json!({ "items": items })))
}

async fn create_client(State(ctx): State<Ctx>, request: Request) -> Result<Response, Failure> {
    // An app gets lasting tokens for users, so a stolen session must not add one.
    identity::require_recent_sign_in(request.extensions(), "adding an app")?;
    let body: ClientRequest = api::decode_json(request).await?;
    let (client, secret) = ctx
        .clients
        .create(body.into())
        .await
        .map_err(|e| client_failure(e, ""))?;
    Ok(api::write_json(
        StatusCode::CREATED,
        &json!({ "client": ClientBody::from(client), "secret": secret.map(|s| s.secret) }),
    ))
}

async fn get_client(State(ctx): State<Ctx>, Path(id): Path<String>) -> Result<Response, Failure> {
    let client = ctx
        .clients
        .get(&id)
        .await
        .map_err(|e| client_failure(e, &id))?;
    Ok(api::write_json(StatusCode::OK, &ClientBody::from(client)))
}

async fn replace_client(
    State(ctx): State<Ctx>,
    Path(id): Path<String>,
    request: Request,
) -> Result<Response, Failure> {
    // Redirect addresses and consent decide where users' tokens go.
    identity::require_recent_sign_in(request.extensions(), "changing an app")?;
    let body: ClientRequest = api::decode_json(request).await?;
    let client = ctx
        .clients
        .update(&id, body.into())
        .await
        .map_err(|e| client_failure(e, &id))?;
    Ok(api::write_json(StatusCode::OK, &ClientBody::from(client)))
}

async fn delete_client(
    State(ctx): State<Ctx>,
    Path(id): Path<String>,
) -> Result<Response, Failure> {
    ctx.clients
        .delete(&id)
        .await
        .map_err(|e| client_failure(e, &id))?;
    Ok(auth::no_content())
}

async fn list_secrets(State(ctx): State<Ctx>, Path(id): Path<String>) -> Result<Response, Failure> {
    let items: Vec<SecretBody> = ctx
        .clients
        .list_secrets(&id)
        .await
        .map_err(|e| client_failure(e, &id))?
        .into_iter()
        .map(SecretBody::from)
        .collect();
    Ok(api::write_json(StatusCode::OK, &json!({ "items": items })))
}

async fn create_secret(
    State(ctx): State<Ctx>,
    Path(id): Path<String>,
    request: Request,
) -> Result<Response, Failure> {
    // A secret lets its holder act as the app.
    identity::require_recent_sign_in(request.extensions(), "making an app secret")?;
    let created = ctx
        .clients
        .add_secret(&id)
        .await
        .map_err(|e| client_failure(e, &id))?;
    Ok(api::write_json(
        StatusCode::CREATED,
        &NewSecretBody {
            info: created.info.into(),
            secret: created.secret,
        },
    ))
}

#[derive(Deserialize)]
struct ClientSecret {
    id: String,
    secret_id: String,
}

async fn delete_secret(
    State(ctx): State<Ctx>,
    Path(ClientSecret { id, secret_id }): Path<ClientSecret>,
) -> Result<Response, Failure> {
    ctx.clients
        .delete_secret(&id, &secret_id)
        .await
        .map_err(|e| client_failure(e, &id))?;
    Ok(auth::no_content())
}

/// The scopes the preview releases.
const PREVIEW_SCOPES: &str = "openid profile email groups";

#[derive(Deserialize)]
struct ClientUser {
    id: String,
    user_id: String,
}

/// What the claims would be if `user_id` signed in to the client now.
async fn preview(
    State(ctx): State<Ctx>,
    Path(ClientUser { id, user_id }): Path<ClientUser>,
) -> Result<Response, Failure> {
    let client = ctx
        .clients
        .get(&id)
        .await
        .map_err(|e| client_failure(e, &id))?;
    let user = match ctx.users.by_id(&user_id).await {
        Ok(user) => user,
        Err(users::Error::NotFound) => {
            return Err(api::not_found("user", &user_id, "no such user").into())
        }
        Err(e) => return Err(Failure::internal(e)),
    };
    let (role_ids, role_names) = match &ctx.access {
        Some(access) => {
            let ids = access
                .user_roles(&user.id)
                .await
                .map_err(Failure::internal)?;
            let names = access
                .list_roles()
                .await
                .map_err(Failure::internal)?
                .into_iter()
                .filter(|r| ids.contains(&r.id))
                .map(|r| r.name)
                .collect::<Vec<_>>();
            (ids, names)
        }
        None => (Vec::new(), Vec::new()),
    };
    let scopes = Scope::parse_list(PREVIEW_SCOPES);
    let userinfo = claims::user_claims(&user, &role_names, &scopes);
    let issuer = ctx.signin.oidc().map(|p| p.issuer().to_string());
    let mut id_token = serde_json::Map::new();
    id_token.insert("iss".to_string(), json!(issuer));
    id_token.insert("aud".to_string(), json!(client.id));
    id_token.extend(userinfo.clone());
    let access_token = json!({
        "iss": issuer,
        "aud": client.id,
        "sub": user.id,
        "client_id": client.id,
        "scope": PREVIEW_SCOPES,
    });
    Ok(api::write_json(
        StatusCode::OK,
        &json!({
            "allowed": claims::allowed(&client, &user, &role_ids),
            "id_token": id_token,
            "userinfo": userinfo,
            "access_token": access_token,
        }),
    ))
}

async fn discovery(State(signin): State<Arc<SignIn>>) -> Result<Response, Failure> {
    published(&signin, Provider::discovery)
}

async fn jwks(State(signin): State<Arc<SignIn>>) -> Result<Response, Failure> {
    published(&signin, Provider::jwks)
}

/// The 404 of every provider route while the provider is off.
pub(super) fn provider_off() -> Failure {
    api::not_found("oidc", "", "this server is not an OpenID Connect provider").into()
}

/// A cacheable JSON document, or 404 when the provider is off.
fn published(signin: &SignIn, document: fn(&Provider) -> Value) -> Result<Response, Failure> {
    let provider = signin.oidc().ok_or_else(provider_off)?;
    let mut response = api::write_json(StatusCode::OK, &document(&provider));
    response
        .headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static(CACHE));
    Ok(response)
}

async fn rotate(State(signin): State<Arc<SignIn>>) -> Result<Response, Failure> {
    let provider = signin.oidc().ok_or_else(|| {
        api::conflict(
            api::ErrorCode::OidcUnavailable,
            "OpenID Connect needs KOWNIP_SERVER_PUBLIC_URL set to an https address",
        )
    })?;
    let kid = provider.keys().rotate().await.map_err(Failure::internal)?;
    Ok(api::write_json(StatusCode::OK, &json!({ "kid": kid })))
}
