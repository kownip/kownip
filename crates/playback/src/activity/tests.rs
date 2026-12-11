//! The activity recorder and endpoint tests, ported from
//! `internal/playback/activity/activity_test.go` and `http_test.go`.

use std::sync::Arc;

use axum::body::Body;
use axum::extract::Request;
use serde_json::Value;
use tower::ServiceExt as _;

use super::*;
use moss_platform::api;
use moss_platform::timestamp::Timestamp;
use moss_vodengine::{Error, Id, RequestEvent};

// --- HTTP --------------------------------------------------------------

async fn get_activity(recorder: &Arc<Recorder>, query: &str) -> (u16, Value, String) {
    let mut mux = api::Mux::new();
    recorder.routes(&mut mux);
    let router = mux.router();
    let mut request = Request::builder()
        .uri(format!("/api/v1/activity{query}"))
        .body(Body::empty())
        .expect("request");
    // The route is an admin route on the real server; the package test mounts
    // it alone, so it supplies the identity the gate would have checked.
    moss_platform::identity::with_user(
        request.extensions_mut(),
        moss_platform::identity::User {
            id: "admin".to_string(),
            is_admin: true,
            ..moss_platform::identity::User::default()
        },
    );
    let response = router.oneshot(request).await.expect("response");
    let status = response.status().as_u16();
    let body = axum::body::to_bytes(response.into_body(), usize::MAX)
        .await
        .expect("body");
    let text = String::from_utf8_lossy(&body).into_owned();
    let value: Value =
        serde_json::from_str(&text).unwrap_or_else(|e| panic!("response is not JSON: {e}: {text}"));
    (status, value, text)
}

#[tokio::test]
async fn event_json_shape() {
    let now = Timestamp(1_792_756_800_123);
    let recorder = new(
        None,
        Options {
            now: Some(Arc::new(move || now)),
            ..Options::default()
        },
    );
    let hooks = recorder.hooks();
    hooks.request(RequestEvent {
        id: Id::new("file-1"),
        kind: "segment".to_string(),
        segment: 3,
        status: 206,
        bytes: 1234,
        range: true,
        duration: std::time::Duration::from_millis(5),
        ..RequestEvent::default()
    });
    hooks.load(LoadEvent {
        id: Id::new("file-1"),
        source: "parse".to_string(),
        bytes_read: 99_000,
        duration: std::time::Duration::from_millis(7),
        err: Some(Error::new("parse failed")),
        ..LoadEvent::default()
    });
    recorder.close().await;

    let (status, body, raw) = get_activity(&recorder, "").await;
    assert_eq!(status, 200, "{raw}");
    let items = body["items"].as_array().expect("items");
    assert_eq!(items.len(), 2);

    let load = &items[0];
    assert_eq!(load["type"], "load");
    assert_eq!(load["file_id"], "file-1");
    assert_eq!(load["source"], "parse");
    assert_eq!(load["duration_ms"], 7);
    assert_eq!(load["bytes_read"], 99_000);
    assert_eq!(load["error"], "parse failed");
    assert_eq!(load["time"], "2026-10-23T12:00:00.123Z");
    assert!(load.get("kind").is_none(), "load carries request fields");

    let request = &items[1];
    assert_eq!(request["type"], "request");
    assert_eq!(request["file_id"], "file-1");
    assert_eq!(request["kind"], "segment");
    assert_eq!(request["segment"], 3);
    assert_eq!(request["status"], 206);
    assert_eq!(request["bytes"], 1234);
    assert_eq!(request["range"], true);
    assert_eq!(request["duration_ms"], 5);
    assert_eq!(request["time"], "2026-10-23T12:00:00.123Z");
    assert!(
        request.get("error").is_none(),
        "a successful request carries an error"
    );
}
