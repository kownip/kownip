//! Ports the remaining transcode_wiring_test.go cases that use only the public
//! engine surface: the transcoded subtitle timestamp map and a real end-to-end
//! stream. The Close-order test needs the manager and segment-cache internals
//! and stays listed in docs/rust-port-notes.md.
use super::*;
use crate::api::engine::Engine;
use std::process::Command;
use std::sync::Arc;

fn ffmpeg() -> Option<String> {
    let path = std::env::var_os("PATH")?;
    for dir in std::env::split_paths(&path) {
        let p = dir.join("ffmpeg");
        if p.is_file() {
            return Some(p.to_string_lossy().into_owned());
        }
    }
    None
}

fn ffprobe() -> Option<String> {
    let path = std::env::var_os("PATH")?;
    for dir in std::env::split_paths(&path) {
        let p = dir.join("ffprobe");
        if p.is_file() {
            return Some(p.to_string_lossy().into_owned());
        }
    }
    None
}

fn corpus() -> Option<String> {
    Some(
        std::env::var_os("VOD_TEST_CORPUS")?
            .to_string_lossy()
            .into_owned(),
    )
}

fn transcode_engine(ffmpeg: &str, timeout: std::time::Duration) -> Engine {
    new(Options {
        root: corpus().unwrap(),
        transcode: TranscodeOptions {
            ffmpeg_path: ffmpeg.into(),
            storage: STORAGE_MEMORY.into(),
            segment_timeout: timeout,
            cache_bytes: 256 << 20,
            ..Default::default()
        },
        ..Default::default()
    })
    .unwrap()
}

fn get(engine: &Engine, path: &str) -> (u16, Vec<u8>) {
    let req = crate::httpx::Request {
        method: "GET".into(),
        path: path.into(),
        ..Default::default()
    };
    let response = engine.handler().handle(&req);
    (response.status, response.body)
}

fn get_ok(engine: &Engine, path: &str) -> Vec<u8> {
    let (status, body) = get(engine, path);
    assert_eq!(
        status,
        200,
        "GET {path} = {status}: {}",
        String::from_utf8_lossy(&body)
    );
    body
}

fn first_uri(playlist: &[u8]) -> String {
    for line in String::from_utf8_lossy(playlist).lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        return line.into();
    }
    panic!("playlist has no URI");
}

#[test]
fn transcode_subtitle_rendition_map() {
    // A real encoder: one at a time across the whole suite, so the machine is
    // never running several ffmpeg encodes beside everything else.
    let _encoder = crate::test_support::serial_slot("real-encoder");
    // Spawns a child process (Go oracle, helper or ffmpeg): one slot from
    // the shared child pool for the test's whole body.
    let _slot = crate::test_support::child_slot();
    let Some(ffmpeg) = ffmpeg() else {
        return;
    };
    let Some(_) = corpus() else {
        return;
    };
    let engine = transcode_engine(&ffmpeg, std::time::Duration::from_secs(30));
    const MAP: &str = "X-TIMESTAMP-MAP=MPEGTS:900000,LOCAL:00:00:00.000";
    let body = get_ok(
        &engine,
        "/hls/avc_aac_subs.mkv/seg-1-v1-a1-t1-qh480r1000.vtt",
    );
    assert!(
        body.starts_with(format!("WEBVTT\n{MAP}\n\n").as_bytes()),
        "transcoded .vtt header: {:?}",
        String::from_utf8_lossy(&body)
    );
    let remux = get_ok(&engine, "/hls/avc_aac_subs.mkv/seg-1-t1.vtt");
    assert!(
        !String::from_utf8_lossy(&remux).contains("MPEGTS:900000"),
        "remux .vtt carries the transcode map"
    );
}

/// The routes [`subtitle_location`] names answer for a remux and for a
/// converted stream: the playlist, every segment it lists in both formats,
/// and the ASS head. Their cue times are media times.
#[test]
fn subtitle_location_routes_answer() {
    let _encoder = crate::test_support::serial_slot("real-encoder");
    let _slot = crate::test_support::child_slot();
    let Some(ffmpeg) = ffmpeg() else {
        return;
    };
    let Some(_) = corpus() else {
        return;
    };
    let engine = transcode_engine(&ffmpeg, std::time::Duration::from_secs(30));
    let remux = Target {
        video: 1,
        audio: 1,
        ..Target::new(PROTOCOL_HLS, PACKAGER_MPEGTS)
    };
    let converted = Target {
        only_selected: true,
        transcode: Some(TranscodeSpec {
            video_codec: "h264".into(),
            max_height: 480,
            max_bitrate_bps: 1_000_000,
            ..Default::default()
        }),
        ..remux.clone()
    };
    for target in [remux, converted] {
        // Track 3 of the fixture is ASS; WebVTT serves every text track.
        let at = subtitle_location("avc_aac_subs.mkv", &target, 3).unwrap();
        let playlist = String::from_utf8(get_ok(&engine, &format!("/{}", at.playlist))).unwrap();
        let count = playlist
            .lines()
            .filter(|l| l.starts_with("#EXTINF"))
            .count();
        assert!(count > 0, "{}: no segments", at.playlist);
        let head = get_ok(&engine, &format!("/{}", at.ass_head));
        assert!(String::from_utf8_lossy(&head).contains("[Events]"));
        for index in 1..=count {
            let index = index.to_string();
            for pattern in [&at.vtt_segment, &at.ass_segment] {
                let path = format!("/{}", pattern.replace(SUBTITLE_SEGMENT_INDEX, &index));
                let body = String::from_utf8(get_ok(&engine, &path)).unwrap();
                // A converted stream's WebVTT maps LOCAL zero to its MPEG-TS
                // start for a native player; the cue times stay media times.
                for line in body.lines().filter(|l| l.starts_with("X-TIMESTAMP-MAP")) {
                    assert!(target.transcode.is_some(), "{path}: remux map {line}");
                    assert_eq!(line, "X-TIMESTAMP-MAP=MPEGTS:900000,LOCAL:00:00:00.000");
                }
            }
        }
    }
}

#[test]
fn transcode_end_to_end() {
    // A real encoder: one at a time across the whole suite, so the machine is
    // never running several ffmpeg encodes beside everything else.
    let _encoder = crate::test_support::serial_slot("real-encoder");
    // Spawns a child process (Go oracle, helper or ffmpeg): one slot from
    // the shared child pool for the test's whole body.
    let _slot = crate::test_support::child_slot();
    let Some(ffmpeg) = ffmpeg() else {
        return;
    };
    let Some(ffprobe) = ffprobe() else {
        return;
    };
    let Some(_) = corpus() else {
        return;
    };
    let engine = transcode_engine(&ffmpeg, std::time::Duration::from_secs(60));
    let master = get_ok(&engine, "/hls/avc_aac.mp4/master-v1-a1-qh480r1000.m3u8");
    let index_uri = first_uri(&master);
    let index = get_ok(&engine, &format!("/hls/avc_aac.mp4/{index_uri}"));
    let segment_uri = first_uri(&index);
    assert!(
        segment_uri.ends_with(".ts"),
        "first media playlist URI {segment_uri:?} is not an MPEG-TS segment"
    );
    let segment = get_ok(&engine, &format!("/hls/avc_aac.mp4/{segment_uri}"));
    assert!(!segment.is_empty(), "segment 1 is empty");
    assert_eq!(segment[0], 0x47, "segment 1 has no MPEG-TS sync byte");

    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("seg-1.ts");
    std::fs::write(&path, &segment).unwrap();
    let out = Command::new(ffprobe)
        .args([
            "-v",
            "error",
            "-show_entries",
            "stream=codec_type,codec_name",
            "-of",
            "csv=p=0",
        ])
        .arg(&path)
        .output()
        .unwrap();
    assert!(out.status.success(), "ffprobe failed");
    let probed = String::from_utf8_lossy(&out.stdout);
    assert!(
        probed.contains("h264") && probed.contains("aac"),
        "ffprobe on segment 1 = {probed:?}"
    );
    let _ = Arc::new(engine);
}

/// Durations (EXTINF) of a media playlist, in seconds.
fn extinf(playlist: &[u8]) -> Vec<f64> {
    String::from_utf8_lossy(playlist)
        .lines()
        .filter_map(|l| l.strip_prefix("#EXTINF:"))
        .map(|v| v.trim_end_matches(',').parse().unwrap())
        .collect()
}

/// A video that starts 5 s in (an empty edit) must have a transcode playlist
/// that covers the same timeline as the remux: the same total and the same
/// number of segments. Both start at the first video frame.
#[test]
fn transcode_playlist_covers_a_late_starting_video() {
    let Some(ffmpeg) = ffmpeg() else { return };
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/corpus/editlist");
    if !root.join("nonzero_start.mp4").is_file() {
        return;
    }
    let engine = new(Options {
        root: root.to_string_lossy().into_owned(),
        transcode: TranscodeOptions {
            ffmpeg_path: ffmpeg,
            storage: STORAGE_MEMORY.into(),
            ..Default::default()
        },
        ..Default::default()
    })
    .unwrap();
    let remux = extinf(&get_ok(&engine, "/hls/nonzero_start.mp4/index.m3u8"));
    let transcode = extinf(&get_ok(
        &engine,
        "/hls/nonzero_start.mp4/index-v1-a1-qh720r4000.m3u8",
    ));
    assert_eq!(transcode.len(), remux.len(), "{transcode:?} vs {remux:?}");
    let (r, t): (f64, f64) = (remux.iter().sum(), transcode.iter().sum());
    assert!((r - t).abs() < 0.001, "remux {r} s, transcode {t} s");
    assert!(
        (4.9..5.2).contains(&r),
        "the timeline starts at the first video frame, no 5 s lead-in: {r}"
    );
}

/// With the B-frame delay undone, the audio ends later than its own length.
/// The playlist must reach that end, so the last segment is declared as long
/// as the audio that is cut into it (it used to declare 0.021 s for 0.064 s).
#[test]
fn hls_playlist_reaches_the_shifted_audio_end() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/corpus/files");
    if !root.join("avc_aac_negcts.mp4").is_file() {
        return;
    }
    let engine = new(Options {
        root: root.to_string_lossy().into_owned(),
        ..Default::default()
    })
    .unwrap();
    let playlist = extinf(&get_ok(&engine, "/hls/avc_aac_negcts.mp4/index.m3u8"));
    let total: f64 = playlist.iter().sum();
    // 564 AAC frames of 1024 samples at 48 kHz.
    let audio_end = 564.0 * 1024.0 / 48000.0;
    assert!(
        total >= audio_end - 0.001,
        "playlist {total} s, audio ends at {audio_end} s"
    );
    let last = *playlist.last().unwrap();
    assert!(last > 0.05, "last segment declared {last} s: {playlist:?}");
}

/// A video that starts 5 s in (an empty edit) has no audio-only lead: the
/// timeline starts at the first video frame and lasts as long as the video
/// (5 s). The DASH manifest must list segments up to that end for both tracks.
#[test]
fn dash_manifest_reaches_the_end_of_a_late_starting_video() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/corpus/editlist");
    if !root.join("nonzero_start.mp4").is_file() {
        return;
    }
    let engine = new(Options {
        root: root.to_string_lossy().into_owned(),
        ..Default::default()
    })
    .unwrap();
    let mpd = String::from_utf8(get_ok(&engine, "/dash/nonzero_start.mp4/manifest.mpd")).unwrap();
    let mut totals = Vec::new();
    for set in mpd.split("<AdaptationSet").skip(1) {
        let mut total = 0u64;
        for s in set.split("<S ").skip(1) {
            let attr = |name: &str| -> Option<u64> {
                let rest = s.split(&format!("{name}=\"")).nth(1)?;
                rest.split('"').next()?.parse().ok()
            };
            total += attr("d").unwrap() * (attr("r").unwrap_or(0) + 1);
        }
        totals.push(total);
    }
    assert_eq!(totals.len(), 2, "{mpd}");
    assert!(
        totals.iter().all(|&t| (4_900..5_200).contains(&t)),
        "{totals:?}"
    );
}

/// With a late video the remux has no audio-only lead segments: the playlist
/// is the video's 5 s and segment 0 carries the video (a TS packet with the
/// video PID would not exist in an audio-only lead).
#[test]
fn remux_timeline_starts_at_the_first_video_frame() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/corpus/editlist");
    if !root.join("nonzero_start.mp4").is_file() {
        return;
    }
    let engine = new(Options {
        root: root.to_string_lossy().into_owned(),
        ..Default::default()
    })
    .unwrap();
    let playlist = extinf(&get_ok(&engine, "/hls/nonzero_start.mp4/index.m3u8"));
    let total: f64 = playlist.iter().sum();
    assert!((4.9..5.2).contains(&total), "{playlist:?}");
    let seg0 = get_ok(&engine, "/hls/nonzero_start.mp4/seg-1-v1-a1.ts");
    // An H.264 access unit delimiter or start code appears in the video PES.
    assert!(
        seg0.windows(4).any(|w| w == [0, 0, 0, 1]),
        "segment 0 has no video"
    );
}

/// The audio of hevc_aac.mp4 ends 67 ms after its 12 s video once the tracks are
/// shifted. The encoder writes nothing after the video, so the transcode
/// playlist must end with it: a fourth segment would be a 404.
#[test]
fn transcode_playlist_has_no_segment_without_frames() {
    let Some(ffmpeg) = ffmpeg() else { return };
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/corpus/files");
    if !root.join("hevc_aac.mp4").is_file() {
        return;
    }
    let engine = new(Options {
        root: root.to_string_lossy().into_owned(),
        transcode: TranscodeOptions {
            ffmpeg_path: ffmpeg,
            storage: STORAGE_MEMORY.into(),
            ..Default::default()
        },
        ..Default::default()
    })
    .unwrap();
    let transcode = extinf(&get_ok(
        &engine,
        "/hls/hevc_aac.mp4/index-v1-a1-qh480r1000.m3u8",
    ));
    assert_eq!(transcode, [4.0, 4.0, 4.0]);
}
