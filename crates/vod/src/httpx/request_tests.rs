//! What `handle_request` reports: one `OnRequest` event and one request line
//! per request.
use super::*;
use crate::transcode::log::Logger;
use std::sync::{Arc, Mutex};

type Events = Arc<Mutex<Vec<RequestEvent>>>;
type Lines = Arc<Mutex<Vec<(String, String)>>>;

fn engine_over(root: &str) -> (Arc<Engine>, Events, Lines) {
    let source = Arc::new(crate::source::DirSource::new(root.to_string()));
    let mut engine = Engine::new(source, 4000).unwrap();
    let (events, lines) = (Events::default(), Lines::default());
    let sink = lines.clone();
    engine.set_logger(Logger::new(Arc::new(move |level: &str, line: &str| {
        sink.lock().unwrap().push((level.into(), line.into()));
    })));
    let sink = events.clone();
    engine.set_on_request(Arc::new(move |event| {
        sink.lock().unwrap().push(event.clone());
    }));
    (Arc::new(engine), events, lines)
}

fn request(method: &str, path: &str, headers: &[(&str, &str)]) -> Request {
    Request {
        method: method.into(),
        path: path.into(),
        headers: headers.iter().copied().collect(),
        ..Default::default()
    }
}

#[test]
fn each_answer_reports_its_status_bytes_and_error() {
    let Ok(corpus) = std::env::var("VOD_TEST_CORPUS") else {
        return;
    };
    const MASTER: &str = "/hls/avc_aac.mp4/master.m3u8";
    const MISSING: &str = "/hls/no-such.mp4/master.m3u8";
    let (engine, events, lines) = engine_over(&corpus);
    let master = engine
        .handle_request(&request("GET", MASTER, &[]))
        .body
        .len() as i64;
    let missing = engine
        .handle_request(&request("GET", MISSING, &[]))
        .body
        .len() as i64;
    assert!(master > 0 && missing > 0);

    for (method, path, header, status, bytes, level, error) in [
        ("GET", MASTER, None, 200, master, "DEBUG", None),
        ("HEAD", MASTER, None, 200, 0, "DEBUG", None),
        (
            "GET",
            MASTER,
            Some(("if-none-match", "*")),
            304,
            0,
            "DEBUG",
            None,
        ),
        (
            "GET",
            MISSING,
            None,
            404,
            missing,
            "INFO",
            Some("failed to open"),
        ),
        // A HEAD of an error page reports the page that GET would get.
        (
            "HEAD",
            MISSING,
            None,
            404,
            missing,
            "INFO",
            Some("failed to open"),
        ),
        (
            "GET",
            MASTER,
            Some(("range", "bytes=999999999-")),
            416,
            197,
            "INFO",
            Some("requested range not satisfiable"),
        ),
    ] {
        events.lock().unwrap().clear();
        lines.lock().unwrap().clear();
        let name = format!("{method} {path} {header:?}");
        let response = engine.handle_request(&request(method, path, header.as_slice()));
        assert_eq!(response.status, status, "{name}");

        let events = events.lock().unwrap();
        assert_eq!(events.len(), 1, "{name}: {events:?}");
        assert_eq!(
            (events[0].status, events[0].bytes),
            (status, bytes),
            "{name}"
        );
        assert_eq!(events[0].kind, "master", "{name}");
        let message = events[0].err.as_ref().map(|error| error.message());
        assert_eq!(message.is_some(), error.is_some(), "{name}: {message:?}");
        assert!(message
            .unwrap_or_default()
            .contains(error.unwrap_or_default()));

        let lines = lines.lock().unwrap();
        assert_eq!(lines.len(), 1, "{name}: {lines:?}");
        assert_eq!(lines[0].0, level, "{name}");
        let want = format!("status={status} bytes={bytes} ");
        assert!(lines[0].1.contains(&want), "{name}: {}", lines[0].1);
    }
}

#[test]
fn a_route_that_does_not_parse_has_a_line_and_no_event() {
    let (engine, events, lines) = engine_over("/nonexistent");
    let response = engine.handle_request(&request("GET", "/dash/a.mp4/bad.xyz", &[]));
    assert_eq!(response.status, 400);
    assert!(events.lock().unwrap().is_empty());
    let lines = lines.lock().unwrap();
    assert_eq!(lines.len(), 1, "{lines:?}");
    assert_eq!(lines[0].0, "INFO");
    assert!(lines[0].1.contains("status=400 bytes=0 "), "{}", lines[0].1);
}

#[test]
fn a_request_for_no_item_has_neither() {
    let (engine, events, lines) = engine_over("/nonexistent");
    const PATH: &str = "/hls/a.mp4/master.m3u8";
    let preflight = [
        ("origin", "https://example.test"),
        ("access-control-request-method", "GET"),
    ];
    for (request, status) in [
        (request("OPTIONS", PATH, &preflight), 204),
        (request("POST", PATH, &[]), 405),
        (request("GET", "/hls/%zz/master.m3u8", &[]), 400),
    ] {
        assert_eq!(engine.handle_request(&request).status, status);
    }
    assert!(events.lock().unwrap().is_empty());
    assert!(lines.lock().unwrap().is_empty());
}

#[test]
fn a_request_line_carries_no_secret() {
    let (engine, _, lines) = engine_over("/nonexistent");
    let mut request = request(
        "GET",
        "/hls/nope.mp4/master.m3u8",
        &[("authorization", "Bearer super-secret")],
    );
    request.query = b"token=super-secret".to_vec();
    assert_eq!(engine.handle_request(&request).status, 404);
    let lines = lines.lock().unwrap();
    assert_eq!(lines.len(), 1, "{lines:?}");
    assert!(lines[0].1.contains("id=nope.mp4"), "{}", lines[0].1);
    for secret in ["super-secret", "uthorization", "token="] {
        assert!(!lines[0].1.contains(secret), "{}", lines[0].1);
    }
}
