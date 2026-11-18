//! Ports of the Go logging contracts: one request line per request at the
//! level of its status, the engine's index and subtitle warnings, and the
//! status-to-level mapping (backlog C7).
use super::{Engine, Request};
use crate::source::Id;
use crate::transcode::log::Logger;
use std::sync::{Arc, Mutex};

/// A capture sink with Go's handler contract: it keeps every level a test
/// cares about, as `(level, message-and-attrs)`.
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
    fn all(&self) -> Vec<(String, String)> {
        self.lines.lock().unwrap().clone()
    }
    /// Records whose message is exactly `message` (the attributes follow it
    /// after one space, so a prefix match would also match another line).
    fn matching(&self, message: &str) -> Vec<(String, String)> {
        self.all()
            .into_iter()
            .filter(|(_, text)| text == message || text.starts_with(&format!("{message} ")))
            .collect()
    }
}

fn corpus_engine(capture: &Capture) -> Option<Arc<Engine>> {
    let corpus = std::env::var_os("VOD_TEST_CORPUS")?;
    let mut engine = Engine::new(
        Arc::new(crate::source::DirSource::new(
            corpus.to_string_lossy().into_owned(),
        )),
        4000,
    )
    .unwrap();
    engine.set_logger(capture.logger());
    Some(Arc::new(engine))
}

fn get(engine: &Arc<Engine>, path: &str, headers: &[(&str, &str)]) -> super::Response {
    engine.handle_request(&Request {
        method: "GET".into(),
        path: path.into(),
        headers: headers
            .iter()
            .map(|(name, value)| (name.to_string(), value.to_string()))
            .collect(),
        ..Default::default()
    })
}

#[test]
fn request_level_mapping() {
    // Backlog C7: 2xx and 304 are Debug, 4xx Info, 5xx Error, and a body write
    // that failed after a success status is Warn (even though the status line
    // already said 200 or 206).
    for (status, write_error, want) in [
        (200, false, "DEBUG"),
        (204, false, "DEBUG"),
        (206, false, "DEBUG"),
        (304, false, "DEBUG"),
        (400, false, "INFO"),
        (404, false, "INFO"),
        (416, false, "INFO"),
        (500, false, "ERROR"),
        (502, false, "ERROR"),
        (503, false, "ERROR"),
        (200, true, "WARN"),
        (206, true, "WARN"),
    ] {
        assert_eq!(
            super::request_level(status, write_error),
            want,
            "request_level({status}, {write_error})"
        );
    }
}

#[test]
fn one_request_line_per_request() {
    let capture = Capture::default();
    let Some(engine) = corpus_engine(&capture) else {
        return;
    };

    let master = get(&engine, "/hls/avc_aac.mp4/master.m3u8", &[]);
    assert_eq!(master.status, 200);
    let etag = master.headers.get("etag").cloned().unwrap();
    get(&engine, "/hls/avc_aac.mp4/index.m3u8", &[]);
    get(&engine, "/hls/avc_aac.mp4/seg-1-v1-a1.ts", &[]);
    get(
        &engine,
        "/hls/avc_aac.mp4/seg-1-v1-a1.ts",
        &[("range", "bytes=0-99")],
    );
    assert_eq!(
        get(&engine, "/hls/no-such.mp4/master.m3u8", &[]).status,
        404
    );
    get(
        &engine,
        "/hls/avc_aac.mp4/master.m3u8",
        &[("if-none-match", &etag)],
    );

    let lines = capture.matching("vod: request");
    assert_eq!(lines.len(), 6, "want one line per request, got {lines:#?}");

    let (mut segments, mut not_found, mut not_modified) = (0, 0, 0);
    for (level, text) in &lines {
        let attr = |key: &str| {
            text.split(' ')
                .find_map(|field| field.strip_prefix(&format!("{key}=")))
        };
        match attr("kind") {
            Some("segment") => {
                segments += 1;
                assert_eq!(level, "DEBUG", "{text}");
                assert!(
                    matches!(attr("status"), Some("200") | Some("206")),
                    "{text}"
                );
                assert_eq!(attr("segment"), Some("1"), "{text}");
            }
            _ if attr("status") == Some("404") => {
                not_found += 1;
                assert_eq!(level, "INFO", "{text}");
            }
            _ if attr("status") == Some("304") => {
                not_modified += 1;
                assert_eq!(level, "DEBUG", "{text}");
            }
            _ => {}
        }
        assert_eq!(attr("method"), Some("GET"), "{text}");
        assert!(
            matches!(attr("id"), Some("avc_aac.mp4") | Some("no-such.mp4")),
            "{text}"
        );
        assert!(
            !text.contains("path="),
            "a request line carries a path: {text}"
        );
    }
    assert_eq!((segments, not_found, not_modified), (2, 1, 1), "{lines:#?}");
}

#[test]
fn serve_defers_the_line_until_the_transport_completes() {
    let capture = Capture::default();
    let Some(engine) = corpus_engine(&capture) else {
        return;
    };
    // `serve` is the transport path: no hook and no line yet; the caller
    // writes the body and completes. A clean 200 is Debug; the same shape of
    // request whose body write failed is Warn and carries the write error
    // (Go's `requestLevel`), and each completion emits exactly one line.
    let request = Request {
        method: "GET".into(),
        path: "/hls/avc_aac.mp4/master.m3u8".into(),
        ..Default::default()
    };
    let (response, completion) = engine.serve(&request);
    assert_eq!(response.status, 200);
    assert!(!response.body.is_empty());
    assert!(
        capture.matching("vod: request").is_empty(),
        "serve wrote a line: {:?}",
        capture.all()
    );
    completion.unwrap().complete();
    let lines = capture.matching("vod: request");
    assert_eq!(lines.len(), 1, "{:?}", capture.all());
    assert_eq!(lines[0].0, "DEBUG");
    assert!(lines[0].1.contains("status=200"), "{}", lines[0].1);

    let (response, completion) = engine.serve(&request);
    assert!(!response.body.is_empty());
    completion
        .unwrap()
        .complete_with(super::WriteOutcome::failed(
            7,
            crate::error::Error::new("write: broken pipe"),
        ));
    let lines = capture.matching("vod: request");
    assert_eq!(lines.len(), 2, "{:?}", capture.all());
    assert_eq!(lines[1].0, "WARN");
    assert!(lines[1].1.contains("bytes=7"), "{}", lines[1].1);
    assert!(
        lines[1].1.contains("err=\"write: broken pipe\""),
        "{}",
        lines[1].1
    );
    assert!(!response.body.is_empty());
}

#[test]
fn failed_authorizer_logs_at_error() {
    let capture = Capture::default();
    let Some(engine) = corpus_engine(&capture) else {
        return;
    };
    // The authorizer is installed after construction, like api::new does.
    let mut engine = Arc::try_unwrap(engine).ok().unwrap();
    engine.set_authorizer(Arc::new(|_: &super::AuthorizerRequest, _: &Id| {
        Err(crate::error::Error::new("boom"))
    }));
    let engine = Arc::new(engine);

    let response = get(&engine, "/hls/avc_aac.mp4/master.m3u8", &[]);
    assert_eq!(response.status, 500);
    let lines = capture.matching("vod: request");
    assert_eq!(lines.len(), 1);
    assert_eq!(lines[0].0, "ERROR");
    assert!(lines[0].1.contains("status=500"), "line = {}", lines[0].1);
}

/// A File that answers every read with an I/O error, so a cue payload cannot
/// be read.
struct BrokenFile;
impl crate::source::File for BrokenFile {
    fn read_at(&self, _buf: &mut [u8], _off: i64) -> (usize, Option<crate::error::Error>) {
        (
            0,
            Some(crate::error::Error::new("read: input/output error")),
        )
    }
    fn close(&self) -> crate::error::Result<()> {
        Ok(())
    }
    fn size(&self) -> i64 {
        1 << 20
    }
    fn mod_time(&self) -> crate::gotime::Time {
        crate::gotime::Time::zero()
    }
    fn version(&self) -> String {
        "broken".into()
    }
}

/// A File whose reads succeed with zeros, so the read path reaches a parser.
struct ZeroFile(i64);
impl crate::source::File for ZeroFile {
    fn read_at(&self, buf: &mut [u8], off: i64) -> (usize, Option<crate::error::Error>) {
        let room = (self.0 - off).max(0) as usize;
        let n = buf.len().min(room);
        buf[..n].fill(0);
        (n, None)
    }
    fn close(&self) -> crate::error::Result<()> {
        Ok(())
    }
    fn size(&self) -> i64 {
        self.0
    }
    fn mod_time(&self) -> crate::gotime::Time {
        crate::gotime::Time::zero()
    }
    fn version(&self) -> String {
        "zeros".into()
    }
}

fn subtitle_track(blocks: Vec<crate::media::SubtitleBlock>) -> crate::media::Track {
    let mut track = crate::media::Track::default();
    track.media_info.media_type = crate::media::MediaType::Subtitle;
    track.media_info.codec_id = crate::media::CodecId::WebVTT;
    track.media_info.track_id = 7;
    track.subtitle_blocks = blocks;
    track
}

fn block(offset: u64, size: u32) -> crate::media::SubtitleBlock {
    crate::media::SubtitleBlock {
        offset,
        size,
        start_ms: 0,
        duration_ms: 1000,
    }
}

#[test]
fn subtitle_tracks_dropped_over_a_cap_log_at_warn() {
    // Backlog C7: a cap drop logs through the embedder's logger at Warn, not
    // through a global log (the crate has no global log to write to).
    let capture = Capture::default();
    let counters = super::ReadCounters::default();
    let over_cues = vec![block(0, 0); crate::subtitles::MAX_CUES + 1];
    let docs = super::extract_subtitle_docs(
        &counters,
        &capture.logger(),
        &BrokenFile,
        &Id::from("item.mkv"),
        &[subtitle_track(over_cues)],
    );
    assert!(docs.is_empty());
    let lines = capture.matching("vod: subtitle track dropped");
    assert_eq!(lines.len(), 1, "{lines:#?}");
    assert_eq!(lines[0].0, "WARN");
    assert!(
        lines[0]
            .1
            .contains("id=item.mkv track=7 reason=\"over the cue cap\" limit=20000"),
        "line = {}",
        lines[0].1
    );

    // Over the byte cap.
    let capture = Capture::default();
    let over_bytes = vec![block(0, crate::subtitles::MAX_CUE_BYTES as u32 + 1)];
    let docs = super::extract_subtitle_docs(
        &counters,
        &capture.logger(),
        &BrokenFile,
        &Id::from("item.mkv"),
        &[subtitle_track(over_bytes)],
    );
    assert!(docs.is_empty());
    let lines = capture.matching("vod: subtitle track dropped");
    assert_eq!(lines.len(), 1, "{lines:#?}");
    assert!(
        lines[0]
            .1
            .contains("reason=\"over the byte cap\" limit=16777216"),
        "line = {}",
        lines[0].1
    );

    // The payload read failed.
    let capture = Capture::default();
    let docs = super::extract_subtitle_docs(
        &counters,
        &capture.logger(),
        &BrokenFile,
        &Id::from("item.mkv"),
        &[subtitle_track(vec![block(0, 5)])],
    );
    assert!(docs.is_empty());
    let lines = capture.matching("vod: subtitle track dropped");
    assert_eq!(lines.len(), 1, "{lines:#?}");
    assert!(
        lines[0].1.contains("reason=\"cue payloads unreadable\""),
        "line = {}",
        lines[0].1
    );

    // A short track, an empty block table and an image codec are silent.
    let capture = Capture::default();
    let mut image = subtitle_track(vec![block(0, 5)]);
    image.media_info.codec_id = crate::media::CodecId::PGS;
    super::extract_subtitle_docs(
        &counters,
        &capture.logger(),
        &BrokenFile,
        &Id::from("item.mkv"),
        &[subtitle_track(Vec::new()), image],
    );
    assert!(capture.matching("vod: subtitle track dropped").is_empty());
}

#[test]
fn hevc_recovery_failure_logs_at_warn() {
    let capture = Capture::default();
    let counters = super::ReadCounters::default();
    let mut track = crate::media::Track::default();
    track.media_info.codec_id = crate::media::CodecId::HEVC;
    track.media_info.track_id = 3;
    track.media_info.extra_data = vec![0; 23];
    track.frames.push(crate::media::Frame {
        offset: 0,
        size: 8,
        ..Default::default()
    });
    let file = ZeroFile(1 << 20);
    super::enrich_mkv_tracks(&counters, &capture.logger(), &file, &mut [track]);
    let lines = capture.matching("vod: HEVC decoder configuration recovery failed");
    assert_eq!(lines.len(), 1, "{lines:#?}");
    assert_eq!(lines[0].0, "WARN");
    assert!(lines[0].1.contains("track=3 error="), "{}", lines[0].1);
}

/// An index store that fails every call, for Go's index read/write warnings.
struct BrokenStore;
impl crate::indexstore::IndexStore for BrokenStore {
    fn get(&self, _id: &Id, _version: &str) -> crate::error::Result<Option<Vec<u8>>> {
        Err(crate::error::Error::new("index read: disk I/O error"))
    }
    fn put(
        &self,
        _id: &Id,
        _version: &str,
        _format: &str,
        _blob: &[u8],
    ) -> crate::error::Result<()> {
        Err(crate::error::Error::new("index write: disk full"))
    }
}

#[test]
fn index_failures_log_at_warn() {
    let capture = Capture::default();
    let Some(corpus) = std::env::var_os("VOD_TEST_CORPUS") else {
        return;
    };
    let mut engine = Engine::new(
        Arc::new(crate::source::DirSource::new(
            corpus.to_string_lossy().into_owned(),
        )),
        4000,
    )
    .unwrap();
    engine.set_logger(capture.logger());
    engine.set_index_store(Arc::new(BrokenStore));
    let engine = Arc::new(engine);

    // The master request is an MP4; use the MKV so the index path runs.
    let response = get(&engine, "/hls/avc_aac.mkv/master.m3u8", &[]);
    assert_eq!(response.status, 200);
    engine.flush_index_writes();

    let reads = capture.matching("vod: index read failed");
    assert_eq!(reads.len(), 1, "{:?}", capture.all());
    assert_eq!(reads[0].0, "WARN");
    assert!(
        reads[0]
            .1
            .contains("id=avc_aac.mkv err=\"index read: disk I/O error\""),
        "line = {}",
        reads[0].1
    );
    let writes = capture.matching("vod: index write failed");
    assert_eq!(writes.len(), 1, "{:?}", capture.all());
    assert_eq!(writes[0].0, "WARN");
    assert!(
        writes[0]
            .1
            .contains("id=avc_aac.mkv err=\"index write: disk full\""),
        "line = {}",
        writes[0].1
    );
}

#[test]
fn default_logger_line_matches_slog_shape() {
    // The default sink is stderr, which a test cannot capture here; the
    // formatter itself is pinned in transcode::log's tests. This only proves
    // that an engine built without a logger still serves (the default is Go's
    // slog.Default, not silence and not a panic).
    let Some(corpus) = std::env::var_os("VOD_TEST_CORPUS") else {
        return;
    };
    let engine = Arc::new(
        Engine::new(
            Arc::new(crate::source::DirSource::new(
                corpus.to_string_lossy().into_owned(),
            )),
            4000,
        )
        .unwrap(),
    );
    assert_eq!(
        get(&engine, "/hls/avc_aac.mp4/master.m3u8", &[]).status,
        200
    );
}
