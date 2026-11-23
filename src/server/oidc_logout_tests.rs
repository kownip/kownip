//! RP-Initiated Logout and connected apps over HTTP.

use http::{header, Method};
use serde_json::{json, Value};

use super::oidc_token_tests::{basic, fixture, form, send_on, Fixture, Resp, CB, ISSUER};
use crate::accounts::oidc::clients::Input;

const LOGGED_OUT: &str = "https://app.example.com/bye";

fn bearer(token: &str) -> (&'static str, String) {
    ("authorization", format!("Bearer {token}"))
}

fn json_header() -> (&'static str, String) {
    ("content-type", "application/json".to_string())
}

impl Fixture {
    /// Registers a post-logout redirect URI on the confidential client.
    async fn register_logout_uri(&self) {
        let client = self.clients.get(&self.confidential).await.unwrap();
        self.clients
            .update(
                &self.confidential,
                Input {
                    name: client.name,
                    redirect_uris: client.redirect_uris,
                    post_logout_redirect_uris: vec![LOGGED_OUT.to_string()],
                    ..Input::default()
                },
            )
            .await
            .unwrap();
    }

    async fn end_session(&self, token: Option<&str>, query: &str) -> Resp {
        let headers: Vec<(&str, String)> = token.map(bearer).into_iter().collect();
        send_on(
            &self.server.router,
            Method::GET,
            &format!("/oidc/end-session?{query}"),
            &headers,
            "",
        )
        .await
    }

    async fn api(&self, method: Method, path: &str, token: &str, body: &str) -> Resp {
        send_on(
            &self.server.router,
            method,
            path,
            &[bearer(token), json_header()],
            body,
        )
        .await
    }

    async fn session_works(&self, token: &str) -> bool {
        self.api(Method::GET, "/api/v1/auth/me", token, "")
            .await
            .status
            == 200
    }
}

fn location(r: &Resp) -> String {
    r.header(header::LOCATION)
}

#[tokio::test]
async fn a_matching_hint_ends_the_session_and_redirects_with_state() {
    let f = fixture().await;
    f.register_logout_uri().await;
    let tokens = f.confidential_tokens("openid").await;
    let hint = tokens["id_token"].as_str().unwrap();
    let query = format!(
        "id_token_hint={hint}&post_logout_redirect_uri={}&state=xyz",
        "https%3A%2F%2Fapp.example.com%2Fbye"
    );
    let response = f.end_session(Some(&f.bearer), &query).await;
    assert_eq!(response.status, 303);
    assert_eq!(response.header(header::CACHE_CONTROL), "no-store");
    assert_eq!(location(&response), format!("{LOGGED_OUT}?state=xyz"));
    let cookie = response.header(header::SET_COOKIE);
    assert!(
        cookie.starts_with("moss_session=;") && cookie.contains("Max-Age=0"),
        "{cookie}"
    );
    assert!(!f.session_works(&f.bearer).await);
}

#[tokio::test]
async fn an_expired_id_token_still_works_as_a_hint() {
    let f = fixture().await;
    let tokens = f.confidential_tokens("openid").await;
    let hint = tokens["id_token"].as_str().unwrap();
    // Re-sign the same claims with an expired `exp`, using the server's key.
    let provider = f.provider.clone();
    let mut claims = super::oidc_token_tests::payload(hint);
    claims["exp"] = json!(1);
    let (kid, key) = provider.keys().signer();
    let expired = crate::accounts::oidc::jwt::sign(&key, &kid, "JWT", &claims).unwrap();
    let response = f
        .end_session(Some(&f.bearer), &format!("id_token_hint={expired}"))
        .await;
    assert_eq!(response.status, 303);
    assert_eq!(location(&response), format!("{ISSUER}/app/#/signed-out"));
    assert!(!f.session_works(&f.bearer).await);
}

#[tokio::test]
async fn bad_redirects_go_to_the_error_page_not_the_uri() {
    let f = fixture().await;
    f.register_logout_uri().await;
    let tokens = f.confidential_tokens("openid").await;
    let hint = tokens["id_token"].as_str().unwrap();
    for query in [
        // Not registered.
        format!("id_token_hint={hint}&post_logout_redirect_uri=https%3A%2F%2Fevil.example.com"),
        // No client at all.
        "post_logout_redirect_uri=https%3A%2F%2Fapp.example.com%2Fbye".to_string(),
        // client_id and the hint disagree.
        format!("id_token_hint={hint}&client_id={}", f.public),
    ] {
        let response = f.end_session(Some(&f.bearer), &query).await;
        assert_eq!(response.status, 303, "{query}");
        assert!(
            location(&response).starts_with(&format!(
                "{ISSUER}/app/#/authorize-error?error=invalid_request"
            )) && location(&response).ends_with("&during=logout"),
            "{}",
            location(&response)
        );
    }
    assert!(f.session_works(&f.bearer).await);
}

#[tokio::test]
async fn without_a_session_the_browser_goes_to_the_destination() {
    let f = fixture().await;
    f.register_logout_uri().await;
    let response = f
        .end_session(
            None,
            &format!(
                "client_id={}&post_logout_redirect_uri=https%3A%2F%2Fapp.example.com%2Fbye",
                f.confidential
            ),
        )
        .await;
    assert_eq!(response.status, 303);
    assert_eq!(location(&response), LOGGED_OUT);
    let plain = f.end_session(None, "").await;
    assert_eq!(location(&plain), format!("{ISSUER}/app/#/signed-out"));
}

#[tokio::test]
async fn a_session_without_a_hint_asks_the_user() {
    let f = fixture().await;
    f.register_logout_uri().await;
    let response = f
        .end_session(
            Some(&f.bearer),
            &format!(
                "client_id={}&post_logout_redirect_uri=https%3A%2F%2Fapp.example.com%2Fbye&state=s",
                f.confidential
            ),
        )
        .await;
    assert_eq!(response.status, 303);
    let to = location(&response);
    let id = to
        .strip_prefix(&format!("{ISSUER}/app/#/logout/"))
        .expect(&to)
        .to_string();
    // The session is still there.
    assert!(f.session_works(&f.bearer).await);

    let path = format!("/api/v1/oidc/logouts/{id}");
    let info = f.api(Method::GET, &path, &f.bearer, "").await;
    assert_eq!(info.status, 200);
    assert_eq!(info.json()["client_name"], "Grafana");

    // Another user does not see it, and cannot use it.
    f.server.create_user("bob", false).await;
    let bob = f.server.token("bob").await;
    assert_eq!(f.api(Method::GET, &path, &bob, "").await.status, 404);
    let theirs = f
        .api(
            Method::POST,
            &format!("{path}/complete"),
            &bob,
            r#"{"confirm":true}"#,
        )
        .await;
    assert_eq!(theirs.status, 404);
    assert_eq!(theirs.json()["error"]["details"]["resource"], "oidc_logout");

    let done = f
        .api(
            Method::POST,
            &format!("{path}/complete"),
            &f.bearer,
            r#"{"confirm":true}"#,
        )
        .await;
    assert_eq!(done.status, 200);
    assert_eq!(done.json()["redirect_to"], format!("{LOGGED_OUT}?state=s"));
    assert!(done.header(header::SET_COOKIE).contains("Max-Age=0"));
    assert!(!f.session_works(&f.bearer).await);
}

#[tokio::test]
async fn declining_keeps_the_session_and_a_request_works_once() {
    let f = fixture().await;
    let response = f.end_session(Some(&f.bearer), "").await;
    let to = location(&response);
    let id = to
        .strip_prefix(&format!("{ISSUER}/app/#/logout/"))
        .expect(&to)
        .to_string();
    let path = format!("/api/v1/oidc/logouts/{id}");
    assert_eq!(
        f.api(Method::GET, &path, &f.bearer, "").await.json()["client_name"],
        Value::Null
    );
    let declined = f
        .api(
            Method::POST,
            &format!("{path}/complete"),
            &f.bearer,
            r#"{"confirm":false}"#,
        )
        .await;
    assert_eq!(declined.status, 200);
    assert_eq!(declined.json()["redirect_to"], format!("{ISSUER}/app/#/"));
    assert!(f.session_works(&f.bearer).await);
    let again = f
        .api(
            Method::POST,
            &format!("{path}/complete"),
            &f.bearer,
            r#"{"confirm":true}"#,
        )
        .await;
    assert_eq!(again.status, 404);
    assert!(f.session_works(&f.bearer).await);
}

#[tokio::test]
async fn a_hint_for_another_user_asks_the_user() {
    let f = fixture().await;
    let tokens = f.confidential_tokens("openid").await;
    let hint = tokens["id_token"].as_str().unwrap();
    f.server.create_user("bob", false).await;
    let bob = f.server.token("bob").await;
    let response = f
        .end_session(Some(&bob), &format!("id_token_hint={hint}"))
        .await;
    assert!(
        location(&response).contains("/app/#/logout/"),
        "{}",
        location(&response)
    );
    assert!(f.session_works(&bob).await);
}

#[tokio::test]
async fn connected_apps_list_and_disconnect() {
    let f = fixture().await;
    // A consent app, and an app that skips consent.
    let skipping = f
        .clients
        .create(Input {
            name: "Auto".to_string(),
            redirect_uris: vec![CB.to_string()],
            skip_consent: true,
            ..Input::default()
        })
        .await
        .unwrap()
        .0;
    let tokens = f.confidential_tokens("openid profile").await;
    let code = f.code(&skipping.id, "openid", "").await;
    let secret = f.clients.add_secret(&skipping.id).await.unwrap().secret;
    let auto = f
        .token_post(
            &[form(), basic(&skipping.id, &secret)],
            &f.code_body(&code, ""),
        )
        .await;
    assert_eq!(auto.status, 200, "{}", String::from_utf8_lossy(&auto.body));

    let list = f
        .api(Method::GET, "/api/v1/me/oidc/apps", &f.bearer, "")
        .await;
    assert_eq!(list.status, 200);
    let body = list.json();
    let apps = body["apps"].as_array().unwrap();
    let names: Vec<&str> = apps.iter().map(|a| a["name"].as_str().unwrap()).collect();
    assert_eq!(names, ["Auto", "Grafana"]);
    assert_eq!(apps[0]["scope"], "openid");
    assert_eq!(apps[1]["scope"], "openid profile");
    assert!(apps[0]["granted_at"].is_string() && apps[1]["last_used_at"].is_string());

    let refresh = tokens["refresh_token"].as_str().unwrap();
    let removed = f
        .api(
            Method::DELETE,
            &format!("/api/v1/me/oidc/apps/{}", f.confidential),
            &f.bearer,
            "",
        )
        .await;
    assert_eq!(removed.status, 204);
    assert_eq!(f.refresh_grant(refresh, "").await.status, 400);
    let after = f
        .api(Method::GET, "/api/v1/me/oidc/apps", &f.bearer, "")
        .await
        .json();
    let names: Vec<&str> = after["apps"]
        .as_array()
        .unwrap()
        .iter()
        .map(|a| a["name"].as_str().unwrap())
        .collect();
    assert_eq!(names, ["Auto"]);

    let unknown = f
        .api(Method::DELETE, "/api/v1/me/oidc/apps/nope", &f.bearer, "")
        .await;
    assert_eq!(unknown.status, 404);
    assert_eq!(unknown.json()["error"]["details"]["resource"], "oidc_app");
    let twice = f
        .api(
            Method::DELETE,
            &format!("/api/v1/me/oidc/apps/{}", f.confidential),
            &f.bearer,
            "",
        )
        .await;
    assert_eq!(twice.status, 404);
}

#[tokio::test]
async fn logout_and_apps_routes_answer_404_when_the_provider_is_off() {
    let server = super::tests::test_server_with(false, None).await;
    server.create_user("alice", false).await;
    let token = server.token("alice").await;
    for (method, path) in [
        (Method::GET, "/oidc/end-session"),
        (Method::GET, "/api/v1/oidc/logouts/x"),
        (Method::POST, "/api/v1/oidc/logouts/x/complete"),
        (Method::GET, "/api/v1/me/oidc/apps"),
        (Method::DELETE, "/api/v1/me/oidc/apps/x"),
    ] {
        let response = send_on(
            &server.router,
            method,
            path,
            &[bearer(&token), json_header()],
            r#"{"confirm":true}"#,
        )
        .await;
        assert_eq!(response.status, 404, "{path}");
    }
}
