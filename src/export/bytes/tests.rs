//! The byte server: ranges, names, validators, markers and unavailable
//! sources.

use std::pin::Pin;
use std::sync::Arc;

use axum::body::Body;
use axum::extract::Request;
use axum::response::Response;
use http::{header, Method, StatusCode};
use http_body_util::BodyExt as _;

use super::*;
use crate::catalog::VideoFile;
use moss_platform::timestamp::Timestamp;
use moss_vodengine::storage::local::testing::CursorOpener;
use moss_vodengine::storage::stream::{Marker, OpenError, Opener, Stream, Unavailable};

#[test]
fn ranges_parse() {
    assert_eq!(parse_range("bytes=0-99", 1000), RangeAsk::Part(0, 100));
    assert_eq!(parse_range("bytes=900-", 1000), RangeAsk::Part(900, 1000));
    assert_eq!(parse_range("bytes=-100", 1000), RangeAsk::Part(900, 1000));
    assert_eq!(parse_range("bytes=-5000", 1000), RangeAsk::Part(0, 1000));
    assert_eq!(
        parse_range("bytes=990-5000", 1000),
        RangeAsk::Part(990, 1000)
    );
    assert_eq!(parse_range("bytes=1000-", 1000), RangeAsk::Unsatisfiable);
    assert_eq!(parse_range("bytes=-0", 1000), RangeAsk::Unsatisfiable);
    assert_eq!(parse_range("bytes=0-1,5-9", 1000), RangeAsk::Whole);
    assert_eq!(parse_range("bytes=9-1", 1000), RangeAsk::Whole);
    assert_eq!(parse_range("items=0-1", 1000), RangeAsk::Whole);
    assert_eq!(parse_range("bytes=x-1", 1000), RangeAsk::Whole);
}

#[test]
fn disposition_escapes_the_name() {
    assert_eq!(
        content_disposition(Disposition::Attachment, "Amélie \"2001\".mkv"),
        "attachment; filename=\"Am_lie _2001_.mkv\"; filename*=UTF-8''Am%C3%A9lie%20%222001%22.mkv"
    );
    assert_eq!(
        content_disposition(Disposition::Inline, "Heat.mp4"),
        "inline; filename=\"Heat.mp4\"; filename*=UTF-8''Heat.mp4"
    );
}

#[test]
fn content_type_follows_the_extension() {
    assert_eq!(content_type("Heat.MKV"), "video/x-matroska");
    assert_eq!(content_type("Heat.mp4"), "video/mp4");
    assert_eq!(content_type("Heat.webm"), "video/webm");
    assert_eq!(content_type("Heat.m2ts"), "video/mp2t");
    assert_eq!(content_type("Heat"), "application/octet-stream");
}

/// A catalog file `rel` holding `bytes` in a fresh library root.
struct Disk {
    root: tempfile::TempDir,
    file: VideoFile,
}

impl Disk {
    fn new(rel: &str, bytes: &[u8]) -> Disk {
        let root = tempfile::tempdir().expect("root");
        std::fs::write(root.path().join(rel), bytes).expect("write");
        let file = VideoFile {
            id: "f1".to_string(),
            library_id: "l1".to_string(),
            rel_path: rel.to_string(),
            size: bytes.len() as i64,
            // 2025-01-02 03:04:05.678 UTC.
            mtime: Timestamp(1_735_787_045_678),
            version: VERSION.to_string(),
            ..VideoFile::default()
        };
        Disk { root, file }
    }

    fn root(&self) -> &str {
        self.root.path().to_str().expect("utf-8 root")
    }

    async fn get(&self, headers: &[(header::HeaderName, &str)]) -> Response {
        self.call(Method::GET, headers, Disposition::Inline, None)
            .await
    }

    async fn call(
        &self,
        method: Method,
        headers: &[(header::HeaderName, &str)],
        disposition: Disposition,
        opener: Option<Arc<dyn Opener>>,
    ) -> Response {
        let mut request = Request::builder().method(method).uri("/x/k/m/f1/Heat.mkv");
        for (name, value) in headers {
            request = request.header(name, *value);
        }
        let request = request.body(Body::empty()).expect("request");
        serve(&self.file, self.root(), disposition, opener, request).await
    }
}

fn header_of(response: &Response, name: header::HeaderName) -> &str {
    response
        .headers()
        .get(name)
        .and_then(|v| v.to_str().ok())
        .unwrap_or_default()
}

async fn body_of(response: Response) -> Vec<u8> {
    response
        .into_body()
        .collect()
        .await
        .expect("body")
        .to_bytes()
        .to_vec()
}

const VERSION: &str = "9-1735787045678000000-1-2";
const ETAG: &str = "\"9-1735787045678000000-1-2\"";
const LAST_MODIFIED: &str = "Thu, 02 Jan 2025 03:04:05 GMT";

#[tokio::test]
async fn a_file_is_served_with_its_type_name_and_validators() {
    let disk = Disk::new("Heat (1995).mkv", b"the movie");
    let response = disk.get(&[]).await;
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(
        header_of(&response, header::CONTENT_TYPE),
        "video/x-matroska"
    );
    assert_eq!(header_of(&response, header::CONTENT_LENGTH), "9");
    assert_eq!(header_of(&response, header::ACCEPT_RANGES), "bytes");
    assert_eq!(header_of(&response, header::ETAG), ETAG);
    assert_eq!(header_of(&response, header::LAST_MODIFIED), LAST_MODIFIED);
    assert_eq!(
        header_of(&response, header::CONTENT_DISPOSITION),
        "inline; filename=\"Heat (1995).mkv\"; filename*=UTF-8''Heat%20%281995%29.mkv"
    );
    assert_eq!(body_of(response).await, b"the movie");

    let response = disk
        .call(Method::HEAD, &[], Disposition::Attachment, None)
        .await;
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(header_of(&response, header::CONTENT_LENGTH), "9");
    assert!(header_of(&response, header::CONTENT_DISPOSITION).starts_with("attachment; "));
    assert!(body_of(response).await.is_empty());
}

#[tokio::test]
async fn a_matching_if_none_match_is_304() {
    let disk = Disk::new("Heat.mkv", b"the movie");
    let weak = format!("W/{ETAG}");
    let listed = format!("\"other\", {ETAG}");
    for value in [ETAG, weak.as_str(), listed.as_str(), "*"] {
        let response = disk.get(&[(header::IF_NONE_MATCH, value)]).await;
        assert_eq!(response.status(), StatusCode::NOT_MODIFIED, "{value}");
        assert_eq!(header_of(&response, header::ETAG), ETAG);
        assert_eq!(header_of(&response, header::LAST_MODIFIED), LAST_MODIFIED);
        assert!(body_of(response).await.is_empty());
    }
    let response = disk.get(&[(header::IF_NONE_MATCH, "\"other\"")]).await;
    assert_eq!(response.status(), StatusCode::OK);
}

#[tokio::test]
async fn a_version_that_cannot_be_an_etag_sends_none() {
    let mut disk = Disk::new("Heat.mkv", b"the movie");
    disk.file.version = "has \"quotes\"".to_string();
    let response = disk.get(&[(header::IF_NONE_MATCH, "*")]).await;
    assert_eq!(response.status(), StatusCode::OK);
    assert!(response.headers().get(header::ETAG).is_none());
}

#[tokio::test]
async fn if_range_keeps_the_range_only_when_it_matches() {
    let disk = Disk::new("Heat.mkv", b"0123456789");
    let range = (header::RANGE, "bytes=2-4");

    let response = disk.get(std::slice::from_ref(&range)).await;
    assert_eq!(response.status(), StatusCode::PARTIAL_CONTENT);
    assert_eq!(header_of(&response, header::CONTENT_RANGE), "bytes 2-4/10");
    assert_eq!(body_of(response).await, b"234");

    for value in [ETAG, LAST_MODIFIED] {
        let response = disk.get(&[range.clone(), (header::IF_RANGE, value)]).await;
        assert_eq!(response.status(), StatusCode::PARTIAL_CONTENT, "{value}");
        assert_eq!(body_of(response).await, b"234");
    }
    let weak = format!("W/{ETAG}");
    for value in [
        "\"other\"",
        weak.as_str(),
        "Thu, 02 Jan 2025 03:04:06 GMT",
        "not a date",
    ] {
        let response = disk.get(&[range.clone(), (header::IF_RANGE, value)]).await;
        assert_eq!(response.status(), StatusCode::OK, "{value}");
        assert_eq!(body_of(response).await, b"0123456789");
    }
}

#[tokio::test]
async fn a_range_past_the_end_is_416() {
    let disk = Disk::new("Heat.mkv", b"0123456789");
    let response = disk.get(&[(header::RANGE, "bytes=10-")]).await;
    assert_eq!(response.status(), StatusCode::RANGE_NOT_SATISFIABLE);
    assert_eq!(header_of(&response, header::CONTENT_RANGE), "bytes */10");
}

#[tokio::test]
async fn other_methods_are_405_and_a_missing_file_is_404() {
    let disk = Disk::new("Heat.mkv", b"x");
    let response = disk
        .call(Method::POST, &[], Disposition::Inline, None)
        .await;
    assert_eq!(response.status(), StatusCode::METHOD_NOT_ALLOWED);
    assert_eq!(header_of(&response, header::ALLOW), "GET, HEAD");

    std::fs::remove_file(disk.root.path().join("Heat.mkv")).expect("remove");
    assert_eq!(disk.get(&[]).await.status(), StatusCode::NOT_FOUND);
}

/// A marker for file 3 of a torrent, of `size` bytes, named `name`.
fn marker_disk(size: u64, name: &str) -> Disk {
    let marker = Marker::Torrent {
        hash: "abc".into(),
        file: 3,
        size,
        name: name.into(),
    };
    let json = serde_json::to_string(&marker).expect("marker");
    let mut disk = Disk::new("Heat (1995).kownip-stream", json.as_bytes());
    disk.file.size = size as i64;
    disk
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_marker_is_read_through_the_opener_under_its_export_name() {
    let data: Vec<u8> = (0..5000u32).map(|i| (i % 199) as u8).collect();
    let disk = marker_disk(data.len() as u64, "Heat.1995/heat.1995.mp4");
    let opener: Arc<dyn Opener> = Arc::new(CursorOpener {
        data: data.clone(),
        runtime: tokio::runtime::Handle::current(),
    });

    let response = disk
        .call(
            Method::GET,
            &[],
            Disposition::Attachment,
            Some(Arc::clone(&opener)),
        )
        .await;
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(header_of(&response, header::CONTENT_TYPE), "video/mp4");
    assert_eq!(header_of(&response, header::CONTENT_LENGTH), "5000");
    assert!(header_of(&response, header::CONTENT_DISPOSITION)
        .ends_with("filename*=UTF-8''Heat%20%281995%29.mp4"));
    assert_eq!(body_of(response).await, data);

    let response = disk
        .call(
            Method::GET,
            &[(header::RANGE, "bytes=1000-1099")],
            Disposition::Inline,
            Some(opener),
        )
        .await;
    assert_eq!(response.status(), StatusCode::PARTIAL_CONTENT);
    assert_eq!(body_of(response).await, data[1000..1100]);
}

/// An opener whose source is gone: `check` answers `check`, and `open`
/// fails with `open`.
struct Broken {
    check: Result<(), Unavailable>,
    open: Unavailable,
}

#[async_trait::async_trait]
impl Opener for Broken {
    async fn check(&self, _marker: &Marker) -> Result<(), Unavailable> {
        self.check
    }

    fn open(
        &self,
        _marker: &Marker,
    ) -> Result<(Pin<Box<dyn Stream>>, tokio::runtime::Handle), OpenError> {
        Err(OpenError::Unavailable(self.open))
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_unavailable_source_is_503_with_its_reason() {
    let disk = marker_disk(100, "heat.mkv");
    let cases = [
        // The check finds the provider gone; nothing is opened.
        (
            Err(Unavailable::ProviderRemoved),
            Unavailable::ProviderRemoved,
        ),
        // The check passes; the open cannot reach the provider.
        (Ok(()), Unavailable::ProviderUnreachable),
    ];
    for (check, open) in cases {
        let want = check.err().unwrap_or(open);
        let opener: Arc<dyn Opener> = Arc::new(Broken { check, open });
        let response = disk
            .call(Method::GET, &[], Disposition::Inline, Some(opener))
            .await;
        assert_eq!(response.status(), StatusCode::SERVICE_UNAVAILABLE);
        assert_eq!(header_of(&response, REASON_HEADER), want.reason());
        assert!(header_of(&response, header::CONTENT_TYPE).starts_with("text/plain"));
        let body = String::from_utf8(body_of(response).await).expect("utf-8");
        assert_eq!(body.trim_end(), want.message());
    }
}
