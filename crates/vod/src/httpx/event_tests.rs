//! Request-hook media windows: what a segment/fragment response reports as its
//! `[start_ms, end_ms)`.
//!
//! Go fills the pair while the body is built (`response.startMS/endMS`, from
//! `(*Engine).SegmentWindow` for a remux and `httpx.TranscodeWindow` for a `-q`
//! stream) and reports zero when there is no response at all. The port used to
//! recompute the window after dispatch, always on the nominal grid, so an
//! aligned (fMP4 / non-AVC HLS) segment reported a window its bytes did not
//! cover, and a failed dispatch still reported one.
use super::*;
use crate::media;
use std::sync::{Arc, Mutex};

/// A synthetic video track: `frames` frames of 100 ms each (10 fps), with a
/// key frame every `key_frame_every` frames, so key frames land on exact
/// millisecond boundaries and a grid that snaps to them is visible directly.
fn synthetic_video(frames: usize, key_frame_every: usize) -> media::Track {
    let mut track = media::Track::default();
    track.media_info.media_type = media::MediaType::Video;
    track.media_info.codec_id = media::CodecId::AVC;
    track.media_info.timescale = 1000;
    track.media_info.duration = (frames as u64) * 100;
    track.media_info.full_duration = (frames as u64) * 100;
    track.frames = (0..frames)
        .map(|i| media::Frame {
            duration: 100,
            key_frame: u32::from(i % key_frame_every == 0),
            ..Default::default()
        })
        .collect();
    track.total_frames_duration = (frames as u64) * 100;
    track
}

fn asset_with(tracks: Vec<media::Track>, duration_millis: u64) -> Asset {
    Asset {
        id: "grid.mp4".into(),
        version: String::new(),
        file_size: 1,
        mod_time: crate::gotime::Time::zero(),
        data: Vec::new(),
        frame_window: Vec::new(),
        has_stss: true,
        format: media::FormatId::MP4,
        doc_type: Vec::new(),
        tracks,
        duration_millis,
        subtitle: None,
        subtitle_docs: std::collections::HashMap::new(),
        index_presence: Default::default(),
        mkv_lazy: None,
        frame_marks: Default::default(),
    }
}

fn engine() -> Arc<Engine> {
    struct Empty;
    impl crate::source::Source for Empty {
        fn open(
            &self,
            _: &crate::context::Context,
            _: &crate::source::Id,
        ) -> crate::error::Result<Box<dyn crate::source::File>> {
            Err(crate::source::ERR_NOT_FOUND.clone())
        }
    }
    Arc::new(Engine::new(Arc::new(Empty), 4000).unwrap())
}

/// 12.3 s of media whose key frames sit on 0, 4100 and 8200 ms: off the 4000 ms
/// nominal grid, so the two grids disagree for every segment (a 4 s-aligned
/// asset would make the check vacuous — Go's `TestAlignedGridOnNominalKeyframes`
/// versus `TestAlignedGridSnapsToKeyframes`).
///
/// `/hlsfmp4/` resolves to fMP4 and must report the key-frame windows;
/// `/hls/` with AVC video resolves to MPEG-TS and keeps the nominal ones.
#[test]
fn segment_windows_follow_the_resolved_grid() {
    let engine = engine();
    let asset = asset_with(vec![synthetic_video(123, 41)], 12_300);

    let aligned: Vec<_> = (0..3)
        .map(|k| {
            let route = parse_route(&format!("/hlsfmp4/grid.mp4/seg-{}-v1.m4s", k + 1)).unwrap();
            engine.segment_window(&route, &asset)
        })
        .collect();
    assert_eq!(
        aligned,
        vec![(0, 4_100), (4_100, 8_200), (8_200, 12_300)],
        "aligned windows must start and end on the 4100 ms key frames"
    );

    let nominal: Vec<_> = (0..4)
        .map(|k| {
            let route = parse_route(&format!("/hls/grid.mp4/seg-{}-v1.ts", k + 1)).unwrap();
            engine.segment_window(&route, &asset)
        })
        .collect();
    assert_eq!(
        nominal,
        vec![
            (0, 4_000),
            (4_000, 8_000),
            (8_000, 12_000),
            (12_000, 12_300)
        ],
        "a TS set keeps the nominal grid"
    );

    // The two grids differ in length as well as in boundaries: the aligned grid
    // has three segments, the nominal one four.
    let past_aligned = parse_route("/hlsfmp4/grid.mp4/seg-4-v1.m4s").unwrap();
    assert_eq!(engine.segment_window(&past_aligned, &asset), (0, 0));
    let past_nominal = parse_route("/hls/grid.mp4/seg-5-v1.ts").unwrap();
    assert_eq!(engine.segment_window(&past_nominal, &asset), (0, 0));
}

/// A route whose tracks cannot be selected has no window. A selected set
/// without video keeps the nominal grid (Go's SegmentWindow only needs the
/// request's own tracks), so its windows are not zero.
#[test]
fn segment_window_is_zero_without_a_servable_track_set() {
    let engine = engine();
    let asset = asset_with(vec![synthetic_video(123, 41)], 12_300);
    // -v9 names a video track that does not exist.
    let route = parse_route("/hlsfmp4/grid.mp4/seg-1-v9.m4s").unwrap();
    assert_eq!(engine.segment_window(&route, &asset), (0, 0));

    let audio_only = asset_with(
        vec![media::Track {
            media_info: media::MediaInfo {
                media_type: media::MediaType::Audio,
                codec_id: media::CodecId::AAC,
                timescale: 1000,
                ..Default::default()
            },
            total_frames_duration: 12_300,
            ..Default::default()
        }],
        12_300,
    );
    let route = parse_route("/hlsfmp4/audio.mp4/seg-1-a1.m4s").unwrap();
    assert_eq!(engine.segment_window(&route, &audio_only), (0, 4_000));
}

/// The transcode grid is the encoder's, not the source track's: segment k
/// covers `[k*D, (k+1)*D)` clamped to the stream. Port of Go's
/// `TestTranscodeWindow` (internal/httpx/transcode_lease_test.go).
#[test]
fn transcode_window_matches_go() {
    for (name, total, seg, k, want) in [
        ("first", 12_000, 4_000, 0, Some((0, 4_000))),
        ("last full", 12_000, 4_000, 2, Some((8_000, 12_000))),
        ("past end", 12_000, 4_000, 3, None),
        ("short last", 10_000, 4_000, 2, Some((8_000, 10_000))),
        ("zero total", 0, 4_000, 0, None),
        ("zero segment", 12_000, 0, 0, None),
    ] {
        assert_eq!(
            transcode_window(total, seg, k),
            want,
            "{name}: transcode_window({total},{seg},{k})"
        );
    }
}

/// The window a `-q` segment reports must be the one the playlist declares:
/// `transcode_durations` lists the same fixed grid TranscodeWindow computes.
/// This is the invariant Go's `TestTranscodeSubtitleWindowUsesEncoderGrid`
/// pins at handler level, without needing an ffmpeg fixture.
#[test]
fn transcode_windows_agree_with_the_playlist_grid() {
    for (total, seg) in [(12_000u64, 4_000u64), (10_000, 4_000), (12_300, 4_100)] {
        let durations = super::transcode::transcode_durations(total, seg);
        let mut start = 0;
        let mut k = 0u32;
        for item in &durations.items {
            for _ in 0..item.repeat_count {
                let window = transcode_window(total, seg, k)
                    .unwrap_or_else(|| panic!("segment {k} has no window"));
                assert_eq!(window, (start, start + item.duration), "total={total}");
                start += item.duration;
                k += 1;
            }
        }
        assert_eq!(start, total, "the playlist covers the whole stream");
        assert_eq!(k, durations.segment_count);
        assert_eq!(transcode_window(total, seg, k), None);
    }
}

/// Go passes `r.URL.Path` — percent-decoded raw bytes — to the Authorizer, not
/// the escaped target the router parses. A name that is not valid UTF-8 must
/// survive decoding as the same bytes.
#[test]
fn authorizer_sees_the_decoded_path_bytes() {
    let seen: Arc<Mutex<Vec<Vec<u8>>>> = Arc::new(Mutex::new(Vec::new()));
    let record = seen.clone();
    let mut engine = Engine::new(
        Arc::new(crate::source::DirSource::new("/nonexistent".to_string())),
        4000,
    )
    .unwrap();
    engine.set_authorizer(Arc::new(move |request, _id| {
        record.lock().unwrap().push(request.path.clone());
        Err(crate::verr::ERR_UNAUTHORIZED.clone())
    }));
    let engine = Arc::new(engine);
    for path in [
        "/hls/a%2Fb/master.m3u8",
        "/dash/movie-%FF.vtt/manifest.mpd",
        "/hls/a%20b/master.m3u8",
    ] {
        let response = engine.handle_request(&Request {
            method: "GET".into(),
            path: path.into(),
            ..Default::default()
        });
        assert_eq!(response.status, 401);
    }
    assert_eq!(
        seen.lock().unwrap().as_slice(),
        [
            b"/hls/a/b/master.m3u8".to_vec(),
            b"/dash/movie-\xff.vtt/manifest.mpd".to_vec(),
            b"/hls/a b/master.m3u8".to_vec(),
        ]
    );
}

#[test]
fn percent_decode_leaves_invalid_escapes_verbatim() {
    assert_eq!(percent_decode("/hls/a%2Fb"), b"/hls/a/b");
    assert_eq!(percent_decode("/hls/%e2%82%ac"), "/hls/\u{20ac}".as_bytes());
    assert_eq!(percent_decode("/hls/%zz"), b"/hls/%zz");
    assert_eq!(percent_decode("/hls/%4"), b"/hls/%4");
    // '+' is literal in a path (unlike a query string).
    assert_eq!(percent_decode("/hls/a+b"), b"/hls/a+b");
}

/// Go hands the Authorizer the whole `*http.Request`, and a signed-URL
/// Authorizer reads `r.URL.Query()` (the consumer test in `testdata/consumer`
/// does exactly that with an HMAC token). The port used to drop the query
/// entirely. The expected values below are Go's `url.ParseQuery` on the same
/// queries (captured from the supplied Go server), including its quirks.
#[test]
fn authorizer_sees_the_query_like_go_url_values() {
    use std::collections::BTreeMap;
    type Seen = (Vec<u8>, Option<Vec<u8>>, BTreeMap<Vec<u8>, Vec<Vec<u8>>>);
    let seen: Arc<Mutex<Vec<Seen>>> = Arc::new(Mutex::new(Vec::new()));
    let record = seen.clone();
    let mut engine = Engine::new(
        Arc::new(crate::source::DirSource::new("/nonexistent".to_string())),
        4000,
    )
    .unwrap();
    engine.set_authorizer(Arc::new(move |request, _id| {
        record.lock().unwrap().push((
            request.query.clone(),
            request.query_get("token"),
            request.query_values(),
        ));
        Err(crate::verr::ERR_UNAUTHORIZED.clone())
    }));
    let engine = Arc::new(engine);
    for (query, token, values) in [
        (
            &b"token=abc&x=1&x=2&plus=a+b"[..],
            Some(&b"abc"[..]),
            vec![
                (&b"plus"[..], vec![&b"a b"[..]]),
                (&b"token"[..], vec![&b"abc"[..]]),
                (&b"x"[..], vec![&b"1"[..], &b"2"[..]]),
            ],
        ),
        (
            b"bad=%zz&token=ok",
            Some(&b"ok"[..]),
            vec![(&b"token"[..], vec![&b"ok"[..]])],
        ),
        (
            b"token=%ff&semi=a;b",
            Some(&b"\xff"[..]),
            vec![(&b"token"[..], vec![&b"\xff"[..]])],
        ),
        (b"other=1", None, vec![(&b"other"[..], vec![&b"1"[..]])]),
    ] {
        let response = engine.handle_request(&Request {
            method: "GET".into(),
            path: "/hls/movie.mp4/master.m3u8".into(),
            query: query.to_vec(),
            ..Default::default()
        });
        assert_eq!(response.status, 401);
        let got: BTreeMap<Vec<u8>, Vec<Vec<u8>>> = values
            .into_iter()
            .map(|(k, v)| (k.to_vec(), v.into_iter().map(<[u8]>::to_vec).collect()))
            .collect();
        let want = (query.to_vec(), token.map(<[u8]>::to_vec), got);
        assert_eq!(seen.lock().unwrap().last().unwrap(), &want, "{query:?}");
    }
    assert_eq!(seen.lock().unwrap().len(), 4);
}

/// The hook reports the window the response was built with, and none when the
/// dispatch failed. Go's `TestHookEventOrderAndFields` pins the first half for
/// a remux segment, HEAD and a Range request; a failed dispatch has no
/// response to take a window from.
///
/// The last row is the sharp one for the old code: a `-q` segment on an engine
/// without transcoding fails before any body is built, yet recomputing the
/// window afterwards (on the remux grid) would still report `[0,4000)`.
#[test]
fn request_hook_reports_response_windows() {
    let Some(corpus) = std::env::var_os("VOD_TEST_CORPUS") else {
        return;
    };
    let events: Arc<Mutex<Vec<RequestEvent>>> = Arc::new(Mutex::new(Vec::new()));
    let engine = engine_with_hook(&corpus, events.clone());
    for (method, path, range, want) in [
        (
            "GET",
            "/hls/avc_aac.mp4/seg-1-v1-a1.ts",
            None,
            (200, 0, 4_000),
        ),
        (
            "HEAD",
            "/hls/avc_aac.mp4/seg-1-v1-a1.ts",
            None,
            (200, 0, 4_000),
        ),
        (
            "GET",
            "/hls/avc_aac.mp4/seg-1-v1-a1.ts",
            Some("bytes=0-9"),
            (206, 0, 4_000),
        ),
        (
            "GET",
            "/hlsfmp4/avc_aac.mp4/seg-1-v1-a1.m4s",
            None,
            (200, 0, 4_000),
        ),
        (
            "GET",
            "/dash/avc_aac.mp4/fragment-1-v1-x3.m4s",
            None,
            (200, 0, 4_000),
        ),
        (
            "GET",
            "/hls/avc_aac.mp4/seg-2-v1-a1.ts",
            None,
            (200, 4_000, 8_000),
        ),
        // Past the end of the stream: no body, no window.
        ("GET", "/hls/avc_aac.mp4/seg-9-v1-a1.ts", None, (404, 0, 0)),
        // Transcoding disabled: the request fails before a body exists.
        (
            "GET",
            "/hls/avc_aac.mp4/seg-1-v1-a1-qh720r3000.ts",
            None,
            (404, 0, 0),
        ),
    ] {
        let mut request = Request {
            method: method.into(),
            path: path.into(),
            ..Default::default()
        };
        if let Some(range) = range {
            request.headers.insert("range", range);
        }
        let response = engine.handle_request(&request);
        let event = events.lock().unwrap().last().cloned().unwrap();
        assert_eq!(
            (response.status, event.start_ms, event.end_ms),
            want,
            "{method} {path} {range:?}"
        );
        if method == "HEAD" {
            assert_eq!(event.bytes, 0);
        }
    }
}

fn engine_with_hook(
    corpus: &std::ffi::OsStr,
    events: Arc<Mutex<Vec<RequestEvent>>>,
) -> Arc<Engine> {
    let mut engine = Engine::new(
        Arc::new(crate::source::DirSource::new(
            corpus.to_string_lossy().into_owned(),
        )),
        4000,
    )
    .unwrap();
    engine.set_on_request(Arc::new(move |event| {
        events.lock().unwrap().push(event.clone())
    }));
    Arc::new(engine)
}

/// An aligned `/hls/` set (HEVC resolves to fMP4 there) reports the same window
/// on both locations, and that window is the key-frame grid — not the 4000 ms
/// nominal one. hevc_aac.mp4's key frames are off the nominal boundaries
/// (measured: EXTINF 4.966/4.000/3.034), so a nominal window here would be the
/// regression.
#[test]
fn hls_and_hlsfmp4_report_the_same_aligned_windows() {
    let Some(corpus) = std::env::var_os("VOD_TEST_CORPUS") else {
        return;
    };
    let events: Arc<Mutex<Vec<RequestEvent>>> = Arc::new(Mutex::new(Vec::new()));
    let engine = engine_with_hook(&corpus, events.clone());
    let window = |path: &str| {
        let response = engine.handle_request(&Request {
            method: "GET".into(),
            path: path.into(),
            ..Default::default()
        });
        assert_eq!(response.status, 200, "{path}");
        let event = events.lock().unwrap().last().cloned().unwrap();
        (event.start_ms, event.end_ms)
    };
    for k in 1..=3 {
        let hls = window(&format!("/hls/hevc_aac.mp4/seg-{k}-v1-a1.m4s"));
        let fmp4 = window(&format!("/hlsfmp4/hevc_aac.mp4/seg-{k}-v1-a1.m4s"));
        assert_eq!(hls, fmp4, "segment {k}");
        if k == 2 {
            assert_ne!(hls, (4_000, 8_000), "segment 2 is not on the nominal grid");
        }
    }
}

/// Both transcode tokens are gated the way Go's ServeHTTP gates them: one
/// check, one message ("transcoding is not enabled"), status 404 wrapping
/// ErrUnsupportedFormat, before the source is even opened.
#[test]
fn transcode_gates_match_go() {
    let Some(corpus) = std::env::var_os("VOD_TEST_CORPUS") else {
        return;
    };
    let events: Arc<Mutex<Vec<RequestEvent>>> = Arc::new(Mutex::new(Vec::new()));
    let engine = engine_with_hook(&corpus, events.clone());
    for path in [
        "/hls/avc_aac.mp4/seg-1-v1-a1-qh720r3000.ts",
        "/hls/avc_aac.mp4/master-qh720r3000.m3u8",
        "/hlsfmp4/avc_aac.mp4/master-v1-a2-qaac6r384.m3u8",
        "/hlsfmp4/avc_aac.mp4/index-a2-qaac6r384.m3u8",
    ] {
        let response = engine.handle_request(&Request {
            method: "GET".into(),
            path: path.into(),
            ..Default::default()
        });
        assert_eq!(response.status, 404, "{path}");
        assert_eq!(
            String::from_utf8_lossy(&response.body),
            "transcoding is not enabled\n",
            "{path}"
        );
        let event = events.lock().unwrap().last().cloned().unwrap();
        let err = event.err.as_ref().expect("event carries the typed error");
        assert!(
            err.is(&crate::verr::ERR_UNSUPPORTED_FORMAT),
            "{path}: {err}"
        );
        assert_eq!((event.start_ms, event.end_ms), (0, 0), "{path}");
    }
}

/// The window reported for a segment must be the one its media playlist
/// declares: a player seeks with the EXTINF it read, so the hook (and the
/// metrics built on it) has to agree with the playlist, not just with the
/// other location. Go pins the same invariant against segment bytes in
/// `TestHLSAutoFMP4GridMatchesSegments`.
#[test]
fn hook_windows_match_the_index_playlist() {
    let Some(corpus) = std::env::var_os("VOD_TEST_CORPUS") else {
        return;
    };
    let events: Arc<Mutex<Vec<RequestEvent>>> = Arc::new(Mutex::new(Vec::new()));
    let engine = engine_with_hook(&corpus, events.clone());
    for index in [
        "/hls/hevc_aac.mp4/index-v1-a1.m3u8",
        "/hls/avc_aac.mp4/index-v1-a1.m3u8",
        "/hlsfmp4/hevc_aac.mp4/index-v1-a1.m3u8",
    ] {
        let playlist = engine.handle_request(&Request {
            method: "GET".into(),
            path: index.into(),
            ..Default::default()
        });
        assert_eq!(playlist.status, 200, "{index}");
        let text = String::from_utf8(playlist.body).unwrap();
        let base = &index[..index.rfind('/').unwrap() + 1];
        let mut start = 0u64;
        let mut checked = 0;
        let mut pending: Option<u64> = None;
        for line in text.lines() {
            let line = line.trim();
            if let Some(duration) = line.strip_prefix("#EXTINF:") {
                pending = Some(
                    (duration.split(',').next().unwrap().parse::<f64>().unwrap() * 1000.0).round()
                        as u64,
                );
                continue;
            }
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            let ms = pending.take().expect("a segment URI without EXTINF");
            let response = engine.handle_request(&Request {
                method: "GET".into(),
                path: format!("{base}{line}"),
                ..Default::default()
            });
            assert_eq!(response.status, 200, "{index} {line}");
            let event = events.lock().unwrap().last().cloned().unwrap();
            assert_eq!(
                (event.start_ms, event.end_ms),
                (start, start + ms),
                "{index} segment {checked} ({line})"
            );
            start += ms;
            checked += 1;
        }
        assert!(checked >= 3, "{index}: checked {checked} segments");
    }
}

/// `RequestEvent.segment` counts from 1 for both the TS and the fMP4 spelling,
/// and stays 0 for every other artifact: the window plumbing must not have
/// changed the numbering (the id and kind carry the same values as before).
#[test]
fn segment_numbering_is_unchanged() {
    let Some(corpus) = std::env::var_os("VOD_TEST_CORPUS") else {
        return;
    };
    let events: Arc<Mutex<Vec<RequestEvent>>> = Arc::new(Mutex::new(Vec::new()));
    let engine = engine_with_hook(&corpus, events.clone());
    for (path, want) in [
        ("/hls/avc_aac.mp4/master.m3u8", ("master", 0)),
        ("/hls/avc_aac.mp4/seg-2-v1-a1.ts", ("segment", 2)),
        ("/hlsfmp4/avc_aac.mp4/seg-3-v1-a1.m4s", ("segment", 3)),
        ("/dash/avc_aac.mp4/fragment-2-v1-x3.m4s", ("fragment", 0)),
    ] {
        let response = engine.handle_request(&Request {
            method: "GET".into(),
            path: path.into(),
            ..Default::default()
        });
        assert_eq!(response.status, 200, "{path}");
        let event = events.lock().unwrap().last().cloned().unwrap();
        assert_eq!((event.kind.as_str(), event.segment), want, "{path}");
    }
}
