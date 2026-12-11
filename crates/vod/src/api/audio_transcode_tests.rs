//! Ports audio_transcode_test.go.
use super::*;
use crate::api::capability::{audio_input_codecs, can_serve_with};
use crate::transcode::ffargs;

fn dts_file() -> MediaInfo {
    MediaInfo {
        container: "matroska".into(),
        tracks: vec![
            Track {
                index: 0,
                number: 1,
                track_type: TRACK_VIDEO.into(),
                codec_name: "h264".into(),
                default: true,
                video: Some(VideoInfo {
                    width: 1920,
                    height: 1080,
                    ..Default::default()
                }),
                ..Default::default()
            },
            Track {
                index: 1,
                number: 1,
                track_type: TRACK_AUDIO.into(),
                codec_name: "dts".into(),
                default: true,
                ..Default::default()
            },
            Track {
                index: 2,
                number: 2,
                track_type: TRACK_AUDIO.into(),
                codec_name: "truehd".into(),
                ..Default::default()
            },
            Track {
                index: 3,
                number: 1,
                track_type: TRACK_SUBTITLE.into(),
                codec_name: "subrip".into(),
                subtitle_format: "srt".into(),
                ..Default::default()
            },
            Track {
                index: 4,
                number: 2,
                track_type: TRACK_SUBTITLE.into(),
                codec_name: "hdmv_pgs_subtitle".into(),
                subtitle_format: "pgs".into(),
                ..Default::default()
            },
        ],
        ..Default::default()
    }
}

fn audio_target(audio: i64, subtitle: i64) -> Target {
    Target {
        protocol: PROTOCOL_HLS.into(),
        packager: PACKAGER_FMP4.into(),
        video: 1,
        audio,
        subtitle,
        audio_transcode: Some(AudioTranscodeSpec {
            codec: "aac".into(),
            channels: 6,
            bitrate_bps: 384_000,
        }),
        ..Default::default()
    }
}

#[test]
fn can_serve_audio_transcode() {
    let info = dts_file();
    let mut plain = audio_target(1, 0);
    plain.audio_transcode = None;
    let pv = can_serve(&info, &plain).unwrap();
    assert!(!pv.ok, "plain hls+fmp4 with DTS must be refused");

    let v = can_serve(&info, &audio_target(1, 1)).unwrap();
    assert!(v.ok);
    assert_eq!(v.mode, MODE_TRANSCODE);
    let want = [
        TrackVerdict {
            index: 0,
            served: true,
            mode: MODE_REMUX.into(),
            ..Default::default()
        },
        TrackVerdict {
            index: 1,
            served: true,
            mode: MODE_TRANSCODE.into(),
            ..Default::default()
        },
        TrackVerdict {
            index: 2,
            served: false,
            reason: REASON_NOT_SELECTED.into(),
            ..Default::default()
        },
        TrackVerdict {
            index: 3,
            served: true,
            mode: MODE_REMUX.into(),
            ..Default::default()
        },
        TrackVerdict {
            index: 4,
            served: false,
            reason: REASON_SUBTITLE_IMAGE_BASED.into(),
            ..Default::default()
        },
    ];
    assert_eq!(v.tracks, want);

    assert!(can_serve(&info, &audio_target(0, 0)).is_err());

    let second = can_serve(&info, &audio_target(2, 0)).unwrap();
    assert!(second.ok);
    assert_eq!(second.tracks[2].mode, MODE_TRANSCODE);
    assert_eq!(second.tracks[1].reason, REASON_NOT_SELECTED);

    let bad = can_serve(&info, &audio_target(1, 2)).unwrap();
    assert!(!bad.ok, "an image subtitle selected must refuse");
}

#[test]
fn can_serve_audio_transcode_refusals() {
    let info = dts_file();
    let mut bad = dts_file();
    bad.tracks[0].codec_name = "mpeg4".into();
    assert!(!can_serve(&bad, &audio_target(1, 0)).unwrap().ok);

    let mut odd = dts_file();
    odd.tracks[1].codec_name = "wmapro".into();
    let v = can_serve(&odd, &audio_target(1, 0)).unwrap();
    assert!(!v.ok);
    assert_eq!(v.tracks[1].reason, REASON_CODEC_UNSUPPORTED_FOR_TARGET);

    let v = can_serve_with(&info, &audio_target(1, 0), false, false, None).unwrap();
    assert!(!v.ok);
    assert_eq!(v.tracks[1].reason, REASON_TRANSCODE_UNAVAILABLE);
    assert_eq!(v.tracks[0].mode, MODE_REMUX);

    let mut dash = audio_target(1, 0);
    dash.protocol = PROTOCOL_DASH.into();
    let mut mpegts = audio_target(1, 0);
    mpegts.packager = PACKAGER_MPEGTS.into();
    let mut bad_spec = audio_target(1, 0);
    bad_spec.audio_transcode.as_mut().unwrap().channels = 9;
    let mut both = audio_target(1, 0);
    both.transcode = Some(TranscodeSpec {
        video_codec: "h264".into(),
        ..Default::default()
    });
    for (name, tg, in_info) in [
        ("dash", dash, info.clone()),
        ("mpegts", mpegts.clone(), info.clone()),
        ("bad spec", bad_spec, info.clone()),
        ("both", both, info.clone()),
        (
            "no audio",
            audio_target(1, 0),
            MediaInfo {
                container: "matroska".into(),
                tracks: vec![info.tracks[0].clone()],
                ..Default::default()
            },
        ),
    ] {
        assert!(
            can_serve(&in_info, &tg).is_err(),
            "{name}: error = nil, want an input error"
        );
    }
    let err = can_serve(&info, &mpegts).unwrap_err();
    assert!(err.is(&crate::verr::ERR_UNSUPPORTED_FORMAT));
}

#[test]
fn location_audio_transcode() {
    let got = location("f1", &audio_target(2, 1)).unwrap();
    assert_eq!(got, "hlsfmp4/f1/master-v1-a2-t1-qaac6r384.m3u8");
    let mut mpegts = audio_target(1, 0);
    mpegts.packager = PACKAGER_MPEGTS.into();
    assert!(location("f1", &mpegts)
        .unwrap_err()
        .is(&crate::verr::ERR_UNSUPPORTED_FORMAT));
    let mut both = audio_target(1, 0);
    both.transcode = Some(TranscodeSpec {
        video_codec: "h264".into(),
        ..Default::default()
    });
    assert!(location("f1", &both).is_err());
}

fn eac3_file() -> MediaInfo {
    MediaInfo {
        container: "matroska".into(),
        tracks: vec![
            Track {
                index: 0,
                number: 1,
                track_type: TRACK_VIDEO.into(),
                codec_name: "hevc".into(),
                default: true,
                video: Some(VideoInfo {
                    width: 3840,
                    height: 2160,
                    ..Default::default()
                }),
                ..Default::default()
            },
            Track {
                index: 1,
                number: 1,
                track_type: TRACK_AUDIO.into(),
                codec_name: "eac3".into(),
                default: true,
                audio: Some(AudioInfo {
                    channels: 6,
                    ..Default::default()
                }),
                ..Default::default()
            },
        ],
        ..Default::default()
    }
}

#[test]
fn can_serve_audio_transcode_eac3() {
    let v = can_serve(&eac3_file(), &audio_target(1, 0)).unwrap();
    assert!(v.ok);
    assert_eq!(v.mode, MODE_TRANSCODE);
    let want = [
        TrackVerdict {
            index: 0,
            served: true,
            mode: MODE_REMUX.into(),
            ..Default::default()
        },
        TrackVerdict {
            index: 1,
            served: true,
            mode: MODE_TRANSCODE.into(),
            ..Default::default()
        },
    ];
    assert_eq!(v.tracks, want);
}

fn fake_ffmpeg_info(decoders: &[&str], encoders: &[&str]) -> ffargs::Info {
    ffargs::Info {
        decoders: decoders.iter().map(|s| s.to_string()).collect(),
        encoders: encoders.iter().map(|s| s.to_string()).collect(),
        ..Default::default()
    }
}

#[test]
fn can_serve_audio_transcode_ffmpeg_components() {
    // Spawns a child process (Go oracle, helper or ffmpeg): one slot from
    // the shared child pool for the test's whole body.
    let _slot = crate::test_support::child_slot();
    for (name, ff, want_ok) in [
        ("complete", fake_ffmpeg_info(&["eac3"], &["aac"]), true),
        (
            "no eac3 decode",
            fake_ffmpeg_info(&["ac3", "aac"], &["aac"]),
            false,
        ),
        (
            "no aac encode",
            fake_ffmpeg_info(&["eac3"], &["libx264"]),
            false,
        ),
    ] {
        let v = can_serve_with(&eac3_file(), &audio_target(1, 0), true, false, Some(&ff)).unwrap();
        assert_eq!(v.ok, want_ok, "{name}");
        if !want_ok {
            assert!(!v.tracks[1].served, "{name}");
            assert_eq!(v.tracks[1].reason, REASON_TRANSCODE_UNAVAILABLE, "{name}");
            assert_eq!(v.tracks[0].mode, MODE_REMUX, "{name}");
        }
    }
    let mut tg = audio_target(1, 0);
    tg.audio_transcode.as_mut().unwrap().codec = "eac3".into();
    let ff = fake_ffmpeg_info(&["eac3"], &["aac"]);
    assert!(
        !can_serve_with(&eac3_file(), &tg, true, false, Some(&ff))
            .unwrap()
            .ok
    );
    let ff = fake_ffmpeg_info(&["dca"], &["aac"]);
    assert!(
        can_serve_with(&dts_file(), &audio_target(1, 0), true, false, Some(&ff))
            .unwrap()
            .ok
    );
}

#[test]
fn audio_input_codecs_test() {
    let mut info = ffargs::Info::default();
    for name in ["eac3", "dca", "aac"] {
        info.decoders.insert(name.into());
    }
    assert_eq!(audio_input_codecs(&info).join(","), "aac,dts,eac3");
}
