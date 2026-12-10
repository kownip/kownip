//! The authorize endpoint and the interaction routes over HTTP, on a server
//! whose provider shares its database.

use std::sync::Arc;

use http::{header, Method, Request};
use http_body_util::BodyExt as _;
use serde_json::json;
use tower::ServiceExt as _;

use super::tests::{test_server_on, TestResponse, TestServer};
use crate::accounts::oidc::clients::Input;
use crate::accounts::oidc::Provider;
use moss_platform::config::publicurl::PublicUrl;
use moss_platform::timestamp::Timestamp;

const ISSUER: &str = "https://media.example.com";
const CB: &str = "https://app.example.com/cb";

struct Fixture {
    server: TestServer,
    client_id: String,
    _dir: tempfile::TempDir,
}

/// A provider server with one client; `skip_consent` as given.
async fn fixture(skip_consent: bool) -> Fixture {
    let dir = tempfile::tempdir().expect("tempdir");
    let url = PublicUrl::parse(ISSUER).unwrap();
    let db = moss_platform::db::dbtest::open_test_db().await;
    let provider = Provider::open(db.db().clone(), dir.path(), &url, Arc::new(Timestamp::now))
        .await
        .expect("provider");
    let server = test_server_on(db, false, Some(url), Some(Arc::new(provider))).await;
    let (client, _) = crate::accounts::oidc::clients::Clients::new(
        server._db.db().clone(),
        Arc::new(Timestamp::now),
    )
    .create(Input {
        name: "Grafana".to_string(),
        redirect_uris: vec![CB.to_string()],
        skip_consent,
        ..Input::default()
    })
    .await
    .expect("client");
    Fixture {
        server,
        client_id: client.id,
        _dir: dir,
    }
}

impl Fixture {
    fn query(&self, extra: &str) -> String {
        format!(
            "/oidc/authorize?client_id={}&redirect_uri=https%3A%2F%2Fapp.example.com%2Fcb\
             &response_type=code&scope=openid%20profile&state=abc{extra}",
            self.client_id
        )
    }

    async fn authorize(&self, extra: &str, bearer: Option<&str>) -> TestResponse {
        self.server
            .call(Method::GET, &self.query(extra), None, bearer, None)
            .await
    }
}

fn location(response: &TestResponse) -> String {
    response.header(header::LOCATION)
}

fn assert_no_store(response: &TestResponse) {
    assert_eq!(response.header(header::CACHE_CONTROL), "no-store");
}

fn query_of(url: &str) -> std::collections::HashMap<String, String> {
    url::Url::parse(url)
        .expect("url")
        .query_pairs()
        .into_owned()
        .collect()
}

#[tokio::test]
async fn untrusted_requests_never_reach_the_app() {
    let f = fixture(false).await;
    let bad = [
        "/oidc/authorize?client_id=nope&redirect_uri=https%3A%2F%2Fapp.example.com%2Fcb"
            .to_string(),
        format!(
            "/oidc/authorize?client_id={}&redirect_uri=https%3A%2F%2Fevil.example.com%2Fcb",
            f.client_id
        ),
        "/oidc/authorize?client_id=x".to_string(),
        f.query("&state=again"),
    ];
    for path in bad {
        let response = f.server.get(&path, None).await;
        assert_eq!(response.status, 302, "{path}");
        let to = location(&response);
        assert!(
            to.starts_with("https://media.example.com/app/#/authorize-error?error=invalid_request&error_description="),
            "{to}"
        );
        assert!(!to.contains("app.example.com"));
        assert_no_store(&response);
    }
}

#[tokio::test]
async fn signed_out_goes_through_an_interaction() {
    let f = fixture(false).await;
    let response = f.authorize("", None).await;
    assert_eq!(response.status, 302);
    assert_no_store(&response);
    let to = location(&response);
    let id = to
        .strip_prefix("https://media.example.com/app/#/authorize/")
        .unwrap_or_else(|| panic!("{to}"))
        .to_string();

    let path = format!("/api/v1/oidc/interactions/{id}");
    let view = f.server.get(&path, None).await;
    assert_eq!(view.status, 200);
    let view = view.json();
    assert_eq!(view["client_name"], "Grafana");
    assert_eq!(view["scopes"], json!(["openid", "profile"]));
    assert_eq!(view["force_login"], false);
    assert_eq!(view["consent_required"], true);
    let missing = f.server.get("/api/v1/oidc/interactions/nope", None).await;
    assert_eq!(missing.status, 404);
    assert_eq!(
        missing.json()["error"]["details"]["resource"],
        "oidc_interaction"
    );

    f.server.create_user("alice", false).await;
    let token = f.server.token("alice").await;
    let complete = format!("{path}/complete");
    let signed_out = f
        .server
        .call(
            Method::POST,
            &complete,
            Some(r#"{"approve":true}"#),
            None,
            None,
        )
        .await;
    assert_eq!(signed_out.status, 401);
    let done = f
        .server
        .call(
            Method::POST,
            &complete,
            Some(r#"{"approve":true}"#),
            Some(&token),
            None,
        )
        .await;
    assert_eq!(done.status, 200, "{}", String::from_utf8_lossy(&done.body));
    let done = done.json();
    let target = done["redirect_to"].as_str().expect("redirect_to");
    assert!(target.starts_with(CB), "{target}");
    let params = query_of(target);
    assert!(params.contains_key("code"));
    assert_eq!(params["state"], "abc");
    assert_eq!(params["iss"], ISSUER);
    assert_eq!(done["response_mode"], "query");
    let names: Vec<&str> = done["params"]
        .as_array()
        .unwrap()
        .iter()
        .map(|p| p["name"].as_str().unwrap())
        .collect();
    assert_eq!(names, ["code", "state", "iss"]);

    let again = f
        .server
        .call(
            Method::POST,
            &complete,
            Some(r#"{"approve":true}"#),
            Some(&token),
            None,
        )
        .await;
    assert_eq!(again.status, 404);

    // The consent is stored, so the next request goes straight to the app.
    let direct = f.authorize("", Some(&token)).await;
    assert_eq!(direct.status, 302);
    assert_no_store(&direct);
    let to = location(&direct);
    assert!(to.starts_with(CB), "{to}");
    assert!(query_of(&to).contains_key("code"));
}

#[tokio::test]
async fn a_cookie_session_counts() {
    let f = fixture(true).await;
    f.server.create_user("alice", false).await;
    let token = f.server.token("alice").await;
    let response = f
        .server
        .call(Method::GET, &f.query(""), None, None, Some(&token))
        .await;
    assert!(
        location(&response).starts_with(CB),
        "{}",
        location(&response)
    );
    // A bad token is just signed out.
    let response = f.authorize("", Some("garbage")).await;
    assert!(location(&response).contains("/app/#/authorize/"));
}

#[tokio::test]
async fn prompt_none_signed_out_is_an_error_to_the_app() {
    let f = fixture(false).await;
    let response = f.authorize("&prompt=none", None).await;
    assert_eq!(response.status, 302);
    assert_no_store(&response);
    let to = location(&response);
    assert!(to.starts_with(CB), "{to}");
    let params = query_of(&to);
    assert_eq!(params["error"], "login_required");
    assert_eq!(params["state"], "abc");
    assert_eq!(params["iss"], ISSUER);
}

#[tokio::test]
async fn check_errors_go_to_the_app() {
    let f = fixture(false).await;
    let path = f
        .query("")
        .replace("response_type=code", "response_type=token");
    let response = f.server.get(&path, None).await;
    let params = query_of(&location(&response));
    assert_eq!(params["error"], "unsupported_response_type");
    assert!(location(&response).starts_with(CB));
}

#[tokio::test]
async fn form_post_answers_with_a_self_submitting_form() {
    let f = fixture(true).await;
    f.server.create_user("alice", false).await;
    let token = f.server.token("alice").await;
    let path = f
        .query("")
        .replace("state=abc", "state=%22%3E%3Cscript%3Ex%3C%2Fscript%3E");
    let path = format!("{path}&response_mode=form_post");
    let response = f
        .server
        .call(Method::GET, &path, None, Some(&token), None)
        .await;
    assert_eq!(response.status, 200);
    assert_no_store(&response);
    assert_eq!(
        response.header(header::CONTENT_TYPE),
        "text/html; charset=utf-8"
    );
    let csp = response.header(header::CONTENT_SECURITY_POLICY);
    assert!(!csp.contains("unsafe-inline") && !csp.contains("form-action"));
    let html = String::from_utf8(response.body.clone()).unwrap();
    assert!(!html.contains("onload"));
    let start = html.find("<script>").expect("script") + "<script>".len();
    let end = html.find("</script>").expect("script end");
    assert!(html.contains("</form><script>"));
    let hash = {
        use base64::Engine as _;
        use sha2::Digest as _;
        base64::engine::general_purpose::STANDARD
            .encode(sha2::Sha256::digest(&html.as_bytes()[start..end]))
    };
    assert_eq!(
        csp,
        format!("default-src 'none'; script-src 'sha256-{hash}'")
    );
    assert!(html.contains("method=\"post\" action=\"https://app.example.com/cb\""));
    assert!(html.contains("<input type=\"hidden\" name=\"code\" value=\""));
    assert!(html.contains("name=\"iss\" value=\"https://media.example.com\""));
    assert!(
        html.contains("name=\"state\" value=\"&quot;&gt;&lt;script&gt;x&lt;/script&gt;\""),
        "{html}"
    );
    assert!(!html.contains("<script>x"));
}

#[tokio::test]
async fn post_reads_a_form_body() {
    let f = fixture(false).await;
    let body = format!(
        "client_id={}&redirect_uri=https%3A%2F%2Fapp.example.com%2Fcb&response_type=code\
         &scope=openid&prompt=none",
        f.client_id
    );
    let request = Request::builder()
        .method(Method::POST)
        .uri("/oidc/authorize")
        .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
        .body(axum::body::Body::from(body.clone()))
        .unwrap();
    let response = f.server.router.clone().oneshot(request).await.unwrap();
    assert_eq!(response.status(), 302);
    assert_eq!(response.headers()[header::CACHE_CONTROL], "no-store");
    let to = response.headers()[header::LOCATION]
        .to_str()
        .unwrap()
        .to_string();
    assert_eq!(query_of(&to)["error"], "login_required");
    let _ = response.into_body().collect().await;

    let wrong_type = Request::builder()
        .method(Method::POST)
        .uri("/oidc/authorize")
        .header(header::CONTENT_TYPE, "application/json")
        .body(axum::body::Body::from(body))
        .unwrap();
    let response = f.server.router.clone().oneshot(wrong_type).await.unwrap();
    assert!(response.headers()[header::LOCATION]
        .to_str()
        .unwrap()
        .contains("authorize-error"));
}

#[tokio::test]
async fn force_login_needs_a_new_session() {
    let f = fixture(true).await;
    f.server.create_user("alice", false).await;
    let token = f.server.token("alice").await;
    // Timestamps are milliseconds; make the session strictly older.
    tokio::time::sleep(std::time::Duration::from_millis(5)).await;
    let response = f.authorize("&prompt=login", Some(&token)).await;
    let to = location(&response);
    let id = to.rsplit('/').next().unwrap().to_string();
    let view = f
        .server
        .get(&format!("/api/v1/oidc/interactions/{id}"), None)
        .await
        .json();
    assert_eq!(view["force_login"], true);
    assert_eq!(view["consent_required"], false);
    // A session older than the interaction is refused, and the interaction
    // survives.
    let complete = format!("/api/v1/oidc/interactions/{id}/complete");
    let refused = f
        .server
        .call(
            Method::POST,
            &complete,
            Some(r#"{"approve":true}"#),
            Some(&token),
            None,
        )
        .await;
    assert_eq!(refused.status, 409);
    assert_eq!(refused.error_code(), "reauthentication_required");
    assert_eq!(
        f.server
            .get(&format!("/api/v1/oidc/interactions/{id}"), None)
            .await
            .status,
        200
    );
}

#[tokio::test]
async fn provider_off_answers_404() {
    let server = super::tests::test_server_with(false, None).await;
    for path in [
        "/oidc/authorize?client_id=x&redirect_uri=y",
        "/api/v1/oidc/interactions/x",
    ] {
        let response = server.get(path, None).await;
        assert_eq!(response.status, 404, "{path}");
        assert_eq!(response.json()["error"]["details"]["resource"], "oidc");
    }
    assert_eq!(
        server
            .get("/oidc/authorize", None)
            .await
            .header(header::CACHE_CONTROL),
        "no-store"
    );
    server.create_user("alice", false).await;
    let token = server.token("alice").await;
    let response = server
        .call(
            Method::POST,
            "/api/v1/oidc/interactions/x/complete",
            Some(r#"{"approve":true}"#),
            Some(&token),
            None,
        )
        .await;
    assert_eq!(response.status, 404);
}
