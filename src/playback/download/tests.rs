//! The download link's GET side through the `/video/` mount, and the pure
//! helpers. The POST side (sign-in, library access) is covered with the whole
//! app in `src/server/app_tests_download.rs`.

use std::sync::Arc;

use axum::body::Body;
use axum::extract::Request;
use http::HeaderMap;
use tower::ServiceExt as _;

use super::*;
use crate::catalog;
use crate::platform::db::dbtest;
use crate::platform::secrets::Secret;
use crate::server::video::VideoMount;
use crate::storage::local::stream_tests::{CursorOpener, SlowOpener};
use crate::storage::stream::Marker;

/// A catalog with one movie library, and a mount serving downloads from it.
struct Fixture {
    _db: dbtest::TestDb,
    _root: tempfile::TempDir,
    root: std::path::PathBuf,
    store: Arc<Store>,
    library: String,
    movie: String,
    signer: Arc<Signer>,
    mount: Arc<VideoMount>,
}

async fn fixture() -> Fixture {
    fixture_with(Arc::new(CursorOpener {
        data: marker_bytes(),
        runtime: tokio::runtime::Handle::current(),
    }))
    .await
}

/// [`fixture`] with on-demand files opened by `opener`.
async fn fixture_with(opener: Arc<dyn crate::storage::stream::Opener>) -> Fixture {
    let db = dbtest::open_test_db().await;
    let store = Arc::new(Store::new(db.db().clone()));
    let root = tempfile::tempdir().expect("root");
    let mut library = catalog::Library {
        name: "Films".to_string(),
        kind: catalog::KIND_MOVIES.to_string(),
        root_path: root.path().to_string_lossy().into_owned(),
        ..catalog::Library::default()
    };
    store.create_library(&mut library).await.expect("library");
    let mut movie = catalog::Movie {
        library_id: library.id.clone(),
        title: "Heat".to_string(),
        sort_title: "heat".to_string(),
        ..catalog::Movie::default()
    };
    store.create_movie(&mut movie).await.expect("movie");
    let signer =
        Arc::new(Signer::new(&Secret::new("test-signing-key-0123456789")).expect("signer"));
    let downloads = Downloads::new(
        Arc::clone(&store),
        Arc::clone(&signer),
        Arc::new(|| crate::timestamp::HOUR),
    )
    .with_opener(opener);
    let mount = Arc::new(
        VideoMount::new(
            Arc::clone(&signer),
            crate::app::tests::fake_engine(),
            crate::playback::mediabytes::Counter::new(None),
            None,
        )
        .with_downloads(Arc::new(downloads)),
    );
    Fixture {
        _db: db,
        root: root.path().to_path_buf(),
        _root: root,
        store,
        library: library.id,
        movie: movie.id,
        signer,
        mount,
    }
}

/// The bytes of the on-demand file the marker stands for.
fn marker_bytes() -> Vec<u8> {
    (0..300_000u32).map(|i| (i % 251) as u8).collect()
}

impl Fixture {
    /// Writes `bytes` at `rel` and records it as the movie's file.
    async fn add_file(&self, rel: &str, bytes: &[u8]) -> String {
        std::fs::write(self.root.join(rel), bytes).expect("write");
        let mut file = catalog::VideoFile {
            owner_kind: catalog::OWNER_MOVIE.to_string(),
            owner_id: self.movie.clone(),
            library_id: self.library.clone(),
            rel_path: rel.to_string(),
            size: bytes.len() as i64,
            mtime: Timestamp(1_000),
            version: "v1".to_string(),
            ..catalog::VideoFile::default()
        };
        self.store
            .save_video_file(&mut file, &mut [])
            .await
            .expect("file");
        file.id
    }

    fn link(&self, file_id: &str, name: &str) -> String {
        let token = self
            .signer
            .issue(file_id, crate::timestamp::HOUR, Timestamp::now());
        format!("/video/{token}/download/{file_id}/{}", segment(name))
    }

    async fn get(&self, path: &str, range: Option<&str>) -> (u16, HeaderMap, Vec<u8>) {
        let mut mux = crate::platform::api::Mux::new();
        self.mount.routes(&mut mux);
        let mut request = Request::builder().uri(path);
        if let Some(range) = range {
            request = request.header(header::RANGE, range);
        }
        let response = mux
            .router()
            .oneshot(request.body(Body::empty()).expect("request"))
            .await
            .expect("response");
        let status = response.status().as_u16();
        let headers = response.headers().clone();
        let body = axum::body::to_bytes(response.into_body(), usize::MAX)
            .await
            .expect("body")
            .to_vec();
        (status, headers, body)
    }
}

fn header_of<'a>(headers: &'a HeaderMap, name: &str) -> &'a str {
    headers
        .get(name)
        .and_then(|v| v.to_str().ok())
        .unwrap_or_default()
}

/// More than one chunk, so the body is streamed in pieces.
fn file_bytes() -> Vec<u8> {
    (0..(CHUNK as u32 * 2 + 1234))
        .map(|i| (i % 253) as u8)
        .collect()
}

#[tokio::test(flavor = "multi_thread")]
async fn serves_the_whole_file_with_download_headers() {
    let f = fixture().await;
    let bytes = file_bytes();
    let id = f.add_file("Heat (1995).mkv", &bytes).await;
    let (status, headers, body) = f.get(&f.link(&id, "Heat (1995).mkv"), None).await;
    assert_eq!(status, 200);
    assert_eq!(body, bytes);
    assert_eq!(header_of(&headers, "content-type"), "video/x-matroska");
    assert_eq!(
        header_of(&headers, "content-disposition"),
        "attachment; filename=\"Heat (1995).mkv\"; filename*=UTF-8''Heat%20%281995%29.mkv"
    );
    assert_eq!(header_of(&headers, "accept-ranges"), "bytes");
    assert_eq!(
        header_of(&headers, "content-length"),
        bytes.len().to_string()
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_range_gets_206_and_those_bytes() {
    let f = fixture().await;
    let bytes = file_bytes();
    let id = f.add_file("heat.mp4", &bytes).await;
    let link = f.link(&id, "heat.mp4");

    let (status, headers, body) = f.get(&link, Some("bytes=100-299")).await;
    assert_eq!(status, 206);
    assert_eq!(body, bytes[100..300]);
    assert_eq!(header_of(&headers, "content-type"), "video/mp4");
    assert_eq!(
        header_of(&headers, "content-range"),
        format!("bytes 100-299/{}", bytes.len())
    );
    assert_eq!(header_of(&headers, "content-length"), "200");

    // Open-ended, across chunk boundaries.
    let start = CHUNK - 10;
    let (status, _, body) = f.get(&link, Some(&format!("bytes={start}-"))).await;
    assert_eq!(status, 206);
    assert_eq!(body, bytes[start..]);

    // A suffix.
    let (status, _, body) = f.get(&link, Some("bytes=-50")).await;
    assert_eq!(status, 206);
    assert_eq!(body, bytes[bytes.len() - 50..]);

    // Past the end.
    let (status, headers, _) = f.get(&link, Some(&format!("bytes={}-", bytes.len()))).await;
    assert_eq!(status, 416);
    assert_eq!(
        header_of(&headers, "content-range"),
        format!("bytes */{}", bytes.len())
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_bad_or_expired_link_is_refused() {
    let f = fixture().await;
    let id = f.add_file("heat.mkv", b"bytes").await;
    let other = f.add_file("other.mkv", b"other").await;

    let expired = f.signer.issue(
        &id,
        crate::timestamp::HOUR,
        Timestamp(Timestamp::now().0 - 2 * 3_600_000),
    );
    let (status, _, _) = f
        .get(&format!("/video/{expired}/download/{id}/heat.mkv"), None)
        .await;
    assert_eq!(status, 401, "expired");

    let (status, _, _) = f
        .get(&format!("/video/forged/download/{id}/heat.mkv"), None)
        .await;
    assert_eq!(status, 401, "forged");

    // A valid token for one file does not open another.
    let token = f
        .signer
        .issue(&id, crate::timestamp::HOUR, Timestamp::now());
    let (status, _, _) = f
        .get(&format!("/video/{token}/download/{other}/other.mkv"), None)
        .await;
    assert_eq!(status, 403, "another file");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_removed_or_missing_file_is_404() {
    let f = fixture().await;
    let id = f.add_file("heat.mkv", b"bytes").await;
    std::fs::remove_file(f.root.join("heat.mkv")).expect("remove");
    let (status, _, _) = f.get(&f.link(&id, "heat.mkv"), None).await;
    assert_eq!(status, 404, "gone from disk");

    let id = f.add_file("other.mkv", b"bytes").await;
    f.store
        .mark_file_removed(&id, Timestamp(5_000))
        .await
        .expect("mark removed");
    let (status, _, _) = f.get(&f.link(&id, "other.mkv"), None).await;
    assert_eq!(status, 404, "removed in the catalog");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_marker_is_served_as_its_stream() {
    let f = fixture().await;
    let data = marker_bytes();
    let marker = Marker::Torrent {
        hash: "abc".into(),
        file: 3,
        size: data.len() as u64,
        name: "Some.Release.1995.1080p/heat.1995.mkv".into(),
    };
    let text = serde_json::to_vec(&marker).expect("marker");
    let id = f.add_file("Heat (1995).kownip-stream", &text).await;
    let link = f.link(&id, "Heat (1995).mkv");

    let (status, headers, body) = f.get(&link, None).await;
    assert_eq!(status, 200);
    assert_eq!(
        header_of(&headers, "content-length"),
        data.len().to_string()
    );
    assert_eq!(body, data);
    assert_eq!(header_of(&headers, "content-type"), "video/x-matroska");
    assert!(
        header_of(&headers, "content-disposition").ends_with("UTF-8''Heat%20%281995%29.mkv"),
        "{headers:?}"
    );

    let (status, _, body) = f.get(&link, Some("bytes=1000-1099")).await;
    assert_eq!(status, 206);
    assert_eq!(body, data[1000..1100]);
}

/// A client that goes away mid-download stops the read from the download
/// engine: dropping the body cancels the read under way.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_dropped_body_stops_reading_the_download() {
    use std::sync::atomic::Ordering::SeqCst;
    use std::time::Duration;

    let read = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let f = fixture_with(Arc::new(SlowOpener {
        read: Arc::clone(&read),
        runtime: tokio::runtime::Handle::current(),
    }))
    .await;
    let marker = Marker::Torrent {
        hash: "abc".into(),
        file: 0,
        size: 1 << 30,
        name: "Slow.mkv".into(),
    };
    let id = f
        .add_file("Slow.kownip-stream", &serde_json::to_vec(&marker).unwrap())
        .await;
    let mut mux = crate::platform::api::Mux::new();
    f.mount.routes(&mut mux);
    let request = Request::builder()
        .uri(f.link(&id, "Slow.mkv"))
        .body(Body::empty())
        .expect("request");
    let response = mux.router().oneshot(request).await.expect("response");
    assert_eq!(response.status(), 200);
    let mut body = response.into_body();
    // The first chunk takes far longer than the wait (1 KiB every 5 ms).
    let got = tokio::time::timeout(Duration::from_millis(100), async {
        http_body_util::BodyExt::frame(&mut body).await
    })
    .await;
    assert!(got.is_err(), "the first chunk arrived");
    drop(body);

    tokio::time::sleep(Duration::from_millis(50)).await;
    let at = read.load(SeqCst);
    assert!(at > 0, "the body never read");
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert_eq!(
        read.load(SeqCst),
        at,
        "the download kept being read after the client went away"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn head_sends_the_headers_only() {
    let f = fixture().await;
    let id = f.add_file("heat.mkv", b"0123456789").await;
    let mut mux = crate::platform::api::Mux::new();
    f.mount.routes(&mut mux);
    let request = Request::builder()
        .method(Method::HEAD)
        .uri(f.link(&id, "heat.mkv"))
        .body(Body::empty())
        .expect("request");
    let response = mux.router().oneshot(request).await.expect("response");
    assert_eq!(response.status(), 200);
    assert_eq!(header_of(response.headers(), "content-length"), "10");
    let body = axum::body::to_bytes(response.into_body(), usize::MAX)
        .await
        .expect("body");
    assert!(body.is_empty());
}

#[test]
fn ranges_parse() {
    let size = 1000;
    for (header, want) in [
        ("bytes=0-99", RangeAsk::Part(0, 100)),
        ("bytes=900-", RangeAsk::Part(900, 1000)),
        ("bytes=900-5000", RangeAsk::Part(900, 1000)),
        ("bytes=-100", RangeAsk::Part(900, 1000)),
        ("bytes=-5000", RangeAsk::Part(0, 1000)),
        ("bytes=999-999", RangeAsk::Part(999, 1000)),
        ("bytes=1000-", RangeAsk::Unsatisfiable),
        ("bytes=-0", RangeAsk::Unsatisfiable),
        ("bytes=0-1,5-6", RangeAsk::Whole),
        ("bytes=5-1", RangeAsk::Whole),
        ("bytes=a-b", RangeAsk::Whole),
        ("items=0-1", RangeAsk::Whole),
        ("bytes=", RangeAsk::Whole),
    ] {
        assert_eq!(parse_range(header, size), want, "{header}");
    }
}

#[test]
fn disposition_escapes_the_name() {
    assert_eq!(
        content_disposition("Amélie \"2001\".mkv"),
        "attachment; filename=\"Am_lie _2001_.mkv\"; filename*=UTF-8''Am%C3%A9lie%20%222001%22.mkv"
    );
    assert_eq!(content_type("a.MKV"), "video/x-matroska");
    assert_eq!(content_type("a.m4v"), "video/mp4");
    assert_eq!(content_type("noext"), "application/octet-stream");
    assert_eq!(content_type("a.xyz"), "application/octet-stream");
}
