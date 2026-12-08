//! The registry's own rules, on small route tables. The full route table is
//! under test in `server/routing_tests.rs`.

use ::http::{header, HeaderMap, StatusCode};
use axum::body::Body;
use axum::response::IntoResponse as _;
use tower::ServiceExt as _;

use super::*;
use crate::http::path_value;

struct Answer {
    status: StatusCode,
    headers: HeaderMap,
    label: Option<String>,
    body: String,
}

impl Answer {
    fn header(&self, name: header::HeaderName) -> &str {
        self.headers
            .get(name)
            .and_then(|value| value.to_str().ok())
            .unwrap_or_default()
    }
}

async fn call(mux: &Mux, method: &str, target: &str) -> Answer {
    let request = Request::builder()
        .method(method)
        .uri(target)
        .body(Body::empty())
        .unwrap();
    let response = mux.clone().router().oneshot(request).await.unwrap();
    let (parts, body) = response.into_parts();
    let body = axum::body::to_bytes(body, usize::MAX).await.unwrap();
    Answer {
        status: parts.status,
        headers: parts.headers,
        label: parts
            .extensions
            .get::<RoutePattern>()
            .map(|pattern| pattern.0.to_string()),
        body: String::from_utf8(body.to_vec()).unwrap(),
    }
}

/// Answers with the parameter `id` and the path as the handler sees them.
async fn echo(request: Request) -> String {
    let id = path_value(request.extensions(), "id").unwrap_or("-");
    format!("{id} {}", request.uri().path())
}

/// A gate that refuses everyone.
async fn refuse(_request: Request, _next: Next) -> Response {
    StatusCode::UNAUTHORIZED.into_response()
}

#[tokio::test]
async fn the_most_specific_pattern_serves_the_request() {
    let mut m = Mux::new();
    m.handle("GET /", echo)
        .handle("GET /long/{id}/x", echo)
        .handle("GET /long/static/x", echo)
        .handle("GET /long/{id}/{other}", echo)
        .handle("GET /tree/", echo)
        .handle("GET /tree/v1/{id}", echo);
    for (path, want) in [
        ("/", Some("GET /")),
        ("/long/static/x", Some("GET /long/static/x")),
        ("/long/other/x", Some("GET /long/{id}/x")),
        ("/long/static/y", Some("GET /long/{id}/{other}")),
        ("/long/other/y", Some("GET /long/{id}/{other}")),
        ("/long/a/b/c", None),
        ("/long/a", None),
        ("/tree/", Some("GET /tree/")),
        ("/tree/v1", Some("GET /tree/")),
        ("/tree/v1/a", Some("GET /tree/v1/{id}")),
        ("/tree/v1/a/b", Some("GET /tree/")),
        ("/tree", None),
        ("/other", None),
    ] {
        let answer = call(&m, "GET", path).await;
        assert_eq!(answer.label.as_deref(), want, "{path}");
        let status = if want.is_some() { 200 } else { 404 };
        assert_eq!(answer.status, status, "{path}");
    }
}

#[tokio::test]
async fn an_unknown_path_is_404() {
    let mut m = Mux::new();
    m.handle("GET /a/b", echo);
    for path in ["/x", "/a/b/", "/a/b/c", "/a//b", "/a/./b", "/a/../a/b"] {
        let answer = call(&m, "GET", path).await;
        assert_eq!(answer.status, StatusCode::NOT_FOUND, "{path}");
        assert_eq!(answer.body, "404 page not found\n", "{path}");
        assert_eq!(
            answer.header(header::CONTENT_TYPE),
            "text/plain; charset=utf-8"
        );
        assert_eq!(answer.header(header::X_CONTENT_TYPE_OPTIONS), "nosniff");
        assert_eq!(answer.label, None, "{path}");
    }
    let answer = call(&m, "GET", "/api/x").await;
    assert_eq!(answer.status, StatusCode::NOT_FOUND);
    assert!(answer.body.contains("no such endpoint"), "{}", answer.body);
}

#[tokio::test]
async fn get_serves_head_without_a_body() {
    let mut m = Mux::new();
    m.handle("GET /files/{id}", echo);
    let answer = call(&m, "HEAD", "/files/42").await;
    assert_eq!(answer.status, StatusCode::OK);
    assert_eq!(answer.label.as_deref(), Some("GET /files/{id}"));
    assert_eq!(answer.body, "");
}

#[tokio::test]
async fn a_wrong_method_is_405_with_allow() {
    let mut m = Mux::new();
    m.handle("GET /files/{id}", echo)
        .handle("DELETE /files/{id}", echo)
        .handle("GET /sub/", echo);
    for method in ["POST", "OPTIONS", "BREW"] {
        let answer = call(&m, method, "/files/42").await;
        assert_eq!(answer.status, StatusCode::METHOD_NOT_ALLOWED, "{method}");
        assert_eq!(answer.header(header::ALLOW), "GET,HEAD,DELETE", "{method}");
        assert_eq!(answer.body, "Method Not Allowed\n", "{method}");
        assert_eq!(answer.header(header::X_CONTENT_TYPE_OPTIONS), "nosniff");
        assert_eq!(answer.label, None, "{method}");
    }
    for path in ["/sub/", "/sub/x/y"] {
        let answer = call(&m, "POST", path).await;
        assert_eq!(answer.status, StatusCode::METHOD_NOT_ALLOWED, "{path}");
        assert_eq!(answer.header(header::ALLOW), "GET,HEAD", "{path}");
    }
}

/// Under `/api/` a wrong method is the subtree's JSON 404, with its label.
#[tokio::test]
async fn a_wrong_method_under_api_is_the_json_404() {
    let mut m = Mux::new();
    m.handle("GET /api/v1/server", echo);
    let answer = call(&m, "DELETE", "/api/v1/server").await;
    assert_eq!(answer.status, StatusCode::NOT_FOUND);
    assert!(answer.body.contains("no such endpoint"), "{}", answer.body);
    assert_eq!(answer.label.as_deref(), Some("/api/"));
}

#[tokio::test]
async fn a_pattern_with_no_method_serves_every_method() {
    let mut m = Mux::new();
    m.handle("/any", echo).handle("/tree/", echo);
    for method in ["GET", "HEAD", "PROPFIND", "DELETE"] {
        for (path, label) in [
            ("/any", "/any"),
            ("/tree/", "/tree/"),
            ("/tree/x", "/tree/"),
        ] {
            let answer = call(&m, method, path).await;
            assert_eq!(answer.status, StatusCode::OK, "{method} {path}");
            assert_eq!(answer.label.as_deref(), Some(label), "{method} {path}");
        }
    }
}

#[tokio::test]
async fn path_parameters_are_percent_decoded() {
    let mut m = Mux::new();
    m.handle("GET /e/{id}", echo);
    for (path, want) in [
        ("/e/a%2Fb", "a/b"),
        ("/e/%2e%2e", ".."),
        ("/e/A%20%C3%9C", "A Ü"),
    ] {
        let answer = call(&m, "GET", path).await;
        assert_eq!(answer.body, format!("{want} {path}"));
    }
}

/// A parameter that is not UTF-8 is an unknown path, but only after the gate.
#[tokio::test]
async fn a_parameter_that_is_not_utf8_names_nothing() {
    let mut m = Mux::new();
    m.handle("GET /e/{id}", echo)
        .handle("GET /api/e/{id}", echo)
        .handle_gated("GET /gated/{id}", "user", from_fn(refuse), (), echo);
    let answer = call(&m, "GET", "/e/%ff").await;
    assert_eq!(answer.status, StatusCode::NOT_FOUND);
    assert_eq!(answer.body, "404 page not found\n");
    assert_eq!(answer.label.as_deref(), Some("GET /e/{id}"));
    let answer = call(&m, "GET", "/api/e/%ff").await;
    assert_eq!(answer.status, StatusCode::NOT_FOUND);
    assert!(answer.body.contains("no such endpoint"), "{}", answer.body);
    let answer = call(&m, "GET", "/gated/%ff").await;
    assert_eq!(answer.status, StatusCode::UNAUTHORIZED);
    assert_eq!(answer.label.as_deref(), Some("GET /gated/{id}"));
}

/// The rest of a subtree's path reaches the handler as it arrived.
#[tokio::test]
async fn a_subtree_handler_sees_the_path_as_sent() {
    let mut m = Mux::new();
    m.handle("/tree/", echo);
    for path in ["/tree/%ff", "/tree/a/../b", "/tree//x", "/tree/%2e%2e%2fx"] {
        let answer = call(&m, "GET", path).await;
        assert_eq!(answer.body, format!("- {path}"));
    }
}

#[test]
fn routes_are_listed_once_with_their_level() {
    let mut m = Mux::new();
    m.handle("/tree/", echo)
        .handle_gated("POST /b", "admin", from_fn(refuse), (), echo)
        .handle_gated("GET /a", "user", from_fn(refuse), (), echo);
    assert_eq!(m.routes(), ["/tree/", "GET /a", "POST /b"]);
    assert_eq!(
        m.routes_with_levels(),
        [
            ("/tree/".to_string(), "own"),
            ("GET /a".to_string(), "user"),
            ("POST /b".to_string(), "admin"),
        ]
    );
}

#[test]
#[should_panic(expected = "Overlapping method route")]
fn the_same_pattern_twice_panics() {
    let mut m = Mux::new();
    m.handle("GET /a", echo).handle("GET /a", echo);
}

#[test]
#[should_panic(expected = "unknown method in the pattern \"PROPFIND /a\"")]
fn a_method_axum_cannot_filter_by_panics() {
    Mux::new().handle("PROPFIND /a", echo);
}
