//! The passkey routes over HTTP. A software authenticator plays the browser.

use http::Method;
use webauthn_authenticator_rs::softpasskey::SoftPasskey;
use webauthn_authenticator_rs::WebauthnAuthenticator;
use webauthn_rs::prelude::{
    CreationChallengeResponse, PublicKeyCredential, RequestChallengeResponse, Url, Uuid,
};

use super::tests::{session_cookie, test_server_at, test_server_with, TestServer};
use moss_accounts::passkeys::testing::{soft, ORIGIN};
use moss_platform::config::publicurl::PublicUrl;

const PASSWORD: &str = "correct horse battery";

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

/// Starts a sign-in and answers it as a platform passkey would.
async fn answer_login(
    server: &TestServer,
    auth: &mut SoftPasskey,
    user_id: &str,
    cred_id: &str,
) -> serde_json::Value {
    let start = server
        .call(Method::POST, "/api/v1/auth/passkey/start", None, None, None)
        .await;
    assert_eq!(start.status, 200);
    let started = start.json();
    let mut options = started["options"].clone();
    options["publicKey"]["allowCredentials"] =
        serde_json::json!([{ "type": "public-key", "id": cred_id }]);
    let rcr: RequestChallengeResponse = serde_json::from_value(options).expect("options");
    let mut pkc: PublicKeyCredential = auth
        .do_authentication(Url::parse(ORIGIN).unwrap(), rcr)
        .expect("authenticator");
    let db = server._db.db();
    let row = db
        .query("SELECT handle FROM passkey_users WHERE user_id = ?")
        .bind(user_id.to_string())
        .fetch_one(db)
        .await
        .expect("handle row");
    let handle = Uuid::parse_str(&row.get::<String>("handle").unwrap()).unwrap();
    pkc.response.user_handle = Some(handle.as_bytes().to_vec());
    serde_json::json!({
        "ceremony_id": started["ceremony_id"],
        "credential": serde_json::to_value(&pkc).unwrap(),
    })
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
async fn full_flow_over_http() {
    let server = server().await;
    let user = server.create_user("alice", false).await;
    let token = server.token("alice").await;
    let mut auth = soft();
    let (finish, cred_id) = register(&server, &token, &mut auth, "Laptop").await;
    assert_eq!(
        finish.status,
        201,
        "{}",
        String::from_utf8_lossy(&finish.body)
    );
    assert_eq!(finish.json()["name"], "Laptop");
    let out = server
        .call(
            Method::POST,
            "/api/v1/auth/logout",
            None,
            Some(&token),
            None,
        )
        .await;
    assert_eq!(out.status, 204);

    let body = answer_login(&server, &mut auth, &user.id, &cred_id).await;
    let response = post(&server, "/api/v1/auth/passkey/finish", body, None).await;
    assert_eq!(
        response.status,
        200,
        "{}",
        String::from_utf8_lossy(&response.body)
    );
    assert!(session_cookie(&response).is_some());
    let new_token = response.json()["token"]
        .as_str()
        .expect("token")
        .to_string();
    let me = server.get("/api/v1/auth/me", Some(&new_token)).await;
    assert_eq!(me.status, 200);
    assert_eq!(me.json()["username"], "alice");
}

#[tokio::test]
async fn bad_credential_is_a_generic_401() {
    let server = server().await;
    server.create_user("alice", false).await;
    let start = server
        .call(Method::POST, "/api/v1/auth/passkey/start", None, None, None)
        .await;
    let response = post(
        &server,
        "/api/v1/auth/passkey/finish",
        serde_json::json!({
            "ceremony_id": start.json()["ceremony_id"],
            "credential": { "id": "AAAA", "rawId": "AAAA", "type": "public-key" },
        }),
        None,
    )
    .await;
    assert_eq!(response.status, 401);
    assert_eq!(response.error_code(), "invalid_credentials");
    assert_eq!(
        response.json()["error"]["message"],
        "passkey sign-in failed"
    );
}

#[tokio::test]
async fn start_without_public_url_is_unavailable() {
    let server = test_server_with(false, None).await;
    let response = server
        .call(Method::POST, "/api/v1/auth/passkey/start", None, None, None)
        .await;
    assert_eq!(response.status, 409);
    assert_eq!(response.error_code(), "passkeys_unavailable");
}

#[tokio::test]
async fn register_start_needs_a_session() {
    let server = server().await;
    let response = server
        .call(
            Method::POST,
            "/api/v1/auth/passkeys/register/start",
            None,
            None,
            None,
        )
        .await;
    assert_eq!(response.status, 401);
}

#[tokio::test]
async fn list_rename_and_delete_own_passkeys() {
    let server = server().await;
    server.create_user("alice", false).await;
    server.create_user("bobby", false).await;
    let alice = server.token("alice").await;
    let bobby = server.token("bobby").await;
    let (finish, _) = register(&server, &alice, &mut soft(), "Laptop").await;
    let id = finish.json()["id"].as_str().unwrap().to_string();
    let (other, _) = register(&server, &bobby, &mut soft(), "Phone").await;
    let other_id = other.json()["id"].as_str().unwrap().to_string();

    let list = server.get("/api/v1/me/passkeys", Some(&alice)).await;
    assert_eq!(list.status, 200);
    assert_eq!(list.json()["items"].as_array().unwrap().len(), 1);
    assert_eq!(
        list.json()["items"][0]["last_used_at"],
        serde_json::Value::Null
    );

    let path = format!("/api/v1/me/passkeys/{id}");
    let renamed = server
        .call(
            Method::PATCH,
            &path,
            Some(r#"{"name":"Desk"}"#),
            Some(&alice),
            None,
        )
        .await;
    assert_eq!(renamed.status, 200);
    assert_eq!(renamed.json()["name"], "Desk");

    let long = format!(r#"{{"name":"{}"}}"#, "x".repeat(65));
    let bad = server
        .call(Method::PATCH, &path, Some(&long), Some(&alice), None)
        .await;
    assert_eq!(bad.status, 400);
    assert_eq!(bad.error_code(), "invalid_passkey_name");

    let theirs = server
        .call(
            Method::DELETE,
            &format!("/api/v1/me/passkeys/{other_id}"),
            None,
            Some(&alice),
            None,
        )
        .await;
    assert_eq!(theirs.status, 404);
    assert_eq!(theirs.error_code(), "not_found");
}

#[tokio::test]
async fn removing_the_password_needs_a_passkey() {
    let server = server().await;
    server.create_user("alice", false).await;
    let token = server.token("alice").await;
    let refused = server
        .call(
            Method::DELETE,
            "/api/v1/auth/password",
            None,
            Some(&token),
            None,
        )
        .await;
    assert_eq!(refused.status, 409);
    assert_eq!(refused.error_code(), "last_sign_in_method");

    let (finish, _) = register(&server, &token, &mut soft(), "Laptop").await;
    assert_eq!(finish.status, 201);
    let before = server.get("/api/v1/me/passkeys", Some(&token)).await;
    assert_eq!(before.json()["has_password"], true);
    let removed = server
        .call(
            Method::DELETE,
            "/api/v1/auth/password",
            None,
            Some(&token),
            None,
        )
        .await;
    assert_eq!(removed.status, 204);
    let after = server.get("/api/v1/me/passkeys", Some(&token)).await;
    assert_eq!(after.json()["has_password"], false);
    let login = server.login("alice", PASSWORD).await;
    assert_eq!(login.status, 401);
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

/// A server whose clock the test moves, and the clock.
async fn server_with_clock() -> (
    TestServer,
    std::sync::Arc<std::sync::Mutex<moss_platform::timestamp::Timestamp>>,
) {
    let clock = std::sync::Arc::new(std::sync::Mutex::new(moss_platform::timestamp::Timestamp(
        1_772_600_767_000,
    )));
    let read = std::sync::Arc::clone(&clock);
    let server = test_server_at(
        Some(PublicUrl::parse(ORIGIN).unwrap()),
        std::sync::Arc::new(move || *read.lock().unwrap()),
    )
    .await;
    (server, clock)
}

fn advance(clock: &std::sync::Mutex<moss_platform::timestamp::Timestamp>, ms: i64) {
    let mut now = clock.lock().unwrap();
    *now = moss_platform::timestamp::Timestamp(now.0 + ms);
}

async fn register_start(server: &TestServer, token: &str) -> super::tests::TestResponse {
    server
        .call(
            Method::POST,
            "/api/v1/auth/passkeys/register/start",
            None,
            Some(token),
            None,
        )
        .await
}

const MIN_MS: i64 = 60_000;

#[tokio::test]
async fn adding_a_passkey_needs_a_sign_in_in_the_last_ten_minutes() {
    let (server, clock) = server_with_clock().await;
    server.create_user("alice", false).await;
    let token = server.token("alice").await;

    // 9 min 59 s after the sign-in: allowed, start and finish.
    advance(&clock, 10 * MIN_MS - 1_000);
    let (finish, _) = register(&server, &token, &mut soft(), "Laptop").await;
    assert_eq!(
        finish.status,
        201,
        "{}",
        String::from_utf8_lossy(&finish.body)
    );

    // 10 min 1 s: refused, start and finish alike.
    advance(&clock, 2_000);
    let start = register_start(&server, &token).await;
    assert_eq!(start.status, 403);
    assert_eq!(start.error_code(), "recent_sign_in_required");
    let finish = post(
        &server,
        "/api/v1/auth/passkeys/register/finish",
        serde_json::json!({"ceremony_id": "x", "name": "Phone", "credential": {}}),
        Some(&token),
    )
    .await;
    assert_eq!(finish.status, 403);
    assert_eq!(finish.error_code(), "recent_sign_in_required");

    // A wrong password does not count.
    let wrong = post(
        &server,
        "/api/v1/auth/reauthenticate",
        serde_json::json!({"password": "not the password"}),
        Some(&token),
    )
    .await;
    assert_eq!(wrong.status, 401);
    assert_eq!(wrong.error_code(), "invalid_credentials");
    assert_eq!(register_start(&server, &token).await.status, 403);

    // The password again on the same session: allowed for ten more minutes.
    let again = post(
        &server,
        "/api/v1/auth/reauthenticate",
        serde_json::json!({"password": PASSWORD}),
        Some(&token),
    )
    .await;
    assert_eq!(
        again.status,
        204,
        "{}",
        String::from_utf8_lossy(&again.body)
    );
    let (finish, _) = register(&server, &token, &mut soft(), "Phone").await;
    assert_eq!(
        finish.status,
        201,
        "{}",
        String::from_utf8_lossy(&finish.body)
    );
    advance(&clock, 10 * MIN_MS + 1_000);
    assert_eq!(register_start(&server, &token).await.status, 403);
}

#[tokio::test]
async fn a_passkey_reauthenticates_the_session() {
    let (server, clock) = server_with_clock().await;
    let alice = server.create_user("alice", false).await;
    let bobby = server.create_user("bobby", false).await;
    let token = server.token("alice").await;
    let bobby_token = server.token("bobby").await;
    let mut alice_key = soft();
    let mut bobby_key = soft();
    let (_, alice_cred) = register(&server, &token, &mut alice_key, "Laptop").await;
    let (_, bobby_cred) = register(&server, &bobby_token, &mut bobby_key, "Laptop").await;
    advance(&clock, 10 * MIN_MS + 1_000);
    assert_eq!(register_start(&server, &token).await.status, 403);

    // Another user's passkey does not confirm alice.
    let body = answer_login(&server, &mut bobby_key, &bobby.id, &bobby_cred).await;
    let refused = post(&server, "/api/v1/auth/reauthenticate", body, Some(&token)).await;
    assert_eq!(refused.status, 401);
    assert_eq!(refused.error_code(), "invalid_credentials");

    let body = answer_login(&server, &mut alice_key, &alice.id, &alice_cred).await;
    let ok = post(&server, "/api/v1/auth/reauthenticate", body, Some(&token)).await;
    assert_eq!(ok.status, 204, "{}", String::from_utf8_lossy(&ok.body));
    assert_eq!(register_start(&server, &token).await.status, 200);
}

#[tokio::test]
async fn reauthenticate_takes_one_kind_of_proof() {
    let (server, _) = server_with_clock().await;
    server.create_user("alice", false).await;
    let token = server.token("alice").await;
    for body in [
        serde_json::json!({}),
        serde_json::json!({"password": PASSWORD, "ceremony_id": "x", "credential": {}}),
        serde_json::json!({"ceremony_id": "x"}),
    ] {
        let response = post(
            &server,
            "/api/v1/auth/reauthenticate",
            body.clone(),
            Some(&token),
        )
        .await;
        assert_eq!(response.status, 400, "{body}");
        assert_eq!(response.error_code(), "invalid_json");
    }
    let anon = post(
        &server,
        "/api/v1/auth/reauthenticate",
        serde_json::json!({"password": PASSWORD}),
        None,
    )
    .await;
    assert_eq!(anon.status, 401);
}
