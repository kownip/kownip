//! The Go tests of `internal/accounts/preferences`, ported.

use super::*;
use moss_platform::api::Failure;
use moss_platform::db::dbtest;

fn new_store(db: &dbtest::TestDb) -> Store {
    Store::new(db.db().clone(), None)
}

fn user() -> moss_platform::identity::User {
    moss_platform::identity::User {
        id: "u1".to_string(),
        ..moss_platform::identity::User::default()
    }
}

async fn body(response: axum::response::Response) -> (u16, serde_json::Value) {
    use http_body_util::BodyExt as _;
    let status = response.status().as_u16();
    let bytes = response
        .into_body()
        .collect()
        .await
        .expect("body")
        .to_bytes();
    let value = serde_json::from_slice(&bytes).unwrap_or(serde_json::Value::Null);
    (status, value)
}

fn code(value: &serde_json::Value) -> &str {
    value
        .get("error")
        .and_then(|e| e.get("code"))
        .and_then(|c| c.as_str())
        .unwrap_or("")
}

#[tokio::test]
async fn handler_refusals() {
    let db = dbtest::open_test_db().await;
    let handler = Handler::new(new_store(&db));
    let u1 = user();
    let big = format!(r#"{{"version":1,"pad":"{}"}}"#, "x".repeat(9 << 10));
    let cases: Vec<(&str, &str, &str, String, u16, &str)> = vec![
        (
            "unknown key on GET",
            "GET",
            "nope",
            String::new(),
            404,
            "unknown_preference",
        ),
        (
            "unknown key on PUT",
            "PUT",
            "nope",
            r#"{"value":{"version":1}}"#.to_string(),
            404,
            "unknown_preference",
        ),
        (
            "unknown key on DELETE",
            "DELETE",
            "nope",
            String::new(),
            404,
            "unknown_preference",
        ),
        (
            "missing value",
            "PUT",
            "subtitle-style",
            "{}".to_string(),
            400,
            "invalid_preference",
        ),
        (
            "value not an object",
            "PUT",
            "subtitle-style",
            r#"{"value":"hi"}"#.to_string(),
            400,
            "invalid_preference",
        ),
        (
            "value is null",
            "PUT",
            "subtitle-style",
            r#"{"value":null}"#.to_string(),
            400,
            "invalid_preference",
        ),
        (
            "no version",
            "PUT",
            "subtitle-style",
            r#"{"value":{"size":5}}"#.to_string(),
            400,
            "invalid_preference",
        ),
        (
            "version zero",
            "PUT",
            "subtitle-style",
            r#"{"value":{"version":0}}"#.to_string(),
            400,
            "invalid_preference",
        ),
        (
            "version not whole",
            "PUT",
            "subtitle-style",
            r#"{"value":{"version":1.5}}"#.to_string(),
            400,
            "invalid_preference",
        ),
        (
            "version is text",
            "PUT",
            "subtitle-style",
            r#"{"value":{"version":"1"}}"#.to_string(),
            400,
            "invalid_preference",
        ),
        (
            "too large",
            "PUT",
            "subtitle-style",
            format!(r#"{{"value":{big}}}"#),
            400,
            "invalid_preference",
        ),
        (
            "unknown field in body",
            "PUT",
            "subtitle-style",
            r#"{"value":{"version":1},"extra":1}"#.to_string(),
            400,
            "invalid_json",
        ),
        (
            "malformed JSON",
            "PUT",
            "subtitle-style",
            r#"{"value":"#.to_string(),
            400,
            "invalid_json",
        ),
    ];
    for (name, method, key, payload, want_status, want_code) in cases {
        let result = match method {
            "GET" => handler.get(&u1, key).await,
            "DELETE" => handler.delete(&u1, key).await,
            _ => handler.put(&u1, key, payload.into_bytes()).await,
        };
        let (status, value) = match result {
            Ok(response) => body(response).await,
            Err(failure) => body(failure.into_response_for_test()).await,
        };
        assert_eq!((status, code(&value)), (want_status, want_code), "{name}");
    }
    assert!(matches!(
        handler.store().get("u1", "subtitle-style").await,
        Err(Error::NotFound)
    ));
}

/// Turns a [`Failure`] into the response a handler would have sent, so the
/// tests read status and body the same way for both outcomes.
trait IntoResponseForTest {
    fn into_response_for_test(self) -> axum::response::Response;
}

impl IntoResponseForTest for Failure {
    fn into_response_for_test(self) -> axum::response::Response {
        moss_platform::api::finish(Err(self))
    }
}
