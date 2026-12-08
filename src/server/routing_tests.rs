//! Requests through the full route table of a real app: which route serves a
//! path, its metrics label, the order of the checks, and that a subtree never
//! serves more than its own files.

use axum::body::Body;
use http::{header, HeaderMap, Method, Request};
use http_body_util::BodyExt as _;
use tower::ServiceExt as _;

use super::app_tests::{new_env, new_env_with, sign_in, str_at, Env};
use super::app_tests_exports::library_with_file;
use super::{add, from_app, Level};
use crate::export::keys;
use crate::platform::api::{self, Failure};
use crate::platform::identity;
use crate::platform::metrics::RoutePattern;
use crate::platform::secrets::Secret;
use crate::timestamp::{Timestamp, HOUR};

struct Answer {
    status: u16,
    headers: HeaderMap,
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
        headers: parts.headers,
        label: parts
            .extensions
            .get::<RoutePattern>()
            .map(|pattern| pattern.0.to_string()),
        body: String::from_utf8_lossy(&body).into_owned(),
    }
}

/// An app with every optional route, and the web app's directory.
async fn full_env() -> (Env, tempfile::TempDir) {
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
    })
    .await;
    (env, base)
}

/// `path` with every `{name}` replaced by `value`.
fn fill(path: &str, value: &str) -> String {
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
async fn table(env: &Env) -> Vec<(String, &'static str, String, String)> {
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

/// A parameter that is not UTF-8 tells an unsigned request nothing: it is 401
/// first. With a session it is the 404 of an unknown path.
#[tokio::test]
async fn the_access_level_is_checked_before_the_parameters() {
    let (env, _web) = full_env().await;
    let admin = format!("Bearer {}", env.token);
    let viewer = format!("Bearer {}", sign_in(&env, "carol", false).await);
    let mut seen = 0;
    for (pattern, level, method, path) in table(&env).await {
        if !path.contains('{') {
            continue;
        }
        seen += 1;
        let path = fill(&path, "%ff");
        let anonymous = send(&env, &method, &path, None).await;
        let want = if level == "public" { 404 } else { 401 };
        assert_eq!(anonymous.status, want, "{pattern}");
        if level == "admin" {
            let refused = send(&env, &method, &path, Some(&viewer)).await;
            assert_eq!(refused.status, 403, "{pattern}");
        }
        let signed_in = send(&env, &method, &path, Some(&admin)).await;
        assert_eq!(signed_in.status, 404, "{pattern}");
        assert_eq!(signed_in.label.as_deref(), Some(pattern.as_str()));
        if path.starts_with("/api/") {
            assert!(
                signed_in.body.contains("no such endpoint"),
                "{pattern}: {}",
                signed_in.body
            );
        } else {
            assert_eq!(signed_in.body, "404 page not found\n", "{pattern}");
        }
    }
    assert!(seen > 100, "only {seen} routes with parameters");
}

/// Every handler takes the parameters its pattern has. When its `Path` does not
/// fit the pattern, axum answers with a text of its own.
#[tokio::test]
async fn every_handler_takes_the_parameters_of_its_pattern() {
    let (env, _web) = full_env().await;
    let admin = format!("Bearer {}", env.token);
    let mut seen = 0;
    for (pattern, _, method, path) in table(&env).await {
        if !path.contains('{') {
            continue;
        }
        seen += 1;
        let answer = send(&env, &method, &fill(&path, "x1"), Some(&admin)).await;
        for text in ["path arguments", "paths parameters", "Invalid URL"] {
            assert!(!answer.body.contains(text), "{pattern}: {}", answer.body);
        }
    }
    assert!(seen > 100, "only {seen} routes with parameters");
}

/// Where a literal and a parameter share a position, the literal wins, and a
/// path that only starts like the literal still finds the parameter.
#[tokio::test]
async fn overlapping_routes_resolve_to_the_literal() {
    let (env, _web) = full_env().await;
    for (method, path, want) in [
        (
            "GET",
            "/api/v1/admin/issues/summary",
            "GET /api/v1/admin/issues/summary",
        ),
        (
            "GET",
            "/api/v1/admin/issues/summary2",
            "GET /api/v1/admin/issues/{id}",
        ),
        (
            "GET",
            "/api/v1/requests/options",
            "GET /api/v1/requests/options",
        ),
        ("GET", "/api/v1/requests/opt", "GET /api/v1/requests/{id}"),
        (
            "GET",
            "/api/v1/lounges/by-code/ws",
            "GET /api/v1/lounges/by-code/{code}",
        ),
        (
            "GET",
            "/api/v1/lounges/by-code/invitable",
            "GET /api/v1/lounges/by-code/{code}",
        ),
        (
            "GET",
            "/api/v1/lounges/by-codes/ws",
            "GET /api/v1/lounges/{id}/ws",
        ),
        (
            "GET",
            "/api/v1/lounges/by/invitable",
            "GET /api/v1/lounges/{id}/invitable",
        ),
        ("GET", "/api/v1/lounges/by-code/a/b", "/api/"),
        ("GET", "/api/v1/lounges/by-code", "/api/"),
        // The method belongs to the path that matched: the literal path has no
        // PATCH, so this is the JSON 404 and not `PATCH .../files/{id}`.
        ("PATCH", "/api/v1/admin/files/delete", "/api/"),
        (
            "PATCH",
            "/api/v1/admin/files/f1",
            "PATCH /api/v1/admin/files/{id}",
        ),
    ] {
        let answer = send(&env, method, path, None).await;
        assert_eq!(answer.label.as_deref(), Some(want), "{method} {path}");
    }
}

/// The labels in the Prometheus text, which the metrics history is keyed by.
#[tokio::test]
async fn the_metrics_keep_their_route_labels() {
    let (env, _web) = full_env().await;
    let viewer = format!("Bearer {}", sign_in(&env, "carol", false).await);
    send(&env, "GET", "/api/v1/movies/m1", None).await;
    send(&env, "HEAD", "/api/v1/movies/m1", None).await;
    send(&env, "GET", "/api/v1/admin/users/u1", Some(&viewer)).await;
    send(&env, "GET", "/app/assets/app.js", None).await;
    send(&env, "GET", "/app/none.js", None).await;
    send(&env, "GET", "/video/bad/hls/f/master.m3u8", None).await;
    send(&env, "GET", "/api/v1/nope", None).await;
    send(&env, "DELETE", "/api/v1/server", None).await;
    send(&env, "GET", "/nope", None).await;
    send(&env, "POST", "/healthz", None).await;
    let text = env.app.metrics.render();
    for line in [
        r#"{method="GET",route="GET /api/v1/movies/{id}",code="401"} 1"#,
        r#"{method="HEAD",route="GET /api/v1/movies/{id}",code="401"} 1"#,
        r#"{method="GET",route="GET /api/v1/admin/users/{id}",code="403"} 1"#,
        r#"{method="GET",route="GET /app/",code="200"} 1"#,
        r#"{method="GET",route="GET /app/",code="404"} 1"#,
        r#"{method="GET",route="/video/",code="401"} 1"#,
        r#"{method="GET",route="/api/",code="404"} 1"#,
        r#"{method="DELETE",route="/api/",code="404"} 1"#,
        r#"{method="GET",route="unmatched",code="404"} 1"#,
        r#"{method="POST",route="unmatched",code="405"} 1"#,
    ] {
        let line = format!("kownip_http_requests_total{line}\n");
        assert!(text.contains(&line), "missing {line} in:\n{text}");
    }
}

/// axum adds `Allow` to the JSON 404 for a wrong method under `/api/`.
#[tokio::test]
async fn a_wrong_method_names_the_methods_of_the_path() {
    let env = new_env().await;
    let answer = send(&env, "DELETE", "/api/v1/server", None).await;
    assert_eq!(answer.status, 404);
    assert_eq!(answer.headers[header::ALLOW], "GET,HEAD");
    let answer = send(&env, "POST", "/healthz", None).await;
    assert_eq!(answer.status, 405);
    assert_eq!(answer.headers[header::ALLOW], "GET,HEAD");
    let unknown = send(&env, "DELETE", "/api/v1/nope", None).await;
    assert_eq!(unknown.status, 404);
    assert!(unknown.headers.get(header::ALLOW).is_none());
}

/// A path is matched as it was sent: nothing is cleaned or redirected, except
/// the addresses people type.
#[tokio::test]
async fn only_typed_addresses_redirect() {
    let (env, _web) = full_env().await;
    for path in [
        "/api",
        "/video",
        "/x",
        "//",
        "//healthz",
        "/./healthz",
        "/app/../healthz/",
        "//api/v1/server",
        "/a/../api/v1/server",
    ] {
        let answer = send(&env, "GET", path, None).await;
        assert_eq!(answer.status, 404, "{path}");
        assert!(answer.headers.get(header::LOCATION).is_none(), "{path}");
    }
    for (path, status, location) in [
        ("/", 302, "/app/"),
        ("/app", 308, "/app/"),
        ("/admin", 308, "/app/#/admin/"),
        ("/dav", 307, "/dav/"),
    ] {
        let answer = send(&env, "GET", path, None).await;
        assert_eq!(answer.status, status, "{path}");
        assert_eq!(answer.headers[header::LOCATION], location, "{path}");
    }
    // A WebDAV client's first request follows the redirect with its method.
    let answer = send(&env, "PROPFIND", "/dav", None).await;
    assert_eq!(answer.status, 307);
    // With the share off there is nothing to redirect to.
    let off = new_env().await;
    let answer = send(&off, "GET", "/dav", None).await;
    assert_eq!(answer.status, 404);
    assert_eq!(answer.body, "404 page not found\n");
}

/// Every spelling of a step out of `/app/` stays in the web app's directory.
#[tokio::test]
async fn the_web_app_never_serves_a_file_outside_its_directory() {
    let (env, base) = full_env().await;
    let absolute = base.path().join("outside.txt");
    let absolute = absolute.to_string_lossy();
    assert_eq!(
        send(&env, "GET", "/app/assets/app.js", None).await.body,
        "app()"
    );
    for path in [
        "/app/../outside.txt".to_string(),
        "/app/assets/../../outside.txt".to_string(),
        "/app/%2e%2e/outside.txt".to_string(),
        "/app/%2E%2E/outside.txt".to_string(),
        "/app/.%2e/outside.txt".to_string(),
        "/app/..%2foutside.txt".to_string(),
        "/app/%2e%2e%2foutside.txt".to_string(),
        "/app/assets%2f..%2f..%2foutside.txt".to_string(),
        "/app//../outside.txt".to_string(),
        "/app/./../outside.txt".to_string(),
        "/app/..%5coutside.txt".to_string(),
        "/app/..%00/outside.txt".to_string(),
        "/app/%252e%252e/outside.txt".to_string(),
        "/app/%ff".to_string(),
        format!("/app/{absolute}"),
        format!("/app{}", absolute.replace('/', "%2f")),
        format!("/app/{}", absolute.replace('/', "%2f")),
    ] {
        let answer = send(&env, "GET", &path, None).await;
        assert_eq!(answer.status, 404, "{path}: {}", answer.body);
        assert!(!answer.body.contains("outside"), "{path}: {}", answer.body);
    }
}

/// The spellings that step from `own` to `other` under one mount, as
/// `<own><step><other>`.
const STEPS: [&str; 10] = [
    "/../",
    "/%2e%2e/",
    "/..%2f",
    "%2f..%2f",
    "%2F%2E%2E%2F",
    "//../",
    "/./../",
    "/x/../../",
    "/x%2f..%2f..%2f",
    "/%2e/%2e%2e/",
];

/// A signed link opens its own file only, however the path steps away from it.
#[tokio::test]
async fn a_signed_link_never_reaches_another_file() {
    let env = new_env().await;
    let (_, own) = library_with_file(&env, "own.mkv", b"own movie").await;
    let (_, other) = library_with_file(&env, "other.mkv", b"other movie").await;
    let token = env.app.signer.issue(&own, HOUR, Timestamp::now());
    let good = send(
        &env,
        "GET",
        &format!("/video/{token}/download/{own}/a.mkv"),
        None,
    )
    .await;
    assert_eq!((good.status, good.body.as_str()), (200, "own movie"));

    for step in STEPS {
        let path = format!("/video/{token}/download/{own}{step}{other}/a.mkv");
        let answer = send(&env, "GET", &path, None).await;
        assert!(!answer.body.contains("other movie"), "{path}");
        assert!(
            answer.status == 403 || answer.body == "own movie",
            "{path}: {} {}",
            answer.status,
            answer.body
        );
        // A path that steps before the token has no token.
        for path in [
            format!("/video{step}{token}/download/{other}/a.mkv"),
            format!("/video/hls{step}download/{other}/a.mkv"),
        ] {
            let answer = send(&env, "GET", &path, None).await;
            assert!(
                matches!(answer.status, 401 | 403 | 404),
                "{path}: {} {}",
                answer.status,
                answer.body
            );
            assert!(!answer.body.contains("movie"), "{path}");
        }
    }
    for path in [
        format!("/video//{token}/download/{own}/a.mkv"),
        format!("/video/{token}//download/{own}/a.mkv"),
        format!("/video/{token}/./download/{own}/a.mkv"),
        format!("/video/{token}/download//{own}/a.mkv"),
        format!("/video/{token}/download/{other}/a.mkv"),
        format!("/video/{token}/%ff/{other}/a.mkv"),
    ] {
        let answer = send(&env, "GET", &path, None).await;
        assert!(
            matches!(answer.status, 403 | 404),
            "{path}: {}",
            answer.status
        );
        assert!(!answer.body.contains("movie"), "{path}");
    }
}

/// Makes an access key for the admin; returns its id and secret.
async fn access_key(env: &Env) -> (String, String) {
    let user = env.user_id("admin").await;
    let (status, created, _) = env
        .call(
            Method::POST,
            "/api/v1/admin/access-keys",
            Some(serde_json::json!({"name": "Player", "user_id": user})),
        )
        .await;
    assert_eq!(status, 201, "{created}");
    (
        str_at(&created, &["id"]).to_string(),
        str_at(&created, &["secret"]).to_string(),
    )
}

/// A per-file URL opens its own file only.
#[tokio::test]
async fn a_per_file_url_never_reaches_another_file() {
    let env = new_env().await;
    let (_, own) = library_with_file(&env, "own.mkv", b"own movie").await;
    let (_, other) = library_with_file(&env, "other.mkv", b"other movie").await;
    let (key, secret) = access_key(&env).await;
    let mac = keys::mac(&keys::MacKey::of(&Secret::new(secret)), &own);
    let good = send(&env, "GET", &format!("/x/{key}/{mac}/{own}/a.mkv"), None).await;
    assert_eq!((good.status, good.body.as_str()), (200, "own movie"));

    for step in STEPS {
        // After the file id comes the name, which is ignored.
        let path = format!("/x/{key}/{mac}/{own}{step}{other}/a.mkv");
        let answer = send(&env, "GET", &path, None).await;
        assert!(
            answer.status == 401 || answer.body == "own movie",
            "{path}: {} {}",
            answer.status,
            answer.body
        );
        let path = format!("/x/{key}/{mac}{step}{other}/a.mkv");
        let answer = send(&env, "GET", &path, None).await;
        assert!(
            matches!(answer.status, 401 | 404),
            "{path}: {}",
            answer.status
        );
        assert!(!answer.body.contains("movie"), "{path}");
    }
    for path in [
        format!("/x//{key}/{mac}/{own}/a.mkv"),
        format!("/x/{key}//{mac}/{own}/a.mkv"),
        format!("/x/./{key}/{mac}/{own}/a.mkv"),
        format!("/x/{key}/{mac}/{other}/a.mkv"),
        format!("/x/{key}/{mac}/%ff/a.mkv"),
    ] {
        let answer = send(&env, "GET", &path, None).await;
        assert!(
            matches!(answer.status, 401 | 404),
            "{path}: {}",
            answer.status
        );
        assert!(!answer.body.contains("movie"), "{path}");
    }
}

/// `/dav/` asks for its credential first and then refuses a path with steps.
#[tokio::test]
async fn the_webdav_share_refuses_a_path_with_steps() {
    use base64::Engine as _;

    let (env, _web) = full_env().await;
    library_with_file(&env, "own.mkv", b"own movie").await;
    let (_, secret) = access_key(&env).await;
    let basic = base64::engine::general_purpose::STANDARD.encode(format!("player:{secret}"));
    let basic = format!("Basic {basic}");
    let good = send(&env, "GET", "/dav/library/Films/own.mkv", Some(&basic)).await;
    assert_eq!((good.status, good.body.as_str()), (200, "own movie"));

    for path in [
        "/dav/library/Films/../Films/own.mkv",
        "/dav/library/Films/%2e%2e/Films/own.mkv",
        "/dav/library/Films/..%2fFilms/own.mkv",
        "/dav/library%2fFilms%2fown.mkv",
        "/dav/library//Films/own.mkv",
        "/dav//library/Films/own.mkv",
        "/dav/library/./Films/own.mkv",
        "/dav/../app/",
        "/dav/%ff",
    ] {
        for method in ["GET", "PROPFIND"] {
            let anonymous = send(&env, method, path, None).await;
            assert_eq!(anonymous.status, 401, "{method} {path}");
            let answer = send(&env, method, path, Some(&basic)).await;
            assert_eq!(answer.status, 400, "{method} {path}");
            assert!(!answer.body.contains("movie"), "{method} {path}");
        }
    }
}

/// A route answers the same whether it is registered with `add` or on the
/// registrar: level, label, parameter, the 404 for a parameter that is not
/// UTF-8, and the cause of an internal failure for the request log.
#[tokio::test]
async fn both_ways_to_register_a_route_answer_the_same() {
    use axum::extract::{Path, State};

    fn answer(state: &str, id: &str) -> Result<axum::response::Response, Failure> {
        if id == "broken" {
            return Err(Failure::internal(std::io::Error::other("disk on fire")));
        }
        Ok(api::write_json(
            http::StatusCode::OK,
            &format!("{state} {id}"),
        ))
    }
    async fn extracted(
        State(state): State<&'static str>,
        Path(id): Path<String>,
    ) -> Result<axum::response::Response, Failure> {
        answer(state, &id)
    }

    let mut mux = api::Mux::new();
    add(
        &mut mux,
        "GET /api/old/{id}",
        Level::Admin,
        |request| async move {
            let id = crate::http::path_value(request.extensions(), "id").unwrap_or_default();
            api::finish(answer("shared", id))
        },
    );
    super::routes(&mut mux, "shared").add("GET /api/new/{id}", Level::Admin, extracted);
    assert_eq!(
        mux.routes_with_levels(),
        [
            ("GET /api/new/{id}".to_string(), "admin"),
            ("GET /api/old/{id}".to_string(), "admin"),
        ]
    );

    let router = mux.router();
    for (id, is_admin, status, text, cause) in [
        ("a%2Fb", None, 401, "sign in required", None),
        ("%ff", None, 401, "sign in required", None),
        (
            "%ff",
            Some(false),
            403,
            "administrator access required",
            None,
        ),
        ("%ff", Some(true), 404, "no such endpoint", None),
        ("a%2Fb", Some(true), 200, "shared a/b", None),
        (
            "broken",
            Some(true),
            500,
            "internal error",
            Some("disk on fire"),
        ),
    ] {
        for way in ["old", "new"] {
            let mut request = Request::builder()
                .uri(format!("/api/{way}/{id}"))
                .body(Body::empty())
                .expect("request");
            if let Some(is_admin) = is_admin {
                let user = identity::User {
                    is_admin,
                    ..identity::User::default()
                };
                identity::with_user(request.extensions_mut(), user);
            }
            let response = router.clone().oneshot(request).await.expect("response");
            let (parts, body) = response.into_parts();
            let body = body.collect().await.expect("body").to_bytes();
            let body = String::from_utf8_lossy(&body);
            assert_eq!(parts.status.as_u16(), status, "{way} {id}: {body}");
            assert!(body.contains(text), "{way} {id}: {body}");
            let label = parts.extensions.get::<RoutePattern>().expect("label");
            assert_eq!(*label.0, *format!("GET /api/{way}/{{id}}"));
            let got = parts.extensions.get::<api::InternalCause>();
            assert_eq!(
                got.map(ToString::to_string).as_deref(),
                cause,
                "{way} {id}: the cause for the log"
            );
        }
    }
}
