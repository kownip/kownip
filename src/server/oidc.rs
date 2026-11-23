//! The OpenID Connect provider routes: the discovery document, the JWKS, and
//! the admin signing key rotation, which answer only when the provider is on;
//! and the client administration routes, which are always served.

use std::sync::Arc;

use axum::extract::Request;
use axum::response::Response;
use http::{header, HeaderValue, StatusCode};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use super::{add, path_param, Deps, Level};
use crate::accounts::oidc::claims::{self, Scope};
use crate::accounts::oidc::clients::{Client, ClientError, Clients, Input, SecretInfo};
use crate::accounts::oidc::Provider;
use crate::accounts::signin::SignIn;
use crate::accounts::{access, users};
use crate::platform::api::{self, Failure};
use crate::timestamp::Timestamp;

/// How long a client may reuse the discovery document and the JWKS.
const CACHE: &str = "public, max-age=300";

/// Mounts the OIDC routes.
pub(super) fn routes(mux: &mut api::Mux, deps: &Deps) {
    for pattern in [
        "GET /.well-known/openid-configuration",
        "GET /.well-known/oauth-authorization-server",
    ] {
        let signin = Arc::clone(&deps.signin);
        add(mux, pattern, Level::Public, move |_request| {
            let provider = signin.oidc();
            async move { published(provider.as_deref(), Provider::discovery) }
        });
    }
    let signin = Arc::clone(&deps.signin);
    add(
        mux,
        "GET /.well-known/jwks.json",
        Level::Public,
        move |_request| {
            let provider = signin.oidc();
            async move { published(provider.as_deref(), Provider::jwks) }
        },
    );
    let signin = Arc::clone(&deps.signin);
    add(
        mux,
        "POST /api/v1/admin/oidc/keys/rotate",
        Level::Admin,
        move |_request| {
            let provider = signin.oidc();
            async move { rotate(provider).await }
        },
    );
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
    macro_rules! mount {
        ($pattern:expr, $handler:ident) => {{
            let ctx = ctx.clone();
            add(mux, $pattern, Level::Admin, move |request| {
                let ctx = ctx.clone();
                async move { api::finish($handler(&ctx, request).await) }
            });
        }};
    }
    mount!("GET /api/v1/admin/oidc/clients", list_clients);
    mount!("POST /api/v1/admin/oidc/clients", create_client);
    mount!("GET /api/v1/admin/oidc/clients/{id}", get_client);
    mount!("PUT /api/v1/admin/oidc/clients/{id}", replace_client);
    mount!("DELETE /api/v1/admin/oidc/clients/{id}", delete_client);
    mount!("GET /api/v1/admin/oidc/clients/{id}/secrets", list_secrets);
    mount!(
        "POST /api/v1/admin/oidc/clients/{id}/secrets",
        create_secret
    );
    mount!(
        "DELETE /api/v1/admin/oidc/clients/{id}/secrets/{secret_id}",
        delete_secret
    );
    mount!(
        "GET /api/v1/admin/oidc/clients/{id}/preview/{user_id}",
        preview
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

async fn list_clients(ctx: &Ctx, _request: Request) -> Result<Response, Failure> {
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

async fn create_client(ctx: &Ctx, request: Request) -> Result<Response, Failure> {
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

async fn get_client(ctx: &Ctx, request: Request) -> Result<Response, Failure> {
    let id = path_param(&request, "id");
    let client = ctx
        .clients
        .get(&id)
        .await
        .map_err(|e| client_failure(e, &id))?;
    Ok(api::write_json(StatusCode::OK, &ClientBody::from(client)))
}

async fn replace_client(ctx: &Ctx, request: Request) -> Result<Response, Failure> {
    let id = path_param(&request, "id");
    let body: ClientRequest = api::decode_json(request).await?;
    let client = ctx
        .clients
        .update(&id, body.into())
        .await
        .map_err(|e| client_failure(e, &id))?;
    Ok(api::write_json(StatusCode::OK, &ClientBody::from(client)))
}

async fn delete_client(ctx: &Ctx, request: Request) -> Result<Response, Failure> {
    let id = path_param(&request, "id");
    ctx.clients
        .delete(&id)
        .await
        .map_err(|e| client_failure(e, &id))?;
    Ok(no_content())
}

async fn list_secrets(ctx: &Ctx, request: Request) -> Result<Response, Failure> {
    let id = path_param(&request, "id");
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

async fn create_secret(ctx: &Ctx, request: Request) -> Result<Response, Failure> {
    let id = path_param(&request, "id");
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

async fn delete_secret(ctx: &Ctx, request: Request) -> Result<Response, Failure> {
    let id = path_param(&request, "id");
    let secret_id = path_param(&request, "secret_id");
    ctx.clients
        .delete_secret(&id, &secret_id)
        .await
        .map_err(|e| client_failure(e, &id))?;
    Ok(no_content())
}

/// The scopes the preview releases.
const PREVIEW_SCOPES: &str = "openid profile email groups";

/// What the claims would be if `user_id` signed in to the client now.
async fn preview(ctx: &Ctx, request: Request) -> Result<Response, Failure> {
    let id = path_param(&request, "id");
    let user_id = path_param(&request, "user_id");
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

fn no_content() -> Response {
    let mut response = Response::new(axum::body::Body::empty());
    *response.status_mut() = StatusCode::NO_CONTENT;
    response
}

/// A cacheable JSON document, or 404 when the provider is off.
fn published(provider: Option<&Provider>, document: fn(&Provider) -> Value) -> Response {
    let Some(provider) = provider else {
        return api::write_error(
            api::not_found("oidc", "", "this server is not an OpenID Connect provider").into(),
        );
    };
    let mut response = api::write_json(StatusCode::OK, &document(provider));
    response
        .headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static(CACHE));
    response
}

async fn rotate(provider: Option<Arc<Provider>>) -> Response {
    let Some(provider) = provider else {
        return api::write_error(
            api::conflict(
                api::ErrorCode::OidcUnavailable,
                "OpenID Connect needs KOWNIP_SERVER_PUBLIC_URL set to an https address",
            )
            .into(),
        );
    };
    match provider.keys().rotate().await {
        Ok(kid) => api::write_json(StatusCode::OK, &json!({ "kid": kid })),
        Err(e) => api::write_error(Failure::internal(e)),
    }
}
