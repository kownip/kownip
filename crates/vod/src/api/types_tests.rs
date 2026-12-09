//! Ports of api_types_test.go: the serialised contract of the public DTOs.
use super::engine::{new, validate_transcode, Options, TranscodeOptions};
use super::types::*;
use crate::verr;
use std::collections::BTreeMap;

fn object<T: serde::Serialize>(value: &T) -> BTreeMap<String, serde_json::Value> {
    let text = serde_json::to_string(value).unwrap();
    serde_json::from_str(&text).unwrap()
}

fn keys<T: serde::Serialize>(value: &T) -> Vec<String> {
    object(value).into_keys().collect()
}

fn want_keys<T: serde::Serialize>(value: &T, want: &[&str]) {
    let mut want: Vec<String> = want.iter().map(|s| s.to_string()).collect();
    want.sort();
    assert_eq!(
        keys(value),
        want,
        "{} JSON keys",
        std::any::type_name::<T>()
    );
}

fn full_media_info() -> MediaInfo {
    MediaInfo {
        id: "9f3a".into(),
        container: "matroska".into(),
        version: "etag:abc123".into(),
        size_bytes: 1234567,
        duration_ms: 5000,
        bitrate_bps: 800000,
        tracks: vec![
            Track {
                index: 0,
                number: 1,
                track_type: TRACK_VIDEO.into(),
                codec: "avc1.640028".into(),
                codec_name: "h264".into(),
                language: "eng".into(),
                title: "Main".into(),
                default: true,
                duration_ms: 5000,
                bitrate_bps: 700000,
                video: Some(VideoInfo {
                    width: 1920,
                    height: 1080,
                    frame_rate: 23.976,
                    hdr: "hdr10".into(),
                }),
                ..Default::default()
            },
            Track {
                index: 1,
                number: 1,
                track_type: TRACK_AUDIO.into(),
                codec: "mp4a.40.2".into(),
                codec_name: "aac".into(),
                language: "eng".into(),
                default: true,
                duration_ms: 5000,
                bitrate_bps: 128000,
                audio: Some(AudioInfo {
                    channels: 6,
                    sample_rate: 48000,
                    layout: "5.1".into(),
                }),
                ..Default::default()
            },
            Track {
                index: 2,
                number: 1,
                track_type: TRACK_SUBTITLE.into(),
                codec_name: "subrip".into(),
                subtitle_format: "srt".into(),
                language: "eng".into(),
                forced: true,
                ..Default::default()
            },
        ],
        extra: Some(Extra::default()),
    }
}

#[test]
fn media_info_json_round_trip() {
    let input = full_media_info();
    let text = serde_json::to_string(&input).unwrap();
    let output: MediaInfo = serde_json::from_str(&text).unwrap();
    assert_eq!(output, input, "{text}");
    assert!(output.extra.is_some(), "extra lost in round trip");
    assert!(output.tracks[0].video.is_some() && output.tracks[1].audio.is_some());
}

/// The media server stores the JSON, also from before `frame_rate` had a
/// fraction for whole numbers.
#[test]
fn frame_rate_json_reads_back_exactly() {
    let rate = |text: &str| serde_json::from_str::<VideoInfo>(text).unwrap().frame_rate;
    assert_eq!(rate(r#"{"frame_rate":30}"#), 30.0);
    assert_eq!(rate(r#"{"frame_rate":0}"#), 0.0);
    for duration in 1..20_000 {
        let input = VideoInfo {
            frame_rate: 90_000.0 / duration as f64,
            ..Default::default()
        };
        let text = serde_json::to_string(&input).unwrap();
        assert_eq!(rate(&text), input.frame_rate, "{text}");
    }
}

#[test]
fn verdict_json_round_trip() {
    let input = Verdict {
        ok: true,
        mode: MODE_REMUX.into(),
        tracks: vec![
            TrackVerdict {
                index: 0,
                served: true,
                ..Default::default()
            },
            TrackVerdict {
                index: 1,
                served: true,
                ..Default::default()
            },
            TrackVerdict {
                index: 2,
                served: false,
                reason: REASON_SUBTITLE_IMAGE_BASED.into(),
                ..Default::default()
            },
        ],
    };
    let text = serde_json::to_string(&input).unwrap();
    let output: Verdict = serde_json::from_str(&text).unwrap();
    assert_eq!(output, input, "{text}");
}

#[test]
fn json_keys() {
    let mi = full_media_info();
    want_keys(
        &mi,
        &[
            "id",
            "container",
            "version",
            "size_bytes",
            "duration_ms",
            "bitrate_bps",
            "tracks",
            "extra",
        ],
    );
    // A track carrying every field pins all fourteen tags.
    want_keys(
        &Track {
            index: 0,
            number: 1,
            track_type: TRACK_VIDEO.into(),
            codec: "avc1.640028".into(),
            codec_name: "h264".into(),
            language: "eng".into(),
            title: "Main".into(),
            default: true,
            forced: true,
            subtitle_format: "srt".into(),
            duration_ms: 5000,
            bitrate_bps: 700000,
            video: Some(VideoInfo::default()),
            audio: Some(AudioInfo::default()),
            ..Default::default()
        },
        &[
            "index",
            "number",
            "type",
            "codec",
            "codec_name",
            "language",
            "title",
            "default",
            "forced",
            "subtitle_format",
            "duration_ms",
            "bitrate_bps",
            "video",
            "audio",
        ],
    );
    want_keys(
        mi.tracks[0].video.as_ref().unwrap(),
        &["width", "height", "frame_rate", "hdr"],
    );
    want_keys(
        mi.tracks[1].audio.as_ref().unwrap(),
        &["channels", "sample_rate", "layout"],
    );
    want_keys(&Extra::default(), &[]);
    want_keys(
        &Target {
            video: 1,
            audio: 2,
            subtitle: 1,
            only_selected: true,
            ..Target::new(PROTOCOL_HLS, PACKAGER_MPEGTS)
        },
        &[
            "protocol",
            "packager",
            "video",
            "audio",
            "subtitle",
            "only_selected",
        ],
    );
    want_keys(
        &Verdict {
            ok: true,
            mode: MODE_TRANSCODE.into(),
            tracks: vec![
                TrackVerdict {
                    index: 0,
                    served: true,
                    ..Default::default()
                },
                TrackVerdict {
                    index: 1,
                    served: false,
                    reason: REASON_SUBTITLE_ONLY.into(),
                    ..Default::default()
                },
            ],
        },
        &["ok", "mode", "tracks"],
    );
    want_keys(
        &TrackVerdict {
            index: 3,
            served: false,
            reason: REASON_NO_AV_TRACKS.into(),
            ..Default::default()
        },
        &["index", "served", "reason"],
    );
    want_keys(
        &TrackVerdict {
            index: 3,
            served: true,
            ..Default::default()
        },
        &["index", "served"],
    );
    want_keys(
        &Capabilities {
            version: 1,
            entries: vec![CapabilityEntry {
                target: Target::new(PROTOCOL_DASH, PACKAGER_FMP4),
                codec: "h264".into(),
                mode: MODE_REMUX.into(),
            }],
            transcode: None,
        },
        &["version", "entries"],
    );
    want_keys(
        &CapabilityEntry {
            target: Target::new(PROTOCOL_DASH, PACKAGER_WEBM),
            codec: "vp9".into(),
            mode: MODE_REMUX.into(),
        },
        &["target", "codec", "mode"],
    );
}

#[test]
fn json_omits_empty_fields() {
    // A zero Track keeps the required keys and drops every optional one.
    want_keys(
        &Track::default(),
        &[
            "index",
            "number",
            "type",
            "codec",
            "codec_name",
            "default",
            "duration_ms",
            "bitrate_bps",
        ],
    );
    // MediaInfo.extra is absent when None.
    want_keys(
        &MediaInfo::default(),
        &[
            "id",
            "container",
            "version",
            "size_bytes",
            "duration_ms",
            "bitrate_bps",
            "tracks",
        ],
    );
    let text = serde_json::to_string(&Target::default()).unwrap();
    assert_eq!(text, r#"{"protocol":"","packager":""}"#);
    want_keys(
        &Target {
            video: 2,
            ..Target::new(PROTOCOL_HLS, PACKAGER_FMP4)
        },
        &["protocol", "packager", "video"],
    );
    let track = Track {
        track_type: TRACK_AUDIO.into(),
        codec_name: "aac".into(),
        ..Default::default()
    };
    assert!(!object(&track).contains_key("video"));
    assert!(!object(&track).contains_key("audio"));
}

#[test]
fn hooks_are_safe_and_deliver() {
    // The zero value is safe.
    let zero = Hooks::default();
    zero.request(RequestEvent::default());
    zero.load(LoadEvent::default());
    zero.transcode(TranscodeEvent::default());

    // Hooks receive the event.
    let got_request = std::sync::Arc::new(std::sync::Mutex::new(None));
    let got_load = std::sync::Arc::new(std::sync::Mutex::new(None));
    let (r, l) = (got_request.clone(), got_load.clone());
    let hooks = Hooks {
        on_request: Some(std::sync::Arc::new(move |event: &RequestEvent| {
            *r.lock().unwrap() = Some(event.clone());
        })),
        on_load: Some(std::sync::Arc::new(move |event: &LoadEvent| {
            *l.lock().unwrap() = Some(event.clone());
        })),
        ..Default::default()
    };
    let request = RequestEvent {
        id: "9f3a".into(),
        kind: "segment".into(),
        segment: 2,
        status: 206,
        bytes: 188,
        range: true,
        start_ms: 4000,
        end_ms: 8000,
        duration: std::time::Duration::from_millis(3),
        err: Some(verr::ERR_FORBIDDEN.clone()),
    };
    let load = LoadEvent {
        id: "9f3a".into(),
        version: "etag:abc".into(),
        source: "parse".into(),
        index_saved: true,
        read_at_calls: 7,
        bytes_read: 4096,
        duration: std::time::Duration::from_millis(1),
        err: None,
    };
    hooks.request(request.clone());
    hooks.load(load.clone());
    let got = got_request.lock().unwrap().clone().unwrap();
    assert_eq!(got.id, request.id);
    assert_eq!((got.status, got.bytes, got.range), (206, 188, true));
    assert_eq!((got.start_ms, got.end_ms), (4000, 8000));
    let got = got_load.lock().unwrap().clone().unwrap();
    assert_eq!(got.read_at_calls, 7);
    assert!(got.index_saved);

    // A panic is recovered, and does not poison later calls.
    let calls = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let counter = calls.clone();
    let panicking = Hooks {
        on_request: Some(std::sync::Arc::new(move |_: &RequestEvent| {
            counter.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            panic!("boom");
        })),
        on_load: Some(std::sync::Arc::new(|_: &LoadEvent| panic!("load hook"))),
        ..Default::default()
    };
    panicking.request(RequestEvent::default());
    panicking.request(RequestEvent::default());
    panicking.load(LoadEvent::default());
    assert_eq!(calls.load(std::sync::atomic::Ordering::SeqCst), 2);
}

#[test]
fn constants_are_the_wire_strings() {
    for (got, want) in [
        (TRACK_VIDEO, "video"),
        (TRACK_AUDIO, "audio"),
        (TRACK_SUBTITLE, "subtitle"),
        (PROTOCOL_HLS, "hls"),
        (PROTOCOL_DASH, "dash"),
        (PACKAGER_MPEGTS, "mpegts"),
        (PACKAGER_FMP4, "fmp4"),
        (PACKAGER_WEBM, "webm"),
        (MODE_REMUX, "remux"),
        (MODE_TRANSCODE, "transcode"),
        (
            REASON_CODEC_UNSUPPORTED_FOR_TARGET,
            "codec_unsupported_for_target",
        ),
        (REASON_NO_AV_TRACKS, "no_av_tracks"),
        (REASON_SUBTITLE_ONLY, "subtitle_only"),
        (REASON_SUBTITLE_IMAGE_BASED, "subtitle_image_based"),
        (REASON_CONTAINER_UNSUPPORTED, "container_unsupported"),
    ] {
        assert_eq!(got, want);
    }
}

#[test]
fn sentinel_errors_are_public() {
    for (error, want) in [
        (&verr::ERR_UNAUTHORIZED, "vod: unauthorized"),
        (&verr::ERR_FORBIDDEN, "vod: forbidden"),
        (
            &verr::ERR_UNSUPPORTED_FORMAT,
            "vod: unsupported container format",
        ),
        (
            &verr::ERR_UNSUPPORTED_CODEC,
            "vod: unsupported codec for target",
        ),
    ] {
        assert_eq!(error.to_string(), want);
    }
}

#[test]
fn transcode_spec_json() {
    let full = TranscodeSpec {
        video_codec: "h264".into(),
        max_height: 720,
        max_bitrate_bps: 3_000_000,
        burn_subtitle: 1,
    };
    want_keys(
        &full,
        &[
            "video_codec",
            "max_height",
            "max_bitrate_bps",
            "burn_subtitle",
        ],
    );
    want_keys(
        &TranscodeSpec {
            video_codec: "h264".into(),
            ..Default::default()
        },
        &["video_codec"],
    );
    for input in [
        full,
        TranscodeSpec {
            video_codec: "h264".into(),
            ..Default::default()
        },
        TranscodeSpec {
            video_codec: "h264".into(),
            burn_subtitle: 2,
            ..Default::default()
        },
    ] {
        let text = serde_json::to_string(&input).unwrap();
        let output: TranscodeSpec = serde_json::from_str(&text).unwrap();
        assert_eq!(output, input, "{text}");
    }
}

#[test]
fn target_transcode_json() {
    let remux = Target {
        video: 1,
        audio: 2,
        only_selected: true,
        ..Target::new(PROTOCOL_HLS, PACKAGER_FMP4)
    };
    assert!(!object(&remux).contains_key("transcode"));

    let input = Target {
        video: 1,
        subtitle: 3,
        only_selected: true,
        transcode: Some(TranscodeSpec {
            video_codec: "h264".into(),
            max_height: 720,
            max_bitrate_bps: 3_000_000,
            burn_subtitle: 0,
        }),
        ..Target::new(PROTOCOL_HLS, PACKAGER_MPEGTS)
    };
    want_keys(
        &input,
        &[
            "protocol",
            "packager",
            "video",
            "subtitle",
            "only_selected",
            "transcode",
        ],
    );
    let text = serde_json::to_string(&input).unwrap();
    let output: Target = serde_json::from_str(&text).unwrap();
    assert_eq!(output, input, "{text}");
}

#[test]
fn track_verdict_mode_keys() {
    want_keys(
        &TrackVerdict {
            index: 0,
            served: true,
            ..Default::default()
        },
        &["index", "served"],
    );
    want_keys(
        &TrackVerdict {
            index: 0,
            served: true,
            mode: MODE_REMUX.into(),
            ..Default::default()
        },
        &["index", "served", "mode"],
    );
    want_keys(
        &TrackVerdict {
            index: 2,
            served: true,
            mode: MODE_TRANSCODE.into(),
            burn_in: true,
            ..Default::default()
        },
        &["index", "served", "mode", "burn_in"],
    );
    want_keys(
        &TrackVerdict {
            index: 2,
            served: false,
            reason: REASON_TRANSCODE_UNAVAILABLE.into(),
            ..Default::default()
        },
        &["index", "served", "reason"],
    );
}

#[test]
fn default_transcode_bitrate_by_height() {
    for (height, want) in [
        (240, 1_500_000),
        (480, 1_500_000),
        (481, 4_000_000),
        (720, 4_000_000),
        (721, 8_000_000),
        (1080, 8_000_000),
        (1081, 20_000_000),
        (2160, 20_000_000),
    ] {
        assert_eq!(default_transcode_bitrate(height), want, "{height}");
    }
}

#[test]
fn transcode_hook_recovers() {
    let zero = Hooks::default();
    zero.transcode(TranscodeEvent::default());

    let got = std::sync::Arc::new(std::sync::Mutex::new(None));
    let sink = got.clone();
    let event = TranscodeEvent {
        kind: "end".into(),
        id: "9f3a".into(),
        run_id: 7,
        segments: 3,
        reason: "idle".into(),
        spec: TranscodeSpec {
            video_codec: "h264".into(),
            max_height: 720,
            ..Default::default()
        },
        running: 1,
        duration: std::time::Duration::from_secs(1),
        ..Default::default()
    };
    let hooks = Hooks {
        on_transcode: Some(std::sync::Arc::new(move |e: &TranscodeEvent| {
            *sink.lock().unwrap() = Some(e.clone());
        })),
        ..Default::default()
    };
    hooks.transcode(event.clone());
    assert_eq!(got.lock().unwrap().as_ref().unwrap().run_id, 7);

    let panicking = Hooks {
        on_transcode: Some(std::sync::Arc::new(|_: &TranscodeEvent| {
            panic!("transcode hook")
        })),
        ..Default::default()
    };
    panicking.transcode(event);
}

#[test]
fn validate_transcode_options() {
    for good in [
        TranscodeOptions::default(),
        TranscodeOptions {
            storage: STORAGE_DISK.into(),
            preset: "veryfast".into(),
            ..Default::default()
        },
        TranscodeOptions {
            storage: STORAGE_MEMORY.into(),
            preset: "placebo".into(),
            max_concurrent: 2,
            cache_bytes: 1 << 20,
            max_ahead: 15,
            threads: 4,
            ..Default::default()
        },
        TranscodeOptions {
            idle_timeout: std::time::Duration::from_secs(60),
            segment_timeout: std::time::Duration::from_secs(30),
            ..Default::default()
        },
    ] {
        validate_transcode(&good).unwrap_or_else(|error| panic!("{good:?}: {error}"));
    }
    // A negative Rust Duration cannot be expressed, so the Go test's negative
    // IdleTimeout/SegmentTimeout rows have no counterpart (recorded in notes).
    for bad in [
        TranscodeOptions {
            storage: "ram".into(),
            ..Default::default()
        },
        TranscodeOptions {
            preset: "superslow".into(),
            ..Default::default()
        },
        TranscodeOptions {
            preset: "Medium".into(),
            ..Default::default()
        },
        TranscodeOptions {
            max_concurrent: -1,
            ..Default::default()
        },
        TranscodeOptions {
            cache_bytes: -1,
            ..Default::default()
        },
        TranscodeOptions {
            max_ahead: -1,
            ..Default::default()
        },
        TranscodeOptions {
            threads: -1,
            ..Default::default()
        },
    ] {
        assert!(validate_transcode(&bad).is_err(), "{bad:?} accepted");
    }
}

#[test]
fn new_rejects_transcode_options() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().to_string_lossy().into_owned();
    assert!(new(Options {
        root: root.clone(),
        transcode: TranscodeOptions {
            storage: "ram".into(),
            ..Default::default()
        },
        ..Default::default()
    })
    .is_err());
    let engine = new(Options {
        root,
        ..Default::default()
    })
    .unwrap();
    engine.close().unwrap();
}
