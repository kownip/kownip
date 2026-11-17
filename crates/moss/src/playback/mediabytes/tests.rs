//! The media byte counter tests, ported from
//! `internal/playback/mediabytes/mediabytes_test.go`.
//!
//! Go wrapped an `http.ResponseWriter`; axum has no writer to wrap, so the port
//! wraps the response body. The four Go tests that assert writer interfaces
//! (`ReadFrom` delegation twice, `Flush`, `Unwrap`) have no counterpart; they are
//! listed in `docs/rust-port-notes.md`.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

use axum::body::Body;
use axum::response::Response;
use http::StatusCode;

use super::*;

async fn collect(response: Response) -> Vec<u8> {
    axum::body::to_bytes(response.into_body(), usize::MAX)
        .await
        .expect("body")
        .to_vec()
}

#[tokio::test]
async fn wrap_counts_bytes_written() {
    for (name, body) in [("body", "0123456789"), ("zero length", "")] {
        let counter = Counter::new(None);
        let response = Response::new(Body::from(body));
        let got = collect(counter.wrap(None, response)).await;
        assert_eq!(counter.total(), body.len() as u64, "{name}");
        assert_eq!(got, body.as_bytes(), "{name}");
    }
}

#[tokio::test]
async fn wrap_counts_partial_writes() {
    let counter = Counter::new(None);
    let chunks: Vec<Result<&'static str, std::io::Error>> = vec![Ok("abc"), Ok(""), Ok("defgh")];
    let stream = futures_util::stream::iter(chunks);
    let response = Response::new(Body::from_stream(stream));
    let got = collect(counter.wrap(None, response)).await;
    assert_eq!(counter.total(), 8);
    assert_eq!(got, b"abcdefgh");
}

#[tokio::test]
async fn wrap_counts_range_response() {
    const CONTENT: &str = "0123456789";
    let counter = Counter::new(None);
    // The 206 body holds only the ranged bytes, as Go's ServeContent wrote.
    let mut response = Response::new(Body::from(&CONTENT[2..6]));
    *response.status_mut() = StatusCode::PARTIAL_CONTENT;
    let got = collect(counter.wrap(None, response)).await;
    assert_eq!(got, b"2345");
    assert_eq!(counter.total(), 4, "the ranged bytes only");
}

#[tokio::test]
async fn wrap_body_is_byte_exact() {
    let counter = Counter::new(None);
    let mut data = Vec::new();
    for _ in 0..100 {
        data.extend_from_slice(&[1, 2, 3]);
    }
    let response = Response::new(Body::from(data.clone()));
    let got = collect(counter.wrap(None, response)).await;
    assert_eq!(got, data, "body changed through the wrapper");
}

#[test]
fn add_and_total() {
    let mirrored = Arc::new(AtomicU64::new(0));
    let seen = Arc::clone(&mirrored);
    let counter = Counter::new(Some(Arc::new(move |n| {
        seen.fetch_add(n, Ordering::Relaxed);
    })));
    counter.add(7);
    counter.add(0);
    counter.add(3);
    assert_eq!(counter.total(), 10);
    assert_eq!(mirrored.load(Ordering::Relaxed), 10);
}

#[tokio::test]
async fn wrap_reports_bytes_to_request_sink() {
    let counter = Counter::new(None);
    let sunk = Arc::new(AtomicU64::new(0));
    let seen = Arc::clone(&sunk);
    let sink = Sink(Arc::new(move |n| {
        seen.fetch_add(n, Ordering::Relaxed);
    }));

    let response = Response::new(Body::from("hello world"));
    let got = collect(counter.wrap(Some(sink), response)).await;
    assert_eq!(got, b"hello world");
    assert_eq!(sunk.load(Ordering::Relaxed), 11);
    assert_eq!(counter.total(), 11);
}

#[tokio::test]
async fn wrap_without_sink_still_counts() {
    let counter = Counter::new(None);
    let response = Response::new(Body::from("abc"));
    let got = collect(counter.wrap(None, response)).await;
    assert_eq!(got, b"abc");
    assert_eq!(counter.total(), 3);
}

/// The counter is process-wide and shared by every response.
#[tokio::test]
async fn one_counter_totals_every_response() {
    let counter = Counter::new(None);
    for _ in 0..3 {
        let response = Response::new(Body::from("abcd"));
        let _ = collect(counter.wrap(None, response)).await;
    }
    assert_eq!(counter.total(), 12);
}
