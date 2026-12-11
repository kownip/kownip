//! Ports codec_honesty_test.go and g8_subtitle_only_dash_test.go: manifests and
//! media bytes agree for FLAC, MP3 and DTS, and a WebVTT side-file asset has no
//! init segment.
use super::*;
use crate::api::engine::Engine;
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
