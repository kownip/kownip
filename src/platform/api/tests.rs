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
            failure: Failure::Api(not_found("library", "x", format!("no library {:?}", "x"))),
            want_status: StatusCode::NOT_FOUND,
            want_code: "not_found",
            want_message: "no library \"x\"",
        },
        Case {
            name: "bad request",
            failure: Failure::Api(bad_request(ErrorCode::InvalidName, "name is empty")),
            want_status: StatusCode::BAD_REQUEST,
            want_code: "invalid_name",
            want_message: "name is empty",
        },
        Case {
            name: "conflict",
            failure: Failure::Api(conflict(ErrorCode::AlreadyRunning, "busy")),
            want_status: StatusCode::CONFLICT,
            want_code: "already_running",
            want_message: "busy",
        },
        // Go wraps an *Error in errors.Join and errors.As unwraps it; in Rust
        // the wrapping is the Failure::Api variant itself.
        Case {
            name: "wrapped api error",
            failure: Failure::Api(not_found("library", "x", "gone")),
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
            .map(|cause| cause.to_string());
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
    }
}

/// A value that does not encode is a 500, never the handler's own status.
#[tokio::test]
async fn a_value_that_does_not_encode_is_an_internal_error() {
    let no_string_key = std::collections::BTreeMap::from([((1, 2), 3)]);
    let request = Request::builder().body(Body::empty()).unwrap();
    for response in [
        write_json(StatusCode::CREATED, &no_string_key),
        finish(write_conditional_json(&request, &no_string_key)),
    ] {
        assert_eq!(response.status(), StatusCode::INTERNAL_SERVER_ERROR);
        let cause = response.extensions().get::<InternalCause>().expect("cause");
        assert!(format!("{cause:?}").contains("api: encode response"));
        let (code, _, _) = decode_error_body(&body_bytes(response).await);
        assert_eq!(code, "internal");
    }
}

#[tokio::test]
async fn write_error_details() {
    let details = serde_json::json!({"job": "abc"});
    let response = write_error(Failure::Api(
        conflict(ErrorCode::AlreadyRunning, "busy").with_details(details),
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
    assert_eq!(body_bytes(response).await, b"{\"n\":1}");

    // Failure.
    let response = finish(Err(Failure::Api(not_found("library", "x", "nope"))));
    assert_eq!(response.status(), StatusCode::NOT_FOUND);
    let (code, _, _) = decode_error_body(&body_bytes(response).await);
    assert_eq!(code, "not_found");
}

#[derive(Debug, Deserialize)]
struct NameBody {
    name: String,
}

fn post(body: impl Into<Body>) -> Request {
    post_as(Some("application/json"), body)
}

fn post_as(content_type: Option<&str>, body: impl Into<Body>) -> Request {
    let mut builder = Request::builder().method("POST").uri("/");
    if let Some(content_type) = content_type {
        builder = builder.header(http::header::CONTENT_TYPE, content_type);
    }
    builder.body(body.into()).unwrap()
}

#[tokio::test]
async fn a_body_not_sent_as_json_is_415() {
    let body = r#"{"name":"x"}"#;
    for json in [
        "application/json",
        "application/json; charset=utf-8",
        "Application/JSON",
        "application/merge-patch+json",
    ] {
        let got = decode_json::<NameBody>(post_as(Some(json), body)).await;
        assert_eq!(got.expect(json).name, "x");
    }
    for other in [
        None,
        Some("application/x-www-form-urlencoded"),
        Some("text/plain"),
        Some("multipart/form-data; boundary=x"),
        Some("application/jsonx"),
        Some("text/json"),
    ] {
        let got = decode_json::<NameBody>(post_as(other, body)).await;
        assert!(
            matches!(&got, Err(Failure::Api(e)) if e.code == "unsupported_media_type"
                && e.status == StatusCode::UNSUPPORTED_MEDIA_TYPE),
            "{other:?}"
        );
        let got = decode_optional_json::<Option<NameBody>>(post_as(other, body)).await;
        assert!(
            matches!(&got, Err(Failure::Api(e)) if e.code == "unsupported_media_type"),
            "{other:?}"
        );
    }
    // No body to misread: the optional decoder takes it without a type.
    let got = decode_optional_json::<Option<NameBody>>(post_as(None, "")).await;
    assert!(got.expect("no body").is_none());
}

#[tokio::test]
async fn an_optional_body_is_missing_or_right() {
    for blank in ["", " \n"] {
        let got = decode_optional_json::<Option<NameBody>>(post(blank)).await;
        assert!(got.expect("no body").is_none());
    }
    let got = decode_optional_json::<Option<NameBody>>(post(r#"{"name":"x"}"#)).await;
    assert_eq!(got.expect("decoded").expect("a body").name, "x");
    // A body that is there and wrong is not ignored.
    let got = decode_optional_json::<Option<NameBody>>(post("{")).await;
    assert!(matches!(got, Err(Failure::Api(e)) if e.code == "invalid_json"));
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

#[test]
fn validation_details_shape() {
    let error = Invalid::new("limit", Expected::Integer, Got::OutOfRange)
        .range(1, 200)
        .error(ErrorCode::InvalidLimit, "limit must be between 1 and 200");
    assert_eq!(error.status, StatusCode::BAD_REQUEST);
    let details: Value = serde_json::from_str(error.details.as_ref().unwrap().get()).unwrap();
    // Keys in this order, and no value echoed back.
    assert_eq!(
        error.details.as_ref().unwrap().get(),
        r#"{"field":"limit","expected":"integer","got_kind":"out_of_range","min":1,"max":200}"#
    );
    assert_eq!(details["field"], "limit");

    let error = Invalid::new("kind", Expected::OneOf, Got::Unknown)
        .allowed(["movie", "series"])
        .error(ErrorCode::InvalidKind, "kind must be movie or series");
    assert_eq!(
        error.details.as_ref().unwrap().get(),
        r#"{"field":"kind","expected":"one_of","got_kind":"unknown","allowed":["movie","series"]}"#
    );

    // A long field name (a client's unknown key) is cut.
    let long = "k".repeat(500);
    let error =
        Invalid::new(long, Expected::Object, Got::Unknown).error(ErrorCode::InvalidJson, "x");
    let details: Value = serde_json::from_str(error.details.as_ref().unwrap().get()).unwrap();
    assert_eq!(details["field"].as_str().unwrap().chars().count(), 64);

    assert_eq!(Got::of_integer("0"), Got::OutOfRange);
    assert_eq!(Got::of_integer("-3"), Got::OutOfRange);
    assert_eq!(Got::of_integer("x"), Got::NotANumber);
    assert_eq!(Got::of_integer(""), Got::NotANumber);

    let details: Value =
        serde_json::from_str(invalid_cursor().details.as_ref().unwrap().get()).unwrap();
    assert_eq!(
        details,
        serde_json::json!({"field": "cursor", "expected": "cursor", "got_kind": "malformed"})
    );
}

#[tokio::test]
async fn json_errors_name_the_field() {
    let details = |failure: Failure| -> Value {
        let Failure::Api(error) = failure else {
            panic!("not an API error: {failure}");
        };
        serde_json::from_str(error.details.expect("details").get()).unwrap()
    };
    let Err(failure) = decode_json::<NameBody>(post(r#"{"name":"x","nmae":"y"}"#)).await else {
        panic!("decoded an unknown field");
    };
    assert_eq!(
        details(failure),
        serde_json::json!({"field": "nmae", "expected": "object", "got_kind": "unknown"})
    );
    // The bad value is not echoed back.
    let Err(failure) = decode_json::<NameBody>(post(r#"{"name": 12345}"#)).await else {
        panic!("decoded a number as a name");
    };
    let got = details(failure);
    assert_eq!(
        got,
        serde_json::json!({"field": "body", "expected": "object", "got_kind": "malformed"})
    );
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

#[test]
fn error_codes_are_unique_slugs() {
    let mut seen = std::collections::HashSet::new();
    for code in ErrorCode::ALL {
        let slug = code.as_str();
        assert!(seen.insert(slug), "{slug} is registered twice");
        assert!(
            !slug.is_empty() && slug.bytes().all(|b| b.is_ascii_lowercase() || b == b'_'),
            "{slug} is not a lowercase slug"
        );
        assert!(
            code.status().is_client_error() || code.status().is_server_error(),
            "{slug} has a non-error status"
        );
        assert!(!code.meaning().is_empty(), "{slug} has no meaning");
    }
}

#[tokio::test]
async fn not_found_names_the_resource() {
    let response = write_error(Failure::Api(not_found(
        "library",
        "abc",
        "library not found",
    )));
    assert_eq!(response.status(), StatusCode::NOT_FOUND);
    let (code, message, details) = decode_error_body(&body_bytes(response).await);
    assert_eq!(code, "not_found");
    assert_eq!(message, "library not found");
    assert_eq!(
        details,
        Some(serde_json::json!({"resource": "library", "id": "abc"}))
    );

    let response = write_error(Failure::Api(no_endpoint()));
    let (code, _, details) = decode_error_body(&body_bytes(response).await);
    assert_eq!(code, "not_found");
    assert_eq!(details, Some(serde_json::json!({"resource": "endpoint"})));
}

#[tokio::test]
async fn error_body_carries_the_request_id() {
    // Outside a request there is no id, so the body has none.
    let response = write_error(Failure::Api(bad_request(ErrorCode::InvalidName, "x")));
    let value: Value = serde_json::from_slice(&body_bytes(response).await).unwrap();
    assert!(value["error"].get("request_id").is_none(), "{value}");

    let ids = requestid::RequestId {
        id: "0123abcd".to_string(),
        client: None,
        addr: None,
    };
    for failure in [
        Failure::Api(bad_request(ErrorCode::InvalidName, "x")),
        Failure::internal(std::io::Error::other("boom")),
    ] {
        let response = requestid::scope(ids.clone(), async { write_error(failure) }).await;
        let value: Value = serde_json::from_slice(&body_bytes(response).await).unwrap();
        assert_eq!(value["error"]["request_id"], "0123abcd", "{value}");
    }
}

#[test]
fn internal_cause_keeps_the_error_chain() {
    #[derive(Debug, ThisError)]
    #[error("open library")]
    struct Outer(#[source] Middle);
    #[derive(Debug, ThisError)]
    #[error("read config: {0}")]
    struct Middle(#[source] std::io::Error);

    let error = Outer(Middle(std::io::Error::other("disk gone")));
    let cause = InternalCause::of(&error);
    assert_eq!(
        cause.chain,
        vec!["open library", "read config: disk gone", "disk gone"]
    );
    // The leaf repeats in the text above it, so it is printed once.
    assert_eq!(cause.to_string(), "open library: read config: disk gone");
}

#[test]
fn request_ids_are_hex_and_time_ordered() {
    let a = requestid::new_id();
    std::thread::sleep(std::time::Duration::from_millis(2));
    let b = requestid::new_id();
    for id in [&a, &b] {
        assert_eq!(id.len(), 32, "{id}");
        assert!(id.bytes().all(|c| c.is_ascii_hexdigit()), "{id}");
    }
    assert!(a[..12] < b[..12], "{a} then {b}");
    assert_ne!(a, b);
}

/// The spec's `ErrorCode` schema as the registry generates it.
fn error_code_schema() -> String {
    let mut out = String::new();
    out.push_str(SPEC_BEGIN);
    out.push('\n');
    out.push_str("    ErrorCode:\n");
    out.push_str("      type: string\n");
    out.push_str("      description: |\n");
    out.push_str("        Every `error.code` the server sends, with the status it comes with.\n");
    out.push_str("        Generated from `src/platform/api/codes.rs`.\n\n");
    for code in ErrorCode::ALL {
        out.push_str(&format!(
            "        - `{}` ({}): {}\n",
            code.as_str(),
            code.status().as_u16(),
            code.meaning()
        ));
    }
    out.push_str("      enum:\n");
    for code in ErrorCode::ALL {
        out.push_str(&format!("        - {}\n", code.as_str()));
    }
    out.push_str(SPEC_END);
    out
}

const SPEC_BEGIN: &str =
    "    # BEGIN generated ErrorCode: run `UPDATE_SPEC=1 cargo test spec_error_codes`";
const SPEC_END: &str = "    # END generated ErrorCode";

/// The spec's `ErrorCode` enum is generated from the registry. Run with
/// `UPDATE_SPEC=1` to rewrite it after a registry change.
#[test]
fn spec_error_codes_match_the_registry() {
    let path = concat!(env!("CARGO_MANIFEST_DIR"), "/api/openapi.yaml");
    let text = std::fs::read_to_string(path).expect("read the spec");
    let start = text
        .find(SPEC_BEGIN)
        .expect("the spec has no generated ErrorCode block");
    let end = text[start..]
        .find(SPEC_END)
        .map(|i| start + i + SPEC_END.len())
        .expect("the generated ErrorCode block has no end");
    let want = error_code_schema();
    if text[start..end] != want {
        if std::env::var_os("UPDATE_SPEC").is_some() {
            let updated = format!("{}{}{}", &text[..start], want, &text[end..]);
            std::fs::write(path, updated).expect("write the spec");
            return;
        }
        panic!(
            "api/openapi.yaml ErrorCode differs from the registry; run \
             `UPDATE_SPEC=1 cargo test spec_error_codes` and review the diff"
        );
    }

    // The parsed spec agrees too, and `Error.code` uses the enum.
    let spec: serde_yaml::Value = serde_yaml::from_str(&text).expect("parse the spec");
    let schemas = &spec["components"]["schemas"];
    let listed: Vec<&str> = schemas["ErrorCode"]["enum"]
        .as_sequence()
        .expect("ErrorCode.enum")
        .iter()
        .map(|v| v.as_str().expect("a string code"))
        .collect();
    let registry: Vec<&str> = ErrorCode::ALL.iter().map(|c| c.as_str()).collect();
    assert_eq!(listed, registry);
    assert_eq!(
        schemas["Error"]["properties"]["error"]["properties"]["code"]["$ref"].as_str(),
        Some("#/components/schemas/ErrorCode")
    );
}
