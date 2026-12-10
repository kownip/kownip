//! The `/video/` mount tests: the signed-link check, the stripped prefix, and
//! the response framing Go's net/http adds.

use std::sync::Arc;

use async_trait::async_trait;
use axum::body::Body;
use axum::extract::Request;
use http::HeaderMap;
use tower::ServiceExt as _;

use super::*;
use crate::vodengine::{
    Error, MediaInfo, Result as VodResult, Target, Verdict, VodRequest, VodResponse,
};
use moss_platform::secrets::Secret;
use moss_platform::timestamp::{Duration, Timestamp};

/// An engine that answers every request with its path, as Go's test engine did.
struct EchoEngine;

#[async_trait]
impl crate::vodengine::Engine for EchoEngine {
    async fn serve(&self, request: VodRequest) -> VodResponse {
        VodResponse {
            status: 200,
            body: format!("video:{}", request.path).into_bytes(),
            ..VodResponse::default()
        }
    }

    async fn probe(
        &self,
        _id: &str,
        _cancel: &tokio_util::sync::CancellationToken,
    ) -> VodResult<MediaInfo> {
        Err(Error::new("not used"))
    }

    async fn capabilities(&self) -> crate::vodengine::Capabilities {
        crate::vodengine::SyncEngine::capabilities(self)
    }

    async fn can_serve(&self, info: &MediaInfo, target: &Target) -> VodResult<Verdict> {
        crate::vodengine::SyncEngine::can_serve(self, info, target)
    }

    async fn location(&self, id: &str, target: &Target) -> VodResult<String> {
        crate::vodengine::SyncEngine::location(self, id, target)
    }

    async fn with_engine(
        &self,
        task: crate::vodengine::EngineTask,
    ) -> VodResult<crate::vodengine::TaskOutput> {
        // The mount never asks for one hop; the fake's answers are plain data.
        Ok(task(self))
    }

    async fn invalidate(&self, _id: &str) {}

    async fn set_hardware(&self, _settings: &crate::vodengine::HWSettings) -> VodResult<()> {
        Ok(())
    }

    async fn close(&self) -> VodResult<()> {
        Ok(())
    }
}

impl crate::vodengine::SyncEngine for EchoEngine {
    fn capabilities(&self) -> crate::vodengine::Capabilities {
        crate::vodengine::Capabilities::default()
    }

    fn can_serve(&self, _info: &MediaInfo, _target: &Target) -> VodResult<Verdict> {
        Err(Error::new("not used"))
    }

    fn location(&self, _id: &str, _target: &Target) -> VodResult<String> {
        Err(Error::new("not used"))
    }
}

fn mount() -> (Arc<VideoMount>, Arc<Signer>) {
    let signer =
        Arc::new(Signer::new(&Secret::new("test-signing-key-0123456789")).expect("signer"));
    let counter = crate::playback::mediabytes::Counter::new(None);
    let engine: Arc<dyn crate::vodengine::Engine> = Arc::new(EchoEngine);
    (
        Arc::new(VideoMount::new(Arc::clone(&signer), engine, counter, None)),
        signer,
    )
}

async fn get(mount: &Arc<VideoMount>, path: &str) -> (u16, HeaderMap, Vec<u8>) {
    let mut mux = moss_platform::api::Mux::new();
    mount.routes(&mut mux);
    let request = Request::builder()
        .uri(path)
        .body(Body::empty())
        .expect("request");
    let response = mux.router().oneshot(request).await.expect("response");
    let status = response.status().as_u16();
    let headers = response.headers().clone();
    let body = axum::body::to_bytes(response.into_body(), usize::MAX)
        .await
        .expect("body")
        .to_vec();
    (status, headers, body)
}

#[tokio::test]
async fn mounted_without_its_prefix() {
    let (mount, signer) = mount();
    let token = signer.issue_session("abc", "", Duration(3600 * 1_000_000_000), Timestamp::now());
    let (status, headers, body) = get(&mount, &format!("/video/{token}/hls/abc/master.m3u8")).await;
    assert_eq!(status, 200);
    assert_eq!(
        String::from_utf8_lossy(&body),
        "video:/hls/abc/master.m3u8",
        "vod saw the path without /video and the token"
    );
    assert_eq!(
        headers.get("content-length").and_then(|v| v.to_str().ok()),
        Some(body.len().to_string().as_str()),
        "net/http frames a small body with a Content-Length"
    );
}

#[tokio::test]
async fn requires_a_signed_link() {
    let (mount, signer) = mount();
    let valid = signer.issue_session("abc", "", Duration(3600 * 1_000_000_000), Timestamp::now());
    let expired = signer.issue_session(
        "abc",
        "",
        Duration(3600 * 1_000_000_000),
        Timestamp(Timestamp::now().0 - 2 * 3600 * 1000),
    );
    let cases = [
        (
            "no token",
            "/video/".to_string(),
            404,
            "404 page not found\n",
        ),
        (
            "unsigned path",
            "/video/hls/abc/master.m3u8".to_string(),
            401,
            "Unauthorized\n",
        ),
        (
            "garbage token",
            "/video/not-a-token/hls/abc/master.m3u8".to_string(),
            401,
            "Unauthorized\n",
        ),
        (
            "expired token",
            format!("/video/{expired}/hls/abc/master.m3u8"),
            401,
            "Unauthorized\n",
        ),
        (
            "token for another file",
            format!("/video/{valid}/hls/other/master.m3u8"),
            403,
            "Forbidden\n",
        ),
    ];
    for (name, path, want, want_body) in cases {
        let (status, headers, body) = get(&mount, &path).await;
        assert_eq!(status, want, "{name}");
        assert_eq!(String::from_utf8_lossy(&body), want_body, "{name}");
        assert_eq!(
            headers.get("content-type").and_then(|v| v.to_str().ok()),
            Some("text/plain; charset=utf-8"),
            "{name}"
        );
        assert_eq!(
            headers
                .get("x-content-type-options")
                .and_then(|v| v.to_str().ok()),
            Some("nosniff"),
            "{name}"
        );
    }
}

/// An engine that answers every request with one canned status, body and
/// headers.
struct CannedEngine {
    status: u16,
    body: Vec<u8>,
    headers: std::collections::BTreeMap<String, String>,
}

#[async_trait]
impl crate::vodengine::Engine for CannedEngine {
    async fn serve(&self, _request: VodRequest) -> VodResponse {
        VodResponse {
            status: self.status,
            body: self.body.clone(),
            headers: self.headers.clone(),
            ..VodResponse::default()
        }
    }
    async fn probe(
        &self,
        _id: &str,
        _cancel: &tokio_util::sync::CancellationToken,
    ) -> VodResult<MediaInfo> {
        Err(Error::new("not used"))
    }
    async fn capabilities(&self) -> crate::vodengine::Capabilities {
        crate::vodengine::SyncEngine::capabilities(self)
    }
    async fn can_serve(&self, info: &MediaInfo, target: &Target) -> VodResult<Verdict> {
        crate::vodengine::SyncEngine::can_serve(self, info, target)
    }
    async fn location(&self, id: &str, target: &Target) -> VodResult<String> {
        crate::vodengine::SyncEngine::location(self, id, target)
    }
    async fn with_engine(
        &self,
        task: crate::vodengine::EngineTask,
    ) -> VodResult<crate::vodengine::TaskOutput> {
        // The mount never asks for one hop; the fake's answers are plain data.
        Ok(task(self))
    }
    async fn invalidate(&self, _id: &str) {}
    async fn set_hardware(&self, _settings: &crate::vodengine::HWSettings) -> VodResult<()> {
        Ok(())
    }
    async fn close(&self) -> VodResult<()> {
        Ok(())
    }
}

impl crate::vodengine::SyncEngine for CannedEngine {
    fn capabilities(&self) -> crate::vodengine::Capabilities {
        crate::vodengine::Capabilities::default()
    }
    fn can_serve(&self, _info: &MediaInfo, _target: &Target) -> VodResult<Verdict> {
        Err(Error::new("not used"))
    }
    fn location(&self, _id: &str, _target: &Target) -> VodResult<String> {
        Err(Error::new("not used"))
    }
}

fn canned_mount(engine: CannedEngine) -> (Arc<VideoMount>, String) {
    let signer =
        Arc::new(Signer::new(&Secret::new("test-signing-key-0123456789")).expect("signer"));
    let counter = crate::playback::mediabytes::Counter::new(None);
    let engine: Arc<dyn crate::vodengine::Engine> = Arc::new(engine);
    let mount = Arc::new(VideoMount::new(Arc::clone(&signer), engine, counter, None));
    let token = signer.issue_session("abc", "", Duration(3600 * 1_000_000_000), Timestamp::now());
    (mount, token)
}

/// A body over 2048 bytes is chunked by net/http, so no Content-Length is set;
/// a smaller one is framed with one.
#[tokio::test]
async fn large_pages_get_no_content_length() {
    let (mount, token) = canned_mount(CannedEngine {
        status: 404,
        body: vec![b'x'; 3000],
        headers: std::collections::BTreeMap::new(),
    });
    let (status, headers, body) = get(&mount, &format!("/video/{token}/hls/abc/master.m3u8")).await;
    assert_eq!(status, 404);
    assert_eq!(body.len(), 3000);
    assert_eq!(
        headers.get("content-length").and_then(|v| v.to_str().ok()),
        None,
        "a page over the 2048-byte buffer is chunked"
    );
}

/// A subtitle route vod cannot answer reaches the client with vod's own
/// status and body: a track it does not serve is a 404, and a segment whose
/// read is still running at the deadline is a 503 the client retries. The
/// mount never turns either into an empty 200.
#[tokio::test]
async fn subtitle_errors_keep_vods_status() {
    for (status, text, path) in [
        (404, "no subtitle track 9\n", "hlsfmp4/abc/seg-3-t9.vtt"),
        (
            503,
            "subtitle read in progress\n",
            "hlsfmp4/abc/seg-3-t2.ass",
        ),
        (
            503,
            "subtitle read in progress\n",
            "hlsfmp4/abc/sub-t2-head.ass",
        ),
    ] {
        let headers = std::collections::BTreeMap::from([(
            "content-type".to_string(),
            "text/plain; charset=utf-8".to_string(),
        )]);
        let (mount, token) = canned_mount(CannedEngine {
            status,
            body: text.as_bytes().to_vec(),
            headers,
        });
        let (got, headers, body) = get(&mount, &format!("/video/{token}/{path}")).await;
        assert_eq!(got, status, "{path}");
        assert_eq!(String::from_utf8_lossy(&body), text, "{path}");
        assert_eq!(
            headers.get("content-type").and_then(|v| v.to_str().ok()),
            Some("text/plain; charset=utf-8"),
            "{path}"
        );
    }
}

/// The body counter sees exactly the bytes a signed request is served.
#[tokio::test]
async fn media_bytes_are_counted() {
    let signer =
        Arc::new(Signer::new(&Secret::new("test-signing-key-0123456789")).expect("signer"));
    let counter = crate::playback::mediabytes::Counter::new(None);
    let engine: Arc<dyn crate::vodengine::Engine> = Arc::new(EchoEngine);
    let mount = Arc::new(VideoMount::new(
        Arc::clone(&signer),
        engine,
        Arc::clone(&counter),
        None,
    ));
    let token = signer.issue_session("abc", "", Duration(3600 * 1_000_000_000), Timestamp::now());
    let (_, _, body) = get(&mount, &format!("/video/{token}/hls/abc/master.m3u8")).await;
    assert_eq!(counter.total(), body.len() as u64);

    // A refused request is not media, so it is not counted.
    let (_, _, _) = get(&mount, "/video/garbage/hls/abc/master.m3u8").await;
    assert_eq!(counter.total(), body.len() as u64);
}
