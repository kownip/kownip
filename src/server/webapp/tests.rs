//! The web app's routes: files, cache policy, redirects, ranges and
//! precompressed files.

use std::sync::Arc;

use ::http::{header, Request, StatusCode};
use axum::body::Body;
use http_body_util::BodyExt as _;
use tower::ServiceExt as _;

use crate::platform::api;
use crate::server::webapp;

static SEQUENCE: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// A stand-in for `dist/app`: the three files the app ships with and one
/// hashed asset.
struct WebDir {
    path: std::path::PathBuf,
}

impl WebDir {
    fn new() -> WebDir {
        let path = std::env::temp_dir().join(format!(
            "moss-webapp-{}-{}",
            std::process::id(),
            SEQUENCE.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
        ));
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir_all(path.join("assets")).unwrap();
        std::fs::write(path.join("index.html"), "<!doctype html><title>kow</title>").unwrap();
        std::fs::write(path.join("config.json"), r#"{"server":"same origin"}"#).unwrap();
        std::fs::write(path.join("assets/index-a1b2.js"), "console.log('kow')").unwrap();
        WebDir {
            path: std::fs::canonicalize(&path).unwrap(),
        }
    }

    fn path(&self) -> String {
        self.path.to_string_lossy().into_owned()
    }
}

impl Drop for WebDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.path);
    }
}

fn router(dir: Option<&str>) -> axum::routing::Router {
    let mut mux = api::Mux::new();
    webapp::mount(&mut mux, dir.unwrap_or(""));
    mux.router()
}

struct Reply {
    status: StatusCode,
    headers: ::http::HeaderMap,
    body: Vec<u8>,
}

async fn send(router: &axum::routing::Router, method: ::http::Method, path: &str) -> Reply {
    send_with(router, method, path, None, None).await
}

async fn send_with(
    router: &axum::routing::Router,
    method: ::http::Method,
    path: &str,
    if_modified_since: Option<&str>,
    range: Option<&str>,
) -> Reply {
    let mut builder = Request::builder().method(method).uri(path);
    if let Some(value) = if_modified_since {
        builder = builder.header(header::IF_MODIFIED_SINCE, value);
    }
    if let Some(value) = range {
        builder = builder.header(header::RANGE, value);
    }
    let request = builder.body(Body::empty()).expect("request");
    let response = router.clone().oneshot(request).await.expect("response");
    let status = response.status();
    let headers = response.headers().clone();
    let body = response.into_body().collect().await.unwrap().to_bytes();
    Reply {
        status,
        headers,
        body: body.to_vec(),
    }
}

fn header(reply: &Reply, name: header::HeaderName) -> String {
    reply
        .headers
        .get(name)
        .and_then(|value| value.to_str().ok())
        .unwrap_or_default()
        .to_string()
}

#[tokio::test]
async fn web_app_is_served_when_configured() {
    let dir = WebDir::new();
    let router = router(Some(&dir.path()));

    // index.html is served at the directory; config.json beside it.
    for path in ["/app/", "/app/config.json"] {
        let reply = send(&router, ::http::Method::GET, path).await;
        assert_eq!(reply.status, StatusCode::OK, "{path}");
        assert_eq!(header(&reply, header::CACHE_CONTROL), "no-cache", "{path}");
    }
    let reply = send(&router, ::http::Method::GET, "/app/").await;
    assert_eq!(
        String::from_utf8_lossy(&reply.body),
        "<!doctype html><title>kow</title>"
    );
    assert_eq!(header(&reply, header::CONTENT_TYPE), "text/html");

    let reply = send(&router, ::http::Method::GET, "/app/assets/index-a1b2.js").await;
    assert_eq!(reply.status, StatusCode::OK);
    assert_eq!(
        header(&reply, header::CACHE_CONTROL),
        "public, max-age=31536000, immutable"
    );
    assert_eq!(header(&reply, header::CONTENT_TYPE), "text/javascript");

    // No SPA fallback: a missing asset is a bare 404 with no cache policy.
    let reply = send(&router, ::http::Method::GET, "/app/assets/missing.js").await;
    assert_eq!(reply.status, StatusCode::NOT_FOUND);
    assert!(reply.body.is_empty());
    assert!(
        reply.headers.get(header::CACHE_CONTROL).is_none(),
        "404 Cache-Control = {:?}",
        reply.headers.get(header::CACHE_CONTROL)
    );
    assert!(reply.headers.get(header::LAST_MODIFIED).is_none());
}

#[tokio::test]
async fn web_app_redirects() {
    let dir = WebDir::new();
    let router = router(Some(&dir.path()));
    let cases = [
        ("/", "/app/", StatusCode::FOUND),
        ("/app", "/app/", StatusCode::PERMANENT_REDIRECT),
        ("/admin", "/app/#/admin/", StatusCode::PERMANENT_REDIRECT),
        ("/admin/", "/app/#/admin/", StatusCode::PERMANENT_REDIRECT),
    ];
    for (path, location, status) in cases {
        let reply = send(&router, ::http::Method::GET, path).await;
        assert_eq!(reply.status, status, "GET {path}");
        assert_eq!(header(&reply, header::LOCATION), location, "GET {path}");
    }
    // Go's redirect bodies.
    let reply = send(&router, ::http::Method::GET, "/").await;
    assert_eq!(
        String::from_utf8_lossy(&reply.body),
        "<a href=\"/app/\">Found</a>.\n\n"
    );
    let reply = send(&router, ::http::Method::GET, "/admin").await;
    assert_eq!(
        String::from_utf8_lossy(&reply.body),
        "<a href=\"/app/#/admin/\">Permanent Redirect</a>.\n\n"
    );
}

#[tokio::test]
async fn web_app_redirects_index_and_a_bare_directory() {
    let dir = WebDir::new();
    let router = router(Some(&dir.path()));

    let reply = send(&router, ::http::Method::GET, "/app/index.html").await;
    assert_eq!(reply.status, StatusCode::MOVED_PERMANENTLY);
    assert_eq!(header(&reply, header::LOCATION), "./");

    let reply = send(&router, ::http::Method::GET, "/app/assets").await;
    assert_eq!(reply.status, StatusCode::MOVED_PERMANENTLY);
    assert_eq!(header(&reply, header::LOCATION), "assets/");
}

#[tokio::test]
async fn web_app_conditionals_and_ranges() {
    let dir = WebDir::new();
    let router = router(Some(&dir.path()));

    let reply = send(&router, ::http::Method::GET, "/app/config.json").await;
    let last_modified = header(&reply, header::LAST_MODIFIED);
    assert!(!last_modified.is_empty());
    assert_eq!(header(&reply, header::ACCEPT_RANGES), "bytes");
    assert_eq!(
        header(&reply, header::CONTENT_LENGTH),
        reply.body.len().to_string()
    );

    // If-Modified-Since at the file's own time is a 304.
    let reply = send_with(
        &router,
        ::http::Method::GET,
        "/app/config.json",
        Some(&last_modified),
        None,
    )
    .await;
    assert_eq!(reply.status, StatusCode::NOT_MODIFIED);
    assert!(reply.body.is_empty());

    // A byte range.
    let reply = send_with(
        &router,
        ::http::Method::GET,
        "/app/config.json",
        None,
        Some("bytes=0-4"),
    )
    .await;
    assert_eq!(reply.status, StatusCode::PARTIAL_CONTENT);
    assert_eq!(String::from_utf8_lossy(&reply.body), "{\"ser");
    assert_eq!(
        header(&reply, header::CONTENT_RANGE),
        format!("bytes 0-4/{}", 24)
    );

    // HEAD carries the headers and no body.
    let reply = send(&router, ::http::Method::HEAD, "/app/config.json").await;
    assert_eq!(reply.status, StatusCode::OK);
    assert!(reply.body.is_empty());

    // An unsatisfiable range.
    let reply = send_with(
        &router,
        ::http::Method::GET,
        "/app/config.json",
        None,
        Some("bytes=99-"),
    )
    .await;
    assert_eq!(reply.status, StatusCode::RANGE_NOT_SATISFIABLE);
    assert_eq!(header(&reply, header::CONTENT_RANGE), "bytes */24");
}

#[tokio::test]
async fn web_app_serves_a_precompressed_file_to_a_client_that_accepts_it() {
    let dir = WebDir::new();
    let js = "console.log('kow')";
    std::fs::write(dir.path.join("assets/index-a1b2.js.gz"), b"gzip-bytes").unwrap();
    std::fs::write(dir.path.join("assets/index-a1b2.js.br"), b"brotli-bytes").unwrap();
    let router = router(Some(&dir.path()));
    let path = "/app/assets/index-a1b2.js";

    let reply = send_encoding(&router, path, Some("br, gzip")).await;
    assert_eq!(reply.status, StatusCode::OK);
    assert_eq!(reply.body, b"brotli-bytes");
    assert_eq!(header(&reply, header::CONTENT_ENCODING), "br");
    assert_eq!(header(&reply, header::CONTENT_TYPE), "text/javascript");
    assert_eq!(
        header(&reply, header::CACHE_CONTROL),
        "public, max-age=31536000, immutable"
    );
    assert!(header(&reply, header::VARY).contains("accept-encoding"));

    let reply = send_encoding(&router, path, Some("gzip")).await;
    assert_eq!(reply.body, b"gzip-bytes");
    assert_eq!(header(&reply, header::CONTENT_ENCODING), "gzip");

    let reply = send_encoding(&router, path, None).await;
    assert_eq!(reply.body, js.as_bytes());
    assert_eq!(header(&reply, header::CONTENT_ENCODING), "");
}

async fn send_encoding(router: &axum::routing::Router, path: &str, accept: Option<&str>) -> Reply {
    let mut builder = Request::builder().method(::http::Method::GET).uri(path);
    if let Some(value) = accept {
        builder = builder.header(header::ACCEPT_ENCODING, value);
    }
    let response = router
        .clone()
        .oneshot(builder.body(Body::empty()).expect("request"))
        .await
        .expect("response");
    let status = response.status();
    let headers = response.headers().clone();
    let body = response.into_body().collect().await.unwrap().to_bytes();
    Reply {
        status,
        headers,
        body: body.to_vec(),
    }
}

#[tokio::test]
async fn web_app_is_off_without_the_setting() {
    let router = router(None);
    for path in ["/", "/app/", "/app", "/admin"] {
        let reply = send(&router, ::http::Method::GET, path).await;
        assert_eq!(reply.status, StatusCode::NOT_FOUND, "GET {path}");
    }
}

/// The route list gains the web app's five patterns when configured.
#[test]
fn web_app_routes_are_registered() {
    let mut mux = api::Mux::new();
    webapp::mount(&mut mux, "/srv/web");
    let routes = mux.routes();
    for want in [
        "GET /{$}",
        "GET /admin",
        "GET /admin/",
        "GET /app",
        "GET /app/",
    ] {
        assert!(routes.iter().any(|route| route == want), "{want} missing");
    }
    let _ = Arc::new(());
}
