//! Requests that pages of other sites send: a foreign `Origin` or `Referer`
//! and a body not sent as JSON are refused, a bearer token is not affected.

use axum::body::Body;
use http::{header, Method, Request};

use super::tests::{session_cookie, test_server, TestResponse, TestServer};

const HOST: &str = "moss.lan:8080";
const PASSWORD: &str = "correct horse battery";

/// A request to `path` with a session cookie (or a bearer token), the given
/// page headers, and a body of `content_type`.
struct Call<'a> {
    method: Method,
    path: &'a str,
    cookie: Option<&'a str>,
    bearer: Option<&'a str>,
    origin: Option<&'a str>,
    referer: Option<&'a str>,
    content_type: Option<&'a str>,
    body: &'a str,
}

impl<'a> Call<'a> {
    fn new(method: Method, path: &'a str) -> Call<'a> {
        Call {
            method,
            path,
            cookie: None,
            bearer: None,
            origin: None,
            referer: None,
            content_type: None,
            body: "",
        }
    }

    fn json(mut self, body: &'a str) -> Self {
        self.content_type = Some("application/json");
        self.body = body;
        self
    }

    async fn send(self, server: &TestServer) -> TestResponse {
        let mut builder = Request::builder()
            .method(self.method)
            .uri(self.path)
            .header(header::HOST, HOST);
        let pairs = [
            (
                header::COOKIE,
                self.cookie.map(|t| format!("moss_session={t}")),
            ),
            (
                header::AUTHORIZATION,
                self.bearer.map(|t| format!("Bearer {t}")),
            ),
            (header::ORIGIN, self.origin.map(str::to_string)),
            (header::REFERER, self.referer.map(str::to_string)),
            (header::CONTENT_TYPE, self.content_type.map(str::to_string)),
        ];
        for (name, value) in pairs {
            if let Some(value) = value {
                builder = builder.header(name, value);
            }
        }
        let request = builder.body(Body::from(self.body.to_string())).unwrap();
        server.send(request).await
    }
}

fn code(response: &TestResponse) -> String {
    response.json()["error"]["code"]
        .as_str()
        .unwrap_or_default()
        .to_string()
}

/// A preference write: a signed-in, state-changing JSON request.
const PREF: &str = "/api/v1/me/preferences/appearance";
const PREF_BODY: &str = r#"{"value":{"version":1,"scheme":"ocean"}}"#;

async fn signed_in() -> (TestServer, String) {
    let server = test_server(false).await;
    server.create_user("alice", true).await;
    let token = server.token("alice").await;
    (server, token)
}

#[tokio::test]
async fn a_foreign_origin_is_refused() {
    let (server, token) = signed_in().await;
    let mut call = Call::new(Method::PUT, PREF).json(PREF_BODY);
    call.cookie = Some(&token);
    call.origin = Some("http://evil.lan");
    let response = call.send(&server).await;
    assert_eq!(response.status, 403);
    assert_eq!(code(&response), "forbidden_origin");
}

#[tokio::test]
async fn the_own_origin_passes() {
    let (server, token) = signed_in().await;
    let mut call = Call::new(Method::PUT, PREF).json(PREF_BODY);
    call.cookie = Some(&token);
    call.origin = Some("http://moss.lan:8080");
    let response = call.send(&server).await;
    assert_eq!(
        response.status,
        200,
        "{}",
        String::from_utf8_lossy(&response.body)
    );
}

#[tokio::test]
async fn a_foreign_referer_without_origin_is_refused() {
    let (server, token) = signed_in().await;
    let mut call = Call::new(Method::PUT, PREF).json(PREF_BODY);
    call.cookie = Some(&token);
    call.referer = Some("http://evil.lan/page");
    let response = call.send(&server).await;
    assert_eq!(response.status, 403);
    assert_eq!(code(&response), "forbidden_origin");

    let mut call = Call::new(Method::PUT, PREF).json(PREF_BODY);
    call.cookie = Some(&token);
    call.referer = Some("http://moss.lan:8080/app/#/settings");
    assert_eq!(call.send(&server).await.status, 200);
}

#[tokio::test]
async fn no_origin_and_no_referer_passes() {
    let (server, token) = signed_in().await;
    let mut call = Call::new(Method::PUT, PREF).json(PREF_BODY);
    call.cookie = Some(&token);
    assert_eq!(call.send(&server).await.status, 200);
}

#[tokio::test]
async fn a_bearer_token_from_a_foreign_origin_passes() {
    let (server, token) = signed_in().await;
    let mut call = Call::new(Method::PUT, PREF).json(PREF_BODY);
    call.bearer = Some(&token);
    call.origin = Some("http://evil.lan");
    assert_eq!(call.send(&server).await.status, 200);
}

#[tokio::test]
async fn a_form_body_is_refused() {
    let (server, token) = signed_in().await;
    let mut call = Call::new(Method::PUT, PREF);
    call.cookie = Some(&token);
    call.content_type = Some("application/x-www-form-urlencoded");
    call.body = "value=dark";
    let response = call.send(&server).await;
    assert_eq!(response.status, 415);
    assert_eq!(code(&response), "unsupported_media_type");

    // A bearer token does not lift the rule: the body is still not JSON.
    let mut call = Call::new(Method::PUT, PREF);
    call.bearer = Some(&token);
    call.content_type = Some("text/plain");
    call.body = PREF_BODY;
    assert_eq!(call.send(&server).await.status, 415);
}

#[tokio::test]
async fn sign_in_from_a_foreign_origin_is_refused() {
    let server = test_server(false).await;
    server.create_user("alice", false).await;
    let body = format!(r#"{{"username":"alice","password":"{PASSWORD}"}}"#);
    let mut call = Call::new(Method::POST, "/api/v1/auth/login").json(&body);
    call.origin = Some("http://evil.lan");
    let response = call.send(&server).await;
    assert_eq!(response.status, 403);
    assert_eq!(code(&response), "forbidden_origin");
    assert!(session_cookie(&response).is_none());

    let mut call = Call::new(Method::POST, "/api/v1/auth/login").json(&body);
    call.origin = Some("http://moss.lan:8080");
    assert_eq!(call.send(&server).await.status, 200);

    // The passkey ceremony is checked the same way.
    let mut call = Call::new(Method::POST, "/api/v1/auth/passkey/start");
    call.origin = Some("http://evil.lan");
    assert_eq!(call.send(&server).await.status, 403);
}

#[tokio::test]
async fn reads_are_not_checked() {
    let (server, token) = signed_in().await;
    let mut call = Call::new(Method::GET, "/api/v1/auth/me");
    call.cookie = Some(&token);
    call.origin = Some("http://evil.lan");
    assert_eq!(call.send(&server).await.status, 200);
}
