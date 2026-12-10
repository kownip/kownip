//! The track and target selection tests, ported from
//! `internal/playback/selection/*_test.go`.

use std::sync::Mutex;

use super::*;
use moss_vodengine::{
    AudioInfo, CapabilityEntry, TrackVerdict, VideoInfo, REASON_BURN_IN_UNSUPPORTED,
    REASON_HDR_UNSUPPORTED, REASON_NOT_SELECTED,
};

fn secs(_n: i64) -> i64 {
    0
}

fn test_profile() -> ClientProfile {
    ClientProfile {
        protocols: vec![PROTOCOL_HLS.to_string(), PROTOCOL_DASH.to_string()],
        packagers: vec![
            PACKAGER_FMP4.to_string(),
            PACKAGER_MPEGTS.to_string(),
            PACKAGER_WEBM.to_string(),
        ],
        video_codecs: vec![
            "h264".to_string(),
            "hevc".to_string(),
            "vp9".to_string(),
            "av1".to_string(),
        ],
        audio_codecs: vec!["aac".to_string(), "opus".to_string()],
        ..ClientProfile::default()
    }
}

fn test_caps() -> Capabilities {
    let mut caps = Capabilities {
        version: 1,
        ..Capabilities::default()
    };
    for (protocol, packager) in TARGET_ORDER {
        caps.entries.push(CapabilityEntry {
            target: Target::new(protocol, packager),
            codec: "h264".to_string(),
            mode: MODE_REMUX.to_string(),
        });
    }
    caps
}

fn playable() -> impl Fn(&MediaInfo, &Target) -> moss_vodengine::Result<Verdict> {
    |_info, _target| {
        Ok(Verdict {
            ok: true,
            mode: MODE_REMUX.to_string(),
            ..Verdict::default()
        })
    }
}

fn track(index: i64, number: i64, track_type: &str, codec: &str, language: &str) -> Track {
    Track {
        index,
        number,
        track_type: track_type.to_string(),
        codec_name: codec.to_string(),
        language: language.to_string(),
        ..Track::default()
    }
}

fn test_info(tracks: Vec<Track>) -> MediaInfo {
    MediaInfo {
        id: moss_vodengine::Id::new("test"),
        container: "matroska".to_string(),
        tracks,
        ..MediaInfo::default()
    }
}

fn select_ok(info: &MediaInfo, prefs: Preferences) -> Selection {
    let judge = playable();
    select(
        info,
        &test_caps(),
        &test_profile(),
        prefs,
        QUALITY_ORIGINAL,
        0,
        &judge,
    )
    .expect("select")
}

#[tokio::test]
async fn select_audio_language() {
    let mut info = test_info(vec![
        track(0, 1, TRACK_VIDEO, "h264", "und"),
        track(1, 1, TRACK_AUDIO, "aac", "eng"),
        track(2, 2, TRACK_AUDIO, "aac", "deu"),
    ]);
    info.tracks[1].default = true;

    // (name, languages, want audio)
    let cases: [(&str, &[&str], i64); 5] = [
        ("preference hit", &["de"], 2),
        ("three letter preference hit", &["ger"], 2),
        ("preference order", &["fr", "deu", "eng"], 2),
        ("preference miss uses default", &["fr"], 1),
        ("no preference uses default", &[], 1),
    ];
    for (name, languages, want_audio) in cases {
        let prefs = Preferences {
            audio_languages: languages.iter().map(|s| s.to_string()).collect(),
            ..Preferences::default()
        };
        let selection = select_ok(&info, prefs);
        assert_eq!(selection.audio, want_audio, "{name}");
        assert_eq!(selection.target.audio, want_audio, "{name}");
        assert_eq!(selection.target.protocol, PROTOCOL_HLS, "{name}");
        assert_eq!(selection.target.packager, PACKAGER_FMP4, "{name}");
    }
}

#[tokio::test]
async fn select_audio_fallback() {
    let mut info = test_info(vec![
        track(0, 1, TRACK_VIDEO, "h264", "und"),
        track(1, 1, TRACK_AUDIO, "aac", "eng"),
        track(2, 2, TRACK_AUDIO, "aac", "deu"),
    ]);
    let selection = select_ok(&info, Preferences::default());
    assert_eq!(selection.audio, 1, "first track");

    info.tracks[2].default = true;
    let selection = select_ok(&info, Preferences::default());
    assert_eq!(selection.audio, 2, "default track");
}

#[tokio::test]
async fn select_subtitles() {
    let mut info = test_info(vec![
        track(0, 1, TRACK_VIDEO, "h264", "und"),
        track(1, 1, TRACK_AUDIO, "aac", "eng"),
        track(2, 1, TRACK_SUBTITLE, "subrip", "eng"),
        track(3, 2, TRACK_SUBTITLE, "subrip", "jpn"),
    ]);
    info.tracks[2].subtitle_format = "srt".to_string();
    info.tracks[2].forced = true;
    info.tracks[3].subtitle_format = "srt".to_string();
    info.tracks[3].forced = true;

    let cases: [(&str, Preferences, i64); 5] = [
        (
            "off",
            Preferences {
                subtitle_mode: "off".to_string(),
                ..Preferences::default()
            },
            0,
        ),
        ("empty means off", Preferences::default(), 0),
        (
            "forced in audio language",
            Preferences {
                subtitle_mode: "forced".to_string(),
                ..Preferences::default()
            },
            1,
        ),
        (
            "on with preferred language",
            Preferences {
                subtitle_mode: "on".to_string(),
                subtitle_languages: vec!["jpn".to_string()],
                ..Preferences::default()
            },
            2,
        ),
        (
            "on with unknown language",
            Preferences {
                subtitle_mode: "on".to_string(),
                subtitle_languages: vec!["fra".to_string()],
                ..Preferences::default()
            },
            0,
        ),
    ];
    for (name, prefs, want) in cases {
        let selection = select_ok(&info, prefs);
        assert_eq!(selection.subtitle, want, "{name}");
        assert_eq!(selection.target.subtitle, want, "{name}");
    }
}

#[tokio::test]
async fn select_forced_uses_chosen_audio_language() {
    let mut info = test_info(vec![
        track(0, 1, TRACK_VIDEO, "h264", "und"),
        track(1, 1, TRACK_AUDIO, "aac", "eng"),
        track(2, 2, TRACK_AUDIO, "aac", "deu"),
        track(3, 1, TRACK_SUBTITLE, "subrip", "eng"),
        track(4, 2, TRACK_SUBTITLE, "subrip", "deu"),
    ]);
    for track in &mut info.tracks {
        track.subtitle_format = "srt".to_string();
    }
    info.tracks[3].forced = true;
    info.tracks[4].forced = true;

    let selection = select_ok(
        &info,
        Preferences {
            audio_languages: vec!["de".to_string()],
            subtitle_mode: "forced".to_string(),
            ..Preferences::default()
        },
    );
    assert_eq!((selection.audio, selection.subtitle), (2, 2));
}

#[tokio::test]
async fn select_image_subtitle_unavailable() {
    let mut info = test_info(vec![
        track(0, 1, TRACK_VIDEO, "h264", "und"),
        track(1, 1, TRACK_AUDIO, "aac", "eng"),
        track(2, 1, TRACK_SUBTITLE, "hdmv_pgs_subtitle", "eng"),
        track(3, 2, TRACK_SUBTITLE, "subrip", "eng"),
    ]);
    info.tracks[2].subtitle_format = "pgs".to_string();
    info.tracks[3].subtitle_format = "srt".to_string();

    let selection = select_ok(
        &info,
        Preferences {
            subtitle_mode: "on".to_string(),
            subtitle_languages: vec!["eng".to_string()],
            ..Preferences::default()
        },
    );
    assert_eq!(selection.subtitle, 2, "the text track");
    assert_eq!(
        selection.unavailable,
        vec![UnavailableTrack {
            track_type: "subtitle".to_string(),
            number: 1,
            reason: REASON_SUBTITLE_IMAGE_BASED.to_string(),
        }]
    );
}

fn pgs_track(index: i64, number: i64, lang: &str, raw: &str) -> Track {
    let mut track = track(index, number, TRACK_SUBTITLE, "hdmv_pgs_subtitle", lang);
    track.subtitle_format = "pgs".to_string();
    track.raw_subtitle = raw.to_string();
    track
}

#[tokio::test]
async fn select_pgs_chosen_when_raw_route_exists() {
    let info = test_info(vec![
        track(0, 1, TRACK_VIDEO, "h264", "und"),
        track(1, 1, TRACK_AUDIO, "aac", "eng"),
        pgs_track(2, 1, "eng", "sub-t1.sup"),
    ]);
    let served = Mutex::new(Target::default());
    let judge = |_info: &MediaInfo, target: &Target| {
        *served.lock().expect("served") = target.clone();
        Ok(Verdict {
            ok: true,
            ..Verdict::default()
        })
    };
    let selection = select(
        &info,
        &test_caps(),
        &test_profile(),
        Preferences {
            subtitle_mode: "on".to_string(),
            subtitle_languages: vec!["eng".to_string()],
            ..Preferences::default()
        },
        QUALITY_ORIGINAL,
        0,
        &judge,
    )
    .expect("select");
    assert_eq!(selection.subtitle, 1);
    assert_eq!(served.lock().expect("served").subtitle, 0);
}

#[tokio::test]
async fn select_text_beats_pgs_in_same_language() {
    let mut info = test_info(vec![
        track(0, 1, TRACK_VIDEO, "h264", "und"),
        track(1, 1, TRACK_AUDIO, "aac", "eng"),
        pgs_track(2, 1, "eng", "sub-t1.sup"),
        track(3, 2, TRACK_SUBTITLE, "subrip", "eng"),
    ]);
    info.tracks[3].subtitle_format = "srt".to_string();
    let selection = select_ok(
        &info,
        Preferences {
            subtitle_mode: "on".to_string(),
            subtitle_languages: vec!["eng".to_string()],
            ..Preferences::default()
        },
    );
    assert_eq!(selection.subtitle, 2);
}

#[tokio::test]
async fn select_pgs_without_raw_route_skipped() {
    let info = test_info(vec![
        track(0, 1, TRACK_VIDEO, "h264", "und"),
        track(1, 1, TRACK_AUDIO, "aac", "eng"),
        pgs_track(2, 1, "eng", ""),
    ]);
    let selection = select_ok(
        &info,
        Preferences {
            subtitle_mode: "on".to_string(),
            subtitle_languages: vec!["eng".to_string()],
            ..Preferences::default()
        },
    );
    assert_eq!(selection.subtitle, 0);
}

#[tokio::test]
async fn select_vob_sub_stays_unavailable() {
    let mut info = test_info(vec![
        track(0, 1, TRACK_VIDEO, "h264", "und"),
        track(1, 1, TRACK_AUDIO, "aac", "eng"),
        track(2, 1, TRACK_SUBTITLE, "dvd_subtitle", "eng"),
    ]);
    info.tracks[2].subtitle_format = "vobsub".to_string();
    let selection = select_ok(
        &info,
        Preferences {
            subtitle_mode: "on".to_string(),
            subtitle_languages: vec!["eng".to_string()],
            ..Preferences::default()
        },
    );
    assert_eq!(selection.subtitle, 0);
    assert_eq!(
        selection.unavailable,
        vec![UnavailableTrack {
            track_type: "subtitle".to_string(),
            number: 1,
            reason: REASON_SUBTITLE_IMAGE_BASED.to_string(),
        }]
    );
}

#[tokio::test]
async fn select_video_codec_and_size() {
    let mut info = test_info(vec![
        track(0, 1, TRACK_VIDEO, "hevc", "und"),
        track(1, 2, TRACK_VIDEO, "h264", "und"),
        track(2, 1, TRACK_AUDIO, "aac", "eng"),
    ]);
    info.tracks[0].video = Some(VideoInfo {
        width: 3840,
        height: 2160,
        ..VideoInfo::default()
    });
    info.tracks[1].video = Some(VideoInfo {
        width: 1280,
        height: 720,
        ..VideoInfo::default()
    });

    let mut profile = test_profile();
    profile.max_width = 1920;
    profile.max_height = 1080;
    let judge = playable();
    let selection = select(
        &info,
        &test_caps(),
        &profile,
        Preferences::default(),
        QUALITY_ORIGINAL,
        0,
        &judge,
    )
    .expect("select");
    assert_eq!(selection.video, 2);

    // No video fits the profile: the client cannot decode either track, so a
    // remux is refused instead of returned, and the message names the codec.
    profile.video_codecs = vec!["av1".to_string()];
    let err = select(
        &info,
        &test_caps(),
        &profile,
        Preferences::default(),
        QUALITY_ORIGINAL,
        0,
        &judge,
    )
    .expect_err("cannot play");
    let Error::CannotPlay(cannot) = err else {
        panic!("err = {err:?}, want CannotPlay");
    };
    assert!(
        cannot.message.contains("video hevc codec"),
        "{}",
        cannot.message
    );
    assert!(
        cannot.message.contains("transcoding is turned off"),
        "{}",
        cannot.message
    );
    assert_eq!(cannot.reasons.len(), 1);
    assert_eq!(cannot.reasons[0].track_type, "video");
    assert_eq!(cannot.reasons[0].reason, REASON_TRANSCODE_UNAVAILABLE);
}

#[tokio::test]
async fn select_rejects_hevc_in_mpegts() {
    let info = test_info(vec![
        track(0, 1, TRACK_VIDEO, "hevc", "und"),
        track(1, 1, TRACK_AUDIO, "aac", "eng"),
    ]);
    // Advertise only TS and DASH fMP4 so the attempted order is mpegts then
    // fmp4; the point is that a refused HEVC/TS verdict does not end selection.
    let caps = Capabilities {
        entries: vec![
            CapabilityEntry {
                target: Target::new(PROTOCOL_HLS, PACKAGER_MPEGTS),
                codec: "h264".to_string(),
                mode: MODE_REMUX.to_string(),
            },
            CapabilityEntry {
                target: Target::new(PROTOCOL_DASH, PACKAGER_FMP4),
                codec: "h264".to_string(),
                mode: MODE_REMUX.to_string(),
            },
        ],
        ..Capabilities::default()
    };
    let tried = Mutex::new(Vec::new());
    let judge = |_info: &MediaInfo, target: &Target| {
        tried.lock().expect("tried").push(target.packager.clone());
        let mpegts = target.packager == PACKAGER_MPEGTS;

        if mpegts {
            Ok(Verdict {
                mode: MODE_REMUX.to_string(),
                tracks: vec![TrackVerdict {
                    index: 0,
                    served: false,
                    reason: REASON_CODEC_UNSUPPORTED_FOR_TARGET.to_string(),
                    ..TrackVerdict::default()
                }],
                ..Verdict::default()
            })
        } else {
            Ok(Verdict {
                ok: true,
                mode: MODE_REMUX.to_string(),
                ..Verdict::default()
            })
        }
    };

    let selection = select(
        &info,
        &caps,
        &test_profile(),
        Preferences::default(),
        QUALITY_ORIGINAL,
        0,
        &judge,
    )
    .expect("select");
    assert_eq!(selection.target.packager, PACKAGER_FMP4);
    assert_eq!(
        *tried.lock().expect("tried"),
        vec![PACKAGER_MPEGTS.to_string(), PACKAGER_FMP4.to_string()]
    );
}

#[tokio::test]
async fn select_cannot_play() {
    let info = test_info(vec![
        track(0, 1, TRACK_VIDEO, "h264", "und"),
        track(1, 1, TRACK_AUDIO, "aac", "eng"),
    ]);
    let judge = |_info: &MediaInfo, _target: &Target| {
        Ok(Verdict {
            tracks: vec![
                TrackVerdict {
                    index: 0,
                    served: false,
                    reason: REASON_CODEC_UNSUPPORTED_FOR_TARGET.to_string(),
                    ..TrackVerdict::default()
                },
                TrackVerdict {
                    index: 1,
                    served: false,
                    reason: REASON_CODEC_UNSUPPORTED_FOR_TARGET.to_string(),
                    ..TrackVerdict::default()
                },
            ],
            ..Verdict::default()
        })
    };

    let err = select(
        &info,
        &test_caps(),
        &test_profile(),
        Preferences::default(),
        QUALITY_ORIGINAL,
        0,
        &judge,
    )
    .expect_err("cannot play");
    let Error::CannotPlay(cannot) = err else {
        panic!("err = {err:?}, want CannotPlay");
    };
    assert_eq!(cannot.reasons.len(), 2);
    for reason in &cannot.reasons {
        assert_eq!(reason.reason, REASON_CODEC_UNSUPPORTED_FOR_TARGET);
    }
}

#[tokio::test]
async fn select_no_supported_combination() {
    let info = test_info(vec![track(0, 1, TRACK_VIDEO, "h264", "und")]);
    let mut profile = test_profile();
    profile.protocols = vec![PROTOCOL_DASH.to_string()];
    profile.packagers = vec![PACKAGER_WEBM.to_string()];
    let caps = Capabilities {
        entries: vec![CapabilityEntry {
            target: Target::new(PROTOCOL_HLS, PACKAGER_FMP4),
            codec: "h264".to_string(),
            mode: MODE_REMUX.to_string(),
        }],
        ..Capabilities::default()
    };
    let judge = playable();
    let err = select(
        &info,
        &caps,
        &profile,
        Preferences::default(),
        QUALITY_ORIGINAL,
        0,
        &judge,
    )
    .expect_err("cannot play");
    assert!(matches!(err, Error::CannotPlay(_)));
}

#[test]
fn parse_quality() {
    for (raw, want) in [
        ("", QUALITY_ORIGINAL),
        ("original", QUALITY_ORIGINAL),
        ("1080p", QUALITY_1080P),
        ("720p", QUALITY_720P),
        ("480p", QUALITY_480P),
    ] {
        assert_eq!(
            super::parse_quality(raw).expect(raw),
            want,
            "ParseQuality({raw:?})"
        );
    }
    for raw in ["auto", "4k", "1080P", "720"] {
        assert!(
            super::parse_quality(raw).is_err(),
            "ParseQuality({raw:?}) returned Ok"
        );
    }
}

fn transcode_caps() -> Capabilities {
    let mut caps = test_caps();
    caps.transcode = Some(moss_vodengine::TranscodeCapabilities {
        targets: vec![
            Target::new(PROTOCOL_HLS, PACKAGER_FMP4),
            Target::new(PROTOCOL_HLS, PACKAGER_MPEGTS),
        ],
        video_codecs: vec!["h264".to_string()],
        audio_codecs: vec!["aac".to_string()],
        max_height: 2160,
        ..moss_vodengine::TranscodeCapabilities::default()
    });
    caps
}

/// Accepts both paths, reporting the mode each represents.
fn remux_or_transcode() -> impl Fn(&MediaInfo, &Target) -> moss_vodengine::Result<Verdict> {
    |_info, target| {
        let transcode = target.transcode.is_some();
        Ok(Verdict {
            ok: true,
            mode: if transcode {
                MODE_TRANSCODE
            } else {
                MODE_REMUX
            }
            .to_string(),
            ..Verdict::default()
        })
    }
}

#[tokio::test]
async fn select_original_stays_remux() {
    let info = test_info(vec![
        track(0, 1, TRACK_VIDEO, "h264", "und"),
        track(1, 1, TRACK_AUDIO, "aac", "eng"),
    ]);
    let judge = remux_or_transcode();
    let selection = select(
        &info,
        &transcode_caps(),
        &test_profile(),
        Preferences::default(),
        QUALITY_ORIGINAL,
        0,
        &judge,
    )
    .expect("select");
    assert_eq!(selection.mode, MODE_REMUX);
    assert_eq!(selection.transcode_reason, "");
    assert!(selection.target.transcode.is_none());
    assert_eq!(selection.target.packager, PACKAGER_FMP4);
}

#[tokio::test]
async fn select_preset_forces_transcode() {
    let info = test_info(vec![
        track(0, 1, TRACK_VIDEO, "h264", "und"),
        track(1, 1, TRACK_AUDIO, "aac", "eng"),
    ]);
    let judge = |_info: &MediaInfo, target: &Target| {
        let remux = target.transcode.is_none();
        if remux {
            return Ok(Verdict::default());
        }
        Ok(Verdict {
            ok: true,
            mode: MODE_TRANSCODE.to_string(),
            ..Verdict::default()
        })
    };
    let selection = select(
        &info,
        &transcode_caps(),
        &test_profile(),
        Preferences::default(),
        QUALITY_720P,
        0,
        &judge,
    )
    .expect("select");
    assert_eq!(selection.mode, MODE_TRANSCODE);
    assert_eq!(selection.transcode_reason, TRANSCODE_REASON_QUALITY);
    assert_eq!(selection.target.protocol, PROTOCOL_HLS);
    assert_eq!(selection.target.packager, PACKAGER_FMP4);
    assert_eq!(
        selection.target.transcode,
        Some(TranscodeSpec {
            video_codec: "h264".to_string(),
            max_height: 720,
            max_bitrate_bps: 4_000_000,
            burn_subtitle: 0,
        })
    );
}

#[tokio::test]
async fn select_preset_height_cap() {
    let info = test_info(vec![
        track(0, 1, TRACK_VIDEO, "h264", "und"),
        track(1, 1, TRACK_AUDIO, "aac", "eng"),
    ]);
    // (name, quality, profile height, want height, want bitrate)
    let cases = [
        ("1080p", QUALITY_1080P, 0, 1080, 8_000_000u64),
        ("480p", QUALITY_480P, 0, 480, 1_500_000),
        ("profile is smaller", QUALITY_1080P, 480, 480, 8_000_000),
        ("odd profile height", QUALITY_1080P, 721, 720, 8_000_000),
    ];
    for (name, quality, profile_height, want_height, want_bitrate) in cases {
        let mut profile = test_profile();
        profile.max_height = profile_height;
        let judge = remux_or_transcode();
        let selection = select(
            &info,
            &transcode_caps(),
            &profile,
            Preferences::default(),
            quality,
            0,
            &judge,
        )
        .expect(name);
        let spec = selection.target.transcode.expect("transcode spec");
        assert_eq!(spec.max_height, want_height, "{name}");
        assert_eq!(spec.max_bitrate_bps, want_bitrate, "{name}");
    }
}

#[tokio::test]
async fn select_remux_impossible_falls_back() {
    let info = test_info(vec![
        track(0, 1, TRACK_VIDEO, "av1", "und"),
        track(1, 1, TRACK_AUDIO, "aac", "eng"),
    ]);
    let judge = |_info: &MediaInfo, target: &Target| {
        let transcode = target.transcode.is_some();
        if transcode {
            return Ok(Verdict {
                ok: true,
                mode: MODE_TRANSCODE.to_string(),
                ..Verdict::default()
            });
        }
        Ok(Verdict {
            tracks: vec![TrackVerdict {
                index: 0,
                served: false,
                reason: REASON_CODEC_UNSUPPORTED_FOR_TARGET.to_string(),
                ..TrackVerdict::default()
            }],
            ..Verdict::default()
        })
    };
    let selection = select(
        &info,
        &transcode_caps(),
        &test_profile(),
        Preferences::default(),
        QUALITY_ORIGINAL,
        0,
        &judge,
    )
    .expect("select");
    assert_eq!(selection.mode, MODE_TRANSCODE);
    assert_eq!(
        selection.transcode_reason,
        TRANSCODE_REASON_CODEC_UNSUPPORTED
    );
    let spec = selection.target.transcode.expect("transcode spec");
    // No preset: the engine picks the bitrate and the source height stands,
    // bounded only by the profile.
    assert_eq!(spec.max_height, 0);
    assert_eq!(spec.max_bitrate_bps, 0);
}

#[tokio::test]
async fn select_transcode_nil_keeps_behaviour() {
    let info = test_info(vec![
        track(0, 1, TRACK_VIDEO, "h264", "und"),
        track(1, 1, TRACK_AUDIO, "aac", "eng"),
    ]);
    let judge = remux_or_transcode();
    let selection = select(
        &info,
        &test_caps(),
        &test_profile(),
        Preferences::default(),
        QUALITY_720P,
        0,
        &judge,
    )
    .expect("select");
    assert_eq!(selection.mode, MODE_REMUX);
    assert_eq!(selection.transcode_reason, "");
    assert!(selection.target.transcode.is_none());
}

#[tokio::test]
async fn select_preset_without_transcode_target_keeps_remux() {
    let info = test_info(vec![
        track(0, 1, TRACK_VIDEO, "h264", "und"),
        track(1, 1, TRACK_AUDIO, "aac", "eng"),
    ]);
    let mut caps = transcode_caps();
    caps.transcode.as_mut().expect("transcode").targets = Vec::new();
    let judge = remux_or_transcode();
    let selection = select(
        &info,
        &caps,
        &test_profile(),
        Preferences::default(),
        QUALITY_720P,
        0,
        &judge,
    )
    .expect("select");
    assert_eq!(selection.mode, MODE_REMUX);
    assert!(selection.target.transcode.is_none());
}

#[tokio::test]
async fn select_transcode_packager() {
    let info = test_info(vec![
        track(0, 1, TRACK_VIDEO, "h264", "und"),
        track(1, 1, TRACK_AUDIO, "aac", "eng"),
    ]);
    // (name, packagers, targets, want)
    #[allow(clippy::type_complexity)]
    let cases: [(&str, Option<Vec<&str>>, Option<Vec<(&str, &str)>>, &str); 3] = [
        (
            "mpegts-only profile falls back to mpegts",
            Some(vec![PACKAGER_MPEGTS]),
            None,
            PACKAGER_MPEGTS,
        ),
        (
            "engine lists only mpegts",
            None,
            Some(vec![(PROTOCOL_HLS, PACKAGER_MPEGTS)]),
            PACKAGER_MPEGTS,
        ),
        (
            "engine lists both, fmp4 wins",
            None,
            Some(vec![
                (PROTOCOL_HLS, PACKAGER_FMP4),
                (PROTOCOL_HLS, PACKAGER_MPEGTS),
            ]),
            PACKAGER_FMP4,
        ),
    ];
    for (name, packagers, targets, want) in cases {
        let mut profile = test_profile();
        if let Some(packagers) = packagers {
            profile.packagers = packagers.iter().map(|p| p.to_string()).collect();
        }
        let mut caps = transcode_caps();
        if let Some(targets) = targets {
            caps.transcode.as_mut().expect("transcode").targets = targets
                .iter()
                .map(|(protocol, packager)| Target::new(protocol, packager))
                .collect();
        }
        let judge = remux_or_transcode();
        let selection = select(
            &info,
            &caps,
            &profile,
            Preferences::default(),
            QUALITY_720P,
            0,
            &judge,
        )
        .expect(name);
        assert_eq!(selection.target.packager, want, "{name}");
        assert_eq!(selection.target.protocol, PROTOCOL_HLS, "{name}");
    }
}

#[tokio::test]
async fn select_transcode_per_track_reasons() {
    let mut info = test_info(vec![
        track(0, 1, TRACK_VIDEO, "h264", "und"),
        track(1, 1, TRACK_AUDIO, "aac", "eng"),
        track(2, 2, TRACK_AUDIO, "aac", "deu"),
        track(3, 1, TRACK_SUBTITLE, "hdmv_pgs_subtitle", "eng"),
    ]);
    info.tracks[3].subtitle_format = "pgs".to_string();
    let judge = |_info: &MediaInfo, target: &Target| {
        if target.transcode.is_none() {
            return Ok(Verdict {
                ok: true,
                mode: MODE_REMUX.to_string(),
                ..Verdict::default()
            });
        }
        Ok(Verdict {
            ok: true,
            mode: MODE_TRANSCODE.to_string(),
            tracks: vec![
                TrackVerdict {
                    index: 0,
                    served: true,
                    mode: MODE_TRANSCODE.to_string(),
                    ..TrackVerdict::default()
                },
                TrackVerdict {
                    index: 1,
                    served: true,
                    mode: MODE_TRANSCODE.to_string(),
                    ..TrackVerdict::default()
                },
                TrackVerdict {
                    index: 2,
                    served: false,
                    reason: REASON_NOT_SELECTED.to_string(),
                    ..TrackVerdict::default()
                },
                TrackVerdict {
                    index: 3,
                    served: false,
                    reason: REASON_SUBTITLE_IMAGE_BASED.to_string(),
                    ..TrackVerdict::default()
                },
            ],
        })
    };
    let selection = select(
        &info,
        &transcode_caps(),
        &test_profile(),
        Preferences::default(),
        QUALITY_720P,
        0,
        &judge,
    )
    .expect("select");
    assert_eq!(
        selection.unavailable,
        vec![
            UnavailableTrack {
                track_type: "subtitle".to_string(),
                number: 1,
                reason: REASON_SUBTITLE_IMAGE_BASED.to_string(),
            },
            UnavailableTrack {
                track_type: "audio".to_string(),
                number: 2,
                reason: REASON_NOT_SELECTED.to_string(),
            },
        ]
    );
}

/// A probe with one video track, one audio track and one PGS subtitle track,
/// the shape burn-in exists for.
fn burn_info() -> MediaInfo {
    let mut info = test_info(vec![
        track(0, 1, TRACK_VIDEO, "h264", "und"),
        track(1, 1, TRACK_AUDIO, "aac", "eng"),
        track(2, 1, TRACK_SUBTITLE, "hdmv_pgs_subtitle", "eng"),
    ]);
    info.tracks[2].subtitle_format = "pgs".to_string();
    info
}

#[tokio::test]
async fn select_burn_subtitle_forces_transcode() {
    let mut info = burn_info();
    // A text track the preferences would normally pick must not displace the
    // explicitly burned one.
    info.tracks
        .push(track(3, 2, TRACK_SUBTITLE, "subrip", "eng"));
    info.tracks[3].subtitle_format = "srt".to_string();
    let prefs = Preferences {
        subtitle_mode: "on".to_string(),
        subtitle_languages: vec!["eng".to_string()],
        ..Preferences::default()
    };

    let spec = Mutex::new(None);
    let judge = |_info: &MediaInfo, target: &Target| {
        assert!(target.transcode.is_some(), "burn-in tried a remux target");
        assert_eq!(target.subtitle, 0, "the burned track is not selected");
        *spec.lock().expect("spec") = target.transcode.clone();
        Ok(Verdict {
            ok: true,
            mode: MODE_TRANSCODE.to_string(),
            tracks: vec![
                TrackVerdict {
                    index: 0,
                    served: true,
                    mode: MODE_TRANSCODE.to_string(),
                    ..TrackVerdict::default()
                },
                TrackVerdict {
                    index: 1,
                    served: true,
                    mode: MODE_TRANSCODE.to_string(),
                    ..TrackVerdict::default()
                },
                TrackVerdict {
                    index: 2,
                    served: true,
                    mode: MODE_TRANSCODE.to_string(),
                    burn_in: true,
                    ..TrackVerdict::default()
                },
                TrackVerdict {
                    index: 3,
                    served: true,
                    mode: MODE_REMUX.to_string(),
                    ..TrackVerdict::default()
                },
            ],
        })
    };

    let selection = select(
        &info,
        &transcode_caps(),
        &test_profile(),
        prefs,
        QUALITY_ORIGINAL,
        1,
        &judge,
    )
    .expect("select");
    assert_eq!(selection.mode, MODE_TRANSCODE);
    assert_eq!(selection.transcode_reason, TRANSCODE_REASON_BURN_SUBTITLE);
    assert_eq!(selection.subtitle, 1);
    assert_eq!(selection.target.subtitle, 0);
    let got = spec.lock().expect("spec").clone().expect("transcode spec");
    assert_eq!(got.burn_subtitle, 1);
    // Original quality has no preset: vod keeps the source height and bitrate.
    assert_eq!(got.max_height, 0);
    assert_eq!(got.max_bitrate_bps, 0);
    assert!(selection.unavailable.is_empty());
}

#[tokio::test]
async fn select_burn_subtitle_invalid_track() {
    let no_subtitles = test_info(vec![
        track(0, 1, TRACK_VIDEO, "h264", "und"),
        track(1, 1, TRACK_AUDIO, "aac", "eng"),
    ]);
    let cases = [
        ("audio track number", no_subtitles.clone(), 1),
        ("no such subtitle", burn_info(), 2),
        ("negative", burn_info(), -1),
    ];
    for (name, info, burn) in cases {
        let judge = playable();
        let err = select(
            &info,
            &transcode_caps(),
            &test_profile(),
            Preferences::default(),
            QUALITY_ORIGINAL,
            burn,
            &judge,
        )
        .expect_err(name);
        assert!(matches!(err, Error::InvalidSubtitle(_)), "{name}: {err:?}");
    }
}

#[tokio::test]
async fn select_burn_subtitle_refused() {
    let mut info = burn_info();
    // A text track cannot be burned in; vod refuses it in the verdict.
    info.tracks[2].subtitle_format = "srt".to_string();
    info.tracks[2].codec_name = "subrip".to_string();

    let judge = |_info: &MediaInfo, target: &Target| {
        assert!(target.transcode.is_some(), "burn-in tried a remux target");
        Ok(Verdict {
            mode: MODE_TRANSCODE.to_string(),
            tracks: vec![
                TrackVerdict {
                    index: 0,
                    served: true,
                    mode: MODE_TRANSCODE.to_string(),
                    ..TrackVerdict::default()
                },
                TrackVerdict {
                    index: 1,
                    served: true,
                    mode: MODE_TRANSCODE.to_string(),
                    ..TrackVerdict::default()
                },
                TrackVerdict {
                    index: 2,
                    served: false,
                    reason: REASON_BURN_IN_UNSUPPORTED.to_string(),
                    ..TrackVerdict::default()
                },
            ],
            ..Verdict::default()
        })
    };

    let err = select(
        &info,
        &transcode_caps(),
        &test_profile(),
        Preferences::default(),
        QUALITY_ORIGINAL,
        1,
        &judge,
    )
    .expect_err("cannot play");
    let Error::CannotPlay(cannot) = err else {
        panic!("err = {err:?}, want CannotPlay");
    };
    assert_eq!(
        cannot.reasons,
        vec![UnavailableTrack {
            track_type: "subtitle".to_string(),
            number: 1,
            reason: REASON_BURN_IN_UNSUPPORTED.to_string(),
        }]
    );
}

#[tokio::test]
async fn select_burn_subtitle_without_transcode() {
    let judge = playable();
    let err = select(
        &burn_info(),
        &test_caps(),
        &test_profile(),
        Preferences::default(),
        QUALITY_ORIGINAL,
        1,
        &judge,
    )
    .expect_err("cannot play");
    let Error::CannotPlay(cannot) = err else {
        panic!("err = {err:?}, want CannotPlay");
    };
    assert_eq!(
        cannot.reasons,
        vec![UnavailableTrack {
            track_type: "subtitle".to_string(),
            number: 1,
            reason: REASON_TRANSCODE_UNAVAILABLE.to_string(),
        }]
    );
}

#[tokio::test]
async fn select_burn_subtitle_with_preset() {
    let judge = remux_or_transcode();
    let selection = select(
        &burn_info(),
        &transcode_caps(),
        &test_profile(),
        Preferences::default(),
        QUALITY_720P,
        1,
        &judge,
    )
    .expect("select");
    assert_eq!(selection.transcode_reason, TRANSCODE_REASON_BURN_SUBTITLE);
    assert_eq!(
        selection.target.transcode,
        Some(TranscodeSpec {
            video_codec: "h264".to_string(),
            max_height: 720,
            max_bitrate_bps: 4_000_000,
            burn_subtitle: 1,
        })
    );
}

#[tokio::test]
async fn select_cannot_play_with_transcode() {
    let info = test_info(vec![
        track(0, 1, TRACK_VIDEO, "hevc", "und"),
        track(1, 1, TRACK_AUDIO, "aac", "eng"),
    ]);
    let judge = |_info: &MediaInfo, target: &Target| {
        let transcode = target.transcode.is_some();
        let reason = if transcode {
            REASON_HDR_UNSUPPORTED
        } else {
            REASON_CODEC_UNSUPPORTED_FOR_TARGET
        };
        Ok(Verdict {
            tracks: vec![TrackVerdict {
                index: 0,
                served: false,
                reason: reason.to_string(),
                ..TrackVerdict::default()
            }],
            ..Verdict::default()
        })
    };
    let err = select(
        &info,
        &transcode_caps(),
        &test_profile(),
        Preferences::default(),
        QUALITY_720P,
        0,
        &judge,
    )
    .expect_err("cannot play");
    let Error::CannotPlay(cannot) = err else {
        panic!("err = {err:?}, want CannotPlay");
    };
    assert_eq!(cannot.reasons.len(), 1);
    assert_eq!(
        cannot.reasons[0].reason, REASON_CODEC_UNSUPPORTED_FOR_TARGET,
        "the remux reason is kept"
    );
}

#[tokio::test]
async fn select_does_not_mutate_inputs() {
    let mut info = test_info(vec![
        track(0, 1, TRACK_VIDEO, "h264", "und"),
        track(1, 1, TRACK_AUDIO, "aac", "eng"),
        track(2, 1, TRACK_SUBTITLE, "subrip", "eng"),
    ]);
    info.tracks[2].subtitle_format = "srt".to_string();
    let before_info = info.clone();
    let before_profile = test_profile();
    let before_prefs = Preferences {
        audio_languages: vec!["eng".to_string()],
        subtitle_languages: vec!["eng".to_string()],
        subtitle_mode: "on".to_string(),
        subtitle_track: 0,
    };

    let judge = playable();
    select(
        &info,
        &test_caps(),
        &before_profile,
        before_prefs.clone(),
        QUALITY_ORIGINAL,
        0,
        &judge,
    )
    .expect("select");
    assert_eq!(info, before_info, "MediaInfo was mutated");
    let _ = before_profile;
    let _ = secs(0);
    // Preferences is taken by value, so it cannot be mutated in place; the
    // assertion is that the copy still equals the caller's value.
    assert_eq!(
        before_prefs,
        Preferences {
            audio_languages: vec!["eng".to_string()],
            subtitle_languages: vec!["eng".to_string()],
            subtitle_mode: "on".to_string(),
            subtitle_track: 0,
        }
    );
}

#[test]
fn validate() {
    let valid_profile = test_profile();
    let valid_prefs = Preferences {
        subtitle_mode: "forced".to_string(),
        audio_languages: vec!["eng".to_string()],
        ..Preferences::default()
    };

    let bad_profiles: Vec<(&str, ClientProfile)> = vec![
        (
            "no protocols",
            ClientProfile {
                protocols: Vec::new(),
                packagers: vec![PACKAGER_FMP4.to_string()],
                ..ClientProfile::default()
            },
        ),
        (
            "unknown protocol",
            ClientProfile {
                protocols: vec!["rtmp".to_string()],
                ..valid_profile.clone()
            },
        ),
        (
            "unknown packager",
            ClientProfile {
                protocols: valid_profile.protocols.clone(),
                packagers: vec!["ts".to_string()],
                ..ClientProfile::default()
            },
        ),
        (
            "negative width",
            ClientProfile {
                max_width: -1,
                ..valid_profile.clone()
            },
        ),
        (
            "huge height",
            ClientProfile {
                max_height: 100_000,
                ..valid_profile.clone()
            },
        ),
        (
            "empty codec",
            ClientProfile {
                video_codecs: vec![String::new()],
                ..valid_profile.clone()
            },
        ),
    ];
    for (name, profile) in bad_profiles {
        assert!(profile.validate().is_err(), "profile/{name}");
    }
    let bad_prefs: Vec<(&str, Preferences)> = vec![
        (
            "unknown mode",
            Preferences {
                subtitle_mode: "always".to_string(),
                ..Preferences::default()
            },
        ),
        (
            "empty language",
            Preferences {
                audio_languages: vec![" ".to_string()],
                ..Preferences::default()
            },
        ),
        (
            "long language",
            Preferences {
                subtitle_languages: vec![
                    "this-language-code-is-much-too-long-to-be-real".to_string()
                ],
                ..Preferences::default()
            },
        ),
    ];
    for (name, prefs) in bad_prefs {
        assert!(prefs.validate().is_err(), "prefs/{name}");
    }
    assert!(valid_profile.validate().is_ok());
    assert!(valid_prefs.validate().is_ok());
}

#[tokio::test]
async fn select_probe_corpus() {
    // vod's probe corpus, in the vod checkout beside moss (the `vod` path
    // dependency in Cargo.toml).
    let dir = concat!(env!("CARGO_MANIFEST_DIR"), "/../../../vod/testdata/probe");
    let entries = std::fs::read_dir(dir).unwrap_or_else(|e| {
        panic!("no probe corpus at {dir}: {e}; check out vod beside moss (../vod)")
    });
    let mut paths: Vec<std::path::PathBuf> = entries
        .filter_map(|entry| entry.ok().map(|entry| entry.path()))
        .filter(|path| path.extension().and_then(|e| e.to_str()) == Some("json"))
        .collect();
    paths.sort();
    assert!(!paths.is_empty(), "no probe corpus at {dir}");
    for path in paths {
        let data = std::fs::read(&path).expect("read probe");
        let mut info: MediaInfo = serde_json::from_slice(&data)
            .unwrap_or_else(|e| panic!("decode {}: {e}", path.display()));
        // The point is that no canned shape makes selection panic; either a
        // selection or a typed refusal is fine.
        let judge = playable();
        match select(
            &info,
            &test_caps(),
            &test_profile(),
            Preferences {
                subtitle_mode: "on".to_string(),
                ..Preferences::default()
            },
            QUALITY_ORIGINAL,
            0,
            &judge,
        ) {
            Ok(selection) => assert!(
                !selection.target.protocol.is_empty(),
                "{}: selection has no protocol",
                path.display()
            ),
            Err(Error::CannotPlay(_)) => {}
            Err(e) => panic!("{}: {e}", path.display()),
        }
        info.tracks.clear();
    }
}

// --- codec spellings ---------------------------------------------------

struct Probed {
    name: &'static str,
    full: &'static str,
}

const P_AVC: Probed = Probed {
    name: "h264",
    full: "avc1.640028",
};
const P_HEVC: Probed = Probed {
    name: "hevc",
    full: "hvc1.2.4.L153.90",
};
const P_AV1: Probed = Probed {
    name: "av1",
    full: "av01.0.08M.10",
};
const P_VP9: Probed = Probed {
    name: "vp9",
    full: "vp9",
};
const P_AAC: Probed = Probed {
    name: "aac",
    full: "mp4a.40.2",
};
const P_AC3: Probed = Probed {
    name: "ac3",
    full: "ac-3",
};
const P_EAC3: Probed = Probed {
    name: "eac3",
    full: "ec-3",
};
const P_MP3: Probed = Probed {
    name: "mp3",
    full: "mp4a.6b",
};
const P_DTS: Probed = Probed {
    name: "dts",
    full: "dtsc",
};
const P_FLAC: Probed = Probed {
    name: "flac",
    full: "fLaC",
};
const P_OPUS: Probed = Probed {
    name: "opus",
    full: "opus",
};
const P_VORBIS: Probed = Probed {
    name: "vorbis",
    full: "vorbis",
};

/// Each spelling a real client sends for a codec must admit that codec; a
/// spelling of another codec must not.
#[test]
fn codec_allowed_spellings() {
    let cases: Vec<(&Probed, Vec<&str>, Vec<&str>)> = vec![
        (
            &P_AVC,
            vec!["h264", "H264", "avc", "avc1", "avc3", "avc1.640028"],
            vec!["hevc", "av1"],
        ),
        (
            &P_HEVC,
            vec!["hevc", "h265", "H.265", "hvc1", "hev1", "hvc1.2.4.L153.90"],
            vec!["h264", "av1"],
        ),
        (
            &P_AV1,
            vec!["av1", "av01", "av01.0.08M.10"],
            vec!["vp9", "hevc"],
        ),
        (
            &P_VP9,
            vec!["vp9", "vp09", "vp09.00.10.08", "vp09.02.10.10"],
            vec!["vp8", "av1"],
        ),
        (
            &P_AAC,
            vec!["aac", "mp4a.40.2", "mp4a.40", "mp4a"],
            vec!["mp3", "ac3"],
        ),
        (&P_AC3, vec!["ac3", "ac-3", "AC-3"], vec!["eac3", "ec-3"]),
        (
            &P_EAC3,
            vec!["eac3", "ec-3", "ec3", "e-ac-3"],
            vec!["ac3", "ac-3"],
        ),
        (
            &P_MP3,
            vec!["mp3", "mp4a.6B", "mp4a.6b", "mp4a.69"],
            vec!["aac", "mp4a.40.2"],
        ),
        (
            &P_DTS,
            vec!["dts", "dtsc", "dtse", "dtsh", "dtsl", "dca"],
            vec!["ac3", "truehd"],
        ),
        (&P_FLAC, vec!["flac", "fLaC", "FLAC"], vec!["opus", "alac"]),
        (&P_OPUS, vec!["opus", "Opus"], vec!["vorbis", "flac"]),
        (&P_VORBIS, vec!["vorbis", "Vorbis"], vec!["opus"]),
    ];
    for (probed, accept, reject) in cases {
        let track = Track {
            codec_name: probed.name.to_string(),
            codec: probed.full.to_string(),
            ..Track::default()
        };
        for spelling in accept {
            assert!(
                codec_allowed(&track, &[spelling.to_string()]),
                "{} ({}): profile {spelling:?} should admit it",
                probed.name,
                probed.full
            );
        }
        for spelling in reject {
            assert!(
                !codec_allowed(&track, &[spelling.to_string()]),
                "{} ({}): profile {spelling:?} should not admit it",
                probed.name,
                probed.full
            );
        }
    }
}

/// A specific profile or level string is a limit, not a family name.
#[test]
fn codec_allowed_keeps_profile_limits() {
    let hevc = Track {
        codec_name: "hevc".to_string(),
        codec: "hvc1.2.4.L153.90".to_string(),
        ..Track::default()
    };
    assert!(!codec_allowed(&hevc, &["hvc1.1.6.L93.B0".to_string()]));
    let avc = Track {
        codec_name: "h264".to_string(),
        codec: "avc1.640028".to_string(),
        ..Track::default()
    };
    assert!(!codec_allowed(&avc, &["avc1.42e01e".to_string()]));
    assert!(codec_allowed(&avc, &[]));
}

/// The audio-only conversion is offered to a client that lists AAC under any of
/// its spellings, and not to one that lists only another AAC profile.
#[test]
fn codec_list_allows_aac_spellings() {
    for spelling in ["aac", "AAC", "mp4a", "mp4a.40", "mp4a.40.2"] {
        assert!(
            codec_list_allows(&[spelling.to_string()], &[AUDIO_ONLY_CODEC, "mp4a.40.2"]),
            "profile {spelling:?} should admit AAC"
        );
    }
    for spelling in ["mp4a.40.5", "mp3", "mp4a.69", "opus"] {
        assert!(
            !codec_list_allows(&[spelling.to_string()], &[AUDIO_ONLY_CODEC, "mp4a.40.2"]),
            "profile {spelling:?} should not admit AAC"
        );
    }
}

// --- resolution ---------------------------------------------------------

fn sized_info(width: i64, height: i64) -> MediaInfo {
    let mut video = track(0, 1, TRACK_VIDEO, "h264", "und");
    video.video = Some(VideoInfo {
        width,
        height,
        ..VideoInfo::default()
    });
    test_info(vec![video, track(1, 1, TRACK_AUDIO, "aac", "eng")])
}

fn limited(max_width: i64, max_height: i64) -> ClientProfile {
    ClientProfile {
        max_width,
        max_height,
        ..test_profile()
    }
}

#[tokio::test]
async fn select_transcodes_when_larger_than_profile() {
    // (name, width, height, max width, max height, mode, want height)
    let cases = [
        (
            "4K to a 1080p client",
            3840,
            2160,
            1920,
            1080,
            MODE_TRANSCODE,
            1080,
        ),
        (
            "height limit only",
            3840,
            2160,
            0,
            1080,
            MODE_TRANSCODE,
            1080,
        ),
        (
            "width limit only, scope picture",
            4096,
            1716,
            1920,
            0,
            MODE_TRANSCODE,
            804,
        ),
        (
            "both limits, width is the tighter",
            3840,
            2160,
            1280,
            1080,
            MODE_TRANSCODE,
            720,
        ),
        (
            "exactly the limit stays a remux",
            1920,
            1080,
            1920,
            1080,
            MODE_REMUX,
            0,
        ),
        ("no limit stays a remux", 3840, 2160, 0, 0, MODE_REMUX, 0),
        (
            "unknown size stays a remux",
            0,
            0,
            1920,
            1080,
            MODE_REMUX,
            0,
        ),
    ];
    for (name, width, height, max_width, max_height, want_mode, want_height) in cases {
        let mut info = sized_info(width, height);
        if width == 0 {
            info.tracks[0].video = None;
        }
        let judge = remux_or_transcode();
        let selection = select(
            &info,
            &transcode_caps(),
            &limited(max_width, max_height),
            Preferences::default(),
            QUALITY_ORIGINAL,
            0,
            &judge,
        )
        .expect(name);
        assert_eq!(selection.mode, want_mode, "{name}");
        if want_mode == MODE_REMUX {
            continue;
        }
        assert_eq!(
            selection.transcode_reason, TRANSCODE_REASON_RESOLUTION,
            "{name}"
        );
        assert_eq!(
            selection.target.transcode.map(|spec| spec.max_height),
            Some(want_height),
            "{name}"
        );
    }
}

#[tokio::test]
async fn select_refuses_oversize_without_transcode() {
    let judge = playable();
    let err = select(
        &sized_info(3840, 2160),
        &test_caps(),
        &limited(1920, 1080),
        Preferences::default(),
        QUALITY_ORIGINAL,
        0,
        &judge,
    )
    .expect_err("cannot play");
    let Error::CannotPlay(cannot) = err else {
        panic!("err = {err:?}, want CannotPlay");
    };
    for want in ["3840x2160", "1920x1080", "transcoding is turned off"] {
        assert!(
            cannot.message.contains(want),
            "message {:?}",
            cannot.message
        );
    }
    assert!(!cannot.message.contains("codec"), "{}", cannot.message);
}

#[tokio::test]
async fn select_resolution_reason_yields_to_codec() {
    let mut info = sized_info(3840, 2160);
    info.tracks[0].codec_name = "hevc".to_string();
    let mut profile = limited(1920, 1080);
    profile.video_codecs = vec!["h264".to_string()];
    let judge = remux_or_transcode();
    let selection = select(
        &info,
        &transcode_caps(),
        &profile,
        Preferences::default(),
        QUALITY_ORIGINAL,
        0,
        &judge,
    )
    .expect("select");
    assert_eq!(
        selection.transcode_reason,
        TRANSCODE_REASON_CODEC_UNSUPPORTED
    );
}

// --- defaults -----------------------------------------------------------

/// Has English and German audio (German is the container default) and English
/// and Japanese text subtitles.
fn defaults_info() -> MediaInfo {
    let mut info = test_info(vec![
        track(0, 1, TRACK_VIDEO, "h264", "und"),
        track(1, 1, TRACK_AUDIO, "aac", "eng"),
        track(2, 2, TRACK_AUDIO, "aac", "deu"),
        track(3, 1, TRACK_SUBTITLE, "subrip", "eng"),
        track(4, 2, TRACK_SUBTITLE, "subrip", "jpn"),
    ]);
    info.tracks[2].default = true;
    info.tracks[3].subtitle_format = "srt".to_string();
    info.tracks[4].subtitle_format = "srt".to_string();
    info
}

fn select_with_defaults_ok(info: &MediaInfo, prefs: Preferences, defaults: &Defaults) -> Selection {
    let judge = playable();
    select_with_defaults(
        info,
        &test_caps(),
        &test_profile(),
        prefs,
        QUALITY_ORIGINAL,
        0,
        &judge,
        defaults,
    )
    .expect("select")
}

#[tokio::test]
async fn defaults_audio() {
    let info = defaults_info();
    let cases: Vec<(&str, Preferences, Defaults, i64)> = vec![
        (
            "built-in takes the default track",
            Preferences::default(),
            Defaults::default(),
            2,
        ),
        (
            "default language used when request names none",
            Preferences::default(),
            Defaults {
                audio_language: "eng".to_string(),
                ..Defaults::default()
            },
            1,
        ),
        (
            "request language wins",
            Preferences {
                audio_languages: vec!["deu".to_string()],
                ..Preferences::default()
            },
            Defaults {
                audio_language: "eng".to_string(),
                ..Defaults::default()
            },
            2,
        ),
        (
            "none means no language",
            Preferences::default(),
            Defaults {
                audio_language: "none".to_string(),
                ..Defaults::default()
            },
            2,
        ),
        (
            "no default track takes the first",
            Preferences::default(),
            Defaults {
                audio_no_default_track: true,
                ..Defaults::default()
            },
            1,
        ),
        (
            "no default track still matches a language",
            Preferences::default(),
            Defaults {
                audio_no_default_track: true,
                audio_language: "deu".to_string(),
                ..Defaults::default()
            },
            2,
        ),
    ];
    for (name, prefs, defaults, want) in cases {
        let selection = select_with_defaults_ok(&info, prefs, &defaults);
        assert_eq!(selection.audio, want, "{name}");
    }
}

#[tokio::test]
async fn defaults_subtitles() {
    let info = defaults_info();
    // English audio: foreign_only shows the Japanese subtitle, and nothing when
    // the audio is itself Japanese.
    let mut jpn_audio = test_info(vec![
        track(0, 1, TRACK_VIDEO, "h264", "und"),
        track(1, 1, TRACK_AUDIO, "aac", "eng"),
        track(2, 2, TRACK_AUDIO, "aac", "jpn"),
        track(3, 1, TRACK_SUBTITLE, "subrip", "eng"),
        track(4, 2, TRACK_SUBTITLE, "subrip", "jpn"),
    ]);
    jpn_audio.tracks[2].default = true;
    jpn_audio.tracks[3].subtitle_format = "srt".to_string();
    jpn_audio.tracks[4].subtitle_format = "srt".to_string();
    jpn_audio.tracks[4].forced = true;

    let cases: Vec<(&str, MediaInfo, Preferences, Defaults, i64)> = vec![
        (
            "built-in is off",
            info.clone(),
            Preferences::default(),
            Defaults::default(),
            0,
        ),
        (
            "always with language",
            info.clone(),
            Preferences::default(),
            Defaults {
                subtitle_mode: "always".to_string(),
                subtitle_language: "jpn".to_string(),
                ..Defaults::default()
            },
            2,
        ),
        (
            "always with no language takes any",
            info.clone(),
            Preferences::default(),
            Defaults {
                subtitle_mode: "always".to_string(),
                subtitle_language: "none".to_string(),
                ..Defaults::default()
            },
            1,
        ),
        (
            "request mode wins over default",
            info.clone(),
            Preferences {
                subtitle_mode: "off".to_string(),
                ..Preferences::default()
            },
            Defaults {
                subtitle_mode: "always".to_string(),
                subtitle_language: "jpn".to_string(),
                ..Defaults::default()
            },
            0,
        ),
        (
            "request languages win over default language",
            info.clone(),
            Preferences {
                subtitle_languages: vec!["eng".to_string()],
                ..Preferences::default()
            },
            Defaults {
                subtitle_mode: "always".to_string(),
                subtitle_language: "jpn".to_string(),
                ..Defaults::default()
            },
            1,
        ),
        (
            "foreign_only shows when audio is not the subtitle language",
            info.clone(),
            Preferences::default(),
            Defaults {
                subtitle_mode: "foreign_only".to_string(),
                subtitle_language: "jpn".to_string(),
                ..Defaults::default()
            },
            2,
        ),
        (
            "foreign_only stays off when audio is the subtitle language",
            jpn_audio.clone(),
            Preferences::default(),
            Defaults {
                subtitle_mode: "foreign_only".to_string(),
                subtitle_language: "jpn".to_string(),
                ..Defaults::default()
            },
            0,
        ),
        (
            "foreign_only without a language stays off",
            info.clone(),
            Preferences::default(),
            Defaults {
                subtitle_mode: "foreign_only".to_string(),
                ..Defaults::default()
            },
            0,
        ),
        (
            "forced_only shows forced subtitles in the audio language",
            jpn_audio.clone(),
            Preferences::default(),
            Defaults {
                subtitle_mode: "forced_only".to_string(),
                ..Defaults::default()
            },
            2,
        ),
    ];
    for (name, media, prefs, defaults, want) in cases {
        let selection = select_with_defaults_ok(&media, prefs, &defaults);
        assert_eq!(selection.subtitle, want, "{name}");
    }
}

// --- profile exclusion --------------------------------------------------

/// A remux the engine would serve is not enough when the client's profile does
/// not list the codec: kow sends h264 and aac only, so HEVC or Opus must be
/// transcoded.
#[tokio::test]
async fn select_transcodes_when_track_outside_profile() {
    let mut profile = test_profile();
    profile.video_codecs = vec!["h264".to_string()];
    profile.audio_codecs = vec!["aac".to_string()];

    for (name, video, audio, caps, want) in [
        (
            "hevc video",
            "hevc",
            "aac",
            transcode_caps(),
            MODE_TRANSCODE,
        ),
        (
            "opus audio",
            "h264",
            "opus",
            transcode_caps(),
            MODE_TRANSCODE,
        ),
        ("both fit", "h264", "aac", transcode_caps(), MODE_REMUX),
    ] {
        let info = test_info(vec![
            track(0, 1, TRACK_VIDEO, video, "und"),
            track(1, 1, TRACK_AUDIO, audio, "eng"),
        ]);
        let judge = remux_or_transcode();
        let selection = select(
            &info,
            &caps,
            &profile,
            Preferences::default(),
            QUALITY_ORIGINAL,
            0,
            &judge,
        )
        .expect(name);
        assert_eq!(selection.mode, want, "{name}");
        if want == MODE_TRANSCODE {
            assert_eq!(
                selection.transcode_reason, TRANSCODE_REASON_CODEC_UNSUPPORTED,
                "{name}"
            );
        }
    }
}

/// An excluded video with no transcode available is refused, not remuxed.
#[tokio::test]
async fn select_refuses_excluded_video_without_transcode() {
    let mut profile = test_profile();
    profile.video_codecs = vec!["h264".to_string()];
    profile.audio_codecs = vec!["aac".to_string()];
    let info = test_info(vec![
        track(0, 1, TRACK_VIDEO, "hevc", "und"),
        track(1, 1, TRACK_AUDIO, "aac", "eng"),
    ]);
    let judge = remux_or_transcode();
    let err = select(
        &info,
        &test_caps(),
        &profile,
        Preferences::default(),
        QUALITY_ORIGINAL,
        0,
        &judge,
    )
    .expect_err("cannot play");
    let Error::CannotPlay(cannot) = err else {
        panic!("err = {err:?}, want CannotPlay");
    };
    assert_eq!(
        cannot.message,
        "This file's video hevc codec isn't supported by this client, and transcoding is turned off on the server."
    );
}

/// The triggering file of vod's B7 follow-up: HEVC with E-AC-3 5.1.
fn eac3_info() -> MediaInfo {
    let mut audio = track(1, 1, TRACK_AUDIO, "eac3", "eng");
    audio.audio = Some(AudioInfo {
        channels: 6,
        ..AudioInfo::default()
    });
    test_info(vec![track(0, 1, TRACK_VIDEO, "hevc", "und"), audio])
}

/// A client that decodes HEVC but excludes E-AC-3.
fn chromium_profile() -> ClientProfile {
    let mut profile = test_profile();
    profile.protocols = vec![PROTOCOL_HLS.to_string()];
    profile.packagers = vec![PACKAGER_FMP4.to_string()];
    profile.audio_codecs = vec!["aac".to_string(), "opus".to_string()];
    profile
}

fn audio_only_caps() -> Capabilities {
    let mut caps = transcode_caps();
    caps.transcode.as_mut().expect("transcode").audio_only = vec!["aac".to_string()];
    caps
}

/// Answers as vod does: the E-AC-3 remux is accepted, the full video transcode
/// is refused (the HDR case), and an audio-only target is served.
fn vod_like(
    video: bool,
    audio_only: bool,
) -> impl Fn(&MediaInfo, &Target) -> moss_vodengine::Result<Verdict> {
    move |_info, target| {
        let audio_only_target = target.audio_transcode.is_some();
        let video_target = target.transcode.is_some();
        if audio_only_target {
            if !audio_only {
                return Ok(Verdict {
                    tracks: vec![TrackVerdict {
                        index: 1,
                        reason: REASON_TRANSCODE_UNAVAILABLE.to_string(),
                        ..TrackVerdict::default()
                    }],
                    ..Verdict::default()
                });
            }
            return Ok(Verdict {
                ok: true,
                mode: MODE_TRANSCODE.to_string(),
                ..Verdict::default()
            });
        }
        if video_target {
            if !video {
                return Ok(Verdict {
                    tracks: vec![TrackVerdict {
                        index: 0,
                        reason: REASON_HDR_UNSUPPORTED.to_string(),
                        ..TrackVerdict::default()
                    }],
                    ..Verdict::default()
                });
            }
            return Ok(Verdict {
                ok: true,
                mode: MODE_TRANSCODE.to_string(),
                ..Verdict::default()
            });
        }
        Ok(Verdict {
            ok: true,
            mode: MODE_REMUX.to_string(),
            ..Verdict::default()
        })
    }
}

/// A client that excludes E-AC-3 gets the audio converted to AAC with the video
/// left as a remux, and the full video transcode is not asked for.
#[tokio::test]
async fn select_audio_only_for_excluded_audio() {
    let judge = vod_like(false, true);
    let selection = select(
        &eac3_info(),
        &audio_only_caps(),
        &chromium_profile(),
        Preferences::default(),
        QUALITY_ORIGINAL,
        0,
        &judge,
    )
    .expect("select");
    assert_eq!(selection.mode, MODE_TRANSCODE);
    assert_eq!(
        selection.transcode_reason,
        TRANSCODE_REASON_CODEC_UNSUPPORTED
    );
    assert!(
        selection.target.transcode.is_none(),
        "full transcode requested"
    );
    assert_eq!(
        selection.target.audio_transcode,
        Some(moss_vodengine::AudioTranscodeSpec {
            codec: "aac".to_string(),
            channels: 6,
            bitrate_bps: 384_000,
        })
    );
    assert_eq!(selection.target.protocol, PROTOCOL_HLS);
    assert_eq!(selection.target.packager, PACKAGER_FMP4);
}

/// A refused or unavailable conversion is cannot_play: the E-AC-3 remux the
/// client excluded is never returned in its place, whichever part was refused.
#[tokio::test]
async fn select_excluded_audio_never_falls_back_to_remux() {
    #[allow(clippy::type_complexity)]
    let cases: Vec<(
        &str,
        Capabilities,
        fn() -> Box<dyn Fn(&MediaInfo, &Target) -> moss_vodengine::Result<Verdict> + Send + Sync>,
        &str,
    )> = vec![
        (
            "audio-only refused, video transcode refused",
            audio_only_caps(),
            || Box::new(vod_like(false, false)),
            REASON_HDR_UNSUPPORTED,
        ),
        (
            "engine lists no audio-only",
            transcode_caps(),
            || Box::new(vod_like(false, true)),
            REASON_HDR_UNSUPPORTED,
        ),
        (
            "transcoding off",
            test_caps(),
            || Box::new(vod_like(true, true)),
            "transcode_unavailable",
        ),
    ];
    for (name, caps, judge_factory, want_reason) in cases {
        let judge = judge_factory();
        let err = select(
            &eac3_info(),
            &caps,
            &chromium_profile(),
            Preferences::default(),
            QUALITY_ORIGINAL,
            0,
            &judge,
        )
        .expect_err(name);
        let Error::CannotPlay(cannot) = err else {
            panic!("{name}: err = {err:?}, want CannotPlay");
        };
        assert!(!cannot.reasons.is_empty(), "{name}: no per-track reasons");
        assert_eq!(cannot.reasons[0].reason, want_reason, "{name}");
    }
}

/// An HDR refusal names the video, not the audio codec the client also lacks.
#[tokio::test]
async fn select_hdr_refusal_message_names_the_video() {
    let judge = vod_like(false, false);
    let err = select(
        &eac3_info(),
        &audio_only_caps(),
        &chromium_profile(),
        Preferences::default(),
        QUALITY_ORIGINAL,
        0,
        &judge,
    )
    .expect_err("cannot play");
    let Error::CannotPlay(cannot) = err else {
        panic!("err = {err:?}, want CannotPlay");
    };
    assert_eq!(
        cannot.message,
        "This file's video is HDR, and the server can't tone-map it to SDR for this client."
    );
}

/// A client that lists E-AC-3 keeps the remux, and with the video excluded too
/// the full transcode (which converts the audio) is still preferred.
#[tokio::test]
async fn select_eac3_clients_and_full_transcode() {
    let mut safari = chromium_profile();
    safari.audio_codecs = vec!["aac".to_string(), "ac3".to_string(), "eac3".to_string()];
    let judge = vod_like(true, true);
    let selection = select(
        &eac3_info(),
        &audio_only_caps(),
        &safari,
        Preferences::default(),
        QUALITY_ORIGINAL,
        0,
        &judge,
    )
    .expect("select");
    assert_eq!(selection.mode, MODE_REMUX);
    assert!(selection.target.audio_transcode.is_none());

    let mut h264_only = chromium_profile();
    h264_only.video_codecs = vec!["h264".to_string()];
    let selection = select(
        &eac3_info(),
        &audio_only_caps(),
        &h264_only,
        Preferences::default(),
        QUALITY_ORIGINAL,
        0,
        &judge,
    )
    .expect("select");
    assert!(
        selection.target.transcode.is_some(),
        "want the full transcode"
    );
    assert!(selection.target.audio_transcode.is_none());
}
