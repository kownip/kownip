//! The Go tests of `internal/accounts/preferences`, ported.

use super::*;
use crate::platform::api::Failure;
use crate::platform::db::dbtest;

const STYLE: &str = r#"{"version":1,"preset":"cinema","size":5,"overrides":{"font":"serif"}}"#;

fn new_store(db: &dbtest::TestDb) -> Store {
    Store::new(db.db().clone(), None)
}

fn user() -> crate::platform::identity::User {
    crate::platform::identity::User {
        id: "u1".to_string(),
        ..crate::platform::identity::User::default()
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
async fn store_round_trip() {
    let db = dbtest::open_test_db().await;
    let store = new_store(&db);
    assert!(matches!(
        store.get("u1", "subtitle-style").await,
        Err(Error::NotFound)
    ));
    store.put("u1", "subtitle-style", STYLE).await.expect("put");
    let got = store.get("u1", "subtitle-style").await.expect("get");
    assert_eq!(got.value, STYLE);
    assert!(got.updated_at.since_ms(got.updated_at) == 0);
    // Put replaces; another user is unaffected.
    store
        .put("u1", "subtitle-style", r#"{"version":2}"#)
        .await
        .expect("replace");
    assert_eq!(
        store.get("u1", "subtitle-style").await.expect("get").value,
        r#"{"version":2}"#
    );
    assert!(matches!(
        store.get("u2", "subtitle-style").await,
        Err(Error::NotFound)
    ));
    store.delete("u1", "subtitle-style").await.expect("delete");
    store
        .delete("u1", "subtitle-style")
        .await
        .expect("delete again");
    assert!(matches!(
        store.get("u1", "subtitle-style").await,
        Err(Error::NotFound)
    ));
}

#[tokio::test]
async fn handler_save_read_clear() {
    let db = dbtest::open_test_db().await;
    let handler = Handler::new(new_store(&db));
    let u1 = user();
    let (status, value) = body(
        handler
            .get(&u1, "subtitle-style")
            .await
            .expect_err("missing")
            .into_response_for_test(),
    )
    .await;
    assert_eq!((status, code(&value)), (404, "no_preference"));

    let put = r#"{"value": {"version": 1, "preset": "cinema", "size": 5, "overrides": {"font": "serif"}}}"#;
    let (status, value) = body(
        handler
            .put(&u1, "subtitle-style", put.as_bytes().to_vec())
            .await
            .expect("put"),
    )
    .await;
    assert_eq!(status, 200);
    assert_eq!(value["key"], "subtitle-style");
    assert_eq!(value["value"]["preset"], "cinema");
    assert_eq!(value["value"]["version"], 1);
    assert!(value["updated_at"].is_string());
    // The value is written compacted, in its original key order.
    let stored = handler
        .store()
        .get("u1", "subtitle-style")
        .await
        .expect("get");
    assert_eq!(
        stored.value,
        r#"{"version":1,"preset":"cinema","size":5,"overrides":{"font":"serif"}}"#
    );

    let (status, value) = body(handler.get(&u1, "subtitle-style").await.expect("get")).await;
    assert_eq!(status, 200);
    assert_eq!(value["value"]["preset"], "cinema");

    let u2 = crate::platform::identity::User {
        id: "u2".to_string(),
        ..crate::platform::identity::User::default()
    };
    assert!(handler.get(&u2, "subtitle-style").await.is_err());

    let response = handler.delete(&u1, "subtitle-style").await.expect("delete");
    assert_eq!(response.status().as_u16(), 204);
    assert_eq!(
        handler
            .delete(&u1, "subtitle-style")
            .await
            .expect("delete again")
            .status()
            .as_u16(),
        204
    );
    assert!(handler.get(&u1, "subtitle-style").await.is_err());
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

#[tokio::test]
async fn handler_appearance() {
    let db = dbtest::open_test_db().await;
    let handler = Handler::new(new_store(&db));
    let u1 = user();
    let (status, value) = body(
        handler
            .put(
                &u1,
                "appearance",
                br#"{"value": {"version": 1, "scheme": "ocean"}}"#.to_vec(),
            )
            .await
            .expect("put"),
    )
    .await;
    assert_eq!((status, value["key"].as_str()), (200, Some("appearance")));
    let (_, value) = body(handler.get(&u1, "appearance").await.expect("get")).await;
    assert_eq!(value["value"]["scheme"], "ocean");
    // The registry name is an alias for the key.
    let (status, value) = body(
        handler
            .get(&u1, "user.settings.appearance.scheme")
            .await
            .expect("get by name"),
    )
    .await;
    assert_eq!((status, value["key"].as_str()), (200, Some("appearance")));
}

#[tokio::test]
async fn handler_playback_document() {
    let db = dbtest::open_test_db().await;
    let handler = Handler::new(new_store(&db));
    let u1 = user();
    let doc = r#"{"value": {"version": 1, "audio": {"language": "ja"}, "subtitles": {"mode": "foreign_only", "language": "en"}, "autoplay_next_episode": true, "some_client_field": [1, 2]}}"#;
    let (status, _) = body(
        handler
            .put(&u1, "playback", doc.as_bytes().to_vec())
            .await
            .expect("put playback"),
    )
    .await;
    assert_eq!(status, 200);
    let (_, value) = body(handler.get(&u1, "playback").await.expect("get")).await;
    assert_eq!(value["value"]["autoplay_next_episode"], true);
    assert!(value["value"]["some_client_field"].is_array());
    let (status, value) = body(
        handler
            .get(&u1, "user.settings.playback.autoplay_next_episode")
            .await
            .expect("alias"),
    )
    .await;
    assert_eq!((status, value["key"].as_str()), (200, Some("playback")));
    let big = format!(
        r#"{{"value":{{"version":1,"pad":"{}"}}}}"#,
        "x".repeat(8 << 10)
    );
    let (status, value) = body(match handler.put(&u1, "playback", big.into_bytes()).await {
        Ok(response) => response,
        Err(failure) => failure.into_response_for_test(),
    })
    .await;
    assert_eq!((status, code(&value)), (400, "invalid_preference"));
    handler.delete(&u1, "playback").await.expect("delete");
}

#[test]
fn registry_lists_autoplay() {
    let found = REGISTRY.iter().any(|s| {
        s.name == "user.settings.playback.autoplay_next_episode"
            && s.key == keys::PLAYBACK
            && s.page == "playback"
            && s.label == "Play next episode automatically"
    });
    assert!(found);
}

#[tokio::test]
async fn item_subtitle_preferences_are_per_user_and_item() {
    let db = dbtest::open_test_db().await;
    let handler = Handler::new(new_store(&db));
    let u1 = user();
    let u2 = crate::platform::identity::User {
        id: "u2".to_string(),
        ..crate::platform::identity::User::default()
    };
    let (status, _) = body(
        handler
            .put(
                &u1,
                "item-subtitle-episode-1",
                br#"{"value":{"version":1,"pick":{"track":3},"fileId":"file-1"}}"#.to_vec(),
            )
            .await
            .expect("put"),
    )
    .await;
    assert_eq!(status, 200);
    let (status, value) = body(
        handler
            .get(&u1, "item-subtitle-episode-1")
            .await
            .expect("get"),
    )
    .await;
    assert_eq!(status, 200);
    assert_eq!(value["value"]["fileId"], "file-1");
    assert!(handler.get(&u2, "item-subtitle-episode-1").await.is_err());
    assert!(handler.get(&u1, "item-subtitle-episode-2").await.is_err());
    let (status, value) = body(
        match handler
            .put(
                &u1,
                "item-subtitle-",
                br#"{"value":{"version":1}}"#.to_vec(),
            )
            .await
        {
            Ok(response) => response,
            Err(failure) => failure.into_response_for_test(),
        },
    )
    .await;
    assert_eq!((status, code(&value)), (404, "unknown_preference"));
}

/// Turns a [`Failure`] into the response a handler would have sent, so the
/// tests read status and body the same way for both outcomes.
trait IntoResponseForTest {
    fn into_response_for_test(self) -> axum::response::Response;
}

impl IntoResponseForTest for Failure {
    fn into_response_for_test(self) -> axum::response::Response {
        crate::platform::api::finish(Err(self))
    }
}
