//! Ports of location_test.go: Location is a pure string builder, and the URL it
//! builds must answer 200 exactly when CanServe says the Target is OK.
use super::capability::{can_serve, pick_track, selected_indexes};
use super::location::{location, path_escape, subtitle_location, SUBTITLE_SEGMENT_INDEX};
use super::types::*;
use crate::verr;

fn hls_fmp4() -> Target {
    Target::new(PROTOCOL_HLS, PACKAGER_FMP4)
}
fn hls_ts() -> Target {
    Target::new(PROTOCOL_HLS, PACKAGER_MPEGTS)
}
fn dash_fmp4() -> Target {
    Target::new(PROTOCOL_DASH, PACKAGER_FMP4)
}
fn dash_webm() -> Target {
    Target::new(PROTOCOL_DASH, PACKAGER_WEBM)
}

#[test]
fn location_builds_relative_manifest_paths() {
    struct Case {
        name: &'static str,
        id: &'static str,
        target: Target,
        want: &'static str,
    }
    let sel = |video, audio, subtitle, only: bool| Target {
        video,
        audio,
        subtitle,
        only_selected: only,
        ..hls_fmp4()
    };
    let cases = [
        Case {
            name: "hls fmp4",
            id: "9f3a",
            target: hls_fmp4(),
            want: "hlsfmp4/9f3a/master.m3u8",
        },
        Case {
            name: "hls mpegts",
            id: "9f3a",
            target: hls_ts(),
            want: "hls/9f3a/master.m3u8",
        },
        Case {
            name: "dash fmp4",
            id: "9f3a",
            target: dash_fmp4(),
            want: "dash/9f3a/manifest.mpd",
        },
        Case {
            name: "dash webm",
            id: "9f3a",
            target: dash_webm(),
            want: "dash/9f3a/manifest.mpd",
        },
        Case {
            name: "only selected video and audio",
            id: "9f3a",
            target: sel(1, 2, 0, true),
            want: "hlsfmp4/9f3a/master-v1-a2.m3u8",
        },
        Case {
            name: "only selected audio (video zero omits the token)",
            id: "9f3a",
            target: sel(0, 2, 0, true),
            want: "hlsfmp4/9f3a/master-a2.m3u8",
        },
        Case {
            name: "only selected video (audio zero omits the token)",
            id: "9f3a",
            target: sel(1, 0, 0, true),
            want: "hlsfmp4/9f3a/master-v1.m3u8",
        },
        Case {
            name: "only selected, all zero",
            id: "9f3a",
            target: Target {
                only_selected: true,
                ..dash_fmp4()
            },
            want: "dash/9f3a/manifest.mpd",
        },
        Case {
            name: "default audio token",
            id: "9f3a",
            target: Target {
                audio: 2,
                ..hls_fmp4()
            },
            want: "hlsfmp4/9f3a/master-da2.m3u8",
        },
        Case {
            name: "default audio with video",
            id: "9f3a",
            target: Target {
                video: 1,
                audio: 2,
                ..hls_fmp4()
            },
            want: "hlsfmp4/9f3a/master-v1-da2.m3u8",
        },
        Case {
            name: "dash default audio",
            id: "9f3a",
            target: Target {
                audio: 2,
                ..dash_fmp4()
            },
            want: "dash/9f3a/manifest-da2.mpd",
        },
        Case {
            name: "only selected subtitle",
            id: "9f3a",
            target: sel(1, 2, 3, true),
            want: "hlsfmp4/9f3a/master-v1-a2-t3.m3u8",
        },
        Case {
            name: "only selected subtitle without a/v",
            id: "9f3a",
            target: sel(0, 0, 2, true),
            want: "hlsfmp4/9f3a/master-t2.m3u8",
        },
        Case {
            name: "default subtitle token",
            id: "9f3a",
            target: Target {
                subtitle: 2,
                ..hls_fmp4()
            },
            want: "hlsfmp4/9f3a/master-dt2.m3u8",
        },
        Case {
            name: "default subtitle with video",
            id: "9f3a",
            target: Target {
                video: 1,
                subtitle: 2,
                ..hls_fmp4()
            },
            want: "hlsfmp4/9f3a/master-v1-dt2.m3u8",
        },
        Case {
            name: "dash default subtitle",
            id: "9f3a",
            target: Target {
                subtitle: 2,
                ..dash_fmp4()
            },
            want: "dash/9f3a/manifest-dt2.mpd",
        },
        Case {
            name: "dash only selected subtitle",
            id: "9f3a",
            target: Target {
                subtitle: 2,
                only_selected: true,
                ..dash_fmp4()
            },
            want: "dash/9f3a/manifest-t2.mpd",
        },
        Case {
            name: "escaped id",
            id: "a/b c",
            target: hls_fmp4(),
            want: "hlsfmp4/a%2Fb%20c/master.m3u8",
        },
    ];
    for case in cases {
        let got = location(case.id, &case.target)
            .unwrap_or_else(|error| panic!("{}: Location: {error}", case.name));
        assert_eq!(got, case.want, "{}", case.name);
        assert!(
            !got.starts_with('/'),
            "{}: Location must be relative",
            case.name
        );
    }
}

#[test]
fn path_escape_matches_go() {
    for (input, want) in [
        ("9f3a", "9f3a"),
        ("a/b c", "a%2Fb%20c"),
        ("a:b@c$d&e+f=g", "a:b@c$d&e+f=g"),
        ("a;b,c", "a%3Bb%2Cc"),
        ("a!b(c)*d", "a%21b%28c%29%2Ad"),
        ("é", "%C3%A9"),
    ] {
        assert_eq!(path_escape(input), want, "{input}");
    }
}

#[test]
fn location_errors() {
    let valid = hls_fmp4();
    for (name, target) in [
        (
            "hls webm has no muxer",
            Target::new(PROTOCOL_HLS, PACKAGER_WEBM),
        ),
        (
            "dash mpegts has no muxer",
            Target::new(PROTOCOL_DASH, PACKAGER_MPEGTS),
        ),
        ("unknown protocol", Target::new("auto", PACKAGER_FMP4)),
    ] {
        let error = location("id", &target).unwrap_err();
        assert!(
            error.is(&verr::ERR_UNSUPPORTED_FORMAT),
            "{name}: Location error = {error}, want ErrUnsupportedFormat"
        );
    }
    for (name, target) in [
        (
            "negative video",
            Target {
                video: -1,
                ..valid.clone()
            },
        ),
        (
            "negative audio",
            Target {
                audio: -1,
                ..valid.clone()
            },
        ),
        (
            "negative subtitle",
            Target {
                subtitle: -1,
                ..valid.clone()
            },
        ),
    ] {
        let error = location("id", &target).unwrap_err();
        assert!(!error.is(&verr::ERR_UNSUPPORTED_FORMAT), "{name}: {error}");
        assert!(
            error.to_string().contains("negative"),
            "{name}: error does not mention the negative number: {error}"
        );
    }
    // Subtitle zero is simply "none".
    location(
        "id",
        &Target {
            subtitle: 0,
            ..hls_fmp4()
        },
    )
    .unwrap();
}

#[test]
fn location_transcode() {
    let ts = |video, audio, only, spec: TranscodeSpec| Target {
        protocol: PROTOCOL_HLS.into(),
        packager: PACKAGER_MPEGTS.into(),
        video,
        audio,
        subtitle: 0,
        only_selected: only,
        transcode: Some(spec),
        ..Default::default()
    };
    for (name, target, want) in [
        (
            "master v1 a2 720p 3 Mbps",
            ts(
                1,
                2,
                true,
                TranscodeSpec {
                    video_codec: "h264".into(),
                    max_height: 720,
                    max_bitrate_bps: 3_000_000,
                    ..Default::default()
                },
            ),
            "hls/9f3a/master-v1-a2-qh720r3000.m3u8",
        ),
        (
            "master v1 a2 720p 3 Mbps on hls+fmp4",
            Target {
                video: 1,
                audio: 2,
                only_selected: true,
                transcode: Some(TranscodeSpec {
                    video_codec: "h264".into(),
                    max_height: 720,
                    max_bitrate_bps: 3_000_000,
                    ..Default::default()
                }),
                ..hls_fmp4()
            },
            "hlsfmp4/9f3a/master-v1-a2-qh720r3000.m3u8",
        ),
        (
            "master v1 a2 720p 3 Mbps, not only selected: still -a2",
            ts(
                1,
                2,
                false,
                TranscodeSpec {
                    video_codec: "h264".into(),
                    max_height: 720,
                    max_bitrate_bps: 3_000_000,
                    ..Default::default()
                },
            ),
            "hls/9f3a/master-v1-a2-qh720r3000.m3u8",
        ),
        (
            "master v1 burn PGS 1 no audio",
            ts(
                1,
                0,
                true,
                TranscodeSpec {
                    video_codec: "h264".into(),
                    max_height: 1080,
                    burn_subtitle: 1,
                    ..Default::default()
                },
            ),
            "hls/9f3a/master-v1-qh1080r0b1.m3u8",
        ),
        (
            "master v1 a2 t3 rendition selection (WebVTT subtitle)",
            Target {
                video: 1,
                audio: 2,
                subtitle: 3,
                only_selected: true,
                transcode: Some(TranscodeSpec {
                    video_codec: "h264".into(),
                    max_height: 720,
                    max_bitrate_bps: 3_000_000,
                    ..Default::default()
                }),
                ..hls_ts()
            },
            "hls/9f3a/master-v1-a2-t3-qh720r3000.m3u8",
        ),
        (
            "default bitrate and no height cap is r0",
            ts(
                1,
                1,
                true,
                TranscodeSpec {
                    video_codec: "h264".into(),
                    ..Default::default()
                },
            ),
            "hls/9f3a/master-v1-a1-qh0r0.m3u8",
        ),
    ] {
        let got = location("9f3a", &target).unwrap();
        assert_eq!(got, want, "{name}");
    }
}

#[test]
fn location_transcode_tokens() {
    for (spec, want) in [
        (
            TranscodeSpec {
                video_codec: "h264".into(),
                max_height: 720,
                max_bitrate_bps: 3_000_000,
                ..Default::default()
            },
            "qh720r3000",
        ),
        (
            TranscodeSpec {
                video_codec: "h264".into(),
                max_height: 1080,
                burn_subtitle: 1,
                ..Default::default()
            },
            "qh1080r0b1",
        ),
    ] {
        assert_eq!(spec.to_spec().token(), want);
    }
}

#[test]
fn location_transcode_errors() {
    let ok = TranscodeSpec {
        video_codec: "h264".into(),
        max_height: 720,
        ..Default::default()
    };
    for (name, target, want_format) in [
        (
            "dash+fmp4 has no -q",
            Target {
                video: 1,
                transcode: Some(ok.clone()),
                ..dash_fmp4()
            },
            true,
        ),
        (
            "dash+webm has no -q",
            Target {
                video: 1,
                transcode: Some(ok.clone()),
                ..dash_webm()
            },
            true,
        ),
        (
            "video 0 is an error",
            Target {
                transcode: Some(ok.clone()),
                ..hls_ts()
            },
            false,
        ),
        (
            "odd max height",
            Target {
                video: 1,
                transcode: Some(TranscodeSpec {
                    video_codec: "h264".into(),
                    max_height: 721,
                    ..Default::default()
                }),
                ..hls_ts()
            },
            false,
        ),
        (
            "bitrate not a multiple of 1000",
            Target {
                video: 1,
                transcode: Some(TranscodeSpec {
                    video_codec: "h264".into(),
                    max_bitrate_bps: 3_000_500,
                    ..Default::default()
                }),
                ..hls_ts()
            },
            false,
        ),
        (
            "unknown video codec",
            Target {
                video: 1,
                transcode: Some(TranscodeSpec {
                    video_codec: "hevc".into(),
                    ..Default::default()
                }),
                ..hls_ts()
            },
            false,
        ),
    ] {
        let error = location("9f3a", &target).unwrap_err();
        if want_format {
            assert!(
                error.is(&verr::ERR_UNSUPPORTED_FORMAT),
                "{name}: error = {error}"
            );
        }
    }
}

/// audioTrackNumbers returns the per-type Numbers of the audio tracks, in order.
fn audio_track_numbers(info: &MediaInfo) -> Vec<i64> {
    info.tracks
        .iter()
        .filter(|t| t.track_type == TRACK_AUDIO)
        .map(|t| t.number)
        .collect()
}

fn subtitle_track_numbers(info: &MediaInfo) -> Vec<i64> {
    info.tracks
        .iter()
        .filter(|t| t.track_type == TRACK_SUBTITLE)
        .map(|t| t.number)
        .collect()
}

fn first_track_number(info: &MediaInfo, typ: &str) -> i64 {
    info.tracks
        .iter()
        .find(|t| t.track_type == typ)
        .map_or(0, |t| t.number)
}

/// Known G-gap cells shared by the capability and location conformance tests.
fn conformance_gaps() -> Vec<(&'static str, &'static str)> {
    vec![
        ("avc_flac.mkv|hls|mpegts", "G4"),
        ("hevc_aac.mp4|hls|mpegts", "G4"),
        ("subs_en.vtt|dash|fmp4", "G8"),
        ("subs_en.vtt|dash|webm", "G8"),
        ("vp9_opus.mkv|dash|fmp4", "G11"),
        ("vp9_opus.mp4|dash|fmp4", "G11"),
        ("avc_aac.mkv|dash|webm", "G11"),
        ("avc_aac.mp4|dash|webm", "G11"),
        ("avc_aac_2audio.mp4|dash|webm", "G11"),
        ("avc_aac_movtext.mp4|dash|webm", "G11"),
        ("avc_aac_allkey.mp4|dash|webm", "G11"),
        ("avc_aac_faststart.mp4|dash|webm", "G11"),
        ("avc_aac_negcts.mp4|dash|webm", "G11"),
        ("avc_aac_nocues.mkv|dash|webm", "G11"),
        ("avc_aac_subs.mkv|dash|webm", "G11"),
        ("avc_aac_vfr.mp4|dash|webm", "G11"),
        ("avc_ac3.mp4|dash|webm", "G11"),
        ("avc_flac.mkv|dash|webm", "G11"),
        ("bunny_qt.mov|dash|webm", "G11"),
        ("hevc_aac.mp4|dash|webm", "G11"),
        ("tiny_3s.mp4|dash|webm", "G11"),
    ]
}

fn conformance_files() -> Vec<&'static str> {
    vec![
        "avc_aac.mkv",
        "avc_aac.mp4",
        "avc_aac_2audio.mp4",
        "avc_aac_allkey.mp4",
        "avc_aac_faststart.mp4",
        "avc_aac_movtext.mp4",
        "avc_aac_negcts.mp4",
        "avc_aac_nocues.mkv",
        "avc_aac_subs.mkv",
        "avc_aac_vfr.mp4",
        "avc_ac3.mp4",
        "avc_flac.mkv",
        "bunny_qt.mov",
        "hevc_aac.mp4",
        "subs_en.vtt",
        "tiny_3s.mp4",
        "vp9_opus.mp4",
        "vp9_opus.mkv",
    ]
}

fn conformance_targets() -> [Target; 4] {
    [hls_fmp4(), hls_ts(), dash_fmp4(), dash_webm()]
}

fn cell_name(id: &str, target: &Target) -> String {
    format!("{id}|{}|{}", target.protocol, target.packager)
}

/// Fetches a URL through the in-process handler.
fn fetch(engine: &std::sync::Arc<super::engine::Engine>, url: &str) -> (u16, Vec<u8>) {
    let path = url.strip_prefix("http://vod.test").unwrap_or(url);
    let request = crate::httpx::Request {
        method: "GET".into(),
        path: path.into(),
        ..Default::default()
    };
    let response = engine.handle_request(&request);
    (response.status, response.body)
}

struct Probe {
    info: Option<MediaInfo>,
}

fn corpus_engine() -> Option<(std::sync::Arc<super::engine::Engine>, String)> {
    let corpus = std::env::var_os("VOD_TEST_CORPUS")?;
    let root = corpus.to_string_lossy().into_owned();
    let engine = super::engine::new(super::engine::Options {
        root: root.clone(),
        segment_duration_ms: 4000,
        ..Default::default()
    })
    .unwrap();
    Some((std::sync::Arc::new(engine), root))
}

fn probe_info(engine: &super::engine::Engine, name: &str) -> Option<MediaInfo> {
    engine
        .probe(&crate::context::Context::background(), name)
        .ok()
}

#[test]
fn location_conformance() {
    let Some((engine, root)) = corpus_engine() else {
        return;
    };
    let gaps: std::collections::HashMap<_, _> = conformance_gaps().into_iter().collect();
    let mut gap_seen = std::collections::HashSet::new();
    let mut gap_tested = std::collections::HashSet::new();
    for name in conformance_files() {
        if !std::path::Path::new(&root).join(name).exists() {
            continue;
        }
        let Some(info) = probe_info(&engine, name) else {
            continue;
        };
        let audio = audio_track_numbers(&info);
        let subs = subtitle_track_numbers(&info);
        for target in conformance_targets() {
            let cell = cell_name(name, &target);
            let known = gaps.get(cell.as_str()).copied();
            if known.is_some() {
                gap_tested.insert(cell.clone());
            }
            for only in [true, false] {
                for a in 0..=audio.len() {
                    let tgt = Target {
                        audio: a as i64,
                        only_selected: only,
                        ..target.clone()
                    };
                    let verdict = can_serve(&info, &tgt)
                        .unwrap_or_else(|e| panic!("{cell}: CanServe(audio={a} only={only}): {e}"));
                    let loc = location(name, &tgt)
                        .unwrap_or_else(|e| panic!("{cell}: Location(audio={a} only={only}): {e}"));
                    let (status, _) = fetch(&engine, &format!("http://vod.test/{loc}"));
                    let served = status == 200;
                    if served == verdict.ok {
                        continue;
                    }
                    if known.is_some() {
                        gap_seen.insert(cell.clone());
                        continue;
                    }
                    panic!(
                        "{cell}: DISAGREEMENT with audio={a} only={only}: CanServe ok={} handler {status}: {:?}",
                        verdict.ok, verdict.tracks
                    );
                }
            }
            // Subtitle selection maps to t<N> (OnlySelected) or dt<N>
            // (default), exactly like audio.
            let video = first_track_number(&info, TRACK_VIDEO);
            let audio_default = first_track_number(&info, TRACK_AUDIO);
            for only in [true, false] {
                if only && video == 0 && audio_default == 0 {
                    continue;
                }
                for sub in &subs {
                    let mut tgt = target.clone();
                    tgt.subtitle = *sub;
                    tgt.only_selected = only;
                    if only {
                        tgt.video = video;
                        tgt.audio = audio_default;
                    }
                    let verdict = can_serve(&info, &tgt).unwrap_or_else(|e| {
                        panic!("{cell}: CanServe(subtitle={sub} only={only}): {e}")
                    });
                    let loc = location(name, &tgt).unwrap_or_else(|e| {
                        panic!("{cell}: Location(subtitle={sub} only={only}): {e}")
                    });
                    let (status, _) = fetch(&engine, &format!("http://vod.test/{loc}"));
                    let served = status == 200;
                    if served == verdict.ok {
                        continue;
                    }
                    if known.is_some() {
                        gap_seen.insert(cell.clone());
                        continue;
                    }
                    panic!(
                        "{cell}: DISAGREEMENT with subtitle={sub} only={only}: CanServe ok={} handler {status}: {:?}",
                        verdict.ok, verdict.tracks
                    );
                }
            }
        }
    }
    for cell in gap_tested {
        assert!(
            gap_seen.contains(&cell),
            "known gap {cell} appears fixed for every selection; remove it from conformance_gaps"
        );
    }
    let _ = (
        selected_indexes as fn(&MediaInfo, &Target) -> Vec<bool>,
        pick_track,
    );
}

#[test]
fn can_serve_conformance() {
    let Some((engine, root)) = corpus_engine() else {
        return;
    };
    let gaps: std::collections::HashMap<_, _> = conformance_gaps().into_iter().collect();
    let mut visited = std::collections::HashSet::new();
    for name in conformance_files() {
        if !std::path::Path::new(&root).join(name).exists() {
            continue;
        }
        let info = probe_info(&engine, name);
        let Some(info) = info else {
            // Unprobeable corpus file (backlog G5/G6): no verdict exists, so the
            // handler must refuse every target.
            for target in conformance_targets() {
                let artifact = if target.protocol == PROTOCOL_DASH {
                    "manifest.mpd"
                } else {
                    "master.m3u8"
                };
                let (status, _) = fetch(
                    &engine,
                    &format!("http://vod.test/{}/{name}/{artifact}", dir_for(&target)),
                );
                assert_ne!(
                    status, 200,
                    "{name}: Probe fails but handler serves {artifact}"
                );
            }
            for target in [
                Target::new(PROTOCOL_HLS, PACKAGER_WEBM),
                Target::new(PROTOCOL_DASH, PACKAGER_MPEGTS),
            ] {
                let error = can_serve(&MediaInfo::default(), &target).unwrap_err();
                assert!(error.is(&verr::ERR_UNSUPPORTED_FORMAT));
            }
            continue;
        };
        for target in conformance_targets() {
            let verdict = can_serve(&info, &target).unwrap();
            let cell = cell_name(name, &target);
            visited.insert(cell.clone());
            let artifact = if target.protocol == PROTOCOL_DASH {
                "manifest.mpd"
            } else {
                "master.m3u8"
            };
            let manifest_url = format!("http://vod.test/{}/{name}/{artifact}", dir_for(&target));
            let (status, body) = fetch(&engine, &manifest_url);
            let (deliverable, detail) = if status == 200 {
                check_deliverable(&engine, &target, &manifest_url, &body)
            } else {
                (false, format!("{artifact} -> {status}"))
            };
            let known = gaps.get(cell.as_str()).copied();
            match (verdict.ok, deliverable, known) {
                (a, b, Some(gap)) if a == b => panic!(
                    "{cell}: known gap {gap} appears fixed (both agree: ok={a}); remove it"
                ),
                (a, b, None) if a != b => panic!(
                    "{cell}: DISAGREEMENT: CanServe ok={a}, handler deliverable={b} ({detail}); tracks={:?}",
                    verdict.tracks
                ),
                _ => {}
            }
        }
        for target in [
            Target::new(PROTOCOL_HLS, PACKAGER_WEBM),
            Target::new(PROTOCOL_DASH, PACKAGER_MPEGTS),
        ] {
            let error = can_serve(&info, &target).unwrap_err();
            assert!(error.is(&verr::ERR_UNSUPPORTED_FORMAT), "{name}");
        }
    }
    for cell in gaps.keys() {
        assert!(
            visited.contains(*cell),
            "conformanceGaps entry {cell:?} matches no cell"
        );
    }
}

fn dir_for(target: &Target) -> &'static str {
    match (target.protocol.as_str(), target.packager.as_str()) {
        (PROTOCOL_HLS, PACKAGER_FMP4) => "hlsfmp4",
        (PROTOCOL_HLS, _) => "hls",
        _ => "dash",
    }
}

fn resolve(base: &str, reference: &str) -> String {
    if reference.starts_with("http://") || reference.starts_with("https://") {
        return reference.into();
    }
    match base.rfind('/') {
        Some(index) => format!("{}{}", &base[..=index], reference),
        None => reference.into(),
    }
}

/// checkDeliverable fetches every URI and returns whether the manifest and all
/// of them answered 200 with a body.
fn check_deliverable(
    engine: &std::sync::Arc<super::engine::Engine>,
    target: &Target,
    manifest_url: &str,
    body: &[u8],
) -> (bool, String) {
    let text = String::from_utf8_lossy(body);
    let mut listed: Vec<String> = Vec::new();
    let mut probes: Vec<String> = Vec::new();
    if target.protocol == PROTOCOL_HLS {
        for line in text.lines() {
            let line = line.trim();
            if line.is_empty() {
                continue;
            }
            if let Some(start) = line.find("URI=\"") {
                let rest = &line[start + 5..];
                if let Some(end) = rest.find('"') {
                    listed.push(resolve(manifest_url, &rest[..end]));
                }
                continue;
            }
            if !line.starts_with('#') {
                listed.push(resolve(manifest_url, line));
            }
        }
        let listed_copy = listed.clone();
        for url in listed_copy {
            let (status, body) = fetch(engine, &url);
            if status != 200 || body.is_empty() || !body.starts_with(b"#EXTM3U") {
                continue;
            }
            let media = String::from_utf8_lossy(&body);
            for line in media.lines() {
                let line = line.trim();
                if line.is_empty() {
                    continue;
                }
                if let Some(start) = line.find("URI=\"") {
                    if line.starts_with("#EXT-X-MAP:") {
                        let rest = &line[start + 5..];
                        if let Some(end) = rest.find('"') {
                            probes.push(resolve(&url, &rest[..end]));
                        }
                    }
                    continue;
                }
                if !line.starts_with('#') {
                    probes.push(resolve(&url, line));
                    break;
                }
            }
        }
    } else {
        // A minimal MPD crawl: per AdaptationSet, its BaseURL children, its
        // SegmentTemplate and its Representation ids (the Go test unmarshals the
        // same fields with XML).
        let mut rest = text.as_ref();
        while let Some(index) = rest.find("<AdaptationSet") {
            let from = &rest[index..];
            let end = from.find("</AdaptationSet>").unwrap_or(from.len());
            let set = &from[..end];
            rest = &from[end..];
            let mut cursor = set;
            while let Some(base_start) = cursor.find("<BaseURL>") {
                cursor = &cursor[base_start + 9..];
                if let Some(base_end) = cursor.find("</BaseURL>") {
                    listed.push(resolve(manifest_url, &cursor[..base_end]));
                    cursor = &cursor[base_end..];
                }
            }
            let (template_media, template_init) = match set.find("SegmentTemplate") {
                Some(template_start) => {
                    let tag = &set[template_start..];
                    (
                        attribute(tag, "media=").unwrap_or(""),
                        attribute(tag, "initialization=").unwrap_or(""),
                    )
                }
                None => ("", ""),
            };
            let mut rep_ids: Vec<&str> = Vec::new();
            let mut reps = set;
            while let Some(rep_start) = reps.find("<Representation") {
                let from = &reps[rep_start..];
                let tag_end = from.find('>').unwrap_or(from.len());
                if let Some(id) = attribute(&from[..tag_end], "id=") {
                    rep_ids.push(id);
                }
                reps = &from["<Representation".len()..];
            }
            if rep_ids.is_empty() {
                rep_ids.push("");
            }
            if template_media.is_empty() {
                continue;
            }
            for rep_id in &rep_ids {
                if !template_init.is_empty() {
                    probes.push(resolve(
                        manifest_url,
                        &template_init.replace("$RepresentationID$", rep_id),
                    ));
                }
                probes.push(resolve(
                    manifest_url,
                    &template_media
                        .replace("$RepresentationID$", rep_id)
                        .replace("$Number$", "1"),
                ));
            }
        }
    }
    let all: Vec<&String> = listed.iter().chain(probes.iter()).collect();
    if all.is_empty() {
        return (false, "manifest is 200 but lists no URI to crawl".into());
    }
    for url in all {
        let (status, body) = fetch(engine, url);
        if status != 200 {
            return (false, format!("{url} -> {status}"));
        }
        if body.is_empty() {
            return (false, format!("{url} -> 200 with empty body"));
        }
    }
    (true, String::new())
}

/// attribute extracts `name="value"` from an XML tag body.
fn attribute<'a>(text: &'a str, name: &str) -> Option<&'a str> {
    let start = text.find(name)? + name.len();
    let rest = text[start..].strip_prefix('"')?;
    let end = rest.find('"')?;
    Some(&rest[..end])
}

#[test]
fn subtitle_location_paths() {
    let h720 = TranscodeSpec {
        video_codec: "h264".into(),
        max_height: 720,
        max_bitrate_bps: 3_000_000,
        ..Default::default()
    };
    let aac = AudioTranscodeSpec {
        codec: "aac".into(),
        channels: 2,
        bitrate_bps: 128_000,
    };
    // Every target answers on the fMP4 HLS route; only a video conversion
    // changes the grid, so only it carries a token.
    for (name, target, token) in [
        (
            "hls fmp4",
            Target {
                video: 1,
                audio: 2,
                ..hls_fmp4()
            },
            "",
        ),
        (
            "hls ts",
            Target {
                video: 1,
                audio: 2,
                ..hls_ts()
            },
            "",
        ),
        (
            "dash fmp4",
            Target {
                video: 1,
                audio: 2,
                ..dash_fmp4()
            },
            "",
        ),
        (
            "dash webm",
            Target {
                video: 1,
                audio: 2,
                ..dash_webm()
            },
            "",
        ),
        (
            "video transcode",
            Target {
                video: 1,
                audio: 2,
                only_selected: true,
                transcode: Some(h720),
                ..hls_ts()
            },
            "-qh720r3000",
        ),
        (
            "audio transcode",
            Target {
                video: 1,
                audio: 2,
                audio_transcode: Some(aac),
                ..hls_fmp4()
            },
            "",
        ),
    ] {
        let got = subtitle_location("a b", &target, 3).unwrap();
        assert_eq!(
            got,
            super::location::SubtitleLocation {
                playlist: format!("hlsfmp4/a%20b/index-t3{token}.m3u8"),
                vtt_segment: format!("hlsfmp4/a%20b/seg-{{index}}-t3{token}.vtt"),
                ass_segment: format!("hlsfmp4/a%20b/seg-{{index}}-t3{token}.ass"),
                ass_head: "hlsfmp4/a%20b/sub-t3-head.ass".into(),
            },
            "{name}"
        );
        // The paths are the routes vod serves for track 3.
        use crate::httpx::{parse_route, Kind};
        let segment = |pattern: &str| format!("/{}", pattern.replace(SUBTITLE_SEGMENT_INDEX, "2"));
        for (path, kind) in [
            (format!("/{}", got.playlist), Kind::HlsIndex),
            (segment(&got.vtt_segment), Kind::HlsVtt),
            (segment(&got.ass_segment), Kind::HlsAss),
            (format!("/{}", got.ass_head), Kind::SubtitleAssHead),
        ] {
            let route = parse_route(&path).unwrap_or_else(|e| panic!("{name}: {path}: {e}"));
            assert_eq!(route.kind, kind, "{name}: {path}");
            assert_eq!(&route.id[..], b"a b", "{name}: {path}");
        }
    }
    assert!(subtitle_location("x", &hls_fmp4(), 0).is_err());
    assert!(subtitle_location("x", &Target::new(PROTOCOL_HLS, "flv"), 1).is_err());
}

/// AllSubtitles lists every subtitle track with a bare t and makes the
/// selected one the default with dt<N>. The handler parses each URL back to
/// that selection, whatever the protocol and conversion.
#[test]
fn location_all_subtitles() {
    let h720 = TranscodeSpec {
        video_codec: "h264".into(),
        max_height: 720,
        max_bitrate_bps: 3_000_000,
        ..Default::default()
    };
    let aac = AudioTranscodeSpec {
        codec: "aac".into(),
        channels: 2,
        bitrate_bps: 128_000,
    };
    let all = |subtitle, base: Target| Target {
        video: 1,
        audio: 2,
        subtitle,
        only_selected: true,
        all_subtitles: true,
        ..base
    };
    for (name, target, want) in [
        (
            "hls fmp4, none selected",
            all(0, hls_fmp4()),
            "hlsfmp4/9f3a/master-v1-a2-t.m3u8",
        ),
        (
            "hls fmp4, one selected",
            all(3, hls_fmp4()),
            "hlsfmp4/9f3a/master-v1-a2-t-dt3.m3u8",
        ),
        (
            "hls ts, one selected",
            all(3, hls_ts()),
            "hls/9f3a/master-v1-a2-t-dt3.m3u8",
        ),
        (
            "dash fmp4, one selected",
            all(3, dash_fmp4()),
            "dash/9f3a/manifest-v1-a2-t-dt3.mpd",
        ),
        (
            "dash webm, none selected",
            all(0, dash_webm()),
            "dash/9f3a/manifest-v1-a2-t.mpd",
        ),
        (
            "video transcode",
            Target {
                transcode: Some(h720.clone()),
                ..all(3, hls_ts())
            },
            "hls/9f3a/master-v1-a2-t-dt3-qh720r3000.m3u8",
        ),
        (
            "video transcode with burn-in, none selected",
            Target {
                transcode: Some(TranscodeSpec {
                    burn_subtitle: 4,
                    ..h720.clone()
                }),
                ..all(0, hls_fmp4())
            },
            "hlsfmp4/9f3a/master-v1-a2-t-qh720r3000b4.m3u8",
        ),
        (
            "audio transcode",
            Target {
                audio_transcode: Some(aac.clone()),
                ..all(3, hls_fmp4())
            },
            "hlsfmp4/9f3a/master-v1-a2-t-dt3-qaac2r128.m3u8",
        ),
        (
            "default audio, no explicit token: every track is listed already",
            Target {
                video: 0,
                only_selected: false,
                ..all(3, hls_fmp4())
            },
            "hlsfmp4/9f3a/master-da2-dt3.m3u8",
        ),
        (
            "default video and audio, nothing selected",
            Target {
                all_subtitles: true,
                ..hls_fmp4()
            },
            "hlsfmp4/9f3a/master.m3u8",
        ),
    ] {
        let got = location("9f3a", &target).unwrap();
        assert_eq!(got, want, "{name}");

        let route = crate::httpx::parse_route(&format!("/{got}"))
            .unwrap_or_else(|e| panic!("{name}: {got}: {e}"));
        let tracks = &route.tokens.as_ref().unwrap().tracks;
        let subs = &tracks.masks[crate::media::MediaType::Subtitle.0 as usize];
        assert_eq!(
            crate::media::track_mask_get_set_bits(subs),
            crate::media::MAX_TRACK_COUNT as u32,
            "{name}: every subtitle track is listed"
        );
        assert_eq!(
            i64::from(tracks.default_subtitle),
            target.subtitle,
            "{name}: default subtitle"
        );
        if target.video > 0 {
            let video = &tracks.masks[crate::media::MediaType::Video.0 as usize];
            assert!(
                crate::media::track_mask_is_bit_set(video, (target.video - 1) as u32),
                "{name}: video kept"
            );
        }
    }
}
