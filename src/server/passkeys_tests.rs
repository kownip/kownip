//! The passkey routes over HTTP. A software authenticator plays the browser.

use http::Method;
use webauthn_authenticator_rs::softpasskey::SoftPasskey;
use webauthn_authenticator_rs::WebauthnAuthenticator;
use webauthn_rs::prelude::{CreationChallengeResponse, Url};

use super::tests::{test_server_with, TestServer};
use moss_accounts::passkeys::testing::{soft, ORIGIN};
use moss_platform::config::publicurl::PublicUrl;

async fn server() -> TestServer {
    test_server_with(false, Some(PublicUrl::parse(ORIGIN).unwrap())).await
}

async fn post(
    server: &TestServer,
    path: &str,
    body: serde_json::Value,
    token: Option<&str>,
) -> super::tests::TestResponse {
    server
        .call(Method::POST, path, Some(&body.to_string()), token, None)
        .await
}

/// Registers a passkey named `name` for the user `token` belongs to. Returns
/// the response of the finish call and the credential id.
async fn register(
    server: &TestServer,
    token: &str,
    auth: &mut SoftPasskey,
    name: &str,
) -> (super::tests::TestResponse, String) {
    let start = server
        .call(
            Method::POST,
            "/api/v1/auth/passkeys/register/start",
            None,
            Some(token),
            None,
        )
        .await;
    assert_eq!(
        start.status,
        200,
        "{}",
        String::from_utf8_lossy(&start.body)
    );
    let started = start.json();
    let options = for_soft_passkey(started["options"].clone());
    let reg = auth
        .do_registration(Url::parse(ORIGIN).unwrap(), options)
        .expect("authenticator");
    let credential = serde_json::to_value(&reg).unwrap();
    let cred_id = credential["id"]
        .as_str()
        .expect("credential id")
        .to_string();
    let finish = post(
        server,
        "/api/v1/auth/passkeys/register/finish",
        serde_json::json!({
            "ceremony_id": started["ceremony_id"],
            "name": name,
            "credential": credential,
        }),
        Some(token),
    )
    .await;
    (finish, cred_id)
}

/// The creation options as the test authenticator can use them. `SoftPasskey`
/// cannot store a resident key, so the test drops that one requirement; the
/// real requirement is checked in `registration_asks_for_a_discoverable_passkey`.
fn for_soft_passkey(options: serde_json::Value) -> CreationChallengeResponse {
    let mut options: CreationChallengeResponse = serde_json::from_value(options).expect("options");
    if let Some(selection) = options.public_key.authenticator_selection.as_mut() {
        selection.resident_key = None;
        selection.require_resident_key = false;
    }
    options
}

#[tokio::test]
async fn admin_lists_and_deletes_passkeys() {
    let server = server().await;
    let admin = server.create_user("admin", true).await;
    let user = server.create_user("alice", false).await;
    let admin_token = server.token("admin").await;
    let user_token = server.token("alice").await;
    let _ = admin;
    let (finish, _) = register(&server, &user_token, &mut soft(), "Laptop").await;
    let id = finish.json()["id"].as_str().unwrap().to_string();

    let path = format!("/api/v1/admin/users/{}/passkeys", user.id);
    let list = server.get(&path, Some(&admin_token)).await;
    assert_eq!(list.status, 200);
    assert_eq!(list.json()["items"].as_array().unwrap().len(), 1);

    let forbidden = server.get(&path, Some(&user_token)).await;
    assert_eq!(forbidden.status, 403);

    let unknown = server
        .get("/api/v1/admin/users/nobody/passkeys", Some(&admin_token))
        .await;
    assert_eq!(unknown.status, 404);
    assert_eq!(unknown.error_code(), "not_found");

    let deleted = server
        .call(
            Method::DELETE,
            &format!("{path}/{id}"),
            None,
            Some(&admin_token),
            None,
        )
        .await;
    assert_eq!(deleted.status, 204);
    let again = server
        .call(
            Method::DELETE,
            &format!("{path}/{id}"),
            None,
            Some(&admin_token),
            None,
        )
        .await;
    assert_eq!(again.status, 404);
}

fn start_request() -> http::Request<axum::body::Body> {
    http::Request::builder()
        .method(Method::POST)
        .uri("/api/v1/auth/passkey/start")
        .body(axum::body::Body::empty())
        .unwrap()
}

#[tokio::test]
async fn sign_in_starts_are_limited_per_client_address() {
    let server = server().await;
    for n in 0..20 {
        let started = server
            .send_from("203.0.113.9:5555", None, start_request())
            .await;
        assert_eq!(started.status, 200, "start {n}");
    }
    let limited = server
        .send_from("203.0.113.9:5555", None, start_request())
        .await;
    assert_eq!(limited.status, 429);
    assert_eq!(limited.error_code(), "rate_limited");
    assert_eq!(limited.header(http::header::RETRY_AFTER), "60");
    let other = server
        .send_from("198.51.100.4:5555", None, start_request())
        .await;
    assert_eq!(other.status, 200);
    let proxied = server
        .send_from("127.0.0.1:40000", Some("192.0.2.1"), start_request())
        .await;
    assert_eq!(
        proxied.status, 200,
        "a client behind the proxy has its own limit"
    );
}

// --- a recent sign-in to add a passkey ------------------------------------
