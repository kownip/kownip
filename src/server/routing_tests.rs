//! Requests through the full route table of a real app: which route serves a
//! path, its metrics label, the order of the checks, and that a subtree never
//! serves more than its own files.

use axum::body::Body;
use http::{header, Request};
use http_body_util::BodyExt as _;
use tower::ServiceExt as _;

use super::app_tests::{new_env_with, sign_in, Env};
use super::from_app;
use moss_platform::metrics::RoutePattern;

struct Answer {
    status: u16,
    label: Option<String>,
    body: String,
}

/// Sends `method path` with `authorization`, if any.
async fn send(env: &Env, method: &str, path: &str, authorization: Option<&str>) -> Answer {
    let mut builder = Request::builder().method(method).uri(path);
    if let Some(value) = authorization {
        builder = builder.header(header::AUTHORIZATION, value);
    }
    let mut request = builder.body(Body::empty()).expect("request");
    request
        .extensions_mut()
        .insert(axum::extract::connect_info::ConnectInfo(
            "127.0.0.1:34567"
                .parse::<std::net::SocketAddr>()
                .expect("addr"),
        ));
    let response = env.router().oneshot(request).await.expect("response");
    let (parts, body) = response.into_parts();
    let body = body.collect().await.expect("body").to_bytes();
    Answer {
        status: parts.status.as_u16(),

        label: parts
            .extensions
            .get::<RoutePattern>()
            .map(|pattern| pattern.0.to_string()),
        body: String::from_utf8_lossy(&body).into_owned(),
    }
}

/// An app with every optional route, and the web app's directory.
pub(super) async fn full_env() -> (Env, tempfile::TempDir) {
    let base = tempfile::tempdir().expect("temp dir");
    let web = base.path().join("web");
    std::fs::create_dir_all(web.join("assets")).expect("web dir");
    std::fs::write(web.join("index.html"), "<html></html>").expect("index");
    std::fs::write(web.join("assets/app.js"), "app()").expect("asset");
    std::fs::write(base.path().join("outside.txt"), "outside").expect("outside");
    let dir = web.to_string_lossy().into_owned();
    let env = new_env_with(move |cfg| {
        cfg.web_dir = dir;
        cfg.export_webdav_enabled = true;
        cfg.export_sabnzbd_enabled = true;
    })
    .await;
    (env, base)
}

/// `path` with every `{name}` replaced by `value`.
pub(super) fn fill(path: &str, value: &str) -> String {
    path.split('/')
        .map(|segment| {
            if segment.starts_with('{') {
                value
            } else {
                segment
            }
        })
        .collect::<Vec<_>>()
        .join("/")
}

/// Every route in the table, as `(pattern, level, method, path)`.
pub(super) async fn table(env: &Env) -> Vec<(String, &'static str, String, String)> {
    from_app(&env.app)
        .await
        .routes_with_levels()
        .into_iter()
        .map(|(pattern, level)| {
            let (method, path) = match pattern.split_once(' ') {
                Some((method, path)) => (method.to_string(), path.to_string()),
                None => ("GET".to_string(), pattern.clone()),
            };
            (pattern, level, method, path)
        })
        .collect()
}

/// Every route is reached by a path of its own pattern, and its answer has its
/// label, also when the access level refuses the request. A request without a
/// session gets the same 401 everywhere.
#[tokio::test]
async fn every_route_is_reached_and_labelled() {
    let (env, _web) = full_env().await;
    let viewer = format!("Bearer {}", sign_in(&env, "carol", false).await);
    let mut seen = 0;
    for (pattern, level, method, path) in table(&env).await {
        let mut paths = vec![fill(&path, "x1")];
        if path.ends_with('/') && path != "/" {
            paths.push(format!("{path}a/b"));
        }
        let mut methods = vec![method.as_str()];
        if method == "GET" {
            methods.push("HEAD");
        }
        for path in &paths {
            for method in &methods {
                let anonymous = send(&env, method, path, None).await;
                assert_eq!(
                    anonymous.label.as_deref(),
                    Some(pattern.as_str()),
                    "{method} {path}"
                );
                if matches!(level, "user" | "admin") {
                    assert_eq!(anonymous.status, 401, "{method} {path}");
                    let refusal = r#""code":"unauthenticated","message":"sign in required""#;
                    assert!(
                        *method == "HEAD" || anonymous.body.contains(refusal),
                        "{method} {path}: {}",
                        anonymous.body
                    );
                }
                if level == "admin" {
                    let refused = send(&env, method, path, Some(&viewer)).await;
                    assert_eq!(refused.status, 403, "{method} {path}");
                    assert_eq!(refused.label.as_deref(), Some(pattern.as_str()));
                }
                seen += 1;
            }
        }
    }
    assert!(seen > 300, "only {seen} requests");
}
