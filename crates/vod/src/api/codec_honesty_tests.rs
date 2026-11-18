//! Ports codec_honesty_test.go and g8_subtitle_only_dash_test.go: manifests and
//! media bytes agree for FLAC, MP3 and DTS, and a WebVTT side-file asset has no
//! init segment.
use super::*;
use crate::api::engine::Engine;
use crate::context::Context;
use std::process::Command;

fn corpus_dir() -> Option<std::path::PathBuf> {
    Some(std::path::PathBuf::from(std::env::var_os(
        "VOD_TEST_CORPUS",
    )?))
}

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

fn engine_for(root: &str) -> Engine {
    new(Options {
        root: root.into(),
        ..Default::default()
    })
    .unwrap()
}

fn get(engine: &Engine, path: &str) -> (u16, String, Vec<u8>) {
    let req = crate::httpx::Request {
        method: "GET".into(),
        path: path.into(),
        ..Default::default()
    };
    let response = engine.handler().handle(&req);
    let ct = response
        .headers
        .iter()
        .find(|(k, _)| k.eq_ignore_ascii_case("content-type"))
        .map(|(_, v)| v.clone())
        .unwrap_or_default();
    (response.status, ct, response.body)
}

fn require_status(engine: &Engine, path: &str, want: u16) -> Vec<u8> {
    let (status, _, body) = get(engine, path);
    assert_eq!(
        status,
        want,
        "GET {path} = {status}, want {want}: {}",
        String::from_utf8_lossy(&body).trim()
    );
    body
}

fn text(body: &[u8]) -> String {
    String::from_utf8_lossy(body).into_owned()
}

fn resolve(base: &str, reference: &str) -> String {
    if reference.starts_with("http://") || reference.starts_with("https://") {
        return reference.into();
    }
    match base.rfind('/') {
        Some(i) => format!("{}{}", &base[..=i], reference),
        None => reference.into(),
    }
}

fn attribute<'a>(text: &'a str, name: &str) -> Option<&'a str> {
    let start = text.find(name)? + name.len();
    let rest = text[start..].strip_prefix('"')?;
    let end = rest.find('"')?;
    Some(&rest[..end])
}

fn check_deliverable(
    engine: &Engine,
    target: &Target,
    manifest_url: &str,
    body: &[u8],
) -> (bool, String) {
    let xml = text(body);
    let mut listed: Vec<String> = Vec::new();
    let mut probes: Vec<String> = Vec::new();
    if target.protocol == PROTOCOL_HLS {
        for line in xml.lines() {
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
        let copy = listed.clone();
        for url in copy {
            let (status, _, media) = get(engine, &url.replace("http://vod.test", ""));
            if status != 200 || media.is_empty() || !media.starts_with(b"#EXTM3U") {
                continue;
            }
            for line in text(&media).lines() {
                let line = line.trim();
                if line.is_empty() {
                    continue;
                }
                if line.starts_with("#EXT-X-MAP:") {
                    if let Some(start) = line.find("URI=\"") {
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
        let mut rest = xml.as_str();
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
                Some(start) => {
                    let tag = &set[start..];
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
        let (status, _, body) = get(engine, &url.replace("http://vod.test", ""));
        if status != 200 {
            return (false, format!("{url} -> {status}"));
        }
        if body.is_empty() {
            return (false, format!("{url} -> 200 with empty body"));
        }
    }
    (true, String::new())
}

fn parse_media_playlist(body: &[u8]) -> (Vec<String>, String) {
    let mut segments = Vec::new();
    let mut init = String::new();
    for line in text(body).lines() {
        if let Some(rest) = line.strip_prefix("#EXT-X-MAP:") {
            if let Some(start) = rest.find("URI=\"") {
                let rest = &rest[start + 5..];
                if let Some(end) = rest.find('"') {
                    init = rest[..end].into();
                }
            }
            continue;
        }
        if !line.is_empty() && !line.starts_with('#') {
            segments.push(line.into());
        }
    }
    (segments, init)
}

#[test]
fn hls_flac_selects_fmp4() {
    let Some(corpus) = corpus_dir() else {
        return;
    };
    if !corpus.join("avc_flac.mkv").is_file() {
        return;
    }
    let root = corpus.to_string_lossy().into_owned();
    let engine = engine_for(&root);
    let base = "http://vod.test/hls/avc_flac.mkv/";
    let master = require_status(&engine, "/hls/avc_flac.mkv/master.m3u8", 200);
    assert!(text(&master).contains("fLaC"), "master lacks FLAC");
    let (ok, detail) = check_deliverable(
        &engine,
        &Target {
            protocol: PROTOCOL_HLS.into(),
            packager: PACKAGER_MPEGTS.into(),
            ..Default::default()
        },
        &format!("{base}master.m3u8"),
        &master,
    );
    assert!(ok, "/hls/ master lists an undeliverable URI: {detail}");

    for playlist in ["index-v1-a1.m3u8", "index-a1.m3u8"] {
        let body = require_status(&engine, &format!("/hls/avc_flac.mkv/{playlist}"), 200);
        let t = text(&body);
        assert!(t.contains("#EXT-X-MAP"), "{playlist}: no EXT-X-MAP");
        assert!(!t.contains(".ts\n"), "{playlist}: lists MPEG-TS segments");
        assert!(t.contains(".m4s\n"), "{playlist}: no .m4s segments");
        let (segments, init) = parse_media_playlist(&body);
        assert!(!init.is_empty(), "{playlist}: no EXT-X-MAP init");
        require_status(&engine, &format!("/hls/avc_flac.mkv/{init}"), 200);
        for seg in segments {
            require_status(&engine, &format!("/hls/avc_flac.mkv/{seg}"), 200);
        }
    }

    let (status, ct, body) = get(&engine, "/hls/avc_flac.mkv/seg-1-a1.m4s");
    assert_eq!(status, 200, "{}", text(&body).trim());
    assert_eq!(ct, "audio/mp4");
    let (status, ct, body) = get(&engine, "/hls/avc_flac.mkv/seg-1-v1-a1.m4s");
    assert_eq!(status, 200, "{}", text(&body).trim());
    assert_eq!(ct, "video/mp4");
}

#[test]
fn dash_flac() {
    let Some(corpus) = corpus_dir() else {
        return;
    };
    if !corpus.join("avc_flac.mkv").is_file() {
        return;
    }
    let engine = engine_for(&corpus.to_string_lossy());
    let base = "http://vod.test/dash/avc_flac.mkv/";
    let manifest = require_status(&engine, "/dash/avc_flac.mkv/manifest.mpd", 200);
    for want in [
        "mimeType=\"audio/mp4\"",
        "codecs=\"flac\"",
        "mimeType=\"video/mp4\"",
    ] {
        assert!(text(&manifest).contains(want), "manifest missing {want}");
    }
    require_status(&engine, "/dash/avc_flac.mkv/manifest-a1.mpd", 200);
    let (ok, detail) = check_deliverable(
        &engine,
        &Target {
            protocol: PROTOCOL_DASH.into(),
            packager: PACKAGER_FMP4.into(),
            ..Default::default()
        },
        &format!("{base}manifest.mpd"),
        &manifest,
    );
    assert!(ok, "/dash/ manifest lists an undeliverable URI: {detail}");
    for rep in ["v1-x3", "a1-x3"] {
        require_status(&engine, &format!("/dash/avc_flac.mkv/init-{rep}.mp4"), 200);
        for n in 1..=3 {
            require_status(
                &engine,
                &format!("/dash/avc_flac.mkv/fragment-{n}-{rep}.m4s"),
                200,
            );
        }
    }
    let (status, ct, init) = get(&engine, "/dash/avc_flac.mkv/init-a1-x3.mp4");
    assert_eq!(status, 200);
    assert_eq!(ct, "audio/mp4");
    assert!(
        init.windows(4).any(|w| w == b"fLaC"),
        "FLAC init has no fLaC"
    );
    let (status, ct, _) = get(&engine, "/dash/avc_flac.mkv/fragment-1-a1-x3.m4s");
    assert_eq!(status, 200);
    assert_eq!(ct, "audio/mp4");
}

fn probe_joined(ffprobe: &str, init: &[u8], frag: &[u8]) -> String {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("joined.mp4");
    let mut joined = init.to_vec();
    joined.extend_from_slice(frag);
    std::fs::write(&path, joined).unwrap();
    let out = Command::new(ffprobe)
        .args([
            "-v",
            "error",
            "-show_entries",
            "stream=codec_name",
            "-of",
            "default=nokey=1:noprint_wrappers=1",
        ])
        .arg(&path)
        .output()
        .unwrap();
    assert!(out.status.success(), "ffprobe failed");
    text(&out.stdout).trim().into()
}

#[test]
fn flac_init_and_fragments_decode() {
    let Some(ffprobe) = ffprobe() else {
        return;
    };
    let Some(corpus) = corpus_dir() else {
        return;
    };
    if !corpus.join("avc_flac.mkv").is_file() {
        return;
    }
    let engine = engine_for(&corpus.to_string_lossy());
    for (init, frag, want) in [
        ("init-v1-x3.mp4", "fragment-1-v1-x3.m4s", "h264"),
        ("init-a1-x3.mp4", "fragment-1-a1-x3.m4s", "flac"),
    ] {
        let i = require_status(&engine, &format!("/dash/avc_flac.mkv/{init}"), 200);
        let f = require_status(&engine, &format!("/dash/avc_flac.mkv/{frag}"), 200);
        assert_eq!(probe_joined(&ffprobe, &i, &f), want, "{init}+{frag}");
    }
}

#[test]
fn dash_audio_mask_mp3_dts() {
    // Spawns a child process (Go oracle, helper or ffmpeg): one slot from
    // the shared child pool for the test's whole body.
    let _slot = crate::test_support::child_slot();
    // A real encoder: one at a time across the whole suite, so the machine is
    // never running several ffmpeg encodes beside everything else.
    let _encoder = crate::test_support::serial_slot("real-encoder");
    let Some(ffmpeg) = ffmpeg() else {
        return;
    };
    let ffprobe = ffprobe();
    let dir = tempfile::tempdir().unwrap();
    let engine = engine_for(&dir.path().to_string_lossy());
    for (name, args, want) in [
        (
            "mp3_av.mp4",
            vec!["-c:v", "libx264", "-c:a", "libmp3lame"],
            "mp3",
        ),
        (
            "dts_av.mp4",
            vec![
                "-c:v", "libx264", "-c:a", "dca", "-strict", "-2", "-b:a", "768k",
            ],
            "dts",
        ),
    ] {
        let out = Command::new(&ffmpeg)
            .args([
                "-v",
                "error",
                "-y",
                "-f",
                "lavfi",
                "-i",
                "testsrc=duration=4:size=320x180:rate=25",
                "-f",
                "lavfi",
                "-i",
                "sine=duration=4",
            ])
            .args(&args)
            .arg("-shortest")
            .arg(dir.path().join(name))
            .output()
            .unwrap();
        if !out.status.success() {
            continue;
        }
        let base = format!("http://vod.test/dash/{name}/");
        let manifest = require_status(&engine, &format!("/dash/{name}/manifest.mpd"), 200);
        assert!(
            text(&manifest).contains("mimeType=\"audio/mp4\""),
            "{name}: no audio set"
        );
        require_status(&engine, &format!("/dash/{name}/manifest-a1.mpd"), 200);
        let (ok, detail) = check_deliverable(
            &engine,
            &Target {
                protocol: PROTOCOL_DASH.into(),
                packager: PACKAGER_FMP4.into(),
                ..Default::default()
            },
            &format!("{base}manifest.mpd"),
            &manifest,
        );
        assert!(ok, "{name}: MPD lists an undeliverable URI: {detail}");
        let init = require_status(&engine, &format!("/dash/{name}/init-a1-x3.mp4"), 200);
        let frag = require_status(&engine, &format!("/dash/{name}/fragment-1-a1-x3.m4s"), 200);
        if let Some(ffprobe) = &ffprobe {
            assert_eq!(probe_joined(ffprobe, &init, &frag), want, "{name}");
        }
    }
}

#[test]
fn probe_and_capability_flac_dash() {
    let Some(corpus) = corpus_dir() else {
        return;
    };
    if !corpus.join("avc_flac.mkv").is_file() {
        return;
    }
    let engine = engine_for(&corpus.to_string_lossy());
    let info = engine
        .probe(&Context::background(), "avc_flac.mkv")
        .unwrap();
    for (target, ok) in [
        (
            Target {
                protocol: PROTOCOL_DASH.into(),
                packager: PACKAGER_FMP4.into(),
                ..Default::default()
            },
            true,
        ),
        (
            Target {
                protocol: PROTOCOL_HLS.into(),
                packager: PACKAGER_FMP4.into(),
                ..Default::default()
            },
            true,
        ),
        (
            Target {
                protocol: PROTOCOL_HLS.into(),
                packager: PACKAGER_MPEGTS.into(),
                ..Default::default()
            },
            false,
        ),
    ] {
        let v = can_serve(&info, &target).unwrap();
        assert_eq!(v.ok, ok, "{target:?}");
    }
    assert_eq!(CAPABILITIES_VERSION, 7);
}

#[test]
fn capabilities_include_dash_audio() {
    let want = ["flac", "mp3", "dts"];
    let mut found = [false; 3];
    for entry in capability_matrix().entries {
        if entry.target.protocol == PROTOCOL_DASH && entry.target.packager == PACKAGER_FMP4 {
            if let Some(i) = want.iter().position(|c| *c == entry.codec) {
                found[i] = true;
            }
        }
    }
    for (i, codec) in want.iter().enumerate() {
        assert!(found[i], "dash+fmp4 does not advertise {codec}");
    }
}

#[test]
fn dash_subtitle_side_file_duration_and_init() {
    let Some(corpus) = corpus_dir() else {
        return;
    };
    let data = match std::fs::read(corpus.join("subs_en.vtt")) {
        Ok(d) => d,
        Err(_) => return,
    };
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("subs_en.vtt"), data).unwrap();
    let engine = engine_for(&dir.path().to_string_lossy());
    for artifact in ["manifest.mpd", "manifest-v1.mpd", "manifest-a1.mpd"] {
        let path = format!("/dash/subs_en.vtt/{artifact}");
        let (status, ct, body) = get(&engine, &path);
        assert_eq!(status, 200, "{path}: {}", text(&body));
        assert_eq!(ct, "application/dash+xml", "{path}");
        let mpd = text(&body);
        let marker = "mediaPresentationDuration=\"";
        let i = mpd.find(marker).expect("no duration");
        let rest = &mpd[i + marker.len()..];
        let j = rest.find('"').expect("unterminated duration");
        assert_eq!(&rest[..j], "PT11.000S", "{path}");
    }
    for artifact in [
        "init-v1.mp4",
        "init-a1.mp4",
        "init-v1-x3.mp4",
        "init-s2-v1-x3.mp4",
    ] {
        let path = format!("/dash/subs_en.vtt/{artifact}");
        let (status, _, body) = get(&engine, &path);
        assert_eq!(status, 400, "{path}: {}", text(&body));
    }
}
