//! Pins the Go `ServeMux` behaviour this module reproduces. Every expectation
//! here was captured by running the same routing table through Go 1.26's
//! `net/http.ServeMux`; the probe programs are described in
//! `docs/rust-port-handoff.md` section 7.

use ::http::{header, HeaderValue, Method, StatusCode};
use axum::body::Body;
use axum::response::Response;

use super::*;
use crate::platform::metrics::RoutePattern;

async fn call(mux: &Mux, method: &str, target: &str) -> Answer {
    let request = Request::builder()
        .method(method)
        .uri(target)
        .body(Body::empty())
        .unwrap();
    let response = mux.clone().router().oneshot(request).await.unwrap();
    let status = response.status();
    let location = header_of(&response, header::LOCATION);
    let allow = header_of(&response, header::ALLOW);
    let content_type = header_of(&response, header::CONTENT_TYPE);
    let nosniff = header_of(&response, header::X_CONTENT_TYPE_OPTIONS);
    let pattern = response
        .extensions()
        .get::<RoutePattern>()
        .map(|p| p.0.to_string());
    let body = axum::body::to_bytes(response.into_body(), usize::MAX)
        .await
        .unwrap();
    Answer {
        status,
        location,
        allow,
        content_type,
        nosniff,
        pattern,
        body: String::from_utf8(body.to_vec()).unwrap(),
    }
}

#[derive(Debug)]
struct Answer {
    status: StatusCode,
    location: Option<String>,
    allow: Option<String>,
    content_type: Option<String>,
    nosniff: Option<String>,
    pattern: Option<String>,
    body: String,
}

fn header_of(response: &Response, name: header::HeaderName) -> Option<String> {
    response
        .headers()
        .get(name)
        .and_then(|v| v.to_str().ok())
        .map(|v| v.to_string())
}

fn text(body: &'static str) -> impl Fn() -> std::future::Ready<Response> + Clone + Send + Sync {
    move || std::future::ready(text_response(body))
}

fn text_response(body: &'static str) -> Response {
    let mut response = Response::new(Body::from(body));
    *response.status_mut() = StatusCode::OK;
    response.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("text/plain; charset=utf-8"),
    );
    response
}

/// The routing table the Go probe used.
fn fixture() -> Mux {
    let mut m = Mux::new();
    m.handle("GET /{$}", text("root"))
        .handle("GET /files/{id}", text("file"))
        .handle("HEAD /headonly", text(""))
        .handle("GET /a/b", text("root"))
        .handle("GET /sub/", text("root"))
        .handle("POST /sub/", text("posted"))
        .handle("DELETE /sub/", text("deleted"))
        .handle("GET /api/", || async {
            // Anything else under /api/ is a JSON 404, never an HTML page.
            let mut response = Response::new(Body::from(
                "{\"error\":{\"code\":\"not_found\",\"message\":\"no such operation\"}}\n",
            ));
            *response.status_mut() = StatusCode::NOT_FOUND;
            response.headers_mut().insert(
                header::CONTENT_TYPE,
                HeaderValue::from_static("application/json"),
            );
            response
        })
        .handle("GET /long/{a}/x", text("root"))
        .handle("GET /long/static/x", text("root"))
        .handle("GET /long/{a}/{b}", text("pair"));
    m
}

#[tokio::test]
async fn go_serve_mux_behaviour() {
    let m = fixture();

    // Root, `{$}` and HEAD on GET.
    let answer = call(&m, "GET", "/").await;
    assert_eq!(answer.status, StatusCode::OK);
    assert_eq!(answer.pattern.as_deref(), Some("GET /{$}"));
    let answer = call(&m, "HEAD", "/").await;
    assert_eq!(answer.status, StatusCode::OK);
    let answer = call(&m, "GET", "/x").await;
    assert_eq!(answer.status, StatusCode::NOT_FOUND);
    assert_eq!(answer.body, "404 page not found\n");
    assert_eq!(
        answer.content_type.as_deref(),
        Some("text/plain; charset=utf-8")
    );
    assert_eq!(answer.nosniff.as_deref(), Some("nosniff"));

    // A path parameter and HEAD served by GET.
    let answer = call(&m, "GET", "/files/42").await;
    assert_eq!(answer.status, StatusCode::OK);
    assert_eq!(answer.pattern.as_deref(), Some("GET /files/{id}"));
    let answer = call(&m, "HEAD", "/files/42").await;
    assert_eq!(answer.status, StatusCode::OK);

    // Method mismatch is 405 with a sorted Allow that includes HEAD for GET.
    for method in ["POST", "OPTIONS", "BREW"] {
        let answer = call(&m, method, "/files/42").await;
        assert_eq!(answer.status, StatusCode::METHOD_NOT_ALLOWED, "{method}");
        assert_eq!(answer.allow.as_deref(), Some("GET, HEAD"), "{method}");
        assert_eq!(answer.body, "Method Not Allowed\n", "{method}");
        assert_eq!(answer.nosniff.as_deref(), Some("nosniff"), "{method}");
        assert_eq!(answer.pattern, None, "{method}");
    }

    // A pattern only for HEAD does not serve GET.
    let answer = call(&m, "GET", "/headonly").await;
    assert_eq!(answer.status, StatusCode::METHOD_NOT_ALLOWED);
    assert_eq!(answer.allow.as_deref(), Some("HEAD"));

    // Extra segments below a non-subtree pattern are a 404.
    let answer = call(&m, "GET", "/files/42/extra").await;
    assert_eq!(answer.status, StatusCode::NOT_FOUND);

    // A path with a trailing slash where only the non-slash pattern exists.
    let answer = call(&m, "GET", "/a/b/").await;
    assert_eq!(answer.status, StatusCode::NOT_FOUND);

    // Cleaning redirects, with 307 (Go's Temporary Redirect).
    for path in ["/a//b", "/a/./b", "/a/../a/b"] {
        let answer = call(&m, "GET", path).await;
        assert_eq!(answer.status, StatusCode::TEMPORARY_REDIRECT, "{path}");
        assert_eq!(answer.location.as_deref(), Some("/a/b"), "{path}");
        assert_eq!(
            answer.body, "<a href=\"/a/b\">Temporary Redirect</a>.\n\n",
            "{path}"
        );
        assert_eq!(
            answer.content_type.as_deref(),
            Some("text/html; charset=utf-8"),
            "{path}"
        );
        assert_eq!(answer.pattern.as_deref(), Some("GET /a/b"), "{path}");
    }

    // The subtree root without its slash redirects.
    let answer = call(&m, "GET", "/sub").await;
    assert_eq!(answer.status, StatusCode::TEMPORARY_REDIRECT);
    assert_eq!(answer.location.as_deref(), Some("/sub/"));
    assert_eq!(answer.pattern.as_deref(), Some("GET /sub/"));
    // ...but only when the request method is served there: otherwise 405.
    let answer = call(&m, "PUT", "/sub").await;
    assert_eq!(answer.status, StatusCode::METHOD_NOT_ALLOWED);
    assert_eq!(answer.allow.as_deref(), Some("DELETE, GET, HEAD, POST"));
    let answer = call(&m, "PUT", "/sub/").await;
    assert_eq!(answer.status, StatusCode::METHOD_NOT_ALLOWED);
    assert_eq!(answer.allow.as_deref(), Some("DELETE, GET, HEAD, POST"));

    // Subtree dispatch keeps the pattern.
    let answer = call(&m, "GET", "/sub/").await;
    assert_eq!(answer.status, StatusCode::OK);
    assert_eq!(answer.pattern.as_deref(), Some("GET /sub/"));
    let answer = call(&m, "POST", "/sub/x").await;
    assert_eq!(answer.body, "posted");

    // The /api/ catch-all answers JSON for every path below it.
    let answer = call(&m, "GET", "/api/none").await;
    assert_eq!(answer.status, StatusCode::NOT_FOUND);
    assert_eq!(answer.pattern.as_deref(), Some("GET /api/"));
    assert_eq!(
        answer.body,
        "{\"error\":{\"code\":\"not_found\",\"message\":\"no such operation\"}}\n"
    );
    let answer = call(&m, "GET", "/api/deep/none").await;
    assert_eq!(answer.pattern.as_deref(), Some("GET /api/"));
    let answer = call(&m, "POST", "/api/none").await;
    assert_eq!(answer.status, StatusCode::METHOD_NOT_ALLOWED);
    assert_eq!(answer.allow.as_deref(), Some("GET, HEAD"));
    let answer = call(&m, "GET", "/api").await;
    assert_eq!(answer.status, StatusCode::TEMPORARY_REDIRECT);
    assert_eq!(answer.location.as_deref(), Some("/api/"));

    // Longest, most specific match.
    let answer = call(&m, "GET", "/long/static/x").await;
    assert_eq!(answer.pattern.as_deref(), Some("GET /long/static/x"));
    let answer = call(&m, "GET", "/long/other/x").await;
    assert_eq!(answer.pattern.as_deref(), Some("GET /long/{a}/x"));
    let answer = call(&m, "GET", "/long/other/y").await;
    assert_eq!(answer.pattern.as_deref(), Some("GET /long/{a}/{b}"));
    assert_eq!(answer.body, "pair");
    let answer = call(&m, "GET", "/long/other").await;
    assert_eq!(answer.status, StatusCode::NOT_FOUND);

    // A double slash at the root redirects to "/".
    let answer = call(&m, "GET", "//").await;
    assert_eq!(answer.status, StatusCode::TEMPORARY_REDIRECT);
    assert_eq!(answer.location.as_deref(), Some("/"));
    assert_eq!(answer.pattern.as_deref(), Some("GET /{$}"));
}

#[tokio::test]
async fn allow_header_is_the_union_of_matching_patterns() {
    let mut m = Mux::new();
    m.handle("GET /a/{x}", text("get"))
        .handle("POST /a/b", text("post"))
        .handle("GET /s/", text("get"))
        .handle("POST /s/deep/{id}", text("post"))
        .handle("PUT /s/deep/exact", text("put"));

    // The most specific matching pattern wins for a method both allow.
    let answer = call(&m, "POST", "/a/b").await;
    assert_eq!(answer.pattern.as_deref(), Some("POST /a/b"));
    let answer = call(&m, "GET", "/a/b").await;
    assert_eq!(answer.pattern.as_deref(), Some("GET /a/{x}"));
    // The Allow set is every pattern that matches the path.
    let answer = call(&m, "DELETE", "/a/b").await;
    assert_eq!(answer.allow.as_deref(), Some("GET, HEAD, POST"));
    let answer = call(&m, "DELETE", "/a/c").await;
    assert_eq!(answer.allow.as_deref(), Some("GET, HEAD"));
    let answer = call(&m, "PUT", "/s/deep/exact").await;
    assert_eq!(answer.pattern.as_deref(), Some("PUT /s/deep/exact"));
    let answer = call(&m, "POST", "/s/deep/x").await;
    assert_eq!(answer.pattern.as_deref(), Some("POST /s/deep/{id}"));
    let answer = call(&m, "DELETE", "/s/deep/x").await;
    assert_eq!(answer.allow.as_deref(), Some("GET, HEAD, POST"));
    let answer = call(&m, "DELETE", "/s/deep/exact").await;
    assert_eq!(answer.allow.as_deref(), Some("GET, HEAD, POST, PUT"));
    let answer = call(&m, "GET", "/s/deep/exact").await;
    assert_eq!(answer.pattern.as_deref(), Some("GET /s/"));

    // Several methods on one path are listed in order, GET expanded to HEAD.
    let mut all = Mux::new();
    for method in ["POST", "GET", "DELETE", "PUT"] {
        all.handle(&format!("{method} /thing"), text("x"));
    }
    let answer = call(&all, "PATCH", "/thing").await;
    assert_eq!(
        answer.allow.as_deref(),
        Some("DELETE, GET, HEAD, POST, PUT")
    );
}

#[tokio::test]
async fn exact_end_beats_the_subtree() {
    let mut m = Mux::new();
    m.handle("GET /t/{$}", text("exact"))
        .handle("GET /t/", text("subtree"));
    let answer = call(&m, "GET", "/t/").await;
    assert_eq!(answer.pattern.as_deref(), Some("GET /t/{$}"));
    let answer = call(&m, "GET", "/t/x").await;
    assert_eq!(answer.pattern.as_deref(), Some("GET /t/"));
}

#[tokio::test]
async fn methodless_patterns_serve_every_method() {
    let mut m = Mux::new();
    m.handle("/any", text("any"));
    for method in ["GET", "BREW", "HEAD"] {
        let answer = call(&m, method, "/any").await;
        assert_eq!(answer.status, StatusCode::OK, "{method}");
        assert_eq!(answer.pattern.as_deref(), Some("/any"), "{method}");
    }
}

#[tokio::test]
async fn rest_wildcards() {
    let mut m = Mux::new();
    m.handle("GET /w/exact", text("exact"))
        .handle("GET /w/{rest...}", |params: PathParams| async move {
            params.get("rest").unwrap_or_default().to_string()
        });

    let answer = call(&m, "GET", "/w/a/b/c").await;
    assert_eq!(answer.body, "a/b/c");
    let answer = call(&m, "GET", "/w/exact").await;
    assert_eq!(answer.pattern.as_deref(), Some("GET /w/exact"));
    let answer = call(&m, "GET", "/w/").await;
    assert_eq!(answer.body, "");
    let answer = call(&m, "GET", "/w").await;
    assert_eq!(answer.status, StatusCode::TEMPORARY_REDIRECT);
    assert_eq!(answer.location.as_deref(), Some("/w/"));
}

#[tokio::test]
async fn path_parameters_are_percent_decoded() {
    let mut m = Mux::new();
    m.handle("GET /e/{id}", |params: PathParams| async move {
        params.get("id").unwrap_or_default().to_string()
    });
    let answer = call(&m, "GET", "/e/a%2Fb").await;
    assert_eq!(answer.body, "a/b");
    let answer = call(&m, "GET", "/e/%2e%2e").await;
    assert_eq!(answer.body, "..");
}

#[test]
fn routes_are_sorted() {
    let mut m = Mux::new();
    m.handle("POST /b", text("")).handle("GET /a", text(""));
    assert_eq!(m.routes(), vec!["GET /a", "POST /b"]);
}

#[test]
#[should_panic(expected = "conflicts with")]
fn conflicting_patterns_panic() {
    let mut m = Mux::new();
    m.handle("GET /a", text(""));
    m.handle("/a", text(""));
}

#[test]
fn clean_paths_match_go() {
    for (input, want) in [
        ("", "/"),
        ("/", "/"),
        ("//", "/"),
        ("/a//b", "/a/b"),
        ("/a/./b", "/a/b"),
        ("/a/../a/b", "/a/b"),
        ("/a/", "/a/"),
        ("/a/b/", "/a/b/"),
        ("/..", "/"),
    ] {
        assert_eq!(clean_path(input), want, "{input:?}");
    }
}

#[tokio::test]
async fn unknown_methods_reach_a_methodless_route() {
    let mut m = Mux::new();
    m.handle("/any", text("any"));
    let answer = call(&m, "BREW", "/any").await;
    assert_eq!(answer.status, StatusCode::OK);
    assert_eq!(
        Method::from_bytes(b"BREW").unwrap().to_string(),
        "BREW".to_string()
    );
}
