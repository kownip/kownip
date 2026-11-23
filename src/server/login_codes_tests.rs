//! The login code routes over HTTP.

use http::Method;

use super::tests::{session_cookie, test_server_with, TestResponse, TestServer};
use crate::platform::config::publicurl::PublicUrl;

const ORIGIN: &str = "https://media.example.com";

async fn server_with_url(url: Option<&str>) -> TestServer {
    test_server_with(false, url.map(|u| PublicUrl::parse(u).unwrap())).await
}

async fn create(
    server: &TestServer,
    user_id: &str,
    body: Option<&str>,
    token: Option<&str>,
) -> TestResponse {
    server
        .call(
            Method::POST,
            &format!("/api/v1/admin/users/{user_id}/login-codes"),
            body,
            token,
            None,
        )
        .await
}

async fn redeem(server: &TestServer, code: &str) -> TestResponse {
    let body = serde_json::json!({ "code": code }).to_string();
    server
        .call(
            Method::POST,
            "/api/v1/auth/login-code",
            Some(&body),
            None,
            None,
        )
        .await
}

#[tokio::test]
async fn create_and_redeem() {
    let server = server_with_url(Some(ORIGIN)).await;
    server.create_user("root", true).await;
    let alice = server.create_user("alice", false).await;
    let admin = server.token("root").await;

    let made = create(&server, &alice.id, Some("{}"), Some(&admin)).await;
    assert_eq!(made.status, 201, "{}", String::from_utf8_lossy(&made.body));
    let body = made.json();
    let code = body["code"].as_str().expect("code").to_string();
    assert_eq!(code.len(), 43);
    assert_eq!(
        body["url"],
        format!("https://media.example.com/app/#/login/code/{code}")
    );
    assert!(body["expires_at"].is_string());

    let signed_in = redeem(&server, &code).await;
    assert_eq!(signed_in.status, 200);
    assert!(session_cookie(&signed_in).is_some());
    let token = signed_in.json()["token"]
        .as_str()
        .expect("token")
        .to_string();
    let me = server
        .call(Method::GET, "/api/v1/auth/me", None, Some(&token), None)
        .await;
    assert_eq!(me.status, 200);
    assert_eq!(me.json()["id"], alice.id);
}

#[tokio::test]
async fn url_is_null_without_a_public_url() {
    let server = server_with_url(None).await;
    server.create_user("root", true).await;
    let alice = server.create_user("alice", false).await;
    let admin = server.token("root").await;
    let made = create(&server, &alice.id, None, Some(&admin)).await;
    assert_eq!(made.status, 201);
    assert!(made.json()["url"].is_null());
}

#[tokio::test]
async fn second_redeem_is_refused() {
    let server = server_with_url(None).await;
    server.create_user("root", true).await;
    let alice = server.create_user("alice", false).await;
    let admin = server.token("root").await;
    let code = create(&server, &alice.id, None, Some(&admin)).await.json()["code"]
        .as_str()
        .unwrap()
        .to_string();
    assert_eq!(redeem(&server, &code).await.status, 200);
    let again = redeem(&server, &code).await;
    assert_eq!(again.status, 401);
    assert_eq!(again.json()["error"]["code"], "invalid_login_code");
}

#[tokio::test]
async fn create_errors() {
    let server = server_with_url(None).await;
    server.create_user("root", true).await;
    let alice = server.create_user("alice", false).await;
    let admin = server.token("root").await;
    let user = server.token("alice").await;

    assert_eq!(
        create(&server, &alice.id, None, Some(&user)).await.status,
        403
    );
    assert_eq!(create(&server, &alice.id, None, None).await.status, 401);
    assert_eq!(
        create(&server, "nobody", None, Some(&admin)).await.status,
        404
    );
    let bad = create(
        &server,
        &alice.id,
        Some(r#"{"ttl_minutes":0}"#),
        Some(&admin),
    )
    .await;
    assert_eq!(bad.status, 400);
    assert_eq!(bad.json()["error"]["code"], "invalid_ttl");
    assert_eq!(
        create(&server, &alice.id, Some(""), Some(&admin))
            .await
            .status,
        201
    );
}
