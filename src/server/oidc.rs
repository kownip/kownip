//! The OpenID Connect provider routes: the discovery document, the JWKS, and
//! the admin signing key rotation. All answer only when the provider is on.

use std::sync::Arc;

use axum::response::Response;
use http::{header, HeaderValue, StatusCode};
use serde_json::{json, Value};

use super::{add, Deps, Level};
use crate::accounts::oidc::Provider;
use crate::platform::api::{self, Failure};

/// How long a client may reuse the discovery document and the JWKS.
const CACHE: &str = "public, max-age=300";

/// Mounts the OIDC routes.
pub(super) fn routes(mux: &mut api::Mux, deps: &Deps) {
    let provider = deps.oidc.clone();
    let discovery = provider.clone();
    for pattern in [
        "GET /.well-known/openid-configuration",
        "GET /.well-known/oauth-authorization-server",
    ] {
        let provider = discovery.clone();
        add(mux, pattern, Level::Public, move |_request| {
            let provider = provider.clone();
            async move { published(provider.as_deref(), Provider::discovery) }
        });
    }
    let jwks = provider.clone();
    add(
        mux,
        "GET /.well-known/jwks.json",
        Level::Public,
        move |_request| {
            let provider = jwks.clone();
            async move { published(provider.as_deref(), Provider::jwks) }
        },
    );
    add(
        mux,
        "POST /api/v1/admin/oidc/keys/rotate",
        Level::Admin,
        move |_request| {
            let provider = provider.clone();
            async move { rotate(provider).await }
        },
    );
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
