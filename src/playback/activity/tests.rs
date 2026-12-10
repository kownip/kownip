//! The activity recorder and endpoint tests, ported from
//! `internal/playback/activity/activity_test.go` and `http_test.go`.

use std::sync::{Arc, Mutex};

use axum::body::Body;
use axum::extract::Request;
use serde_json::Value;
use tower::ServiceExt as _;

use super::*;
use crate::vodengine::{Error, Id, RequestEvent, TranscodeSpec};
use moss_platform::api;
use moss_platform::timestamp::Timestamp;

fn at(seconds: i64) -> Timestamp {
    Timestamp(seconds * 1000)
}

/// A clock the test advances by hand, so the log interval needs no sleeping.
#[derive(Clone)]
struct FakeClock(Arc<Mutex<Timestamp>>);

impl FakeClock {
    fn new(start: Timestamp) -> FakeClock {
        FakeClock(Arc::new(Mutex::new(start)))
    }

    fn clock(&self) -> Arc<dyn Fn() -> Timestamp + Send + Sync> {
        let handle = Arc::clone(&self.0);
        Arc::new(move || *handle.lock().expect("clock"))
    }

    fn add(&self, seconds: i64) {
        let mut now = self.0.lock().expect("clock");
        *now = Timestamp(now.0 + seconds * 1000);
    }
}

/// A log destination that keeps every line.
#[derive(Default)]
struct Capture {
    lines: Mutex<Vec<String>>,
}

impl Capture {
    fn new() -> Arc<Capture> {
        Arc::new(Capture::default())
    }

    fn log(self: &Arc<Self>) -> Arc<dyn Log> {
        Arc::clone(self) as Arc<dyn Log>
    }

    fn text(&self) -> String {
        self.lines.lock().expect("capture").join("\n")
    }

    fn count(&self, needle: &str) -> usize {
        self.text().matches(needle).count()
    }
}

impl Log for Capture {
    fn info(&self, message: &str, fields: &[(&str, i64)]) {
        let mut line = String::from(message);
        for (key, value) in fields {
            line.push(' ');
            line.push_str(key);
            line.push('=');
            line.push_str(&value.to_string());
        }
        self.lines.lock().expect("capture").push(line);
    }
}

fn request_event(id: &str, kind: &str, status: i64) -> RequestEvent {
    RequestEvent {
        id: Id::new(id),
        kind: kind.to_string(),
        status: status as u16,
        ..RequestEvent::default()
    }
}

#[tokio::test]
async fn hooks_never_block_on_a_full_queue() {
    // No consumer: the queue fills and stays full, so every later hook must
    // take the drop path instead of waiting.
    let recorder = new_recorder(None, Options::default());
    let recorder = Arc::new(recorder);
    let hooks = recorder.hooks();
    for _ in 0..QUEUE_SIZE {
        hooks.request(request_event("file", "segment", 200));
    }
    assert_eq!(recorder.dropped(), 0, "dropped before the queue was full");
    for _ in 0..5 {
        hooks.load(LoadEvent {
            id: Id::new("file"),
            source: "index".to_string(),
            ..LoadEvent::default()
        });
    }
    assert_eq!(
        recorder.dropped(),
        5,
        "dropped after five hooks on a full queue"
    );
}

#[tokio::test]
async fn ring_keeps_the_newest_events() {
    let now = at(1_793_020_800);
    let recorder = new(
        None,
        Options {
            now: Some(Arc::new(move || now)),
            ..Options::default()
        },
    );
    let hooks = recorder.hooks();
    const EXTRA: usize = 44;
    for i in 0..RING_SIZE + EXTRA {
        hooks.request(request_event(&format!("file-{i}"), "segment", 200));
    }
    // Close drains what the hooks already queued, so the ring is complete.
    recorder.close().await;

    let (items, dropped) = recorder.snapshot(RING_SIZE);
    assert_eq!(dropped, 0);
    assert_eq!(items.len(), RING_SIZE);
    for (i, event) in items.iter().enumerate() {
        let want = format!("file-{}", RING_SIZE + EXTRA - 1 - i);
        assert_eq!(event.file_id, want, "items[{i}] (newest first)");
    }

    let (items, _) = recorder.snapshot(3);
    assert_eq!(items.len(), 3);
    assert_eq!(items[0].file_id, format!("file-{}", RING_SIZE + EXTRA - 1));
}

#[tokio::test]
async fn close_is_idempotent_and_late_hooks_are_safe() {
    let recorder = new(None, Options::default());
    recorder.close().await;
    recorder.close().await;

    let hooks = recorder.hooks();
    let finished = Arc::new(Mutex::new(false));
    let done = Arc::clone(&finished);
    let (sender, receiver) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        for _ in 0..1000 {
            hooks.request(request_event("file", "segment", 200));
            hooks.load(LoadEvent {
                id: Id::new("file"),
                source: "parse".to_string(),
                ..LoadEvent::default()
            });
        }
        *done.lock().expect("flag") = true;
        let _ = sender.send(());
    });
    receiver
        .recv_timeout(std::time::Duration::from_secs(5))
        .expect("hooks blocked after close");
    // Events after close are dropped silently, not counted as queue drops.
    assert_eq!(recorder.dropped(), 0);
}

#[tokio::test]
async fn log_line_is_rate_limited() {
    let capture = Capture::new();
    let clock = FakeClock::new(at(1_792_987_200));
    let recorder = Arc::new(new_recorder(
        Some(capture.log()),
        Options {
            log_interval: Duration(10 * 1_000_000_000),
            now: Some(clock.clock()),
        },
    ));

    recorder.record(Event {
        event_type: "request".to_string(),
        status: 200,
        bytes: 100,
        ..Event::default()
    });
    assert_eq!(capture.text(), "", "logged before the first interval");

    clock.add(11);
    recorder.record(Event {
        event_type: "request".to_string(),
        status: 500,
        bytes: 50,
        error: "boom".to_string(),
        ..Event::default()
    });
    recorder.record(Event {
        event_type: "load".to_string(),
        source: "index".to_string(),
        ..Event::default()
    });
    assert_eq!(capture.count("playback activity"), 1);
    for want in [
        "requests=2",
        "bytes=150",
        "errors=1",
        "loads=0",
        "dropped=0",
    ] {
        assert!(capture.text().contains(want), "summary lacks {want}");
    }

    // Still inside the interval: no second line.
    clock.add(9);
    recorder.record(Event {
        event_type: "load".to_string(),
        source: "index".to_string(),
        ..Event::default()
    });
    assert_eq!(capture.count("playback activity"), 1);

    // At the interval boundary a new line summarizes only what happened since
    // the previous one: the load recorded at 11s plus the two after it.
    clock.add(1);
    recorder.record(Event {
        event_type: "load".to_string(),
        source: "parse".to_string(),
        ..Event::default()
    });
    assert_eq!(capture.count("playback activity"), 2);
    assert!(capture.text().contains("loads=3"));
    assert!(capture.text().contains("requests=0"));
}

#[tokio::test]
async fn log_line_stays_quiet_when_idle() {
    let capture = Capture::new();
    let clock = FakeClock::new(at(1_792_987_200));
    let recorder = new(
        Some(capture.log()),
        Options {
            log_interval: Duration(1_000_000_000),
            now: Some(clock.clock()),
        },
    );
    clock.add(3600);
    assert_eq!(capture.text(), "", "an idle recorder logged");
    recorder.close().await;
}

#[tokio::test]
async fn dropped_counts_are_reported() {
    // No consumer, so the queue stays full and the overflow is deterministic.
    let recorder = Arc::new(new_recorder(None, Options::default()));
    let hooks = recorder.hooks();
    for _ in 0..QUEUE_SIZE + 7 {
        hooks.request(request_event("file", "segment", 200));
    }
    assert_eq!(recorder.dropped(), 7);
    let (_, dropped) = recorder.snapshot(50);
    assert_eq!(dropped, 7);
}

#[tokio::test]
async fn errors_are_flattened() {
    let recorder = Arc::new(new_recorder(None, Options::default()));
    let hooks = recorder.hooks();
    hooks.request(RequestEvent {
        id: Id::new("f"),
        kind: "segment".to_string(),
        status: 500,
        err: Some(Error::new("write failed")),
        ..RequestEvent::default()
    });
    hooks.load(LoadEvent {
        id: Id::new("f"),
        source: "parse".to_string(),
        err: Some(Error::new("parse failed")),
        ..LoadEvent::default()
    });
    hooks.request(request_event("f", "segment", 200));

    // Nothing drains a manually built recorder; read the queued events
    // directly to check the conversion.
    let mut receiver = recorder
        .rx
        .lock()
        .expect("lock")
        .take()
        .expect("test receiver");
    let mut got = Vec::new();
    while got.len() < 3 {
        got.push(receiver.try_recv().expect("queued event"));
    }
    assert_eq!(got[0].error, "write failed");
    assert_eq!(got[1].error, "parse failed");
    assert_eq!(got[2].error, "");
}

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
async fn empty_activity_is_an_array() {
    let recorder = new(None, Options::default());
    let (status, body, raw) = get_activity(&recorder, "").await;
    recorder.close().await;
    assert_eq!(status, 200);
    assert!(body["items"].is_array());
    assert_eq!(body["items"].as_array().map(Vec::len), Some(0));
    assert!(raw.contains("\"items\":[]"), "empty items is not []: {raw}");
    assert_eq!(body["dropped"], 0);
}

#[tokio::test]
async fn activity_limits() {
    let recorder = new(None, Options::default());
    let hooks = recorder.hooks();
    for i in 0..60 {
        hooks.request(request_event(&format!("file-{i}"), "segment", 200));
    }
    recorder.close().await;

    for (query, want) in [
        ("", 50),
        ("?limit=1", 1),
        ("?limit=5", 5),
        ("?limit=256", 60),
    ] {
        let (status, body, raw) = get_activity(&recorder, query).await;
        assert_eq!(status, 200, "{query} {raw}");
        let items = body["items"].as_array().expect("items");
        assert_eq!(items.len(), want, "{query}");
        assert_eq!(items[0]["file_id"], "file-59", "{query}");
    }

    for (query, code) in [
        ("?limit=0", "invalid_limit"),
        ("?limit=-1", "invalid_limit"),
        ("?limit=257", "invalid_limit"),
        ("?limit=abc", "invalid_limit"),
        ("?limit=%zz", "invalid_query_string"),
    ] {
        let (status, body, raw) = get_activity(&recorder, query).await;
        assert_eq!(status, 400, "{query} {raw}");
        assert_eq!(body["error"]["code"], code, "{query}");
    }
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

#[tokio::test]
async fn transcode_event_shape() {
    let now = Timestamp(1_792_756_800_123);
    let recorder = new(
        None,
        Options {
            now: Some(Arc::new(move || now)),
            ..Options::default()
        },
    );
    let hooks = recorder.hooks();
    hooks.transcode(TranscodeEvent {
        kind: "start".to_string(),
        id: Id::new("file-1"),
        stream: "9f3a".to_string(),
        run_id: 7,
        spec: TranscodeSpec {
            video_codec: "h264".to_string(),
            max_height: 720,
            max_bitrate_bps: 4_000_000,
            burn_subtitle: 0,
        },
        start_segment: 1,
        segments: 3,
        reason: "idle".to_string(),
        duration: std::time::Duration::from_millis(8),
        running: 2,
        ..TranscodeEvent::default()
    });
    recorder.close().await;

    let (status, body, raw) = get_activity(&recorder, "").await;
    assert_eq!(status, 200, "{raw}");
    let items = body["items"].as_array().expect("items");
    assert_eq!(items.len(), 1);
    let event = &items[0];
    for (key, value) in [
        ("type", Value::from("transcode")),
        ("file_id", Value::from("file-1")),
        ("transcode_kind", Value::from("start")),
        ("stream", Value::from("9f3a")),
        ("run_id", Value::from(7)),
        ("reason", Value::from("idle")),
        ("start_segment", Value::from(1)),
        ("segments", Value::from(3)),
        ("running", Value::from(2)),
        ("codec", Value::from("h264")),
        ("max_height", Value::from(720)),
        ("max_bitrate_bps", Value::from(4_000_000)),
        ("duration_ms", Value::from(8)),
        ("time", Value::from("2026-10-23T12:00:00.123Z")),
    ] {
        assert_eq!(event[key], value, "event[{key:?}]");
    }
    assert!(
        event.get("kind").is_none(),
        "a transcode carries request kind"
    );
}
