//! The Go tests of `internal/vodengine/stub`.

use std::collections::BTreeMap;

use tokio_util::sync::CancellationToken;

use super::*;
use crate::vodengine::{
    AudioInfo, MediaInfo, Target, Track, TranscodeSpec, VideoInfo, MODE_TRANSCODE, PACKAGER_FMP4,
    PACKAGER_MPEGTS, PACKAGER_WEBM, PROTOCOL_DASH, PROTOCOL_HLS,
    REASON_CODEC_UNSUPPORTED_FOR_TARGET, REASON_SUBTITLE_IMAGE_BASED, REASON_SUBTITLE_ONLY,
    TRACK_AUDIO, TRACK_SUBTITLE, TRACK_VIDEO,
};

fn probe_dir() -> std::path::PathBuf {
    std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("testdata/probe")
}

fn probes_of(pairs: &[(&str, MediaInfo)]) -> BTreeMap<String, MediaInfo> {
    pairs
        .iter()
        .map(|(id, info)| (id.to_string(), info.clone()))
        .collect()
}

fn base_info(id: &str) -> MediaInfo {
    MediaInfo {
        id: crate::vodengine::Id::new(id.as_bytes()),
        container: "mp4".into(),
        version: "v1".into(),
        tracks: vec![
            Track {
                index: 0,
                number: 1,
                track_type: TRACK_VIDEO.into(),
                codec: "avc1.42c01e".into(),
                codec_name: "h264".into(),
                default: true,
                video: Some(VideoInfo {
                    width: 640,
                    height: 360,
                    frame_rate: 30.0,
                    hdr: String::new(),
                }),
                ..Track::default()
            },
            Track {
                index: 1,
                number: 1,
                track_type: TRACK_AUDIO.into(),
                codec: "mp4a.40.2".into(),
                codec_name: "aac".into(),
                default: true,
                audio: Some(AudioInfo {
                    channels: 2,
                    sample_rate: 48000,
                    layout: "stereo".into(),
                }),
                ..Track::default()
            },
        ],
        ..MediaInfo::default()
    }
}

fn target(protocol: &str, packager: &str) -> Target {
    Target::new(protocol, packager)
}

async fn probe(e: &Engine, id: &str) -> crate::vodengine::Result<MediaInfo> {
    crate::vodengine::Engine::probe(e, id, &CancellationToken::new()).await
}

#[tokio::test]
async fn probe_answers_from_the_canned_map() {
    let probes = load_probe_dir(&probe_dir()).expect("probe dir");
    let e = new(probes).build();

    for (id, want_err) in [
        ("avc_aac.mp4", false),
        ("avc_aac_2audio.mp4", false),
        ("missing.mp4", true),
        ("", true),
    ] {
        let result = probe(&e, id).await;
        if want_err {
            let error = result.expect_err("want an error");
            assert!(
                error.is(&crate::vodengine::ERR_NOT_FOUND),
                "Probe({id:?}) error = {error}, want ErrNotFound"
            );
            continue;
        }
        let info = result.expect("probe");
        assert_eq!(info.id.as_str(), Some(id));
        assert!(!info.tracks.is_empty(), "Probe returned no tracks");
    }

    let cancelled = CancellationToken::new();
    cancelled.cancel();
    let error = crate::vodengine::Engine::probe(&e, "avc_aac.mp4", &cancelled)
        .await
        .expect_err("cancelled probe");
    assert!(
        error.is(&vod::error::CONTEXT_CANCELED),
        "Probe error = {error}, want context canceled"
    );
}

#[tokio::test]
async fn probe_returns_a_copy() {
    let e = new(probes_of(&[("x", base_info("x"))])).build();

    let mut first = probe(&e, "x").await.expect("first probe");
    first.tracks[0].codec_name = "mutated".into();

    let second = probe(&e, "x").await.expect("second probe");
    assert_eq!(
        second.tracks[0].codec_name, "h264",
        "canned MediaInfo was mutated"
    );
}

#[test]
fn load_probe_dir_reads_every_json_fixture() {
    let probes = load_probe_dir(&probe_dir()).expect("probe dir");
    for id in ["avc_aac.mp4", "avc_aac_2audio.mp4", "subs_en.vtt"] {
        assert!(probes.contains_key(id), "missing id {id:?}");
    }
    assert!(
        load_probe_dir(std::path::Path::new("does-not-exist")).is_err(),
        "load_probe_dir on a missing dir returned Ok"
    );
}

#[tokio::test]
async fn can_serve_reports_the_same_verdicts_as_vod() {
    let mut sub_info = base_info("subs");
    sub_info.tracks.push(Track {
        index: 2,
        number: 1,
        track_type: TRACK_SUBTITLE.into(),
        codec_name: "pgs".into(),
        subtitle_format: "pgs".into(),
        ..Track::default()
    });
    let mut hevc_info = base_info("hevc");
    hevc_info.tracks[0].codec_name = "hevc".into();
    let subtitle_only = MediaInfo {
        id: crate::vodengine::Id::new(b"subs-only"),
        container: "webvtt".into(),
        tracks: vec![Track {
            index: 0,
            number: 1,
            track_type: TRACK_SUBTITLE.into(),
            codec_name: "webvtt".into(),
            subtitle_format: "webvtt".into(),
            ..Track::default()
        }],
        ..MediaInfo::default()
    };
    let only_hevc = MediaInfo {
        id: crate::vodengine::Id::new(b"hevc-only"),
        container: "mp4".into(),
        tracks: vec![Track {
            index: 0,
            number: 1,
            track_type: TRACK_VIDEO.into(),
            codec_name: "hevc".into(),
            default: true,
            ..Track::default()
        }],
        ..MediaInfo::default()
    };

    let hls_ts = target(PROTOCOL_HLS, PACKAGER_MPEGTS);
    let hls_fmp4 = target(PROTOCOL_HLS, PACKAGER_FMP4);

    struct Case {
        name: &'static str,
        info: Option<MediaInfo>,
        target: Target,
        ok: bool,
        served: Vec<bool>,
        reason: Vec<&'static str>,
    }
    let cases = vec![
        Case {
            name: "hls mpegts remux",
            info: Some(base_info("x")),
            target: hls_ts.clone(),
            ok: true,
            served: vec![true, true],
            reason: vec!["", ""],
        },
        Case {
            name: "image subtitle refused",
            info: Some(sub_info),
            target: hls_ts.clone(),
            ok: true,
            served: vec![true, true, false],
            reason: vec!["", "", REASON_SUBTITLE_IMAGE_BASED],
        },
        Case {
            name: "hevc over mpegts refused",
            info: Some(hevc_info.clone()),
            target: hls_ts.clone(),
            ok: true,
            served: vec![false, true],
            reason: vec![REASON_CODEC_UNSUPPORTED_FOR_TARGET, ""],
        },
        Case {
            name: "hevc over fmp4 served",
            info: Some(hevc_info),
            target: hls_fmp4.clone(),
            ok: true,
            served: vec![true, true],
            reason: vec!["", ""],
        },
        Case {
            name: "subtitle only",
            info: Some(subtitle_only),
            target: hls_ts.clone(),
            ok: false,
            served: vec![false],
            reason: vec![REASON_SUBTITLE_ONLY],
        },
        Case {
            name: "no serveable A/V",
            info: Some(only_hevc),
            target: hls_ts.clone(),
            ok: false,
            served: vec![false],
            reason: vec![REASON_CODEC_UNSUPPORTED_FOR_TARGET],
        },
    ];

    let e = new(BTreeMap::new()).build();
    for case in cases {
        let info = case.info.clone().expect("case info");
        let verdict = crate::vodengine::Engine::can_serve(&e, &info, &case.target)
            .await
            .expect("CanServe");
        assert_eq!(verdict.ok, case.ok, "{}: OK", case.name);
        assert_eq!(
            verdict.tracks.len(),
            case.served.len(),
            "{}: track verdicts",
            case.name
        );
        for (i, tv) in verdict.tracks.iter().enumerate() {
            assert_eq!(tv.served, case.served[i], "{}: track {i} served", case.name);
            assert_eq!(tv.reason, case.reason[i], "{}: track {i} reason", case.name);
        }
    }

    // Go's table has no nil MediaInfo (a Rust reference cannot be nil); the
    // refusals it does have are checked here.
    for (name, target) in [
        (
            "missing selected track",
            Target {
                protocol: PROTOCOL_HLS.into(),
                packager: PACKAGER_MPEGTS.into(),
                audio: 9,
                ..Target::default()
            },
        ),
        ("unsupported packager", target(PROTOCOL_HLS, PACKAGER_WEBM)),
    ] {
        let info = base_info("x");
        let error = crate::vodengine::Engine::can_serve(&e, &info, &target)
            .await
            .expect_err(name);
        assert!(!error.to_string().is_empty());
    }
}

#[tokio::test]
async fn location_is_the_relative_manifest_path() {
    let e = new(BTreeMap::new()).build();
    struct Case {
        name: &'static str,
        id: &'static str,
        target: Target,
        want: &'static str,
        want_err: Option<&'static crate::vodengine::Error>,
    }
    let cases = vec![
        Case {
            name: "hls mpegts",
            id: "abc",
            target: target(PROTOCOL_HLS, PACKAGER_MPEGTS),
            want: "hls/abc/master.m3u8",
            want_err: None,
        },
        Case {
            name: "hls fmp4",
            id: "abc",
            target: target(PROTOCOL_HLS, PACKAGER_FMP4),
            want: "hlsfmp4/abc/master.m3u8",
            want_err: None,
        },
        Case {
            name: "dash fmp4",
            id: "abc",
            target: target(PROTOCOL_DASH, PACKAGER_FMP4),
            want: "dash/abc/manifest.mpd",
            want_err: None,
        },
        Case {
            name: "dash webm",
            id: "abc",
            target: target(PROTOCOL_DASH, PACKAGER_WEBM),
            want: "dash/abc/manifest.mpd",
            want_err: None,
        },
        Case {
            name: "escaped id",
            id: "a/b",
            target: target(PROTOCOL_HLS, PACKAGER_MPEGTS),
            want: "hls/a%2Fb/master.m3u8",
            want_err: None,
        },
        Case {
            name: "empty id",
            id: "",
            target: target(PROTOCOL_HLS, PACKAGER_MPEGTS),
            want: "",
            want_err: Some(&crate::vodengine::ERR_NOT_FOUND),
        },
        Case {
            name: "unsupported target",
            id: "abc",
            target: target(PROTOCOL_HLS, PACKAGER_WEBM),
            want: "",
            want_err: Some(&crate::vodengine::ERR_UNSUPPORTED_FORMAT),
        },
    ];
    for case in cases {
        let got = crate::vodengine::Engine::location(&e, case.id, &case.target).await;
        match case.want_err {
            Some(want) => {
                let error = got.expect_err(case.name);
                assert!(error.is(want), "{}: error = {error}", case.name);
            }
            None => {
                let path = got.expect(case.name);
                assert_eq!(path, case.want, "{}: location", case.name);
            }
        }
    }
}

#[tokio::test]
async fn handler_serves_a_master_manifest_per_known_item() {
    let e = new(probes_of(&[("avc_aac.mp4", base_info("avc_aac.mp4"))])).build();
    let e = std::sync::Arc::new(e);
    let cases = [
        ("hls master", "/hls/avc_aac.mp4/master.m3u8", 200, "#EXTM3U"),
        (
            "hlsfmp4 master",
            "/hlsfmp4/avc_aac.mp4/master.m3u8",
            200,
            "#EXTM3U",
        ),
        (
            "transcode master",
            "/hls/avc_aac.mp4/master-qh720r0.m3u8",
            200,
            "#EXTM3U",
        ),
        (
            "dash manifest",
            "/dash/avc_aac.mp4/manifest.mpd",
            200,
            "<?xml",
        ),
        ("unknown id", "/hls/missing/master.m3u8", 404, ""),
        ("unknown artifact", "/hls/avc_aac.mp4/seg-1.ts", 404, ""),
        ("unknown protocol", "/nope/avc_aac.mp4/master.m3u8", 404, ""),
        ("short path", "/hls/avc_aac.mp4", 404, ""),
    ];
    for (name, path, want_status, want_body) in cases {
        let response = crate::vodengine::Engine::serve(
            e.as_ref(),
            crate::vodengine::VodRequest {
                method: "GET".into(),
                path: path.into(),
                ..Default::default()
            },
        )
        .await;
        assert_eq!(response.status, want_status, "{name}: status");
        if !want_body.is_empty() {
            let body = String::from_utf8_lossy(&response.body);
            assert!(
                body.starts_with(want_body),
                "{name}: body = {body:?}, want prefix {want_body:?}"
            );
        }
    }
}

#[tokio::test]
async fn invalidate_records_and_close_is_clean() {
    let e = new(BTreeMap::new()).build();
    crate::vodengine::Engine::invalidate(&e, "one").await;
    crate::vodengine::Engine::invalidate(&e, "two").await;
    assert_eq!(e.invalidated(), vec!["one".to_string(), "two".to_string()]);
    crate::vodengine::Engine::close(&e).await.expect("close");
}

#[tokio::test]
async fn capabilities_has_remux_and_transcode_rows() {
    let e = new(BTreeMap::new()).build();
    let caps = crate::vodengine::Engine::capabilities(&e).await;
    assert!(caps.version != 0 && !caps.entries.is_empty(), "{caps:?}");
    let transcode = caps.transcode.as_ref().expect("transcode capabilities");
    assert!(!transcode.targets.is_empty());
    assert!(
        caps.entries.iter().any(|e| e.mode == MODE_TRANSCODE),
        "Capabilities.Entries has no transcode rows"
    );
}

#[tokio::test]
async fn transcode_targets_answer_in_transcode_mode() {
    let info = base_info("x");
    let mut hls_ts = target(PROTOCOL_HLS, PACKAGER_MPEGTS);
    hls_ts.video = 1;
    hls_ts.audio = 1;
    hls_ts.transcode = Some(TranscodeSpec {
        video_codec: "h264".into(),
        max_height: 720,
        ..TranscodeSpec::default()
    });
    let mut hls_fmp4 = hls_ts.clone();
    hls_fmp4.packager = PACKAGER_FMP4.into();

    let e = new(BTreeMap::new()).build();
    for t in [hls_ts, hls_fmp4] {
        let verdict = crate::vodengine::Engine::can_serve(&e, &info, &t)
            .await
            .expect("can serve");
        assert!(
            verdict.ok && verdict.mode == MODE_TRANSCODE,
            "verdict = {verdict:?}, want OK in transcode mode"
        );
        for tv in &verdict.tracks {
            assert!(
                tv.served && tv.mode == MODE_TRANSCODE,
                "track {} = {tv:?}, want served transcode",
                tv.index
            );
        }
        let location = crate::vodengine::Engine::location(&e, "abc", &t)
            .await
            .expect("location");
        assert!(
            location.ends_with("master-qh720r0.m3u8"),
            "location = {location:?}"
        );
    }
}

#[tokio::test]
async fn transcode_refusals_match_vod() {
    let info = base_info("x");
    let e = new(BTreeMap::new()).build();
    let cases = [
        (
            "no video track selected",
            Target {
                protocol: PROTOCOL_HLS.into(),
                packager: PACKAGER_MPEGTS.into(),
                transcode: Some(TranscodeSpec {
                    video_codec: "h264".into(),
                    ..TranscodeSpec::default()
                }),
                ..Target::default()
            },
        ),
        (
            "unsupported codec",
            Target {
                protocol: PROTOCOL_HLS.into(),
                packager: PACKAGER_MPEGTS.into(),
                video: 1,
                transcode: Some(TranscodeSpec {
                    video_codec: "hevc".into(),
                    ..TranscodeSpec::default()
                }),
                ..Target::default()
            },
        ),
        (
            "dash has no transcode",
            Target {
                protocol: PROTOCOL_DASH.into(),
                packager: PACKAGER_FMP4.into(),
                video: 1,
                transcode: Some(TranscodeSpec {
                    video_codec: "h264".into(),
                    ..TranscodeSpec::default()
                }),
                ..Target::default()
            },
        ),
    ];
    for (name, t) in cases {
        crate::vodengine::Engine::can_serve(&e, &info, &t)
            .await
            .expect_err(name);
        crate::vodengine::Engine::location(&e, "abc", &t)
            .await
            .expect_err(name);
    }
}
