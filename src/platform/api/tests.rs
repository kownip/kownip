//! Ports of `internal/platform/api/api_test.go`.

use ::http::{header, StatusCode};
use axum::body::Body;
use serde::Deserialize;
use serde_json::Value;
use tower::ServiceExt as _;

use super::*;

fn decode_error_body(body: &[u8]) -> (String, String, Option<Value>) {
    let value: Value = serde_json::from_slice(body).expect("error body is not JSON");
    let error = &value["error"];
    (
        error["code"].as_str().unwrap_or_default().to_string(),
        error["message"].as_str().unwrap_or_default().to_string(),
        error.get("details").cloned(),
    )
}

async fn body_bytes(response: Response) -> Vec<u8> {
    axum::body::to_bytes(response.into_body(), usize::MAX)
        .await
        .unwrap()
        .to_vec()
}

/// Runs `f` with a tracing subscriber that captures formatted events.
#[tokio::test]
async fn writes_the_error_body() {
    struct Case {
        name: &'static str,
        failure: Failure,
        want_status: StatusCode,
        want_code: &'static str,
        want_message: &'static str,
    }
    let cases = vec![
        Case {
            name: "not found",
            failure: Failure::Api(not_found(format!("no library {:?}", "x"))),
            want_status: StatusCode::NOT_FOUND,
            want_code: "not_found",
            want_message: "no library \"x\"",
        },
        Case {
            name: "bad request",
            failure: Failure::Api(bad_request("invalid_name", "name is empty")),
            want_status: StatusCode::BAD_REQUEST,
            want_code: "invalid_name",
            want_message: "name is empty",
        },
        Case {
            name: "conflict",
            failure: Failure::Api(conflict("already_running", "busy")),
            want_status: StatusCode::CONFLICT,
            want_code: "already_running",
            want_message: "busy",
        },
        // Go wraps an *Error in errors.Join and errors.As unwraps it; in Rust
        // the wrapping is the Failure::Api variant itself.
        Case {
            name: "wrapped api error",
            failure: Failure::Api(not_found("gone")),
            want_status: StatusCode::NOT_FOUND,
            want_code: "not_found",
            want_message: "gone",
        },
        Case {
            name: "unknown error hides details",
            failure: Failure::internal(std::io::Error::other("pq: password=hunter2")),
            want_status: StatusCode::INTERNAL_SERVER_ERROR,
            want_code: "internal",
            want_message: "internal error",
        },
    ];
    for case in cases {
        let response = write_error(case.failure);
        // The cause rides on the response for the server's request log; Go's
        // `api.WriteError` logged it there instead.
        let internal_cause = response
            .extensions()
            .get::<InternalCause>()
            .map(|cause| cause.0.clone());
        assert_eq!(response.status(), case.want_status, "{}", case.name);
        assert_eq!(
            response.headers().get(header::CONTENT_TYPE).unwrap(),
            "application/json",
            "{}",
            case.name
        );
        let body = body_bytes(response).await;
        let (code, message, _) = decode_error_body(&body);
        assert_eq!(code, case.want_code, "{}", case.name);
        assert_eq!(message, case.want_message, "{}", case.name);
        let text = String::from_utf8(body).unwrap();
        if case.want_status == StatusCode::INTERNAL_SERVER_ERROR {
            assert!(!text.contains("hunter2"), "an internal error leaked");
            assert_eq!(
                internal_cause.as_deref(),
                Some("pq: password=hunter2"),
                "the internal error is not reported to the log"
            );
        }
        // Go's Encoder.Encode ends the body with a newline.
        assert!(text.ends_with("}\n"), "{}: body {text:?}", case.name);
    }
}

#[tokio::test]
async fn write_error_details() {
    let details = serde_json::json!({"job": "abc"});
    let response = write_error(Failure::Api(
        conflict("already_running", "busy").with_details(details),
    ));
    let (_, _, got) = decode_error_body(&body_bytes(response).await);
    assert_eq!(got, Some(serde_json::json!({"job": "abc"})));
}

#[tokio::test]
async fn finish_adapts_handler_results() {
    // Success.
    let response = finish(Ok(write_json(
        StatusCode::CREATED,
        &serde_json::json!({"n": 1}),
    )));
    assert_eq!(response.status(), StatusCode::CREATED);
    assert_eq!(body_bytes(response).await, b"{\"n\":1}\n");

    // Failure.
    let response = finish(Err(Failure::Api(not_found("nope"))));
    assert_eq!(response.status(), StatusCode::NOT_FOUND);
    let (code, _, _) = decode_error_body(&body_bytes(response).await);
    assert_eq!(code, "not_found");
}

#[derive(Debug, Deserialize)]
struct NameBody {
    name: String,
}

fn post(body: impl Into<Body>) -> Request {
    Request::builder()
        .method("POST")
        .uri("/")
        .body(body.into())
        .unwrap()
}

#[tokio::test]
async fn decodes_json_bodies() {
    struct Case {
        name: &'static str,
        body: String,
        want_name: &'static str,
        want_status: Option<StatusCode>,
        want_code: &'static str,
    }
    let cases = vec![
        Case {
            name: "valid",
            body: r#"{"name":"x"}"#.to_string(),
            want_name: "x",
            want_status: None,
            want_code: "",
        },
        Case {
            name: "unknown field",
            body: r#"{"name":"x","nmae":"y"}"#.to_string(),
            want_name: "",
            want_status: Some(StatusCode::BAD_REQUEST),
            want_code: "invalid_json",
        },
        Case {
            name: "not json",
            body: "name=x".to_string(),
            want_name: "",
            want_status: Some(StatusCode::BAD_REQUEST),
            want_code: "invalid_json",
        },
        Case {
            name: "empty body",
            body: String::new(),
            want_name: "",
            want_status: Some(StatusCode::BAD_REQUEST),
            want_code: "invalid_json",
        },
        Case {
            name: "two values",
            body: r#"{"name":"x"}{"name":"y"}"#.to_string(),
            want_name: "",
            want_status: Some(StatusCode::BAD_REQUEST),
            want_code: "invalid_json",
        },
        Case {
            name: "trailing junk",
            body: r#"{"name":"x"} extra"#.to_string(),
            want_name: "",
            want_status: Some(StatusCode::BAD_REQUEST),
            want_code: "invalid_json",
        },
        Case {
            name: "too large",
            body: format!(r#"{{"name":"{}"}}"#, "a".repeat(MAX_BODY_BYTES)),
            want_name: "",
            want_status: Some(StatusCode::PAYLOAD_TOO_LARGE),
            want_code: "body_too_large",
        },
    ];
    for case in cases {
        let result = decode_json::<NameBody>(post(case.body.clone())).await;
        match (result, case.want_status) {
            (Ok(got), None) => assert_eq!(got.name, case.want_name, "{}", case.name),
            (Ok(_), Some(_)) => panic!("{}: decoded an invalid body", case.name),
            (Err(Failure::Api(error)), Some(status)) => {
                assert_eq!(error.status, status, "{}", case.name);
                assert_eq!(error.code, case.want_code, "{}", case.name);
            }
            (Err(other), _) => panic!("{}: unexpected failure {other}", case.name),
        }
    }
}

#[tokio::test]
async fn mux_routes_are_sorted_and_serve() {
    let mut m = Mux::new();
    m.handle("POST /b", || async { "" })
        .handle("GET /a", || async { "" })
        .handle("GET /b/{id}", || async { "" });
    assert_eq!(m.routes(), vec!["GET /a", "GET /b/{id}", "POST /b"]);

    let response = m
        .router()
        .oneshot(Request::builder().uri("/a").body(Body::empty()).unwrap())
        .await
        .unwrap();
    assert_eq!(response.status(), 200);
}
