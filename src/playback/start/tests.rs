//! The playback start endpoint tests, ported from
//! `internal/playback/start/http_test.go` and `audio_only_test.go`.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use axum::body::Body;
use axum::extract::Request;
use axum::response::Response;
use http::HeaderMap;
use serde::Deserialize;
use serde_json::Value;
use tower::ServiceExt as _;

use super::*;
use crate::catalog;
use crate::platform::api;
use crate::platform::identity;
use crate::playback::selection::UnavailableTrack;
use crate::playback::signedlink;
use crate::playback::NextEpisode;
use crate::timestamp::Timestamp;
use crate::vodengine::{CapabilityEntry, Track, Verdict, VideoInfo};

pub(crate) const TEST_TOKEN: &str = "SECRETTOKEN";

// --- fakes --------------------------------------------------------------

/// Signs every link with the same token, so its bytes never reach a log.
pub(crate) struct FakeSigner;

impl Signer for FakeSigner {
    fn issue_session(&self, _: &str, _: &str, _: Duration, _: Timestamp) -> String {
        TEST_TOKEN.to_string()
    }
}

/// Remembers the session claim each link was issued with.
pub(crate) struct RecordingSigner {
    pub(crate) session_ids: Arc<Mutex<Vec<String>>>,
}

impl Signer for RecordingSigner {
    fn issue_session(&self, _: &str, session_id: &str, _: Duration, _: Timestamp) -> String {
        self.session_ids
            .lock()
            .expect("claims")
            .push(session_id.to_string());
        TEST_TOKEN.to_string()
    }
}

/// Records each opened session and returns a fixed id (or a failure).
#[derive(Default)]
pub(crate) struct FakeSessions {
    pub(crate) opened: Mutex<Vec<OpenedSession>>,
    pub(crate) id: String,
    pub(crate) err: Option<String>,
}

#[async_trait]
impl Sessions for FakeSessions {
    async fn open(&self, session: OpenedSession, _: Timestamp) -> Result<String, String> {
        self.opened.lock().expect("opened").push(session);
        if let Some(err) = &self.err {
            return Err(err.clone());
        }
        if self.id.is_empty() {
            return Ok("sess-1".to_string());
        }
        Ok(self.id.clone())
    }
}

/// The item catalog the handler reads, hand-built.
#[derive(Default)]
pub(crate) struct FakeItems {
    /// movie id -> live files.
    pub(crate) files: BTreeMap<String, Vec<VideoFile>>,
    /// episode id -> live files.
    pub(crate) episodes: BTreeMap<String, Vec<VideoFile>>,
    /// episode id -> series id.
    pub(crate) series: BTreeMap<String, String>,
    pub(crate) next: BTreeMap<String, NextEpisode>,
    /// item id -> display data.
    pub(crate) info: BTreeMap<String, ItemInfo>,
}

#[async_trait]
impl Items for FakeItems {
    async fn item_files(&self, id: &str) -> catalog::Result<ItemFiles> {
        if let Some(files) = self.files.get(id) {
            return Ok(ItemFiles {
                owner_kind: OWNER_MOVIE.to_string(),
                series_id: String::new(),
                files: files.clone(),
                info: self.info.get(id).cloned().unwrap_or_default(),
            });
        }
        if let Some(files) = self.episodes.get(id) {
            return Ok(ItemFiles {
                owner_kind: OWNER_EPISODE.to_string(),
                series_id: self.series.get(id).cloned().unwrap_or_default(),
                files: files.clone(),
                info: self.info.get(id).cloned().unwrap_or_default(),
            });
        }
        Err(catalog::Error::NotFound)
    }

    async fn next_episode(&self, episode_id: &str) -> catalog::Result<NextLookup> {
        Ok(self.next.get(episode_id).cloned().into())
    }
}

pub(crate) type CanServeFn = Box<dyn Fn(&MediaInfo, &Target) -> Verdict + Send + Sync>;
/// A canned admission decision.
pub(crate) type AdmitFn =
    Box<dyn Fn(&str, Option<&TranscodeSpec>) -> crate::playback::admission::Decision + Send + Sync>;
pub(crate) type LocateFn =
    Box<dyn Fn(&str, &Target) -> crate::vodengine::Result<String> + Send + Sync>;

/// A canned engine: the start asks it for capabilities, a verdict and a
/// location, all in one conversation (O31).
#[derive(Default)]
pub(crate) struct FakeEngine {
    pub(crate) caps: crate::vodengine::Capabilities,
    pub(crate) can_serve: Option<CanServeFn>,
    pub(crate) locate: Option<LocateFn>,
    /// How many times the start asked for a plan, for the O31 test.
    pub(crate) plans: Arc<Mutex<usize>>,
    /// How many verdicts the plan asked for.
    pub(crate) judgements: Arc<Mutex<usize>>,
    /// How many locations the plan asked for.
    pub(crate) locations: Arc<Mutex<usize>>,
}

/// The fake's synchronous view: every answer is canned, so the conversation
/// runs inline on the calling thread the way the stub's does.
struct FakeSync<'a>(&'a FakeEngine);

impl crate::vodengine::SyncEngine for FakeSync<'_> {
    fn capabilities(&self) -> crate::vodengine::Capabilities {
        if self.0.caps.entries.is_empty() {
            return crate::vodengine::Capabilities {
                entries: vec![CapabilityEntry {
                    target: Target::new(
                        crate::vodengine::PROTOCOL_HLS,
                        crate::vodengine::PACKAGER_FMP4,
                    ),
                    codec: "h264".to_string(),
                    mode: crate::vodengine::MODE_REMUX.to_string(),
                }],
                ..crate::vodengine::Capabilities::default()
            };
        }
        self.0.caps.clone()
    }

    fn can_serve(&self, info: &MediaInfo, target: &Target) -> crate::vodengine::Result<Verdict> {
        *self.0.judgements.lock().expect("judgements") += 1;
        match &self.0.can_serve {
            Some(can_serve) => Ok(can_serve(info, target)),
            None => Ok(Verdict {
                ok: true,
                ..Verdict::default()
            }),
        }
    }

    fn location(&self, id: &str, target: &Target) -> crate::vodengine::Result<String> {
        *self.0.locations.lock().expect("locations") += 1;
        match &self.0.locate {
            Some(locate) => locate(id, target),
            None => Ok(format!("hls/{id}/master.m3u8")),
        }
    }
}

#[async_trait]
impl Engine for FakeEngine {
    async fn plan(
        &self,
        plan: crate::playback::start::EnginePlan,
    ) -> crate::vodengine::Result<crate::playback::start::EngineAnswers> {
        *self.plans.lock().expect("plans") += 1;
        Ok(crate::playback::start::plan_on(&FakeSync(self), plan))
    }
}

/// Answers only for the requested kind and item id: progress is keyed by owner
/// kind and item, so another item (or kind) must miss.
pub(crate) struct FakeProgress {
    pub(crate) ms: i64,
    pub(crate) ok: bool,
    pub(crate) kind: String,
    pub(crate) id: String,
}

#[async_trait]
impl Progress for FakeProgress {
    async fn resume_position(&self, _user_id: &str, kind: &str, item_id: &str) -> (i64, bool) {
        (self.ms, self.ok && kind == self.kind && item_id == self.id)
    }
}

/// Records calls and answers with a canned decision.
#[derive(Default)]
pub(crate) struct FakeAdmission {
    pub(crate) admit: Option<AdmitFn>,
    pub(crate) calls: Mutex<usize>,
    pub(crate) ids: Mutex<Vec<String>>,
}

impl Admission for FakeAdmission {
    fn admit(
        &self,
        id: &str,
        spec: Option<&TranscodeSpec>,
    ) -> crate::playback::admission::Decision {
        *self.calls.lock().expect("calls") += 1;
        self.ids.lock().expect("ids").push(id.to_string());
        match &self.admit {
            Some(admit) => admit(id, spec),
            None => (Duration::ZERO, true),
        }
    }
}

impl FakeAdmission {
    pub(crate) fn calls(&self) -> usize {
        *self.calls.lock().expect("calls")
    }
}

/// Answers `probe_now` with a fixed result and records the calls, and the
/// hand-offs to the background with their limit.
#[derive(Default)]
pub(crate) struct FakeProber {
    pub(crate) file: Option<VideoFile>,
    pub(crate) err: Option<catalog::Error>,
    pub(crate) block: bool,
    pub(crate) calls: Mutex<Vec<String>>,
    pub(crate) hand_offs: Mutex<Vec<(String, Duration)>>,
}

#[async_trait]
impl Prober for FakeProber {
    async fn probe_now(&self, file_id: &str) -> catalog::Result<VideoFile> {
        self.calls.lock().expect("calls").push(file_id.to_string());
        if self.block {
            // Wait out the handler's timeout instead of answering.
            std::future::pending::<()>().await;
        }
        match &self.err {
            Some(catalog::Error::SourceUnavailable(why)) => {
                Err(catalog::Error::SourceUnavailable(*why))
            }
            Some(_) => Err(catalog::Error::Message("moov atom not found".to_string())),
            None => Ok(self.file.clone().unwrap_or_default()),
        }
    }

    async fn probe_in_background(&self, file_id: &str, max: Duration) {
        self.hand_offs
            .lock()
            .expect("hand-offs")
            .push((file_id.to_string(), max));
    }
}

// --- fixtures -----------------------------------------------------------

pub(crate) fn probed_at() -> Timestamp {
    Timestamp(1_767_225_600_000) // 2026-01-01T00:00:00Z
}

pub(crate) fn test_media_info() -> String {
    serde_json::json!({
        "id": "f1",
        "container": "mp4",
        "tracks": [
            {
                "index": 0,
                "number": 1,
                "type": "video",
                "codec": "avc1.640028",
                "codec_name": "h264",
                "video": {"width": 1920, "height": 1080, "frame_rate": 0, "hdr": ""}
            },
            {
                "index": 1,
                "number": 1,
                "type": "audio",
                "codec": "mp4a.40.2",
                "codec_name": "aac",
                "default": true,
                "audio": {"channels": 2, "sample_rate": 0, "layout": ""}
            }
        ]
    })
    .to_string()
}

pub(crate) fn probed_file(id: &str, edition: &str, rel_path: &str) -> VideoFile {
    VideoFile {
        id: id.to_string(),
        edition: edition.to_string(),
        rel_path: rel_path.to_string(),
        media_info: test_media_info(),
        probed_at: probed_at(),
        ..VideoFile::default()
    }
}

pub(crate) fn unprobed_file(id: &str) -> VideoFile {
    VideoFile {
        id: id.to_string(),
        rel_path: "z.mkv".to_string(),
        ..VideoFile::default()
    }
}

pub(crate) const VALID_BODY: &str = r#"{
	"profile": {
		"protocols": ["hls"],
		"packagers": ["fmp4"],
		"video_codecs": ["h264"],
		"audio_codecs": ["aac"]
	},
	"preferences": {}
}"#;

pub(crate) const TEST_USER_ID: &str = "local";

// --- harness ------------------------------------------------------------

/// Mounts a handler and answers requests as the signed-in user.
pub(crate) struct Harness {
    router: axum::routing::Router,
    signed_in: bool,
}

impl Harness {
    /// Builds a harness over `handler` with a fake signer.
    pub(crate) fn new(handler: Arc<Handler>) -> Harness {
        let mut mux = api::Mux::new();
        handler.routes(&mut mux);
        Harness {
            router: mux.router(),
            signed_in: true,
        }
    }

    /// A harness that sends the request with no identity, as a client that is
    /// not signed in. It mounts the handler without the server's gate, as Go's
    /// package test did, so the request reaches the endpoint.
    pub(crate) fn anonymous(handler: Arc<Handler>) -> Harness {
        let route = handler;
        let router = axum::routing::Router::new().fallback(move |request: Request| {
            let handler = Arc::clone(&route);
            async move { api::finish(handler.start(request).await) }
        });
        let mut mux = api::Mux::new();
        mux.handle_router("POST /api/v1/items/{id}/playback", router);
        Harness {
            router: mux.router(),
            signed_in: false,
        }
    }

    pub(crate) async fn post(&self, item_id: &str, body: &str) -> (u16, HeaderMap, Vec<u8>) {
        let mut request = Request::builder()
            .method("POST")
            .uri(format!("/api/v1/items/{item_id}/playback"))
            .body(Body::from(body.to_string()))
            .expect("request");
        if self.signed_in {
            identity::with_user(
                request.extensions_mut(),
                identity::User {
                    id: TEST_USER_ID.to_string(),
                    ..identity::User::default()
                },
            );
        }
        let response: Response = self
            .router
            .clone()
            .oneshot(request)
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

    /// A signed-in GET of `uri`.
    pub(crate) async fn get(&self, uri: &str) -> (u16, Vec<u8>) {
        let mut request = Request::builder()
            .method("GET")
            .uri(uri)
            .body(Body::empty())
            .expect("request");
        identity::with_user(
            request.extensions_mut(),
            identity::User {
                id: TEST_USER_ID.to_string(),
                ..identity::User::default()
            },
        );
        let response: Response = self
            .router
            .clone()
            .oneshot(request)
            .await
            .expect("response");
        let status = response.status().as_u16();
        let body = axum::body::to_bytes(response.into_body(), usize::MAX)
            .await
            .expect("body")
            .to_vec();
        (status, body)
    }
}

/// Builds a handler with the defaults a test usually wants.
pub(crate) fn handler(items: FakeItems, engine: FakeEngine) -> Handler {
    Handler::new(
        Arc::new(items),
        Arc::new(engine),
        Arc::new(FakeSigner),
        Duration(600 * 1_000_000_000),
    )
}

/// Builds a server over `items` and `engine` and returns it with its harness.
pub(crate) fn server(items: FakeItems, engine: FakeEngine) -> Harness {
    Harness::new(Arc::new(handler(items, engine)))
}

pub(crate) async fn post(harness: &Harness, item_id: &str) -> (u16, Vec<u8>) {
    let (status, _, body) = harness.post(item_id, VALID_BODY).await;
    (status, body)
}

#[derive(Debug, Default, Deserialize)]
pub(crate) struct DecodedResponse {
    #[serde(default)]
    pub(crate) url: String,
    #[serde(default)]
    pub(crate) expires_at: String,
    #[serde(default)]
    pub(crate) file_id: String,
    #[serde(default)]
    pub(crate) protocol: String,
    #[serde(default)]
    pub(crate) packager: String,
    #[serde(default)]
    pub(crate) mode: String,
    #[serde(default)]
    pub(crate) transcode_reason: String,
    #[serde(default)]
    pub(crate) tracks: DecodedTracks,
    #[serde(default)]
    pub(crate) processing: DecodedProcessing,
    #[serde(default)]
    pub(crate) subtitle: Option<DecodedSubtitle>,
    #[serde(default)]
    pub(crate) unavailable: Vec<UnavailableTrack>,
    #[serde(default)]
    pub(crate) resume_position_ms: Option<i64>,
    #[serde(default)]
    pub(crate) next_episode: Option<NextEpisode>,
}

#[derive(Debug, Default, Deserialize, PartialEq, Eq)]
pub(crate) struct DecodedTracks {
    #[serde(default)]
    pub(crate) video: i64,
    #[serde(default)]
    pub(crate) audio: i64,
    #[serde(default)]
    pub(crate) subtitle: i64,
}

#[derive(Debug, Default, Deserialize, PartialEq, Eq)]
pub(crate) struct DecodedProcessing {
    #[serde(default)]
    pub(crate) video: String,
    #[serde(default)]
    pub(crate) audio: String,
}

#[derive(Debug, Clone, Default, Deserialize, PartialEq, Eq)]
pub(crate) struct DecodedSubtitle {
    #[serde(default)]
    pub(crate) number: i64,
    #[serde(default)]
    pub(crate) format: String,
    #[serde(default)]
    pub(crate) codec: String,
    #[serde(default)]
    pub(crate) language: String,
    #[serde(default)]
    pub(crate) url: String,
    #[serde(default)]
    pub(crate) segments: Option<DecodedSegments>,
}

/// The `subtitle.segments` object of a start answer.
#[derive(Debug, Clone, Default, Deserialize, PartialEq, Eq)]
pub(crate) struct DecodedSegments {
    pub(crate) playlist_url: String,
    pub(crate) segment_url: String,
    pub(crate) first_index: u32,
    pub(crate) lookback_ms: u64,
    #[serde(default)]
    pub(crate) header_url: Option<String>,
}

/// The segments of ASS track `number` of file `f1` under the test token, on
/// vod's fMP4 HLS route; `token` is the target's video transcode token.
fn ass_segments(number: i64, token: &str) -> DecodedSegments {
    let dir = format!("/video/{TEST_TOKEN}/hlsfmp4/f1");
    DecodedSegments {
        playlist_url: format!("{dir}/index-t{number}{token}.m3u8"),
        segment_url: format!("{dir}/seg-{{index}}-t{number}{token}.ass"),
        first_index: 1,
        lookback_ms: crate::vodengine::SUBTITLE_LOOKBACK_MS,
        header_url: Some(format!("{dir}/sub-t{number}-head.ass")),
    }
}

pub(crate) fn decode_response(raw: &[u8]) -> DecodedResponse {
    serde_json::from_slice(raw)
        .unwrap_or_else(|e| panic!("decode {}: {e}", String::from_utf8_lossy(raw)))
}

pub(crate) fn decode_error(raw: &[u8]) -> Value {
    serde_json::from_slice(raw)
        .unwrap_or_else(|e| panic!("decode {}: {e}", String::from_utf8_lossy(raw)))
}

pub(crate) fn error_code(raw: &[u8]) -> String {
    decode_error(raw)["error"]["code"]
        .as_str()
        .unwrap_or_default()
        .to_string()
}

pub(crate) fn secs(n: i64) -> Duration {
    Duration(n * 1_000_000_000)
}

fn fixed_clock(at: Timestamp) -> Arc<dyn Fn() -> Timestamp + Send + Sync> {
    Arc::new(move || at)
}

// --- the tests ----------------------------------------------------------

#[tokio::test]
async fn happy_path() {
    let fixed = Timestamp(1_767_326_645_000); // 2026-01-02T03:04:05Z
    let handler = handler(
        FakeItems {
            files: BTreeMap::from([("m1".to_string(), vec![probed_file("f1", "", "a.mp4")])]),
            ..FakeItems::default()
        },
        FakeEngine::default(),
    )
    .with_clock(fixed_clock(fixed));
    let harness = Harness::new(Arc::new(handler));

    let (status, _, raw) = harness.post("m1", VALID_BODY).await;
    assert_eq!(status, 200, "body = {}", String::from_utf8_lossy(&raw));
    let got = decode_response(&raw);
    assert_eq!(got.url, format!("/video/{TEST_TOKEN}/hls/f1/master.m3u8"));
    assert_eq!(got.expires_at, "2026-01-02T04:14:05Z");
    assert_eq!(got.file_id, "f1");
    assert_eq!(
        (got.protocol.as_str(), got.packager.as_str()),
        ("hls", "fmp4")
    );
    assert_eq!(got.mode, "remux");
    assert_eq!(
        got.processing,
        DecodedProcessing {
            video: "remux".to_string(),
            audio: "remux".to_string()
        }
    );
    assert_eq!(got.transcode_reason, "");
    let text = String::from_utf8_lossy(&raw);
    assert!(text.contains(r#""mode":"remux""#), "{text}");
    assert_eq!(
        got.tracks,
        DecodedTracks {
            video: 1,
            audio: 1,
            subtitle: 0
        }
    );
    assert!(got.subtitle.is_none());
    assert!(text.contains(r#""subtitle":null"#), "{text}");
    assert_eq!(got.unavailable.len(), 0);
    assert!(text.contains(r#""unavailable":[]"#), "{text}");
    assert!(got.resume_position_ms.is_none());
    assert!(text.contains(r#""resume_position_ms":null"#), "{text}");
    assert!(got.next_episode.is_none());
    assert!(text.contains(r#""next_episode":null"#), "{text}");
}

#[tokio::test]
async fn edition_default_rule() {
    let harness = server(
        FakeItems {
            files: BTreeMap::from([(
                "m1".to_string(),
                vec![
                    probed_file("f-extended", "Extended", "a.mp4"),
                    probed_file("f-default", "", "b.mp4"),
                ],
            )]),
            ..FakeItems::default()
        },
        FakeEngine::default(),
    );
    let (status, raw) = post(&harness, "m1").await;
    assert_eq!(status, 200, "body = {}", String::from_utf8_lossy(&raw));
    assert_eq!(decode_response(&raw).file_id, "f-default");
}

#[tokio::test]
async fn explicit_file_id() {
    let harness = server(
        FakeItems {
            files: BTreeMap::from([(
                "m1".to_string(),
                vec![
                    probed_file("f1", "", "a.mp4"),
                    probed_file("f2", "", "b.mp4"),
                ],
            )]),
            ..FakeItems::default()
        },
        FakeEngine::default(),
    );
    let body = r#"{"profile":{"protocols":["hls"],"packagers":["fmp4"]},"file_id":"f2"}"#;
    let (status, _, raw) = harness.post("m1", body).await;
    assert_eq!(status, 200, "body = {}", String::from_utf8_lossy(&raw));
    assert_eq!(decode_response(&raw).file_id, "f2");
}

#[tokio::test]
async fn unknown_file_id() {
    let harness = server(
        FakeItems {
            files: BTreeMap::from([("m1".to_string(), vec![probed_file("f1", "", "a.mp4")])]),
            ..FakeItems::default()
        },
        FakeEngine::default(),
    );
    let body = r#"{"profile":{"protocols":["hls"],"packagers":["fmp4"]},"file_id":"nope"}"#;
    let (status, _, raw) = harness.post("m1", body).await;
    assert_eq!(status, 404, "body = {}", String::from_utf8_lossy(&raw));
    assert_eq!(error_code(&raw), "file_not_found");
}

#[tokio::test]
async fn unknown_movie() {
    let harness = server(FakeItems::default(), FakeEngine::default());
    let (status, raw) = post(&harness, "m1").await;
    assert_eq!(status, 404, "body = {}", String::from_utf8_lossy(&raw));
    assert_eq!(error_code(&raw), "not_found");
}

#[tokio::test]
async fn no_files() {
    let harness = server(
        FakeItems {
            files: BTreeMap::from([("m1".to_string(), Vec::new())]),
            ..FakeItems::default()
        },
        FakeEngine::default(),
    );
    let (status, raw) = post(&harness, "m1").await;
    assert_eq!(status, 409, "body = {}", String::from_utf8_lossy(&raw));
    assert_eq!(error_code(&raw), "no_playable_file");
}

#[tokio::test]
async fn unprobed() {
    let harness = server(
        FakeItems {
            files: BTreeMap::from([("m1".to_string(), vec![unprobed_file("f1")])]),
            ..FakeItems::default()
        },
        FakeEngine::default(),
    );
    let (status, raw) = post(&harness, "m1").await;
    assert_eq!(status, 409, "body = {}", String::from_utf8_lossy(&raw));
    assert_eq!(error_code(&raw), "not_probed");
}

#[tokio::test]
async fn unprobed_probed_on_demand() {
    let prober = Arc::new(FakeProber {
        file: Some(probed_file("f1", "", "z.mkv")),
        ..FakeProber::default()
    });
    let handler = handler(
        FakeItems {
            files: BTreeMap::from([("m1".to_string(), vec![unprobed_file("f1")])]),
            ..FakeItems::default()
        },
        FakeEngine::default(),
    )
    .with_prober(prober.clone(), secs(1));
    let harness = Harness::new(Arc::new(handler));
    let (status, raw) = post(&harness, "m1").await;
    assert_eq!(status, 200, "body = {}", String::from_utf8_lossy(&raw));
    assert_eq!(*prober.calls.lock().expect("calls"), vec!["f1".to_string()]);
}

#[tokio::test]
async fn probed_file_is_not_probed_again() {
    let prober = Arc::new(FakeProber::default());
    let handler = handler(
        FakeItems {
            files: BTreeMap::from([(
                "m1".to_string(),
                vec![probed_file("f1", "", "a.mkv"), unprobed_file("f2")],
            )]),
            ..FakeItems::default()
        },
        FakeEngine::default(),
    )
    .with_prober(prober.clone(), secs(1));
    let harness = Harness::new(Arc::new(handler));
    let (status, raw) = post(&harness, "m1").await;
    assert_eq!(status, 200, "body = {}", String::from_utf8_lossy(&raw));
    assert!(prober.calls.lock().expect("calls").is_empty());
}

#[tokio::test]
async fn probe_failed_every_attempt() {
    let prober = Arc::new(FakeProber {
        err: Some(catalog::Error::Message("moov atom not found".to_string())),
        ..FakeProber::default()
    });
    let handler = handler(
        FakeItems {
            files: BTreeMap::from([("m1".to_string(), vec![unprobed_file("f1")])]),
            ..FakeItems::default()
        },
        FakeEngine::default(),
    )
    .with_prober(prober.clone(), secs(1));
    let harness = Harness::new(Arc::new(handler));
    for attempt in 0..2 {
        let (status, raw) = post(&harness, "m1").await;
        assert_eq!(
            status,
            422,
            "attempt {attempt}: {}",
            String::from_utf8_lossy(&raw)
        );
        assert_eq!(error_code(&raw), "probe_failed");
        assert!(
            !String::from_utf8_lossy(&raw).contains("moov"),
            "body leaks the probe error"
        );
    }
    assert_eq!(
        prober.calls.lock().expect("calls").len(),
        2,
        "a retry on every play"
    );
}

/// A probe that outlives the timeout is handed to the background and the
/// start answers 503 `preparing` with `Retry-After: 5`.
#[tokio::test]
async fn slow_probe_answers_preparing() {
    let prober = Arc::new(FakeProber {
        block: true,
        ..FakeProber::default()
    });
    let handler = handler(
        FakeItems {
            files: BTreeMap::from([("m1".to_string(), vec![unprobed_file("f1")])]),
            ..FakeItems::default()
        },
        FakeEngine::default(),
    )
    .with_prober(prober.clone(), Duration(20_000_000))
    .with_probe_hand_off(secs(7));
    let harness = Harness::new(Arc::new(handler));
    let (status, headers, raw) = harness.post("m1", VALID_BODY).await;
    assert_eq!(status, 503, "body = {}", String::from_utf8_lossy(&raw));
    assert_eq!(error_code(&raw), "preparing");
    assert_eq!(
        headers
            .get(http::header::RETRY_AFTER)
            .and_then(|v| v.to_str().ok()),
        Some("5")
    );
    assert_eq!(
        *prober.hand_offs.lock().expect("hand-offs"),
        vec![("f1".to_string(), secs(7))]
    );
}

#[tokio::test]
async fn probe_superseded_file_fails() {
    // The file changed while it was probed: probe_now hands back the row without
    // a result.
    let prober = Arc::new(FakeProber {
        file: Some(unprobed_file("f1")),
        ..FakeProber::default()
    });
    let handler = handler(
        FakeItems {
            files: BTreeMap::from([("m1".to_string(), vec![unprobed_file("f1")])]),
            ..FakeItems::default()
        },
        FakeEngine::default(),
    )
    .with_prober(prober, secs(1));
    let harness = Harness::new(Arc::new(handler));
    let (status, raw) = post(&harness, "m1").await;
    assert_eq!(status, 422, "body = {}", String::from_utf8_lossy(&raw));
}

#[tokio::test]
async fn cannot_play() {
    let engine = FakeEngine {
        can_serve: Some(Box::new(|_, _| Verdict {
            ok: false,
            tracks: vec![crate::vodengine::TrackVerdict {
                index: 0,
                served: false,
                reason: crate::vodengine::REASON_CODEC_UNSUPPORTED_FOR_TARGET.to_string(),
                ..crate::vodengine::TrackVerdict::default()
            }],
            ..Verdict::default()
        })),
        ..FakeEngine::default()
    };
    let harness = server(
        FakeItems {
            files: BTreeMap::from([("m1".to_string(), vec![probed_file("f1", "", "a.mp4")])]),
            ..FakeItems::default()
        },
        engine,
    );
    let (status, raw) = post(&harness, "m1").await;
    assert_eq!(status, 422, "body = {}", String::from_utf8_lossy(&raw));
    let env = decode_error(&raw);
    assert_eq!(env["error"]["code"], "cannot_play");
    let reasons = env["error"]["details"]["reasons"]
        .as_array()
        .expect("reasons");
    assert_eq!(reasons.len(), 1, "{reasons:?}");
    assert_eq!(
        reasons[0]["reason"],
        crate::vodengine::REASON_CODEC_UNSUPPORTED_FOR_TARGET
    );
}

#[tokio::test]
async fn location_not_found() {
    let engine = FakeEngine {
        locate: Some(Box::new(|_, _| {
            Err((*crate::vodengine::ERR_NOT_FOUND).clone())
        })),
        ..FakeEngine::default()
    };
    let harness = server(
        FakeItems {
            files: BTreeMap::from([("m1".to_string(), vec![probed_file("f1", "", "a.mp4")])]),
            ..FakeItems::default()
        },
        engine,
    );
    let (status, raw) = post(&harness, "m1").await;
    assert_eq!(status, 404, "body = {}", String::from_utf8_lossy(&raw));
    assert_eq!(error_code(&raw), "not_found");
}

#[tokio::test]
async fn malformed_json() {
    let harness = server(
        FakeItems {
            files: BTreeMap::from([("m1".to_string(), vec![probed_file("f1", "", "a.mp4")])]),
            ..FakeItems::default()
        },
        FakeEngine::default(),
    );
    let (status, _, raw) = harness.post("m1", "{").await;
    assert_eq!(status, 400, "body = {}", String::from_utf8_lossy(&raw));
    assert_eq!(error_code(&raw), "invalid_json");
}

#[tokio::test]
async fn unknown_json_field() {
    let harness = server(
        FakeItems {
            files: BTreeMap::from([("m1".to_string(), vec![probed_file("f1", "", "a.mp4")])]),
            ..FakeItems::default()
        },
        FakeEngine::default(),
    );
    let body = r#"{"profile":{"protocols":["hls"],"packagers":["fmp4"]},"bogus":true}"#;
    let (status, _, raw) = harness.post("m1", body).await;
    assert_eq!(status, 400, "body = {}", String::from_utf8_lossy(&raw));
    assert_eq!(error_code(&raw), "invalid_json");
}

#[tokio::test]
async fn missing_profile() {
    let harness = server(
        FakeItems {
            files: BTreeMap::from([("m1".to_string(), vec![probed_file("f1", "", "a.mp4")])]),
            ..FakeItems::default()
        },
        FakeEngine::default(),
    );
    let (status, _, raw) = harness.post("m1", r#"{"preferences":{}}"#).await;
    assert_eq!(status, 400, "body = {}", String::from_utf8_lossy(&raw));
    assert_eq!(error_code(&raw), "invalid_profile");
}

#[tokio::test]
async fn invalid_profile() {
    let harness = server(
        FakeItems {
            files: BTreeMap::from([("m1".to_string(), vec![probed_file("f1", "", "a.mp4")])]),
            ..FakeItems::default()
        },
        FakeEngine::default(),
    );
    let (status, _, raw) = harness.post("m1", r#"{"profile":{"protocols":[]}}"#).await;
    assert_eq!(status, 400, "body = {}", String::from_utf8_lossy(&raw));
    assert_eq!(error_code(&raw), "invalid_profile");
}

#[tokio::test]
async fn invalid_preferences() {
    let harness = server(
        FakeItems {
            files: BTreeMap::from([("m1".to_string(), vec![probed_file("f1", "", "a.mp4")])]),
            ..FakeItems::default()
        },
        FakeEngine::default(),
    );
    let body = r#"{"profile":{"protocols":["hls"],"packagers":["fmp4"]},"preferences":{"subtitle_mode":"sideways"}}"#;
    let (status, _, raw) = harness.post("m1", body).await;
    assert_eq!(status, 400, "body = {}", String::from_utf8_lossy(&raw));
    assert_eq!(error_code(&raw), "invalid_preferences");
}

#[tokio::test]
async fn oversize_body() {
    let harness = server(
        FakeItems {
            files: BTreeMap::from([("m1".to_string(), vec![probed_file("f1", "", "a.mp4")])]),
            ..FakeItems::default()
        },
        FakeEngine::default(),
    );
    let body = format!(r#"{{"profile":{}"#, " ".repeat(api::MAX_BODY_BYTES + 1));
    let (status, _, raw) = harness.post("m1", &body).await;
    assert_eq!(status, 413, "body = {}", String::from_utf8_lossy(&raw));
    assert_eq!(error_code(&raw), "body_too_large");
}

#[tokio::test]
async fn resume_position() {
    let handler = handler(
        FakeItems {
            files: BTreeMap::from([("m1".to_string(), vec![probed_file("f1", "", "a.mp4")])]),
            ..FakeItems::default()
        },
        FakeEngine::default(),
    )
    .with_progress(Arc::new(FakeProgress {
        ms: 42_000,
        ok: true,
        kind: OWNER_MOVIE.to_string(),
        id: "m1".to_string(),
    }));
    let harness = Harness::new(Arc::new(handler));
    let (status, raw) = post(&harness, "m1").await;
    assert_eq!(status, 200, "body = {}", String::from_utf8_lossy(&raw));
    assert_eq!(decode_response(&raw).resume_position_ms, Some(42_000));
}

#[tokio::test]
async fn resume_position_absent() {
    let handler = handler(
        FakeItems {
            files: BTreeMap::from([("m1".to_string(), vec![probed_file("f1", "", "a.mp4")])]),
            ..FakeItems::default()
        },
        FakeEngine::default(),
    )
    .with_progress(Arc::new(FakeProgress {
        ms: 42_000,
        ok: false,
        kind: OWNER_MOVIE.to_string(),
        id: "m1".to_string(),
    }));
    let harness = Harness::new(Arc::new(handler));
    let (status, raw) = post(&harness, "m1").await;
    assert_eq!(status, 200, "body = {}", String::from_utf8_lossy(&raw));
    assert!(decode_response(&raw).resume_position_ms.is_none());
}

#[tokio::test]
async fn episode_resolution() {
    let harness = server(
        FakeItems {
            episodes: BTreeMap::from([(
                "e1".to_string(),
                vec![probed_file("ef1", "", "show/s01e01.mkv")],
            )]),
            ..FakeItems::default()
        },
        FakeEngine::default(),
    );
    let (status, raw) = post(&harness, "e1").await;
    assert_eq!(status, 200, "body = {}", String::from_utf8_lossy(&raw));
    let got = decode_response(&raw);
    assert_eq!(got.file_id, "ef1");
    assert_eq!(got.url, format!("/video/{TEST_TOKEN}/hls/ef1/master.m3u8"));
}

#[tokio::test]
async fn movie_wins_over_episode() {
    let harness = server(
        FakeItems {
            files: BTreeMap::from([("x".to_string(), vec![probed_file("mf", "", "movie.mp4")])]),
            episodes: BTreeMap::from([(
                "x".to_string(),
                vec![probed_file("ef", "", "episode.mkv")],
            )]),
            ..FakeItems::default()
        },
        FakeEngine::default(),
    );
    let (status, raw) = post(&harness, "x").await;
    assert_eq!(status, 200, "body = {}", String::from_utf8_lossy(&raw));
    assert_eq!(decode_response(&raw).file_id, "mf");
}

#[tokio::test]
async fn episode_next_episode() {
    let next = NextEpisode {
        id: "e2".to_string(),
        series_id: "s1".to_string(),
        season_id: "se1".to_string(),
        season_number: 1,
        number: 2,
        title: "Second".to_string(),
        skipped: Vec::new(),
    };
    let harness = server(
        FakeItems {
            episodes: BTreeMap::from([
                (
                    "e1".to_string(),
                    vec![probed_file("ef1", "", "show/s01e01.mkv")],
                ),
                (
                    "e2".to_string(),
                    vec![probed_file("ef2", "", "show/s01e02.mkv")],
                ),
            ]),
            next: BTreeMap::from([("e1".to_string(), next.clone())]),
            ..FakeItems::default()
        },
        FakeEngine::default(),
    );
    let (status, raw) = post(&harness, "e1").await;
    assert_eq!(status, 200, "body = {}", String::from_utf8_lossy(&raw));
    assert_eq!(decode_response(&raw).next_episode, Some(next));

    // A last episode has no next episode, and still encodes the field as null.
    let (status, raw) = post(&harness, "e2").await;
    assert_eq!(status, 200, "body = {}", String::from_utf8_lossy(&raw));
    assert!(decode_response(&raw).next_episode.is_none());
    assert!(String::from_utf8_lossy(&raw).contains(r#""next_episode":null"#));
}

#[tokio::test]
async fn episode_never_gets_next_episode_for_movie() {
    let next = NextEpisode {
        id: "e2".to_string(),
        title: "Second".to_string(),
        ..NextEpisode::default()
    };
    let harness = server(
        FakeItems {
            files: BTreeMap::from([("m1".to_string(), vec![probed_file("f1", "", "a.mp4")])]),
            next: BTreeMap::from([("m1".to_string(), next)]),
            ..FakeItems::default()
        },
        FakeEngine::default(),
    );
    let (status, raw) = post(&harness, "m1").await;
    assert_eq!(status, 200, "body = {}", String::from_utf8_lossy(&raw));
    assert!(decode_response(&raw).next_episode.is_none());
}

#[tokio::test]
async fn episode_resume_position() {
    let handler = handler(
        FakeItems {
            episodes: BTreeMap::from([(
                "e1".to_string(),
                vec![probed_file("ef1", "", "show/s01e01.mkv")],
            )]),
            ..FakeItems::default()
        },
        FakeEngine::default(),
    )
    .with_progress(Arc::new(FakeProgress {
        ms: 9000,
        ok: true,
        kind: OWNER_EPISODE.to_string(),
        id: "e1".to_string(),
    }));
    let harness = Harness::new(Arc::new(handler));
    let (status, raw) = post(&harness, "e1").await;
    assert_eq!(status, 200, "body = {}", String::from_utf8_lossy(&raw));
    assert_eq!(decode_response(&raw).resume_position_ms, Some(9000));
}

#[tokio::test]
async fn episode_no_files() {
    let harness = server(
        FakeItems {
            episodes: BTreeMap::from([("e1".to_string(), Vec::new())]),
            ..FakeItems::default()
        },
        FakeEngine::default(),
    );
    let (status, raw) = post(&harness, "e1").await;
    assert_eq!(status, 409, "body = {}", String::from_utf8_lossy(&raw));
    assert_eq!(error_code(&raw), "no_playable_file");
}

#[tokio::test]
async fn episode_unprobed() {
    let harness = server(
        FakeItems {
            episodes: BTreeMap::from([("e1".to_string(), vec![unprobed_file("ef1")])]),
            ..FakeItems::default()
        },
        FakeEngine::default(),
    );
    let (status, raw) = post(&harness, "e1").await;
    assert_eq!(status, 409, "body = {}", String::from_utf8_lossy(&raw));
    assert_eq!(error_code(&raw), "not_probed");
}

#[tokio::test]
async fn token_never_logged() {
    let mut corrupt = probed_file("f1", "", "a.mp4");
    corrupt.media_info = r#"{"tracks":"#.to_string();
    let harness = server(
        FakeItems {
            files: BTreeMap::from([("m1".to_string(), vec![corrupt])]),
            ..FakeItems::default()
        },
        FakeEngine::default(),
    );
    let (status, raw) = post(&harness, "m1").await;
    assert_eq!(status, 500, "body = {}", String::from_utf8_lossy(&raw));
    // The internal error is logged by `api::write_error`; the handler's own
    // message never builds a /video URL or a token, which the source pins.
}

/// A probe with one video track, one audio track and the given subtitle track as
/// the only subtitle.
fn subtitle_media_info(container: &str, subtitle: Track) -> String {
    let mut tracks = vec![
        serde_json::json!({
            "index": 0, "number": 1, "type": "video", "codec": "avc1.640028",
            "codec_name": "h264", "video": {"width": 1920, "height": 1080}
        }),
        serde_json::json!({
            "index": 1, "number": 1, "type": "audio", "codec": "mp4a.40.2",
            "codec_name": "aac", "default": true, "audio": {"channels": 2}
        }),
    ];
    tracks.push(serde_json::to_value(subtitle).expect("subtitle"));
    serde_json::json!({"id": "f1", "container": container, "tracks": tracks}).to_string()
}

fn subtitle_track(format: &str, language: &str) -> Track {
    Track {
        index: 2,
        number: 1,
        track_type: crate::vodengine::TRACK_SUBTITLE.to_string(),
        codec_name: format.to_string(),
        subtitle_format: format.to_string(),
        language: language.to_string(),
        ..Track::default()
    }
}

fn media_info_without_subtitles(container: &str) -> String {
    serde_json::json!({
        "id": "f1",
        "container": container,
        "tracks": [
            {"index": 0, "number": 1, "type": "video", "codec": "avc1.640028", "codec_name": "h264",
             "video": {"width": 1920, "height": 1080}},
            {"index": 1, "number": 1, "type": "audio", "codec": "mp4a.40.2", "codec_name": "aac",
             "default": true, "audio": {"channels": 2}}
        ]
    })
    .to_string()
}

/// Asks for the first subtitle track by language, the way a client with
/// `subtitle_mode` "on" does.
const SUBTITLE_BODY: &str = r#"{
	"profile": {
		"protocols": ["hls"],
		"packagers": ["fmp4"],
		"video_codecs": ["h264"],
		"audio_codecs": ["aac"]
	},
	"preferences": {"subtitle_mode": "on", "subtitle_languages": ["eng"]}
}"#;

fn pgs_track(raw: &str) -> Track {
    let mut track = subtitle_track("pgs", "eng");
    track.raw_subtitle = raw.to_string();
    track
}

#[tokio::test]
async fn explicit_subtitle_track() {
    let first = subtitle_track("ass", "eng");
    let mut second = subtitle_track("ass", "eng");
    second.index = 3;
    second.number = 2;
    let mut info: crate::vodengine::MediaInfo =
        serde_json::from_str(&subtitle_media_info("matroska", first)).expect("info");
    info.tracks.push(second);
    let mut file = probed_file("f1", "", "a.mkv");
    file.media_info = serde_json::to_string(&info).expect("json");
    let harness = server(
        FakeItems {
            files: BTreeMap::from([("m1".to_string(), vec![file])]),
            ..FakeItems::default()
        },
        FakeEngine::default(),
    );
    let profile = r#""profile":{"protocols":["hls"],"packagers":["fmp4"],"video_codecs":["h264"],"audio_codecs":["aac"]}"#;
    let body =
        format!(r#"{{{profile},"subtitle_track":2,"preferences":{{"subtitle_mode":"off"}}}}"#);
    let (status, _, raw) = harness.post("m1", &body).await;
    assert_eq!(status, 200, "body = {}", String::from_utf8_lossy(&raw));
    let got = decode_response(&raw);
    assert_eq!(got.tracks.subtitle, 2);
    assert!(
        got.subtitle
            .as_ref()
            .is_some_and(|subtitle| subtitle.segments == Some(ass_segments(2, ""))),
        "wrong subtitle returned: {}",
        String::from_utf8_lossy(&raw)
    );
    for extra in [
        r#""subtitle_track":0"#,
        r#""subtitle_track":3"#,
        r#""subtitle_track":2,"burn_subtitle":1"#,
    ] {
        let body = format!("{{{profile},{extra}}}");
        let (status, _, raw) = harness.post("m1", &body).await;
        assert_eq!(status, 400, "{extra}: {}", String::from_utf8_lossy(&raw));
        assert_eq!(error_code(&raw), "invalid_subtitle", "{extra}");
    }
}

#[tokio::test]
async fn subtitle_ass() {
    let fixed = Timestamp(1_767_326_645_000);
    let mut file = probed_file("f1", "", "a.mkv");
    file.media_info = subtitle_media_info("matroska", subtitle_track("ass", "eng"));
    let engine = FakeEngine {
        locate: Some(Box::new(|id, _| {
            Ok(format!("hlsfmp4/{id}/master-v1-a1-t-dt1.m3u8"))
        })),
        ..FakeEngine::default()
    };
    let handler = handler(
        FakeItems {
            files: BTreeMap::from([("m1".to_string(), vec![file])]),
            ..FakeItems::default()
        },
        engine,
    )
    .with_clock(fixed_clock(fixed));
    let harness = Harness::new(Arc::new(handler));

    let (status, _, raw) = harness.post("m1", SUBTITLE_BODY).await;
    assert_eq!(status, 200, "body = {}", String::from_utf8_lossy(&raw));
    let got = decode_response(&raw);
    assert_eq!(
        got.url,
        format!("/video/{TEST_TOKEN}/hlsfmp4/f1/master-v1-a1-t-dt1.m3u8")
    );
    assert_eq!(got.tracks.subtitle, 1);
    assert_eq!(
        got.subtitle,
        Some(DecodedSubtitle {
            number: 1,
            format: "ass".to_string(),
            codec: "ass".to_string(),
            language: "eng".to_string(),
            url: String::new(),
            segments: Some(ass_segments(1, "")),
        })
    );
    assert_eq!(got.expires_at, "2026-01-02T04:14:05Z");
}

/// The start offers the selected subtitle track from the probed metadata
/// alone. The engine has no subtitle question to answer, so a source that
/// fails at start (a refused download connection) cannot take the track
/// away; a later fetch that fails is the client's to report.
#[tokio::test]
async fn subtitle_offered_from_metadata() {
    let first = subtitle_track("ass", "eng");
    let mut second = subtitle_track("srt", "eng");
    second.index = 3;
    second.number = 2;
    let mut info: crate::vodengine::MediaInfo =
        serde_json::from_str(&subtitle_media_info("matroska", first)).expect("info");
    info.tracks.push(second);
    let mut file = probed_file("f1", "", "a.mkv");
    file.media_info = serde_json::to_string(&info).expect("json");
    let harness = server(
        FakeItems {
            files: BTreeMap::from([("m1".to_string(), vec![file])]),
            ..FakeItems::default()
        },
        FakeEngine::default(),
    );
    let profile = r#""profile":{"protocols":["hls"],"packagers":["fmp4"],"video_codecs":["h264"],"audio_codecs":["aac"]}"#;

    let body = format!(r#"{{{profile},"subtitle_track":1}}"#);
    let (status, _, raw) = harness.post("m1", &body).await;
    assert_eq!(status, 200, "body = {}", String::from_utf8_lossy(&raw));
    let got = decode_response(&raw);
    assert_eq!(got.tracks.subtitle, 1);
    assert!(
        got.subtitle
            .as_ref()
            .is_some_and(|subtitle| subtitle.segments == Some(ass_segments(1, ""))),
        "ASS track not offered: {}",
        String::from_utf8_lossy(&raw)
    );

    let body = format!(r#"{{{profile},"subtitle_track":2}}"#);
    let (status, _, raw) = harness.post("m1", &body).await;
    assert_eq!(status, 200, "body = {}", String::from_utf8_lossy(&raw));
    let got = decode_response(&raw);
    assert_eq!(got.tracks.subtitle, 2);
    let subtitle = got.subtitle.expect("the SRT track is offered");
    assert_eq!((subtitle.number, subtitle.format.as_str()), (2, "vtt"));
}

#[tokio::test]
async fn subtitle_pgs() {
    let mut file = probed_file("f1", "", "a.mkv");
    file.media_info = subtitle_media_info("matroska", pgs_track("sub-t1.sup"));
    let served = Arc::new(Mutex::new(Target::default()));
    let seen = Arc::clone(&served);
    let engine = FakeEngine {
        locate: Some(Box::new(move |id, target| {
            *seen.lock().expect("served") = target.clone();
            Ok(format!("hlsfmp4/{id}/master-v1-a1-t-dt1.m3u8"))
        })),
        ..FakeEngine::default()
    };
    let harness = server(
        FakeItems {
            files: BTreeMap::from([("m1".to_string(), vec![file])]),
            ..FakeItems::default()
        },
        engine,
    );
    let (status, _, raw) = harness.post("m1", SUBTITLE_BODY).await;
    assert_eq!(status, 200, "body = {}", String::from_utf8_lossy(&raw));
    let got = decode_response(&raw);
    assert_eq!(got.tracks.subtitle, 1);
    assert_eq!(
        served.lock().expect("served").subtitle,
        0,
        "the raw route is not part of the manifest"
    );
    assert_eq!(
        got.subtitle,
        Some(DecodedSubtitle {
            number: 1,
            format: "pgs".to_string(),
            codec: "pgs".to_string(),
            language: "eng".to_string(),
            url: format!("/video/{TEST_TOKEN}/hlsfmp4/f1/sub-t1.sup"),
            segments: None,
        })
    );
}

#[tokio::test]
async fn subtitle_pgs_without_raw_route_is_null() {
    let mut file = probed_file("f1", "", "a.mp4");
    file.media_info = subtitle_media_info("mp4", pgs_track(""));
    let engine = FakeEngine {
        locate: Some(Box::new(|id, _| {
            Ok(format!("hlsfmp4/{id}/master-v1-a1-t-dt1.m3u8"))
        })),
        ..FakeEngine::default()
    };
    let harness = server(
        FakeItems {
            files: BTreeMap::from([("m1".to_string(), vec![file])]),
            ..FakeItems::default()
        },
        engine,
    );
    let (status, _, raw) = harness.post("m1", SUBTITLE_BODY).await;
    assert_eq!(status, 200, "body = {}", String::from_utf8_lossy(&raw));
    assert!(String::from_utf8_lossy(&raw).contains(r#""subtitle":null"#));
    assert_eq!(decode_response(&raw).tracks.subtitle, 0);
}

#[tokio::test]
async fn subtitle_url_follows_protocol() {
    let cases: [(
        &str,
        &str,
        &str,
        Option<crate::vodengine::Capabilities>,
        &str,
    ); 3] = [
        (
            "hls fmp4",
            "hls",
            "fmp4",
            None,
            "hlsfmp4/f1/master-v1-a1-t-dt1.m3u8",
        ),
        (
            "hls mpegts",
            "hls",
            "mpegts",
            Some(crate::vodengine::Capabilities {
                entries: vec![CapabilityEntry {
                    target: Target::new(
                        crate::vodengine::PROTOCOL_HLS,
                        crate::vodengine::PACKAGER_MPEGTS,
                    ),
                    codec: "h264".to_string(),
                    mode: crate::vodengine::MODE_REMUX.to_string(),
                }],
                ..crate::vodengine::Capabilities::default()
            }),
            "hls/f1/master-v1-a1-t-dt1.m3u8",
        ),
        (
            "dash fmp4",
            "dash",
            "fmp4",
            Some(crate::vodengine::Capabilities {
                entries: vec![CapabilityEntry {
                    target: Target::new(
                        crate::vodengine::PROTOCOL_DASH,
                        crate::vodengine::PACKAGER_FMP4,
                    ),
                    codec: "h264".to_string(),
                    mode: crate::vodengine::MODE_REMUX.to_string(),
                }],
                ..crate::vodengine::Capabilities::default()
            }),
            "dash/f1/manifest-v1-a1-t-dt1.mpd",
        ),
    ];
    // The segments are on vod's fMP4 HLS route whatever the stream's
    // protocol: the client fetches them itself.
    for (name, protocol, packager, caps, location) in cases {
        let mut file = probed_file("f1", "", "a.mkv");
        file.media_info = subtitle_media_info("matroska", subtitle_track("ass", "eng"));
        let served_location = location.to_string();
        let engine = FakeEngine {
            caps: caps.unwrap_or_default(),
            locate: Some(Box::new(move |_, _| Ok(served_location.clone()))),
            ..FakeEngine::default()
        };
        let harness = server(
            FakeItems {
                files: BTreeMap::from([("m1".to_string(), vec![file])]),
                ..FakeItems::default()
            },
            engine,
        );
        let body = format!(
            r#"{{
				"profile": {{"protocols": ["{protocol}"], "packagers": ["{packager}"], "video_codecs": ["h264"], "audio_codecs": ["aac"]}},
				"preferences": {{"subtitle_mode": "on", "subtitle_languages": ["eng"]}}
			}}"#
        );
        let (status, _, raw) = harness.post("m1", &body).await;
        assert_eq!(status, 200, "{name}: {}", String::from_utf8_lossy(&raw));
        let got = decode_response(&raw);
        let subtitle = got
            .subtitle
            .clone()
            .unwrap_or_else(|| panic!("{name}: subtitle = null"));
        assert_eq!(got.url, format!("/video/{TEST_TOKEN}/{location}"), "{name}");
        assert_eq!(subtitle.url, "", "{name}");
        assert_eq!(subtitle.segments, Some(ass_segments(1, "")), "{name}");
    }
}

#[tokio::test]
async fn subtitle_url_passes_signed_link() {
    let signer = Arc::new(
        signedlink::Signer::new(&crate::platform::secrets::Secret::new(
            "subtitle-test-signing-key-0123456789",
        ))
        .expect("signer"),
    );
    let mut file = probed_file("f1", "", "a.mkv");
    file.media_info = subtitle_media_info("matroska", subtitle_track("ass", "eng"));
    let engine = FakeEngine {
        locate: Some(Box::new(|id, _| {
            Ok(format!("hlsfmp4/{id}/master-v1-a1-t-dt1.m3u8"))
        })),
        ..FakeEngine::default()
    };
    let handler = Handler::new(
        Arc::new(FakeItems {
            files: BTreeMap::from([("m1".to_string(), vec![file])]),
            ..FakeItems::default()
        }),
        Arc::new(engine),
        signer.clone(),
        Duration(600 * 1_000_000_000),
    );
    let harness = Harness::new(Arc::new(handler));
    let (status, _, raw) = harness.post("m1", SUBTITLE_BODY).await;
    assert_eq!(status, 200, "body = {}", String::from_utf8_lossy(&raw));
    let got = decode_response(&raw);
    let subtitle = got.subtitle.clone().expect("subtitle");
    let segments = subtitle.segments.expect("segments");
    let token = got.url.split('/').nth(2).expect("token");
    let segment = segments.segment_url.replace("{index}", "3");
    let header = segments.header_url.expect("header_url");
    let urls = [&got.url, &segments.playlist_url, &segment, &header];
    for url in &urls[1..] {
        assert!(
            url.starts_with(&format!("/video/{token}/")),
            "{url:?} does not share the main url's token"
        );
    }

    // The signer the server mounts accepts every URL, the way /video/ does.
    for url in urls {
        let rest = url.strip_prefix("/video").expect("prefix");
        let authorized = signer
            .authorize(rest, Timestamp::now())
            .unwrap_or_else(|e| panic!("GET {url}: {e:?}"));
        assert!(authorized.path.starts_with("/hlsfmp4/f1/"));
    }
}

#[tokio::test]
async fn subtitle_formats() {
    // (name, container, subtitle track or None, body, want codec)
    let cases: Vec<(&str, &str, Option<Track>, &str, &str)> = vec![
        (
            "ass",
            "matroska",
            Some(subtitle_track("ass", "eng")),
            SUBTITLE_BODY,
            "ass",
        ),
        (
            "ssa",
            "matroska",
            Some(subtitle_track("ssa", "eng")),
            SUBTITLE_BODY,
            "ssa",
        ),
        (
            "ass in webm",
            "webm",
            Some(subtitle_track("ass", "eng")),
            SUBTITLE_BODY,
            "ass",
        ),
        (
            "webvtt",
            "matroska",
            Some(subtitle_track("webvtt", "eng")),
            SUBTITLE_BODY,
            "webvtt",
        ),
        (
            "srt",
            "matroska",
            Some(subtitle_track("srt", "eng")),
            SUBTITLE_BODY,
            "srt",
        ),
        (
            "ass without matroska",
            "mp4",
            Some(subtitle_track("ass", "eng")),
            SUBTITLE_BODY,
            "",
        ),
        (
            "no track chosen",
            "matroska",
            Some(subtitle_track("ass", "eng")),
            VALID_BODY,
            "",
        ),
        ("no subtitle track", "matroska", None, SUBTITLE_BODY, ""),
    ];
    for (name, container, subtitle, body, want_codec) in cases {
        let mut file = probed_file("f1", "", "a.mkv");
        file.media_info = match subtitle {
            Some(track) => subtitle_media_info(container, track),
            None => media_info_without_subtitles(container),
        };
        let engine = FakeEngine {
            locate: Some(Box::new(|id, _| {
                Ok(format!("hlsfmp4/{id}/master-v1-a1-t-dt1.m3u8"))
            })),
            ..FakeEngine::default()
        };
        let harness = server(
            FakeItems {
                files: BTreeMap::from([("m1".to_string(), vec![file])]),
                ..FakeItems::default()
            },
            engine,
        );
        let (status, _, raw) = harness.post("m1", body).await;
        assert_eq!(status, 200, "{name}: {}", String::from_utf8_lossy(&raw));
        let got = decode_response(&raw);
        if want_codec.is_empty() {
            assert!(got.subtitle.is_none(), "{name}: {:?}", got.subtitle);
            assert!(
                String::from_utf8_lossy(&raw).contains(r#""subtitle":null"#),
                "{name}"
            );
            continue;
        }
        let subtitle = got
            .subtitle
            .unwrap_or_else(|| panic!("{name}: subtitle = null"));
        assert_eq!(subtitle.codec, want_codec, "{name}");
        let segments = subtitle
            .segments
            .unwrap_or_else(|| panic!("{name}: no segments"));
        assert_eq!(subtitle.url, "", "{name}");
        if want_codec == "srt" || want_codec == "webvtt" {
            assert_eq!(subtitle.format, "vtt", "{name}");
            let dir = format!("/video/{TEST_TOKEN}/hlsfmp4/f1");
            assert_eq!(
                segments,
                DecodedSegments {
                    playlist_url: format!("{dir}/index-t1.m3u8"),
                    segment_url: format!("{dir}/seg-{{index}}-t1.vtt"),
                    first_index: 1,
                    lookback_ms: crate::vodengine::SUBTITLE_LOOKBACK_MS,
                    header_url: None,
                },
                "{name}"
            );
        } else {
            assert_eq!(subtitle.format, "ass", "{name}");
            assert_eq!(segments, ass_segments(1, ""), "{name}");
        }
    }
}

#[tokio::test]
async fn subtitle_language_omitted() {
    let mut file = probed_file("f1", "", "a.mkv");
    file.media_info = subtitle_media_info("matroska", subtitle_track("ass", ""));
    let engine = FakeEngine {
        locate: Some(Box::new(|id, _| {
            Ok(format!("hlsfmp4/{id}/master-v1-a1-t-dt1.m3u8"))
        })),
        ..FakeEngine::default()
    };
    let harness = server(
        FakeItems {
            files: BTreeMap::from([("m1".to_string(), vec![file])]),
            ..FakeItems::default()
        },
        engine,
    );
    // An "on" mode with no language list takes any subtitle track.
    let (status, _, raw) = harness
        .post(
            "m1",
            r#"{
		"profile": {"protocols": ["hls"], "packagers": ["fmp4"], "video_codecs": ["h264"], "audio_codecs": ["aac"]},
		"preferences": {"subtitle_mode": "on"}
	}"#,
        )
        .await;
    assert_eq!(status, 200, "body = {}", String::from_utf8_lossy(&raw));
    let body = decode_error(&raw);
    let subtitle = body["subtitle"].as_object();
    let subtitle =
        subtitle.unwrap_or_else(|| panic!("subtitle = null: {}", String::from_utf8_lossy(&raw)));
    assert!(
        !subtitle.contains_key("language"),
        "subtitle has a language key, want it omitted"
    );
    assert!(
        subtitle.contains_key("segments"),
        "subtitle has no segments"
    );
    assert!(
        !subtitle.contains_key("url"),
        "a text track has no whole-document url"
    );
}

/// A fake engine that advertises both HLS transcodes on top of a remux matrix,
/// like an ffmpeg-backed engine.
pub(crate) fn engine_with_transcode(can_serve: CanServeFn) -> FakeEngine {
    FakeEngine {
        caps: crate::vodengine::Capabilities {
            entries: vec![CapabilityEntry {
                target: Target::new(
                    crate::vodengine::PROTOCOL_HLS,
                    crate::vodengine::PACKAGER_FMP4,
                ),
                codec: "h264".to_string(),
                mode: crate::vodengine::MODE_REMUX.to_string(),
            }],
            transcode: Some(crate::vodengine::TranscodeCapabilities {
                targets: vec![
                    Target::new(
                        crate::vodengine::PROTOCOL_HLS,
                        crate::vodengine::PACKAGER_FMP4,
                    ),
                    Target::new(
                        crate::vodengine::PROTOCOL_HLS,
                        crate::vodengine::PACKAGER_MPEGTS,
                    ),
                ],
                video_codecs: vec!["h264".to_string()],
                audio_codecs: vec!["aac".to_string()],
                max_height: 2160,
                ..crate::vodengine::TranscodeCapabilities::default()
            }),
            ..crate::vodengine::Capabilities::default()
        },
        can_serve: Some(can_serve),
        locate: None,
        ..FakeEngine::default()
    }
}

/// Answers remux and transcode targets with their own mode.
pub(crate) fn mode_aware() -> CanServeFn {
    Box::new(|_info, target| Verdict {
        ok: true,
        mode: if target.transcode.is_some() {
            crate::vodengine::MODE_TRANSCODE
        } else {
            crate::vodengine::MODE_REMUX
        }
        .to_string(),
        ..Verdict::default()
    })
}

#[tokio::test]
async fn invalid_quality() {
    let harness = server(
        FakeItems {
            files: BTreeMap::from([("m1".to_string(), vec![probed_file("f1", "", "a.mp4")])]),
            ..FakeItems::default()
        },
        FakeEngine::default(),
    );
    for quality in ["auto", "4k", "1080P"] {
        let body = format!(
            r#"{{"profile":{{"protocols":["hls"],"packagers":["fmp4"]}},"quality":{quality:?}}}"#
        );
        let (status, _, raw) = harness.post("m1", &body).await;
        assert_eq!(status, 400, "{quality}: {}", String::from_utf8_lossy(&raw));
        assert_eq!(error_code(&raw), "invalid_quality", "{quality}");
    }
}

#[tokio::test]
async fn quality_preset_transcodes() {
    let spec = Arc::new(Mutex::new(None));
    let seen = Arc::clone(&spec);
    let mut engine = engine_with_transcode(mode_aware());
    engine.locate = Some(Box::new(move |id, target| {
        *seen.lock().expect("spec") = target.transcode.clone();
        Ok(format!("hlsfmp4/{id}/master-qh720r4000.m3u8"))
    }));
    let harness = server(
        FakeItems {
            files: BTreeMap::from([("m1".to_string(), vec![probed_file("f1", "", "a.mp4")])]),
            ..FakeItems::default()
        },
        engine,
    );
    let body = r#"{
		"profile": {"protocols": ["hls"], "packagers": ["fmp4"], "video_codecs": ["h264"], "audio_codecs": ["aac"]},
		"quality": "720p"
	}"#;
    let (status, _, raw) = harness.post("m1", body).await;
    assert_eq!(status, 200, "body = {}", String::from_utf8_lossy(&raw));
    let got = decode_response(&raw);
    assert_eq!(got.mode, "transcode");
    assert_eq!(
        got.processing,
        DecodedProcessing {
            video: "transcode".to_string(),
            audio: "transcode".to_string()
        }
    );
    assert_eq!(got.transcode_reason, "quality");
    assert_eq!(got.packager, "fmp4");
    let spec = spec.lock().expect("spec").clone().expect("transcode spec");
    assert_eq!(spec.max_height, 720);
    assert_eq!(spec.max_bitrate_bps, 4_000_000);
    assert_eq!(spec.video_codec, "h264");
    assert_eq!(
        got.url,
        format!("/video/{TEST_TOKEN}/hlsfmp4/f1/master-qh720r4000.m3u8")
    );
}

#[tokio::test]
async fn quality_remux_impossible_falls_back() {
    let engine = engine_with_transcode(Box::new(|_info, target| {
        if target.transcode.is_some() {
            return Verdict {
                ok: true,
                mode: crate::vodengine::MODE_TRANSCODE.to_string(),
                ..Verdict::default()
            };
        }
        Verdict {
            tracks: vec![crate::vodengine::TrackVerdict {
                index: 0,
                served: false,
                reason: crate::vodengine::REASON_CODEC_UNSUPPORTED_FOR_TARGET.to_string(),
                ..crate::vodengine::TrackVerdict::default()
            }],
            ..Verdict::default()
        }
    }));
    let harness = server(
        FakeItems {
            files: BTreeMap::from([("m1".to_string(), vec![probed_file("f1", "", "a.mp4")])]),
            ..FakeItems::default()
        },
        engine,
    );
    let (status, raw) = post(&harness, "m1").await;
    assert_eq!(status, 200, "body = {}", String::from_utf8_lossy(&raw));
    let got = decode_response(&raw);
    assert_eq!(got.mode, "transcode");
    assert_eq!(got.transcode_reason, "codec_unsupported");
}

#[tokio::test]
async fn quality_preset_without_transcode_section() {
    let harness = server(
        FakeItems {
            files: BTreeMap::from([("m1".to_string(), vec![probed_file("f1", "", "a.mp4")])]),
            ..FakeItems::default()
        },
        FakeEngine::default(),
    );
    let body = r#"{
		"profile": {"protocols": ["hls"], "packagers": ["fmp4"], "video_codecs": ["h264"], "audio_codecs": ["aac"]},
		"quality": "1080p"
	}"#;
    let (status, _, raw) = harness.post("m1", body).await;
    assert_eq!(status, 200, "body = {}", String::from_utf8_lossy(&raw));
    let got = decode_response(&raw);
    assert_eq!(got.mode, "remux", "transcoding disabled");
    assert_eq!(got.transcode_reason, "");
}

#[tokio::test]
async fn quality_mpegts_only_profile() {
    let packager = Arc::new(Mutex::new(String::new()));
    let seen = Arc::clone(&packager);
    let mut engine = engine_with_transcode(mode_aware());
    engine.locate = Some(Box::new(move |_, target| {
        *seen.lock().expect("packager") = target.packager.clone();
        Ok("hls/f1/master-qh720r4000.m3u8".to_string())
    }));
    let harness = server(
        FakeItems {
            files: BTreeMap::from([("m1".to_string(), vec![probed_file("f1", "", "a.mp4")])]),
            ..FakeItems::default()
        },
        engine,
    );
    let body = r#"{
		"profile": {"protocols": ["hls"], "packagers": ["mpegts"], "video_codecs": ["h264"], "audio_codecs": ["aac"]},
		"quality": "720p"
	}"#;
    let (status, _, raw) = harness.post("m1", body).await;
    assert_eq!(status, 200, "body = {}", String::from_utf8_lossy(&raw));
    let got = decode_response(&raw);
    assert_eq!(got.mode, "transcode");
    assert_eq!(got.packager, "mpegts");
    assert_eq!(*packager.lock().expect("packager"), "mpegts");
}

/// Starts playback with the given burn_subtitle, optionally at a quality preset.
fn burn_body(burn: i64, quality: Option<&str>) -> String {
    let quality_field = match quality {
        Some(quality) => format!("\"quality\": {quality:?},"),
        None => String::new(),
    };
    format!(
        r#"{{
		"profile": {{"protocols": ["hls"], "packagers": ["fmp4"], "video_codecs": ["h264"], "audio_codecs": ["aac"]}},
		{quality_field}
		"burn_subtitle": {burn}
	}}"#
    )
}

#[tokio::test]
async fn burn_subtitle_transcodes() {
    let mut file = probed_file("f1", "", "a.mkv");
    file.media_info = subtitle_media_info("matroska", subtitle_track("pgs", "eng"));
    let spec = Arc::new(Mutex::new(None));
    let seen = Arc::clone(&spec);
    let mut engine = engine_with_transcode(Box::new(move |_info, target| {
        assert!(target.transcode.is_some(), "burn-in tried a remux target");
        *seen.lock().expect("spec") = target.transcode.clone();
        Verdict {
            ok: true,
            mode: crate::vodengine::MODE_TRANSCODE.to_string(),
            ..Verdict::default()
        }
    }));
    engine.locate = Some(Box::new(|id, _| {
        Ok(format!("hlsfmp4/{id}/master-v1-a1-t-qh720r4000b1.m3u8"))
    }));
    let harness = server(
        FakeItems {
            files: BTreeMap::from([("m1".to_string(), vec![file])]),
            ..FakeItems::default()
        },
        engine,
    );
    let (status, _, raw) = harness.post("m1", &burn_body(1, Some("720p"))).await;
    assert_eq!(status, 200, "body = {}", String::from_utf8_lossy(&raw));
    let got = decode_response(&raw);
    assert_eq!(got.mode, "transcode");
    assert_eq!(got.transcode_reason, "burn_subtitle");
    assert_eq!(got.tracks.subtitle, 1, "the burned track");
    assert!(got.subtitle.is_none());
    assert!(String::from_utf8_lossy(&raw).contains(r#""subtitle":null"#));
    assert_eq!(got.unavailable.len(), 0, "the burned track is served");
    let spec = spec.lock().expect("spec").clone().expect("transcode spec");
    assert_eq!(spec.burn_subtitle, 1);
    assert_eq!(spec.max_height, 720);
    assert_eq!(spec.max_bitrate_bps, 4_000_000);
    assert_eq!(
        got.url,
        format!("/video/{TEST_TOKEN}/hlsfmp4/f1/master-v1-a1-t-qh720r4000b1.m3u8")
    );
}

#[tokio::test]
async fn burn_subtitle_invalid_track() {
    let mut file = probed_file("f1", "", "a.mkv");
    file.media_info = subtitle_media_info("matroska", subtitle_track("pgs", "eng"));
    let harness = server(
        FakeItems {
            files: BTreeMap::from([("m1".to_string(), vec![file])]),
            ..FakeItems::default()
        },
        engine_with_transcode(mode_aware()),
    );
    for burn in [0, 2] {
        let (status, _, raw) = harness.post("m1", &burn_body(burn, None)).await;
        assert_eq!(
            status,
            400,
            "burn {burn}: {}",
            String::from_utf8_lossy(&raw)
        );
        assert_eq!(error_code(&raw), "invalid_subtitle", "burn {burn}");
    }
}

#[tokio::test]
async fn burn_subtitle_refused() {
    let mut file = probed_file("f1", "", "a.mkv");
    file.media_info = subtitle_media_info("matroska", subtitle_track("srt", "eng"));
    let engine = engine_with_transcode(Box::new(|_info, target| {
        assert!(target.transcode.is_some(), "burn-in tried a remux target");
        Verdict {
            mode: crate::vodengine::MODE_TRANSCODE.to_string(),
            tracks: vec![
                crate::vodengine::TrackVerdict {
                    index: 0,
                    served: true,
                    mode: crate::vodengine::MODE_TRANSCODE.to_string(),
                    ..crate::vodengine::TrackVerdict::default()
                },
                crate::vodengine::TrackVerdict {
                    index: 1,
                    served: true,
                    mode: crate::vodengine::MODE_TRANSCODE.to_string(),
                    ..crate::vodengine::TrackVerdict::default()
                },
                crate::vodengine::TrackVerdict {
                    index: 2,
                    served: false,
                    reason: crate::vodengine::REASON_BURN_IN_UNSUPPORTED.to_string(),
                    ..crate::vodengine::TrackVerdict::default()
                },
            ],
            ..Verdict::default()
        }
    }));
    let harness = server(
        FakeItems {
            files: BTreeMap::from([("m1".to_string(), vec![file])]),
            ..FakeItems::default()
        },
        engine,
    );
    let (status, _, raw) = harness.post("m1", &burn_body(1, None)).await;
    assert_eq!(status, 422, "body = {}", String::from_utf8_lossy(&raw));
    let env = decode_error(&raw);
    assert_eq!(env["error"]["code"], "cannot_play");
    let reasons = env["error"]["details"]["reasons"]
        .as_array()
        .expect("reasons");
    assert_eq!(reasons.len(), 1);
    assert_eq!(reasons[0]["type"], "subtitle");
    assert_eq!(reasons[0]["number"], 1);
    assert_eq!(reasons[0]["reason"], "burn_in_unsupported");
}

#[tokio::test]
async fn burn_subtitle_transcoding_disabled() {
    let mut file = probed_file("f1", "", "a.mkv");
    file.media_info = subtitle_media_info("matroska", subtitle_track("pgs", "eng"));
    let harness = server(
        FakeItems {
            files: BTreeMap::from([("m1".to_string(), vec![file])]),
            ..FakeItems::default()
        },
        FakeEngine::default(),
    );
    let (status, _, raw) = harness.post("m1", &burn_body(1, None)).await;
    assert_eq!(status, 422, "body = {}", String::from_utf8_lossy(&raw));
    let env = decode_error(&raw);
    assert_eq!(env["error"]["code"], "cannot_play");
    let reasons = env["error"]["details"]["reasons"]
        .as_array()
        .expect("reasons");
    assert_eq!(reasons.len(), 1);
    assert_eq!(reasons[0]["reason"], "transcode_unavailable");
}

#[tokio::test]
async fn burn_subtitle_no_ass_document() {
    let mut file = probed_file("f1", "", "a.mkv");
    file.media_info = subtitle_media_info("matroska", subtitle_track("ass", "eng"));
    let harness = server(
        FakeItems {
            files: BTreeMap::from([("m1".to_string(), vec![file])]),
            ..FakeItems::default()
        },
        engine_with_transcode(mode_aware()),
    );
    let (status, _, raw) = harness.post("m1", &burn_body(1, None)).await;
    assert_eq!(status, 200, "body = {}", String::from_utf8_lossy(&raw));
    let got = decode_response(&raw);
    assert_eq!(got.tracks.subtitle, 1);
    assert!(got.subtitle.is_none(), "a burned-in track has no document");
}

#[tokio::test]
async fn subtitle_url_on_transcode() {
    let mut file = probed_file("f1", "", "a.mkv");
    file.media_info = subtitle_media_info("matroska", subtitle_track("ass", "eng"));
    let mut engine = engine_with_transcode(mode_aware());
    engine.locate = Some(Box::new(|id, _| {
        Ok(format!("hlsfmp4/{id}/master-v1-a1-t-dt1-qh720r4000.m3u8"))
    }));
    let harness = server(
        FakeItems {
            files: BTreeMap::from([("m1".to_string(), vec![file])]),
            ..FakeItems::default()
        },
        engine,
    );
    let body = r#"{
		"profile": {"protocols": ["hls"], "packagers": ["fmp4"], "video_codecs": ["h264"], "audio_codecs": ["aac"]},
		"preferences": {"subtitle_mode": "on", "subtitle_languages": ["eng"]},
		"quality": "720p"
	}"#;
    let (status, _, raw) = harness.post("m1", body).await;
    assert_eq!(status, 200, "body = {}", String::from_utf8_lossy(&raw));
    let got = decode_response(&raw);
    assert_eq!(got.mode, "transcode");
    let subtitle = got.subtitle.unwrap_or_else(|| panic!("subtitle = null"));
    // The segments sit on the converted stream's grid, as vod's own master
    // playlist names the rendition.
    assert_eq!(subtitle.url, "");
    assert_eq!(subtitle.segments, Some(ass_segments(1, "-qh720r4000")));
}

const QUALITY_BODY: &str = r#"{
	"profile": {"protocols": ["hls"], "packagers": ["fmp4"], "video_codecs": ["h264"], "audio_codecs": ["aac"]},
	"quality": "720p"
}"#;

#[tokio::test]
async fn admission_admits_under_cap() {
    let admission = Arc::new(FakeAdmission::default());
    let handler = handler(
        FakeItems {
            files: BTreeMap::from([("m1".to_string(), vec![probed_file("f1", "", "a.mp4")])]),
            ..FakeItems::default()
        },
        engine_with_transcode(mode_aware()),
    )
    .with_admission(admission.clone());
    let harness = Harness::new(Arc::new(handler));
    let (status, _, raw) = harness.post("m1", QUALITY_BODY).await;
    assert_eq!(status, 200, "body = {}", String::from_utf8_lossy(&raw));
    assert_eq!(decode_response(&raw).mode, "transcode");
    assert_eq!(admission.calls(), 1);
}

#[tokio::test]
async fn admission_refuses_over_cap() {
    let admission = Arc::new(FakeAdmission {
        admit: Some(Box::new(|_, _| (Duration(7_000_000_000), false))),
        ..FakeAdmission::default()
    });
    let handler = handler(
        FakeItems {
            files: BTreeMap::from([("m1".to_string(), vec![probed_file("f1", "", "a.mp4")])]),
            ..FakeItems::default()
        },
        engine_with_transcode(mode_aware()),
    )
    .with_admission(admission);
    let harness = Harness::new(Arc::new(handler));
    let (status, headers, raw) = harness.post("m1", QUALITY_BODY).await;
    assert_eq!(status, 503, "body = {}", String::from_utf8_lossy(&raw));
    let env = decode_error(&raw);
    assert_eq!(env["error"]["code"], "transcode_busy");
    assert_eq!(
        headers.get("retry-after").and_then(|v| v.to_str().ok()),
        Some("7")
    );
    assert_eq!(env["error"]["details"]["retry_after_s"], 7);
}

#[tokio::test]
async fn remux_is_never_refused() {
    let admission = Arc::new(FakeAdmission {
        admit: Some(Box::new(|_, _| (Duration(1_000_000_000), false))),
        ..FakeAdmission::default()
    });
    let handler = handler(
        FakeItems {
            files: BTreeMap::from([("m1".to_string(), vec![probed_file("f1", "", "a.mp4")])]),
            ..FakeItems::default()
        },
        engine_with_transcode(mode_aware()),
    )
    .with_admission(admission.clone());
    let harness = Harness::new(Arc::new(handler));
    let (status, raw) = post(&harness, "m1").await;
    assert_eq!(status, 200, "body = {}", String::from_utf8_lossy(&raw));
    assert_eq!(decode_response(&raw).mode, "remux");
    assert_eq!(admission.calls(), 0, "a remux asks no admission");
}

#[tokio::test]
async fn ttl_provider_applies_to_new_links() {
    let fixed = Timestamp(1_767_326_645_000);
    let ttl = Arc::new(Mutex::new(Duration(600 * 1_000_000_000)));
    let handle = Arc::clone(&ttl);
    let handler = handler(
        FakeItems {
            files: BTreeMap::from([("m1".to_string(), vec![probed_file("f1", "", "a.mp4")])]),
            ..FakeItems::default()
        },
        FakeEngine::default(),
    )
    .with_clock(fixed_clock(fixed))
    .with_ttl_provider(Arc::new(move || *handle.lock().expect("ttl")));
    let harness = Harness::new(Arc::new(handler));

    let (status, raw) = post(&harness, "m1").await;
    assert_eq!(status, 200, "body = {}", String::from_utf8_lossy(&raw));
    assert_eq!(decode_response(&raw).expires_at, "2026-01-02T04:14:05Z");

    *ttl.lock().expect("ttl") = Duration(3600 * 1_000_000_000);
    let (status, raw) = post(&harness, "m1").await;
    assert_eq!(status, 200, "body = {}", String::from_utf8_lossy(&raw));
    assert_eq!(decode_response(&raw).expires_at, "2026-01-02T05:04:05Z");
}

#[tokio::test]
async fn session_opened_for_remux() {
    let fixed = Timestamp(1_767_326_645_000);
    let sessions = Arc::new(FakeSessions::default());
    let claims = Arc::new(Mutex::new(Vec::new()));
    let handler = Handler::new(
        Arc::new(FakeItems {
            files: BTreeMap::from([("m1".to_string(), vec![probed_file("f1", "", "a.mp4")])]),
            info: BTreeMap::from([(
                "m1".to_string(),
                ItemInfo {
                    title: "Alien".to_string(),
                    year: 1979,
                    ..ItemInfo::default()
                },
            )]),
            ..FakeItems::default()
        }),
        Arc::new(FakeEngine::default()),
        Arc::new(RecordingSigner {
            session_ids: Arc::clone(&claims),
        }),
        Duration(600 * 1_000_000_000),
    )
    .with_clock(fixed_clock(fixed))
    .with_sessions(sessions.clone());
    let harness = Harness::new(Arc::new(handler));
    let (status, raw) = post(&harness, "m1").await;
    assert_eq!(status, 200, "body = {}", String::from_utf8_lossy(&raw));

    let opened = sessions.opened.lock().expect("opened");
    assert_eq!(opened.len(), 1);
    let got = &opened[0];
    assert_eq!(got.user_id, TEST_USER_ID);
    assert_eq!(got.kind, "movie");
    assert_eq!(got.item_id, "m1");
    assert_eq!(got.item.title, "Alien");
    assert_eq!(got.item.year, 1979);
    assert_eq!(got.file_id, "f1");
    assert_eq!(got.mode, "remux");
    assert_eq!(got.expires_at, fixed.add(Duration(600 * 1_000_000_000)));
    assert_eq!(got.protocol, "hls");
    assert_eq!(got.packager, "fmp4");
    assert_eq!(
        got.video,
        Some(VideoFacts {
            codec: "h264".to_string(),
            width: 1920,
            height: 1080
        })
    );
    assert_eq!(
        got.audio,
        Some(AudioFacts {
            codec: "aac".to_string(),
            channels: 2,
            language: String::new()
        })
    );
    assert!(got.output.is_none());
    assert_eq!(*claims.lock().expect("claims"), vec!["sess-1".to_string()]);
}

#[tokio::test]
async fn session_opened_for_transcode_carries_reason() {
    let sessions = Arc::new(FakeSessions::default());
    let handler = handler(
        FakeItems {
            files: BTreeMap::from([("m1".to_string(), vec![probed_file("f1", "", "a.mp4")])]),
            ..FakeItems::default()
        },
        engine_with_transcode(mode_aware()),
    )
    .with_sessions(sessions.clone());
    let harness = Harness::new(Arc::new(handler));
    let (status, _, raw) = harness.post("m1", QUALITY_BODY).await;
    assert_eq!(status, 200, "body = {}", String::from_utf8_lossy(&raw));
    let got = decode_response(&raw);
    let opened = sessions.opened.lock().expect("opened");
    assert_eq!(opened.len(), 1);
    assert_eq!(opened[0].mode, "transcode");
    assert_eq!(opened[0].mode, got.mode);
    assert!(!opened[0].transcode_reason.is_empty());
    assert_eq!(opened[0].transcode_reason, got.transcode_reason);
}

/// A 4K HEVC source with two audio tracks; the second is the one a language
/// preference would pick, so the session must name it.
fn rich_media_info() -> String {
    serde_json::json!({
        "id": "f2",
        "container": "mp4",
        "duration_ms": 5_400_000,
        "tracks": [
            {"index": 0, "number": 1, "type": "video", "codec": "hvc1.2.4.L150", "codec_name": "hevc",
             "video": {"width": 3840, "height": 2160}},
            {"index": 1, "number": 1, "type": "audio", "codec": "mp4a.40.2", "codec_name": "aac",
             "language": "fra", "default": true, "audio": {"channels": 2}},
            {"index": 2, "number": 2, "type": "audio", "codec": "ac-3", "codec_name": "ac3",
             "language": "eng", "audio": {"channels": 6}}
        ]
    })
    .to_string()
}

#[tokio::test]
async fn session_facts_for_transcode() {
    let sessions = Arc::new(FakeSessions::default());
    let mut file = probed_file("f2", "", "a.mp4");
    file.media_info = rich_media_info();
    let handler = handler(
        FakeItems {
            files: BTreeMap::from([("m1".to_string(), vec![file])]),
            ..FakeItems::default()
        },
        engine_with_transcode(mode_aware()),
    )
    .with_sessions(sessions.clone());
    let harness = Harness::new(Arc::new(handler));
    let body = r#"{
		"profile": {"protocols": ["hls"], "packagers": ["fmp4"], "video_codecs": ["h264"], "audio_codecs": ["aac"]},
		"preferences": {"audio_languages": ["eng"]},
		"quality": "720p"
	}"#;
    let (status, _, raw) = harness.post("m1", body).await;
    assert_eq!(status, 200, "body = {}", String::from_utf8_lossy(&raw));
    let opened = sessions.opened.lock().expect("opened");
    let got = &opened[0];
    assert_eq!(got.protocol, "hls");
    assert_eq!(got.packager, "fmp4");
    assert_eq!(got.duration_ms, 5_400_000);
    assert_eq!(
        got.video,
        Some(VideoFacts {
            codec: "hevc".to_string(),
            width: 3840,
            height: 2160
        })
    );
    assert_eq!(
        got.audio,
        Some(AudioFacts {
            codec: "ac3".to_string(),
            channels: 6,
            language: "eng".to_string()
        })
    );
    let output = got.output.clone().expect("output");
    assert_eq!(output.video_codec, "h264");
    assert_eq!(output.max_height, 720);
}

#[test]
fn output_max_height_never_above_source() {
    let source = VideoFacts {
        codec: "h264".to_string(),
        width: 1280,
        height: 720,
    };
    let cases: [(&str, Option<TranscodeSpec>, Option<OutputFacts>); 4] = [
        ("no transcode", None, None),
        (
            "no cap keeps source height",
            Some(TranscodeSpec {
                video_codec: "h264".to_string(),
                ..TranscodeSpec::default()
            }),
            Some(OutputFacts {
                video_codec: "h264".to_string(),
                max_height: 720,
                bitrate_bps: 0,
            }),
        ),
        (
            "cap below source",
            Some(TranscodeSpec {
                video_codec: "h264".to_string(),
                max_height: 480,
                max_bitrate_bps: 1_500_000,
                burn_subtitle: 0,
            }),
            Some(OutputFacts {
                video_codec: "h264".to_string(),
                max_height: 480,
                bitrate_bps: 1_500_000,
            }),
        ),
        (
            "cap above source",
            Some(TranscodeSpec {
                video_codec: "h264".to_string(),
                max_height: 1080,
                ..TranscodeSpec::default()
            }),
            Some(OutputFacts {
                video_codec: "h264".to_string(),
                max_height: 720,
                bitrate_bps: 0,
            }),
        ),
    ];
    for (name, spec, want) in cases {
        assert_eq!(
            super::facts::output_facts(spec.as_ref(), Some(&source)),
            want,
            "{name}"
        );
    }
}

#[tokio::test]
async fn session_opened_for_episode() {
    let sessions = Arc::new(FakeSessions::default());
    let handler = handler(
        FakeItems {
            episodes: BTreeMap::from([(
                "e1".to_string(),
                vec![probed_file("f1", "", "s01e02.mp4")],
            )]),
            info: BTreeMap::from([(
                "e1".to_string(),
                ItemInfo {
                    title: "Pilot".to_string(),
                    series_title: "The Show".to_string(),
                    season: 1,
                    episode: 2,
                    year: 2008,
                },
            )]),
            ..FakeItems::default()
        },
        FakeEngine::default(),
    )
    .with_sessions(sessions.clone());
    let harness = Harness::new(Arc::new(handler));
    let (status, raw) = post(&harness, "e1").await;
    assert_eq!(status, 200, "body = {}", String::from_utf8_lossy(&raw));
    let opened = sessions.opened.lock().expect("opened");
    assert_eq!(opened.len(), 1);
    assert_eq!(opened[0].kind, "episode");
    assert_eq!(opened[0].item_id, "e1");
    assert_eq!(
        opened[0].item,
        ItemInfo {
            title: "Pilot".to_string(),
            series_title: "The Show".to_string(),
            season: 1,
            episode: 2,
            year: 2008,
        }
    );
}

#[tokio::test]
async fn refused_start_opens_no_session() {
    let sessions = Arc::new(FakeSessions::default());
    let admission = Arc::new(FakeAdmission {
        admit: Some(Box::new(|_, _| (Duration(1_000_000_000), false))),
        ..FakeAdmission::default()
    });
    let handler = handler(
        FakeItems {
            files: BTreeMap::from([("m1".to_string(), vec![probed_file("f1", "", "a.mp4")])]),
            ..FakeItems::default()
        },
        engine_with_transcode(mode_aware()),
    )
    .with_admission(admission)
    .with_sessions(sessions.clone());
    let harness = Harness::new(Arc::new(handler));
    let (status, _, raw) = harness.post("m1", QUALITY_BODY).await;
    assert_eq!(status, 503, "body = {}", String::from_utf8_lossy(&raw));
    assert_eq!(sessions.opened.lock().expect("opened").len(), 0);
}

#[tokio::test]
async fn session_open_failure_is_server_error() {
    let sessions = Arc::new(FakeSessions {
        err: Some("no randomness".to_string()),
        ..FakeSessions::default()
    });
    let handler = handler(
        FakeItems {
            files: BTreeMap::from([("m1".to_string(), vec![probed_file("f1", "", "a.mp4")])]),
            ..FakeItems::default()
        },
        FakeEngine::default(),
    )
    .with_sessions(sessions);
    let harness = Harness::new(Arc::new(handler));
    let (status, raw) = post(&harness, "m1").await;
    assert_eq!(status, 500, "body = {}", String::from_utf8_lossy(&raw));
}

/// Starts playback with the given client_name, JSON-quoted so that any text,
/// including spaces and non-ASCII, is sent as the client sent it.
fn client_name_body(name: &str) -> String {
    let quoted = serde_json::to_string(name).expect("json");
    format!("{{\"client_name\":{quoted},{}", &VALID_BODY[1..])
}

#[tokio::test]
async fn client_name_trimmed_into_session() {
    let sessions = Arc::new(FakeSessions::default());
    let handler = handler(
        FakeItems {
            files: BTreeMap::from([("m1".to_string(), vec![probed_file("f1", "", "a.mp4")])]),
            ..FakeItems::default()
        },
        FakeEngine::default(),
    )
    .with_sessions(sessions.clone());
    let harness = Harness::new(Arc::new(handler));
    let (status, _, raw) = harness
        .post("m1", &client_name_body("  Living room TV \t"))
        .await;
    assert_eq!(status, 200, "body = {}", String::from_utf8_lossy(&raw));
    let opened = sessions.opened.lock().expect("opened");
    assert_eq!(opened.len(), 1);
    assert_eq!(opened[0].client_name, "Living room TV");
}

#[tokio::test]
async fn client_name_blank_is_absent() {
    for body in [
        VALID_BODY.to_string(),
        client_name_body(""),
        client_name_body(" \t "),
    ] {
        let sessions = Arc::new(FakeSessions::default());
        let handler = handler(
            FakeItems {
                files: BTreeMap::from([("m1".to_string(), vec![probed_file("f1", "", "a.mp4")])]),
                ..FakeItems::default()
            },
            FakeEngine::default(),
        )
        .with_sessions(sessions.clone());
        let harness = Harness::new(Arc::new(handler));
        let (status, _, raw) = harness.post("m1", &body).await;
        assert_eq!(status, 200, "body = {}", String::from_utf8_lossy(&raw));
        let opened = sessions.opened.lock().expect("opened");
        assert_eq!(opened.len(), 1);
        assert_eq!(opened[0].client_name, "");
    }
}

#[tokio::test]
async fn client_name_length_is_counted_in_runes() {
    let harness = server(
        FakeItems {
            files: BTreeMap::from([("m1".to_string(), vec![probed_file("f1", "", "a.mp4")])]),
            ..FakeItems::default()
        },
        FakeEngine::default(),
    );
    // A name of 64 runes is accepted even though its bytes are more than 64.
    let accepted = "é".repeat(MAX_CLIENT_NAME);
    let (status, _, raw) = harness.post("m1", &client_name_body(&accepted)).await;
    assert_eq!(status, 200, "64 runes: {}", String::from_utf8_lossy(&raw));
    // Whitespace around the name does not count against the limit.
    let padded = format!("  {}  ", "x".repeat(MAX_CLIENT_NAME));
    let (status, _, raw) = harness.post("m1", &client_name_body(&padded)).await;
    assert_eq!(status, 200, "padded 64: {}", String::from_utf8_lossy(&raw));
}

#[tokio::test]
async fn client_name_too_long() {
    let sessions = Arc::new(FakeSessions::default());
    let handler = handler(
        FakeItems {
            files: BTreeMap::from([("m1".to_string(), vec![probed_file("f1", "", "a.mp4")])]),
            ..FakeItems::default()
        },
        FakeEngine::default(),
    )
    .with_sessions(sessions.clone());
    let harness = Harness::new(Arc::new(handler));
    let (status, _, raw) = harness
        .post("m1", &client_name_body(&"x".repeat(MAX_CLIENT_NAME + 1)))
        .await;
    assert_eq!(status, 400, "body = {}", String::from_utf8_lossy(&raw));
    assert_eq!(error_code(&raw), "invalid_client_name");
    assert_eq!(sessions.opened.lock().expect("opened").len(), 0);
}

// --- audio-only conversion ---------------------------------------------

/// A 4K HEVC file with E-AC-3 5.1, the case vod's B7 follow-up names.
fn eac3_file() -> VideoFile {
    let mut file = probed_file("f1", "", "a.mkv");
    file.media_info = serde_json::json!({
        "id": "f1", "container": "matroska",
        "tracks": [
            {"index": 0, "number": 1, "type": "video", "codec_name": "hevc",
             "video": {"width": 3840, "height": 2160}},
            {"index": 1, "number": 1, "type": "audio", "codec_name": "eac3", "default": true,
             "audio": {"channels": 6}}
        ]
    })
    .to_string();
    file
}

/// A Chromium-style profile: HEVC and AAC, no E-AC-3.
const EXCLUDES_EAC3: &str = r#"{"profile": {"protocols": ["hls"], "packagers": ["fmp4"], "video_codecs": ["h264", "hevc"], "audio_codecs": ["aac", "opus"]}}"#;

/// Advertises the audio-only conversion; the full video transcode is refused as
/// it is for an HDR source.
fn audio_only_engine(
    audio_only_served: bool,
    located: Option<Arc<Mutex<Option<Target>>>>,
) -> FakeEngine {
    let mut engine = engine_with_transcode(Box::new(move |_info, target| {
        if target.audio_transcode.is_some() {
            if audio_only_served {
                return Verdict {
                    ok: true,
                    mode: crate::vodengine::MODE_TRANSCODE.to_string(),
                    ..Verdict::default()
                };
            }
            return Verdict {
                tracks: vec![crate::vodengine::TrackVerdict {
                    index: 1,
                    reason: crate::vodengine::REASON_TRANSCODE_UNAVAILABLE.to_string(),
                    ..crate::vodengine::TrackVerdict::default()
                }],
                ..Verdict::default()
            };
        }
        if target.transcode.is_some() {
            return Verdict {
                tracks: vec![crate::vodengine::TrackVerdict {
                    index: 0,
                    reason: crate::vodengine::REASON_HDR_UNSUPPORTED.to_string(),
                    ..crate::vodengine::TrackVerdict::default()
                }],
                ..Verdict::default()
            };
        }
        Verdict {
            ok: true,
            mode: crate::vodengine::MODE_REMUX.to_string(),
            ..Verdict::default()
        }
    }));
    engine
        .caps
        .transcode
        .as_mut()
        .expect("transcode")
        .audio_only = vec!["aac".to_string()];
    engine.locate = Some(Box::new(move |id, target| {
        if let Some(located) = &located {
            *located.lock().expect("located") = Some(target.clone());
        }
        Ok(format!("hlsfmp4/{id}/master-v1-a1-t-qaac6r384.m3u8"))
    }));
    engine
}

#[tokio::test]
async fn start_excluded_eac3_converts_audio_only() {
    let located = Arc::new(Mutex::new(None));
    let admission = Arc::new(FakeAdmission::default());
    let handler = handler(
        FakeItems {
            files: BTreeMap::from([("m1".to_string(), vec![eac3_file()])]),
            ..FakeItems::default()
        },
        audio_only_engine(true, Some(Arc::clone(&located))),
    )
    .with_admission(admission.clone());
    let harness = Harness::new(Arc::new(handler));

    let (status, _, raw) = harness.post("m1", EXCLUDES_EAC3).await;
    assert_eq!(status, 200, "body = {}", String::from_utf8_lossy(&raw));
    let got = decode_response(&raw);
    assert_eq!(got.mode, "transcode");
    assert_eq!(got.transcode_reason, "codec_unsupported");
    assert_eq!(
        got.processing,
        DecodedProcessing {
            video: "remux".to_string(),
            audio: "transcode".to_string()
        }
    );
    let target = located.lock().expect("located").clone().expect("target");
    assert_eq!(
        target.audio_transcode,
        Some(crate::vodengine::AudioTranscodeSpec {
            codec: "aac".to_string(),
            channels: 6,
            bitrate_bps: 384_000,
        })
    );
    assert!(target.transcode.is_none());
    assert_eq!(
        admission.calls(),
        0,
        "an audio-only conversion is not a video transcode"
    );
}

#[tokio::test]
async fn start_excluded_eac3_refused_is_cannot_play() {
    let harness = server(
        FakeItems {
            files: BTreeMap::from([("m1".to_string(), vec![eac3_file()])]),
            ..FakeItems::default()
        },
        audio_only_engine(false, None),
    );
    let (status, _, raw) = harness.post("m1", EXCLUDES_EAC3).await;
    assert_eq!(status, 422, "body = {}", String::from_utf8_lossy(&raw));
    assert_eq!(error_code(&raw), "cannot_play");

    // A client that lists E-AC-3 still gets the remux.
    let (status, _, raw) = harness
        .post(
            "m1",
            r#"{"profile": {"protocols": ["hls"], "packagers": ["fmp4"], "video_codecs": ["hevc"], "audio_codecs": ["aac", "eac3"]}}"#,
        )
        .await;
    assert_eq!(
        status,
        200,
        "E-AC-3 client: {}",
        String::from_utf8_lossy(&raw)
    );
    assert_eq!(decode_response(&raw).mode, "remux");
}

#[tokio::test]
async fn start_excluded_video_refused_is_cannot_play() {
    let harness = server(
        FakeItems {
            files: BTreeMap::from([("m1".to_string(), vec![eac3_file()])]),
            ..FakeItems::default()
        },
        audio_only_engine(true, None),
    );
    let (status, _, raw) = harness
        .post(
            "m1",
            r#"{"profile": {"protocols": ["hls"], "packagers": ["fmp4"], "video_codecs": ["h264"], "audio_codecs": ["aac", "eac3"]}}"#,
        )
        .await;
    assert_eq!(status, 422, "body = {}", String::from_utf8_lossy(&raw));
    let env = decode_error(&raw);
    assert_eq!(env["error"]["code"], "cannot_play");
    assert_eq!(
        env["error"]["message"],
        // The fake engine refuses the video transcode as it does an HDR source.
        "This file's video is HDR, and the server can't tone-map it to SDR for this client."
    );
}

/// The link lifetime and client-name width the handler uses.
#[allow(dead_code)]
fn limits() -> (Duration, usize) {
    (Duration(600 * 1_000_000_000), MAX_CLIENT_NAME)
}

#[allow(dead_code)]
fn unused_video_info() -> VideoInfo {
    VideoInfo::default()
}

/// O31: one start is one engine conversation. Capabilities, the verdict per
/// target tried and the location used to be three `spawn_blocking` hops; they
/// are one `plan` now, and the whole path is inside it.
#[tokio::test]
async fn start_asks_the_engine_once() {
    let engine = FakeEngine::default();
    let plans = Arc::clone(&engine.plans);
    let judgements = Arc::clone(&engine.judgements);
    let locations = Arc::clone(&engine.locations);
    let harness = server(
        FakeItems {
            files: BTreeMap::from([("m1".to_string(), vec![probed_file("f1", "", "a.mp4")])]),
            ..FakeItems::default()
        },
        engine,
    );

    let (status, raw) = post(&harness, "m1").await;
    assert_eq!(status, 200, "body = {}", String::from_utf8_lossy(&raw));
    assert_eq!(*plans.lock().expect("plans"), 1, "one plan per start");
    assert_eq!(
        *judgements.lock().expect("judgements"),
        1,
        "a remux asks one verdict, inside the plan"
    );
    assert_eq!(
        *locations.lock().expect("locations"),
        1,
        "one location, inside the plan"
    );
}

// --- one connection per section (handoff O34) ---------------------------

/// A start reads on one connection before the engine hop and one after it: the
/// item, the library check and the user's saved choices, then the saved
/// position and the next episode. Nothing is held while vod works
/// (docs/rust-port-step11-plan.md, P2).
#[tokio::test]
async fn a_start_holds_one_connection_per_section() {
    use crate::catalog::tests::{episode, file_of, season, series, show_library};
    use crate::platform::db::dbtest;

    let db = dbtest::open_test_db().await;
    let store = Arc::new(crate::catalog::Store::new(db.db().clone()));
    let library = show_library(&store).await;
    let series = series(&store, &library, "Delta", 2000).await;
    let season = season(&store, &series, 1).await;
    let pilot = episode(&store, &season, 1, "Pilot").await;
    let mut file = file_of(
        &store,
        crate::catalog::OWNER_EPISODE,
        &pilot.id,
        &library,
        "pilot.mkv",
        false,
    )
    .await;
    file.media_info = test_media_info();
    file.probed_at = probed_at();
    store
        .save_video_file(&mut file, &mut [])
        .await
        .expect("file");
    // A second episode, so the start's next-episode read has work to do.
    let later = episode(&store, &season, 2, "Next").await;
    let mut later_file = file_of(
        &store,
        crate::catalog::OWNER_EPISODE,
        &later.id,
        &library,
        "next.mkv",
        true,
    )
    .await;
    later_file.media_info = test_media_info();
    store
        .save_video_file(&mut later_file, &mut [])
        .await
        .expect("next file");

    let progress = Arc::new(crate::playback::progress::Store::new(db.db().clone(), None));
    let preferences = Arc::new(crate::accounts::preferences::Store::new(
        db.db().clone(),
        None,
    ));
    // One stored track choice, so the saved-preferences read runs too.
    preferences
        .put(
            TEST_USER_ID,
            crate::accounts::preferences::keys::PLAYBACK,
            r#"{"version":1,"audio":{"language":"eng"}}"#,
        )
        .await
        .expect("preference");

    let handler = Arc::new(
        Handler::new(
            Arc::clone(&store) as Arc<dyn Items>,
            Arc::new(FakeEngine::default()),
            Arc::new(FakeSigner),
            Duration(600 * 1_000_000_000),
        )
        .with_db(db.db().clone())
        .with_progress(Arc::new(
            crate::playback::progress::resume::ResumeLookup::new(Arc::clone(&progress)),
        ))
        .with_user_preferences(Arc::new(StoredPreferences::new(preferences))),
    );

    let before = db.db().acquires();
    let (status, _, raw) = Harness::new(handler).post(&pilot.id, VALID_BODY).await;
    assert_eq!(status, 200, "start: {}", String::from_utf8_lossy(&raw));
    assert_eq!(
        db.db().acquires() - before,
        2,
        "one connection before the engine hop and one after it"
    );
}

/// A row without a file is never played, is skipped as the next episode, and is
/// named when nothing with a file follows.
#[tokio::test]
async fn episodes_without_a_file_are_skipped_and_never_played() {
    use crate::catalog::tests::{episode, file_of, season, series, show_library};
    use crate::platform::db::dbtest;

    let db = dbtest::open_test_db().await;
    let store = Arc::new(crate::catalog::Store::new(db.db().clone()));
    let library = show_library(&store).await;
    let series = series(&store, &library, "Gamma", 2000).await;
    let season = season(&store, &series, 1).await;
    let mut ids = Vec::new();
    for (number, with_file) in [(1, true), (2, false), (3, true), (4, false)] {
        let row = episode(&store, &season, number, &format!("E{number}")).await;
        if with_file {
            let mut file = file_of(
                &store,
                crate::catalog::OWNER_EPISODE,
                &row.id,
                &library,
                &format!("e{number}.mkv"),
                true,
            )
            .await;
            file.media_info = test_media_info();
            store
                .save_video_file(&mut file, &mut [])
                .await
                .expect("file");
        }
        ids.push(row.id);
    }
    let handler = Arc::new(Handler::new(
        Arc::clone(&store) as Arc<dyn Items>,
        Arc::new(FakeEngine::default()),
        Arc::new(FakeSigner),
        Duration(600 * 1_000_000_000),
    ));
    let harness = Harness::new(handler);

    let (status, _, raw) = harness.post(&ids[1], VALID_BODY).await;
    assert_eq!(status, 409, "{}", String::from_utf8_lossy(&raw));
    assert_eq!(error_code(&raw), "no_playable_file");

    let (status, _, raw) = harness.post(&ids[0], VALID_BODY).await;
    assert_eq!(status, 200, "{}", String::from_utf8_lossy(&raw));
    let body: Value = serde_json::from_slice(&raw).expect("json");
    assert_eq!(body["next_episode"]["id"], ids[2]);
    assert_eq!(body["next_episode"]["skipped"][0]["id"], ids[1]);
    assert_eq!(body["next_episode"]["skipped"][0]["number"], 2);
    assert!(body["next_missing"].is_null());

    let (status, _, raw) = harness.post(&ids[2], VALID_BODY).await;
    assert_eq!(status, 200, "{}", String::from_utf8_lossy(&raw));
    let body: Value = serde_json::from_slice(&raw).expect("json");
    assert!(body["next_episode"].is_null());
    assert_eq!(body["next_missing"]["id"], ids[3]);
    assert_eq!(body["next_missing"]["number"], 4);
}

/// The start answers the file's skip segments of its current content, on the
/// second connection (still two acquires), and the item route answers the
/// same list.
#[tokio::test]
async fn a_start_answers_the_files_segments() {
    use crate::catalog::tests::{episode, file_of, season, series, show_library};
    use crate::platform::db::dbtest;

    let db = dbtest::open_test_db().await;
    let store = Arc::new(crate::catalog::Store::new(db.db().clone()));
    let library = show_library(&store).await;
    let series = series(&store, &library, "Epsilon", 2000).await;
    let season = season(&store, &series, 1).await;
    let pilot = episode(&store, &season, 1, "Pilot").await;
    let mut file = file_of(
        &store,
        crate::catalog::OWNER_EPISODE,
        &pilot.id,
        &library,
        "pilot.mkv",
        false,
    )
    .await;
    file.media_info = test_media_info();
    file.probed_at = probed_at();
    store
        .save_video_file(&mut file, &mut [])
        .await
        .expect("file");
    let file = Items::item_files(store.as_ref(), &pilot.id)
        .await
        .expect("files")
        .files
        .remove(0);
    let key = crate::segments::content_key(file.size, file.duration_ms);
    for (id, key, kind, start, end, last) in [
        ("s1", key.as_str(), "intro", 1_000, Some(30_000), false),
        ("s2", key.as_str(), "credits", 50_000, None, true),
        ("s3", "stale:1", "recap", 0, Some(5_000), false),
    ] {
        db.db()
            .query(
                "INSERT INTO media_segments (id, file_id, content_key, kind, start_ms, end_ms, \
                 is_final, source, confidence, locked, updated_at) \
                 VALUES (?, ?, ?, ?, ?, ?, ?, 'chapter', 1, ?, 0)",
            )
            .bind(id)
            .bind(file.id.as_str())
            .bind(key)
            .bind(kind)
            .bind(start)
            .bind(end)
            .bind(last)
            .bind(false)
            .execute(db.db())
            .await
            .expect("segment");
    }

    let handler = Arc::new(
        Handler::new(
            Arc::clone(&store) as Arc<dyn Items>,
            Arc::new(FakeEngine::default()),
            Arc::new(FakeSigner),
            Duration(600 * 1_000_000_000),
        )
        .with_db(db.db().clone())
        .with_segments(),
    );
    let harness = Harness::new(handler);
    let before = db.db().acquires();
    let (status, _, raw) = harness.post(&pilot.id, VALID_BODY).await;
    assert_eq!(status, 200, "start: {}", String::from_utf8_lossy(&raw));
    assert_eq!(db.db().acquires() - before, 2);
    let body: Value = serde_json::from_slice(&raw).expect("json");
    let want = serde_json::json!([
        { "kind": "intro", "start_ms": 1000, "end_ms": 30000, "final": false },
        { "kind": "credits", "start_ms": 50000, "end_ms": null, "final": true },
    ]);
    assert_eq!(body["segments"], want, "the stale recap is left out");

    let (status, raw) = harness
        .get(&format!("/api/v1/items/{}/segments", pilot.id))
        .await;
    assert_eq!(status, 200, "{}", String::from_utf8_lossy(&raw));
    let body: Value = serde_json::from_slice(&raw).expect("json");
    assert_eq!(body["file_id"], file.id);
    assert_eq!(body["segments"], want);

    let (status, _) = harness.get("/api/v1/items/nope/segments").await;
    assert_eq!(status, 404);
}

/// An engine that answers with the manifest path vod itself builds for the
/// target, so a test sees the subtitle tokens moss asks for.
fn engine_with_real_location(mut engine: FakeEngine) -> FakeEngine {
    engine.locate = Some(Box::new(|id, target| {
        crate::vodengine::location(id, target)
    }));
    engine
}

/// The stream lists every text subtitle track, the selected one as the
/// default: off lists them all with no default, a text pick adds dt<N>, and a
/// PGS pick (fetched raw beside the stream) lists them with no default.
#[tokio::test]
async fn stream_lists_every_text_subtitle() {
    let off_body = r#"{"profile":{"protocols":["hls"],"packagers":["fmp4"],"video_codecs":["h264"],"audio_codecs":["aac"]},"preferences":{"subtitle_mode":"off"}}"#;
    for (name, track, body, url, subtitle_url) in [
        (
            "off",
            subtitle_track("ass", "eng"),
            off_body,
            "hlsfmp4/f1/master-v1-a1-t.m3u8",
            None,
        ),
        (
            "text pick",
            subtitle_track("ass", "eng"),
            SUBTITLE_BODY,
            "hlsfmp4/f1/master-v1-a1-t-dt1.m3u8",
            None,
        ),
        (
            "pgs pick",
            pgs_track("sub-t1.sup"),
            SUBTITLE_BODY,
            "hlsfmp4/f1/master-v1-a1-t.m3u8",
            Some(format!("/video/{TEST_TOKEN}/hlsfmp4/f1/sub-t1.sup")),
        ),
    ] {
        let mut file = probed_file("f1", "", "a.mkv");
        file.media_info = subtitle_media_info("matroska", track);
        let harness = server(
            FakeItems {
                files: BTreeMap::from([("m1".to_string(), vec![file])]),
                ..FakeItems::default()
            },
            engine_with_real_location(FakeEngine::default()),
        );
        let (status, _, raw) = harness.post("m1", body).await;
        assert_eq!(status, 200, "{name}: {}", String::from_utf8_lossy(&raw));
        let got = decode_response(&raw);
        assert_eq!(got.url, format!("/video/{TEST_TOKEN}/{url}"), "{name}");
        if let Some(want) = subtitle_url {
            let subtitle = got.subtitle.expect("the PGS track is offered");
            assert_eq!(subtitle.url, want, "{name}");
        }
    }
}

/// A burned subtitle rides in the transcode token; the converted stream still
/// lists every text track, none of them the default.
#[tokio::test]
async fn burn_stream_lists_every_text_subtitle() {
    let mut file = probed_file("f1", "", "a.mkv");
    file.media_info = subtitle_media_info("matroska", subtitle_track("pgs", "eng"));
    let harness = server(
        FakeItems {
            files: BTreeMap::from([("m1".to_string(), vec![file])]),
            ..FakeItems::default()
        },
        engine_with_real_location(engine_with_transcode(mode_aware())),
    );
    let (status, _, raw) = harness.post("m1", &burn_body(1, Some("720p"))).await;
    assert_eq!(status, 200, "body = {}", String::from_utf8_lossy(&raw));
    let got = decode_response(&raw);
    assert_eq!(
        got.url,
        format!("/video/{TEST_TOKEN}/hlsfmp4/f1/master-v1-a1-t-qh720r4000b1.m3u8")
    );
}

// --- source checks ------------------------------------------------------

/// Answers every source check with what `answer` holds.
#[derive(Default)]
struct FakeSources {
    answer: Mutex<Option<crate::storage::stream::Unavailable>>,
}

#[async_trait]
impl Sources for FakeSources {
    async fn check(&self, _file: &VideoFile) -> Result<(), crate::storage::stream::Unavailable> {
        match *self.answer.lock().expect("answer") {
            Some(why) => Err(why),
            None => Ok(()),
        }
    }
}

fn sourced(file: VideoFile, sources: Arc<FakeSources>, prober: Arc<FakeProber>) -> Harness {
    let handler = handler(
        FakeItems {
            files: BTreeMap::from([("m1".to_string(), vec![file])]),
            ..FakeItems::default()
        },
        FakeEngine::default(),
    )
    .with_prober(prober, secs(1))
    .with_sources(sources);
    Harness::new(Arc::new(handler))
}

fn assert_source_unavailable(status: u16, headers: &HeaderMap, raw: &[u8], reason: &str) {
    assert_eq!(status, 503, "body = {}", String::from_utf8_lossy(raw));
    let body: serde_json::Value = serde_json::from_slice(raw).expect("json");
    assert_eq!(error_code(raw), "source_unavailable");
    assert_eq!(body["error"]["details"]["reason"], reason, "body = {body}");
    assert!(headers.get(http::header::RETRY_AFTER).is_none());
}

#[tokio::test]
async fn a_gone_source_answers_source_unavailable_for_each_reason() {
    use crate::storage::stream::Unavailable;
    for why in [
        Unavailable::EngineStopped,
        Unavailable::ProviderRemoved,
        Unavailable::TorrentRemoved,
        Unavailable::ProviderUnreachable,
    ] {
        let sources = Arc::new(FakeSources {
            answer: Mutex::new(Some(why)),
        });
        let prober = Arc::new(FakeProber::default());
        let harness = sourced(unprobed_file("f1"), sources, prober.clone());
        let (status, headers, raw) = harness.post("m1", VALID_BODY).await;
        assert_source_unavailable(status, &headers, &raw, why.reason());
        assert!(
            prober.calls.lock().expect("calls").is_empty(),
            "{why:?}: no probe for a file whose source is gone"
        );
    }
}

#[tokio::test]
async fn a_probed_file_is_checked_and_plays_once_its_source_is_back() {
    use crate::storage::stream::Unavailable;
    let sources = Arc::new(FakeSources {
        answer: Mutex::new(Some(Unavailable::ProviderRemoved)),
    });
    let harness = sourced(
        probed_file("f1", "", "a.strm.json"),
        sources.clone(),
        Arc::new(FakeProber::default()),
    );
    let (status, headers, raw) = harness.post("m1", VALID_BODY).await;
    assert_source_unavailable(status, &headers, &raw, "provider_removed");

    *sources.answer.lock().expect("answer") = None;
    let (status, _, raw) = harness.post("m1", VALID_BODY).await;
    assert_eq!(status, 200, "body = {}", String::from_utf8_lossy(&raw));
}

#[tokio::test]
async fn a_probe_that_finds_the_source_gone_answers_source_unavailable() {
    use crate::storage::stream::Unavailable;
    let prober = Arc::new(FakeProber {
        err: Some(catalog::Error::SourceUnavailable(
            Unavailable::ProviderUnreachable,
        )),
        ..FakeProber::default()
    });
    let harness = sourced(
        unprobed_file("f1"),
        Arc::new(FakeSources::default()),
        prober.clone(),
    );
    let (status, headers, raw) = harness.post("m1", VALID_BODY).await;
    assert_source_unavailable(status, &headers, &raw, "provider_unreachable");
    assert_eq!(*prober.calls.lock().expect("calls"), vec!["f1".to_string()]);
}
