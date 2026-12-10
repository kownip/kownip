//! The OpenID Connect routes over HTTP.

use std::sync::Arc;

use http::{header, Method};

use super::tests::{test_server_with_oidc, TestServer};
use crate::accounts::oidc::Provider;
use moss_platform::config::publicurl::PublicUrl;
use moss_platform::timestamp::Timestamp;

const ISSUER: &str = "https://media.example.com";

/// A server with a provider. The temp dir holds the key and the test database
/// holds its row; both must outlive the server.
async fn with_provider() -> (
    TestServer,
    tempfile::TempDir,
    moss_platform::db::dbtest::TestDb,
) {
    let dir = tempfile::tempdir().expect("tempdir");
    let url = PublicUrl::parse(ISSUER).unwrap();
    let db = moss_platform::db::dbtest::open_test_db().await;
    let provider = Provider::open(db.db().clone(), dir.path(), &url, Arc::new(Timestamp::now))
        .await
        .expect("provider");
    let server = test_server_with_oidc(false, Some(url), Some(Arc::new(provider))).await;
    (server, dir, db)
}

async fn rotate(server: &TestServer, token: &str) -> super::tests::TestResponse {
    server
        .call(
            Method::POST,
            "/api/v1/admin/oidc/keys/rotate",
            None,
            Some(token),
            None,
        )
        .await
}

#[tokio::test]
async fn discovery_and_jwks_are_public_and_cacheable() {
    let (server, _dir, _db) = with_provider().await;
    for path in [
        "/.well-known/openid-configuration",
        "/.well-known/oauth-authorization-server",
    ] {
        let found = server.get(path, None).await;
        assert_eq!(found.status, 200, "{path}");
        assert_eq!(found.json()["issuer"], ISSUER);
        assert_eq!(found.header(header::CACHE_CONTROL), "public, max-age=300");
    }
    let jwks = server.get("/.well-known/jwks.json", None).await;
    assert_eq!(jwks.status, 200);
    assert_eq!(jwks.header(header::CONTENT_TYPE), "application/json");
    assert_eq!(jwks.header(header::CACHE_CONTROL), "public, max-age=300");
    assert_eq!(jwks.json()["keys"].as_array().map(Vec::len), Some(1));
}

#[tokio::test]
async fn admin_rotates_the_signing_key() {
    let (server, _dir, _db) = with_provider().await;
    server.create_user("root", true).await;
    server.create_user("alice", false).await;
    let admin = server.token("root").await;
    let user = server.token("alice").await;

    assert_eq!(rotate(&server, &user).await.status, 403);
    let rotated = rotate(&server, &admin).await;
    assert_eq!(rotated.status, 200);
    let kid = rotated.json()["kid"].as_str().expect("kid").to_string();
    let jwks = server.get("/.well-known/jwks.json", None).await.json();
    let keys = jwks["keys"].as_array().expect("keys");
    assert_eq!(keys.len(), 2);
    assert_eq!(keys[0]["kid"], kid);
}

#[tokio::test]
async fn without_a_provider() {
    let server = test_server_with_oidc(false, None, None).await;
    server.create_user("root", true).await;
    let admin = server.token("root").await;
    for path in [
        "/.well-known/openid-configuration",
        "/.well-known/oauth-authorization-server",
        "/.well-known/jwks.json",
    ] {
        let found = server.get(path, None).await;
        assert_eq!(found.status, 404, "{path}");
        assert_eq!(found.error_code(), "not_found");
    }
    let rotated = rotate(&server, &admin).await;
    assert_eq!(rotated.status, 409);
    assert_eq!(rotated.error_code(), "oidc_unavailable");
}
