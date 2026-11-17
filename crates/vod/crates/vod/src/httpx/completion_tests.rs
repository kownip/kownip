//! The request-hook completion contract: `serve` builds the event, and the
//! transport's write result decides when `OnRequest` fires and what the request
//! line says.
//!
//! Go's `ServeHTTP` reports after `writeResponse`:
//!
//! * a success body reports `(status, n, nil)` or `(status, n, writeErr)`, so
//!   the hook's `bytes` is what the transport accepted and a failed write is
//!   Warn with the write error;
//! * `http.Error`'s write result is discarded, so a 4xx/5xx event keeps its
//!   status, intended byte count and typed error whatever the transport did;
//! * HEAD, 304 and 204 write no body (`WriteHeader` reports nothing), so their
//!   event has `bytes` 0 and no write error;
//! * a request cancelled before any response is written has status 0 and no
//!   request line.
//!
//! The port used to fire the hook inside `serve`, before the body was written,
//! with the intended length and the handler's duration. These tests pin the
//! completion step that replaced it.
use super::*;
use crate::error::Error;
use crate::transcode::log::Logger;
use std::sync::{Arc, Mutex};

#[derive(Clone, Default)]
struct Capture {
    lines: Arc<Mutex<Vec<(String, String)>>>,
}

impl Capture {
    fn logger(&self) -> Logger {
        let sink = self.lines.clone();
        Logger::new(Arc::new(move |level: &str, message: &str| {
            sink.lock()
                .unwrap()
                .push((level.to_string(), message.to_string()));
        }))
    }
    fn lines(&self) -> Vec<(String, String)> {
        self.lines.lock().unwrap().clone()
    }
}

fn engine_with(capture: &Capture, events: Arc<Mutex<Vec<RequestEvent>>>) -> Arc<Engine> {
    let corpus = std::env::var_os("VOD_TEST_CORPUS").expect("VOD_TEST_CORPUS");
    let mut engine = Engine::new(
        Arc::new(crate::source::DirSource::new(
            corpus.to_string_lossy().into_owned(),
        )),
        4000,
    )
    .unwrap();
    engine.set_logger(capture.logger());
    engine.set_on_request(Arc::new(move |event| {
        events.lock().unwrap().push(event.clone());
    }));
    Arc::new(engine)
}

fn get(engine: &Arc<Engine>, method: &str, path: &str) -> Request {
    let _ = engine;
    Request {
        method: method.into(),
        path: path.into(),
        ..Default::default()
    }
}

#[test]
fn on_request_fires_once_when_the_transport_completes() {
    if std::env::var_os("VOD_TEST_CORPUS").is_none() {
        return;
    }
    let capture = Capture::default();
    let events = Arc::new(Mutex::new(Vec::new()));
    let engine = engine_with(&capture, events.clone());
    let request = get(&engine, "GET", "/hls/avc_aac.mp4/master.m3u8");

    let (response, completion) = engine.serve(&request);
    assert_eq!(response.status, 200);
    assert!(
        events.lock().unwrap().is_empty(),
        "serve fired the hook before the body was written"
    );
    assert!(capture.lines().is_empty(), "serve wrote a line");

    completion.unwrap().complete();
    {
        let events = events.lock().unwrap();
        assert_eq!(events.len(), 1, "one hook event per served request");
        let event = &events[0];
        assert_eq!(
            (event.status, event.bytes),
            (200, response.body.len() as i64),
            "a whole write reports the body bytes"
        );
        assert!(event.err.is_none());
        assert!(event.duration > std::time::Duration::ZERO);
    }
    let lines = capture.lines();
    assert_eq!(lines.len(), 1, "{lines:?}");
    assert_eq!(lines[0].0, "DEBUG");
    assert!(lines[0].1.contains("status=200"), "{}", lines[0].1);
    assert!(
        lines[0]
            .1
            .contains(&format!("bytes={}", response.body.len())),
        "{}",
        lines[0].1
    );

    // Dropping a completion without a write result is an aborted request: the
    // hook still fires exactly once, with no status and no request line.
    let (_response, completion) = engine.serve(&request);
    drop(completion);
    let events = events.lock().unwrap();
    assert_eq!(events.len(), 2, "the dropped completion must still fire");
    let event = &events[1];
    assert_eq!((event.status, event.bytes), (0, 0));
    let error = event
        .err
        .as_ref()
        .expect("an aborted event carries an error");
    assert!(error.is(&ERR_COMPLETION_DROPPED), "{error}");
    assert_eq!(capture.lines().len(), 1, "status 0 writes no line");
}

#[test]
fn partial_and_failed_writes_report_the_transport_result() {
    if std::env::var_os("VOD_TEST_CORPUS").is_none() {
        return;
    }
    let capture = Capture::default();
    let events = Arc::new(Mutex::new(Vec::new()));
    let engine = engine_with(&capture, events.clone());
    let mut request = get(&engine, "GET", "/hls/avc_aac.mp4/seg-1-v1-a1.ts");
    request.headers.insert("range", "bytes=0-99");

    let (response, completion) = engine.serve(&request);
    assert_eq!((response.status, response.body.len()), (206, 100));
    completion
        .unwrap()
        .complete_with(WriteOutcome::failed(10, Error::new("write: broken pipe")));
    {
        let events = events.lock().unwrap();
        let event = &events[0];
        assert_eq!(
            (event.status, event.bytes),
            (206, 10),
            "Go reports the partial n"
        );
        assert_eq!(
            event.err.as_ref().map(Error::message),
            Some("write: broken pipe")
        );
    }
    let lines = capture.lines();
    assert_eq!(lines.len(), 1, "{lines:?}");
    assert_eq!(lines[0].0, "WARN");
    assert!(lines[0].1.contains("bytes=10"), "{}", lines[0].1);
    assert!(
        lines[0].1.contains("err=\"write: broken pipe\""),
        "{}",
        lines[0].1
    );

    // A client that went away before the response: Go's status-0 event, which
    // writes no line.
    let (_response, completion) = engine.serve(&request);
    completion
        .unwrap()
        .complete_with(WriteOutcome::cancelled(Error::new("context canceled")));
    let events = events.lock().unwrap();
    let event = &events[1];
    assert_eq!((event.status, event.bytes), (0, 0));
    assert_eq!(
        event.err.as_ref().map(Error::message),
        Some("context canceled")
    );
    assert_eq!(capture.lines().len(), 1, "status 0 writes no line");
}

#[test]
fn head_and_bodiless_responses_ignore_the_write_result() {
    if std::env::var_os("VOD_TEST_CORPUS").is_none() {
        return;
    }
    let capture = Capture::default();
    let events = Arc::new(Mutex::new(Vec::new()));
    let engine = engine_with(&capture, events.clone());

    // HEAD: Go's writeResponse returns (200, 0, nil) after WriteHeader; a
    // failed head write is invisible to it, so the event has no error.
    let (response, completion) =
        engine.serve(&get(&engine, "HEAD", "/hls/avc_aac.mp4/master.m3u8"));
    assert!(response.body.is_empty());
    completion
        .unwrap()
        .complete_with(WriteOutcome::failed(0, Error::new("write: broken pipe")));
    {
        let events = events.lock().unwrap();
        let event = &events[0];
        assert_eq!((event.status, event.bytes), (200, 0));
        assert!(
            event.err.is_none(),
            "a bodiless response has no write result: {:?}",
            event.err
        );
    }
    let lines = capture.lines();
    assert_eq!(lines.len(), 1, "{lines:?}");
    assert_eq!(lines[0].0, "DEBUG");
    assert!(lines[0].1.contains("bytes=0"), "{}", lines[0].1);

    // 304: conditional hit, no body.
    let mut request = get(&engine, "GET", "/hls/avc_aac.mp4/master.m3u8");
    request.headers.insert("if-none-match", "*");
    let (response, completion) = engine.serve(&request);
    assert_eq!(response.status, 304);
    completion.unwrap().complete();
    let events = events.lock().unwrap();
    let event = &events[1];
    assert_eq!((event.status, event.bytes), (304, 0));
    assert!(event.err.is_none());
    let lines = capture.lines();
    assert_eq!(lines.len(), 2, "{lines:?}");
    assert_eq!(lines[1].0, "DEBUG");
}

#[test]
fn error_pages_keep_go_fields_whatever_the_write_did() {
    if std::env::var_os("VOD_TEST_CORPUS").is_none() {
        return;
    }
    let capture = Capture::default();
    let events = Arc::new(Mutex::new(Vec::new()));
    let engine = engine_with(&capture, events.clone());

    // Go's writeError ignores http.Error's write result and emits
    // `(code, len(err.Error())+1, handlerErr)`, so a failed write does not turn
    // a 404 into a Warn or replace the typed error.
    let request = get(&engine, "GET", "/hls/no-such.mp4/master.m3u8");
    let (response, completion) = engine.serve(&request);
    assert_eq!(response.status, 404);
    let intended = response.body.len() as i64;
    completion
        .unwrap()
        .complete_with(WriteOutcome::failed(1, Error::new("write: broken pipe")));
    {
        let events = events.lock().unwrap();
        let event = &events[0];
        assert_eq!((event.status, event.bytes), (404, intended));
        let error = event.err.as_ref().expect("the handler error survives");
        assert!(
            error.is(&crate::source::ERR_NOT_FOUND),
            "event error = {error}"
        );
    }
    let lines = capture.lines();
    assert_eq!(lines.len(), 1, "{lines:?}");
    assert_eq!(lines[0].0, "INFO");
    assert!(
        lines[0].1.contains("err=\"failed to open"),
        "{}",
        lines[0].1
    );

    // The 416 page is the other error shape: status 416, the whole 197-byte
    // page, and the typed range error.
    let mut request = get(&engine, "GET", "/hls/avc_aac.mp4/master.m3u8");
    request.headers.insert("range", "bytes=999999999-");
    let (response, completion) = engine.serve(&request);
    assert_eq!(response.status, 416);
    completion.unwrap().complete_with(WriteOutcome::written(0));
    let events = events.lock().unwrap();
    let event = &events[1];
    assert_eq!((event.status, event.bytes), (416, 197));
    assert_eq!(
        event.err.as_ref().map(Error::message),
        Some("requested range not satisfiable")
    );
    let lines = capture.lines();
    assert_eq!(lines.len(), 2, "{lines:?}");
    assert_eq!(lines[1].0, "INFO");
}

#[test]
fn duration_covers_the_write() {
    if std::env::var_os("VOD_TEST_CORPUS").is_none() {
        return;
    }
    let capture = Capture::default();
    let events = Arc::new(Mutex::new(Vec::new()));
    let engine = engine_with(&capture, events.clone());
    let request = get(&engine, "GET", "/hls/avc_aac.mp4/master.m3u8");
    let (_response, completion) = engine.serve(&request);
    std::thread::sleep(std::time::Duration::from_millis(40));
    completion.unwrap().complete();
    let events = events.lock().unwrap();
    assert!(
        events[0].duration >= std::time::Duration::from_millis(40),
        "duration = {:?}, want the write time included",
        events[0].duration
    );
}

#[test]
fn a_route_that_never_parsed_logs_without_firing_the_hook() {
    let capture = Capture::default();
    let events = Arc::new(Mutex::new(Vec::new()));
    let mut engine = Engine::new(
        Arc::new(crate::source::DirSource::new("/nonexistent".to_string())),
        4000,
    )
    .unwrap();
    engine.set_logger(capture.logger());
    let sink = events.clone();
    engine.set_on_request(Arc::new(move |event| {
        sink.lock().unwrap().push(event.clone());
    }));
    let engine = Arc::new(engine);
    // No descriptor matches, so ParseRoute fails before an item exists. Go
    // writes the line but never fires OnRequest for it.
    let response = engine.handle_request(&Request {
        method: "GET".into(),
        path: "/dash/a.mp4/bad.xyz".into(),
        ..Default::default()
    });
    assert_eq!(response.status, 400);
    assert!(
        events.lock().unwrap().is_empty(),
        "Go fires no hook event for a route that never parsed"
    );
    let lines = capture.lines();
    assert_eq!(lines.len(), 1, "{lines:?}");
    assert_eq!(lines[0].0, "INFO");
    assert!(lines[0].1.contains("status=400"), "{}", lines[0].1);
    // Go's parse-failure path never fills in the event's Bytes: logRequest is
    // called directly with a zero RequestEvent (server.go:157-168).
    assert!(
        lines[0].1.contains("bytes=0"),
        "a parse failure reports 0 bytes: {}",
        lines[0].1
    );
}

#[test]
fn a_dropped_completion_never_invents_a_success() {
    if std::env::var_os("VOD_TEST_CORPUS").is_none() {
        return;
    }
    let capture = Capture::default();
    let events = Arc::new(Mutex::new(Vec::new()));
    let engine = engine_with(&capture, events.clone());

    // An error page that carries a handler error keeps its fields when the
    // transport never reports a write: unlike a success, Go's error path never
    // looked at the write either, so the line must still go out.
    let (response, completion) = engine.serve(&get(&engine, "GET", "/hls/no-such.mp4/master.m3u8"));
    assert_eq!(response.status, 404);
    let intended = response.body.len() as i64;
    drop(completion);
    {
        let events = events.lock().unwrap();
        assert_eq!(events.len(), 1, "one event per served request");
        let event = &events[0];
        assert_eq!((event.status, event.bytes), (404, intended));
        assert!(
            event.err.is_some(),
            "a dropped completion must not replace the handler error"
        );
    }
    let lines = capture.lines();
    assert_eq!(lines.len(), 1, "{lines:?}");
    assert_eq!(lines[0].0, "INFO");
    assert!(lines[0].1.contains("status=404"), "{}", lines[0].1);

    // A route that never parsed has a completion but no hook event; dropping it
    // still writes the one line Go writes on that path.
    let response = engine.handle_request(&Request {
        method: "GET".into(),
        path: "/dash/a.mp4/bad.xyz".into(),
        ..Default::default()
    });
    assert_eq!(response.status, 400);
    assert_eq!(events.lock().unwrap().len(), 1, "no hook for a route error");
    let lines = capture.lines();
    assert_eq!(lines.len(), 2, "{lines:?}");
    assert!(lines[1].1.contains("status=400"), "{}", lines[1].1);
    assert!(
        lines[1].1.contains("bytes=0"),
        "a parse failure reports 0 bytes: {}",
        lines[1].1
    );
}

#[test]
fn a_cancelled_segment_reports_no_media_window() {
    if std::env::var_os("VOD_TEST_CORPUS").is_none() {
        return;
    }
    let capture = Capture::default();
    let events = Arc::new(Mutex::new(Vec::new()));
    let engine = engine_with(&capture, events.clone());
    let (response, completion) =
        engine.serve(&get(&engine, "GET", "/hls/avc_aac.mp4/seg-1-v1-a1.ts"));
    assert_eq!(response.status, 200);
    // The engine knew the window the segment covered, but a request that wrote
    // nothing reports none: Go's status-0 event is emitted with no response.
    assert!(completion.is_some());
    completion
        .unwrap()
        .complete_with(WriteOutcome::cancelled(Error::new("context canceled")));
    let events = events.lock().unwrap();
    let event = &events[0];
    assert_eq!((event.status, event.bytes), (0, 0));
    assert_eq!(
        (event.start_ms, event.end_ms),
        (0, 0),
        "a cancelled request covers no media time"
    );
    assert_eq!(
        event.err.as_ref().map(Error::message),
        Some("context canceled")
    );
    assert!(capture.lines().is_empty(), "status 0 writes no line");
}

#[test]
fn requests_net_http_answers_get_no_completion() {
    let capture = Capture::default();
    let events = Arc::new(Mutex::new(Vec::new()));
    let mut engine = Engine::new(
        Arc::new(crate::source::DirSource::new("/nonexistent".to_string())),
        4000,
    )
    .unwrap();
    engine.set_logger(capture.logger());
    let sink = events.clone();
    engine.set_on_request(Arc::new(move |event| {
        sink.lock().unwrap().push(event.clone());
    }));
    let engine = Arc::new(engine);
    let mut preflight = Request {
        method: "OPTIONS".into(),
        path: "/hls/a.mp4/master.m3u8".into(),
        ..Default::default()
    };
    preflight
        .headers
        .insert("origin", b"https://example.test".to_vec());
    preflight
        .headers
        .insert("access-control-request-method", b"GET".to_vec());
    for request in [
        preflight,
        Request {
            method: "POST".into(),
            path: "/hls/a.mp4/master.m3u8".into(),
            ..Default::default()
        },
        Request {
            method: "GET".into(),
            path: "/hls/%zz/master.m3u8".into(),
            ..Default::default()
        },
    ] {
        let (response, completion) = engine.serve(&request);
        assert!(
            completion.is_none(),
            "{} {} is answered before the route parser",
            request.method,
            request.path
        );
        assert!(response.status >= 200, "{}", request.path);
    }
    assert!(events.lock().unwrap().is_empty(), "no hook without an item");
    assert!(
        capture.lines().is_empty(),
        "Go writes no line on those paths"
    );
}

#[test]
fn handle_request_completes_as_a_whole_write() {
    if std::env::var_os("VOD_TEST_CORPUS").is_none() {
        return;
    }
    let capture = Capture::default();
    let events = Arc::new(Mutex::new(Vec::new()));
    let engine = engine_with(&capture, events.clone());
    let response = engine.handle_request(&get(&engine, "GET", "/hls/avc_aac.mp4/master.m3u8"));
    let events = events.lock().unwrap();
    assert_eq!(events.len(), 1);
    assert_eq!(events[0].bytes, response.body.len() as i64);
    assert_eq!(capture.lines().len(), 1);
}
