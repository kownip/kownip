//! The HTTP request metrics middleware. Port of `internal/platform/metrics/http.go`.

use std::borrow::Cow;
use std::sync::Arc;

use axum::extract::Request;
use axum::extract::State;
use axum::middleware::Next;
use axum::response::Response;
use http::{Method, StatusCode};

use super::Registry;

/// Requests that no route pattern matched.
pub const UNMATCHED_ROUTE: &str = "unmatched";

/// The route pattern a request matched, as a response extension. The mux sets
/// it; the middleware labels the request with it.
///
/// The pattern is shared, not copied: the mux resolves it once at registration
/// and every request on that route holds a reference (profile P6).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RoutePattern(pub Arc<str>);

/// Records every request that `next` serves: its method, the route pattern it
/// matched, its status and its duration. It is the outermost layer.
///
/// The route label is the mux pattern, never the URL path: paths carry file ids
/// and tokens, and one series per path would grow without bound.
pub async fn track(
    State(registry): State<Arc<Registry>>,
    request: Request,
    next: Next,
) -> Response {
    let start = std::time::Instant::now();
    let method = method_label(request.method());
    registry.http_in_flight().inc();
    let in_flight = InFlightGuard(&registry);
    let response = next.run(request).await;
    drop(in_flight);

    let route: Arc<str> = response
        .extensions()
        .get::<RoutePattern>()
        .map(|p| Arc::clone(&p.0))
        .unwrap_or_else(|| Arc::from(UNMATCHED_ROUTE));
    let status = status_label(response.status());
    registry
        .http_requests()
        .with_label_values(&[method, &route, &status])
        .inc();
    registry
        .http_duration()
        .with_label_values(&[&route])
        .observe(start.elapsed().as_secs_f64());
    response
}

/// Decrements the in-flight gauge even when the inner service panics, like
/// Go's deferred bookkeeping.
struct InFlightGuard<'a>(&'a Registry);

impl Drop for InFlightGuard<'_> {
    fn drop(&mut self) {
        self.0.http_in_flight().dec();
    }
}

/// Keeps the standard methods and folds anything else into "other", since
/// clients may send any token as a method.
fn method_label(method: &Method) -> &'static str {
    match *method {
        Method::GET => "GET",
        Method::HEAD => "HEAD",
        Method::POST => "POST",
        Method::PUT => "PUT",
        Method::PATCH => "PATCH",
        Method::DELETE => "DELETE",
        Method::OPTIONS => "OPTIONS",
        _ => "other",
    }
}

/// The status label. Every status moss answers has a static label, so the
/// counter's label set costs no per-request allocation; anything else is
/// formatted once.
fn status_label(status: StatusCode) -> Cow<'static, str> {
    let label = match status {
        StatusCode::OK => "200",
        StatusCode::CREATED => "201",
        StatusCode::ACCEPTED => "202",
        StatusCode::NO_CONTENT => "204",
        StatusCode::PARTIAL_CONTENT => "206",
        StatusCode::MOVED_PERMANENTLY => "301",
        StatusCode::FOUND => "302",
        StatusCode::NOT_MODIFIED => "304",
        StatusCode::TEMPORARY_REDIRECT => "307",
        StatusCode::PERMANENT_REDIRECT => "308",
        StatusCode::BAD_REQUEST => "400",
        StatusCode::UNAUTHORIZED => "401",
        StatusCode::FORBIDDEN => "403",
        StatusCode::NOT_FOUND => "404",
        StatusCode::METHOD_NOT_ALLOWED => "405",
        StatusCode::CONFLICT => "409",
        StatusCode::IM_A_TEAPOT => "418",
        StatusCode::UNPROCESSABLE_ENTITY => "422",
        StatusCode::RANGE_NOT_SATISFIABLE => "416",
        StatusCode::PAYLOAD_TOO_LARGE => "413",
        StatusCode::TOO_MANY_REQUESTS => "429",
        StatusCode::INTERNAL_SERVER_ERROR => "500",
        StatusCode::NOT_IMPLEMENTED => "501",
        StatusCode::BAD_GATEWAY => "502",
        StatusCode::SERVICE_UNAVAILABLE => "503",
        other => return Cow::Owned(other.as_u16().to_string()),
    };
    Cow::Borrowed(label)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::http::PathParams;
    use crate::platform::api::Mux;
    use axum::body::Body;
    use axum::middleware as axum_middleware;
    use axum::routing::get;
    use axum::Router;
    use tower::ServiceExt;

    fn registry() -> Arc<Registry> {
        Arc::new(Registry::new())
    }

    async fn send(router: Router, method: &str, path: &str) -> axum::response::Response {
        let request = Request::builder()
            .method(method)
            .uri(path)
            .body(Body::empty())
            .unwrap();
        router.oneshot(request).await.unwrap()
    }

    #[tokio::test]
    async fn records_route_pattern_not_path() {
        let r = registry();
        let mut mux = Mux::new();
        mux.handle("GET /files/{id}", |params: PathParams| async move {
            params.get("id").unwrap_or_default().to_string()
        });
        let app = mux
            .router()
            .layer(axum_middleware::from_fn_with_state(r.clone(), track));

        for path in ["/files/a", "/files/b", "/files/c?token=secret", "/nope"] {
            let _ = send(app.clone(), "GET", path).await;
        }

        let out = r.render();
        for line in [
            r#"kownip_http_requests_total{method="GET",route="GET /files/{id}",code="200"} 3"#,
            r#"kownip_http_requests_total{method="GET",route="unmatched",code="404"} 1"#,
            r#"kownip_http_request_duration_seconds_count{route="GET /files/{id}"} 3"#,
            r#"kownip_http_request_duration_seconds_count{route="unmatched"} 1"#,
        ] {
            assert!(
                out.contains(&format!("{line}\n")),
                "missing {line:?} in:\n{out}"
            );
        }
        for leak in ["/files/a", "secret", "/nope"] {
            assert!(!out.contains(leak), "exposition leaks {leak:?}:\n{out}");
        }
    }

    #[tokio::test]
    async fn defaults_to_200_and_survives_head() {
        let r = registry();
        let app = Router::new()
            .fallback(|| async { "" })
            .layer(axum_middleware::from_fn_with_state(r.clone(), track));
        let response = send(app, "HEAD", "/x").await;
        assert_eq!(response.status(), 200);
        let out = r.render();
        assert!(
            out.contains(
                r#"kownip_http_requests_total{method="HEAD",route="unmatched",code="200"} 1"#
            ),
            "silent HEAD not recorded as 200:\n{out}"
        );
    }

    #[tokio::test]
    async fn folds_unknown_methods() {
        let r = registry();
        let app = Router::new()
            .fallback(|| async { (http::StatusCode::IM_A_TEAPOT, "") })
            .layer(axum_middleware::from_fn_with_state(r.clone(), track));
        let _ = send(app, "BREW", "/x").await;
        let out = r.render();
        assert!(
            out.contains(
                r#"kownip_http_requests_total{method="other",route="unmatched",code="418"} 1"#
            ),
            "unknown method not folded:\n{out}"
        );
    }

    #[tokio::test]
    async fn tracks_in_flight() {
        let r = registry();
        let during = Arc::new(std::sync::Mutex::new(String::new()));
        let during2 = during.clone();
        let r2 = r.clone();
        let app = Router::new()
            .route(
                "/x",
                get(move || {
                    let during = during2.clone();
                    let r = r2.clone();
                    async move {
                        *during.lock().unwrap() = r.render();
                        "ok"
                    }
                }),
            )
            .layer(axum_middleware::from_fn_with_state(r.clone(), track));
        let _ = send(app, "GET", "/x").await;
        assert!(
            during
                .lock()
                .unwrap()
                .contains("kownip_http_requests_in_flight 1\n"),
            "in flight during the request:\n{}",
            during.lock().unwrap()
        );
        assert!(
            r.render().contains("kownip_http_requests_in_flight 0\n"),
            "in flight after the request:\n{}",
            r.render()
        );
    }

    #[test]
    fn folds_unknown_request_methods() {
        assert_eq!(method_label(&Method::GET), "GET");
        assert_eq!(method_label(&Method::from_bytes(b"BREW").unwrap()), "other");
    }

    #[test]
    fn status_labels_are_go_status_text_numbers() {
        for code in [
            200, 201, 202, 204, 206, 301, 302, 304, 307, 308, 400, 401, 403, 404, 405, 409, 413,
            416, 418, 422, 429, 500, 501, 502, 503,
        ] {
            let status = StatusCode::from_u16(code).unwrap();
            assert_eq!(status_label(status), code.to_string(), "status {code}");
        }
        assert_eq!(
            status_label(StatusCode::from_u16(599).unwrap()),
            "599",
            "an unexpected status is still labelled with its number"
        );
    }
}
