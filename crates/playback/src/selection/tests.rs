//! The track and target selection tests, ported from
//! `internal/playback/selection/*_test.go`.

use super::*;
use moss_vodengine::{AudioInfo, CapabilityEntry, TrackVerdict, VideoInfo, REASON_HDR_UNSUPPORTED};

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
