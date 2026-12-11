//! Ports of `internal/platform/api/api_test.go`.

use ::http::StatusCode;
use axum::body::Body;
use serde::Deserialize;
use serde_json::Value;

use super::*;

async fn body_bytes(response: Response) -> Vec<u8> {
    axum::body::to_bytes(response.into_body(), usize::MAX)
        .await
        .unwrap()
        .to_vec()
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
async fn error_body_carries_the_request_id() {
    // Outside a request there is no id, so the body has none.
    let response = write_error(Failure::Api(bad_request(codes::INVALID_NAME, "x")));
    let value: Value = serde_json::from_slice(&body_bytes(response).await).unwrap();
    assert!(value["error"].get("request_id").is_none(), "{value}");

    let ids = requestid::RequestId {
        id: "0123abcd".to_string(),
        client: None,
        addr: None,
    };
    for failure in [
        Failure::Api(bad_request(codes::INVALID_NAME, "x")),
        Failure::internal(std::io::Error::other("boom")),
    ] {
        let response = requestid::scope(ids.clone(), async { write_error(failure) }).await;
        let value: Value = serde_json::from_slice(&body_bytes(response).await).unwrap();
        assert_eq!(value["error"]["request_id"], "0123abcd", "{value}");
    }
}
