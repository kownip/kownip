//! Ports subtitle_serve_test.go: embedded Matroska and MP4 text subtitles
//! served as HLS renditions and DASH text representations through the real
//! handler. The fixtures are generated with ffmpeg in a temp dir.
use super::*;
use crate::api::engine::Engine;
use crate::context::Context;
use std::path::Path;
use std::process::Command;
use std::sync::Arc;

const SRT_ENGLISH: &str = "1\n00:00:00,500 --> 00:00:02,000\nHello <i>world</i> & friends\n\n2\n00:00:02,500 --> 00:00:04,000\nBoundary cue\n\n3\n00:00:05,000 --> 00:00:06,500\nSecond cue\n";
const SRT_JAPANESE: &str =
    "1\n00:00:01,000 --> 00:00:02,500\nKonnichiwa\n\n2\n00:00:05,500 --> 00:00:06,000\nSayonara\n";
const ASS_FIXTURE: &str = "[Script Info]\nScriptType: v4.00+\nPlayResX: 640\nPlayResY: 360\n\n[V4+ Styles]\nFormat: Name, Fontname, Fontsize, PrimaryColour, SecondaryColour, OutlineColour, BackColour, Bold, Italic, Underline, StrikeOut, ScaleX, ScaleY, Spacing, Angle, BorderStyle, Outline, Shadow, Alignment, MarginL, MarginR, MarginV, Encoding\nStyle: Default,Arial,16,&Hffffff,&Hffffff,&H0,&H0,0,0,0,0,100,100,0,0,1,1,0,2,10,10,10,0\n\n[Events]\nFormat: Layer, Start, End, Style, Name, MarginL, MarginR, MarginV, Effect, Text\nDialogue: 0,0:00:03.00,0:00:04.50,Default,,0,0,0,,{\\i1}Italic{\\i0}\\Nnext line\n";
const VTT_FIXTURE: &str = "WEBVTT\n\n00:00:06.000 --> 00:00:07.000\nWebVTT cue one\n\n00:00:08.000 --> 00:00:08.500\nWebVTT cue two\n";
const SRT_ENGLISH_EARLY: &str =
    "1\n00:00:00,500 --> 00:00:02,000\nHello\n\n2\n00:00:02,500 --> 00:00:04,000\nLast cue\n";
const SRT_JAPANESE_EARLY: &str = "1\n00:00:03,000 --> 00:00:04,000\nKonnichiwa\n";
const MOVTEXT_ENGLISH: &str = "1\n00:00:00,500 --> 00:00:02,000\nHello world\n\n2\n00:00:02,500 --> 00:00:04,000\nSecond cue\n";
const MOVTEXT_JAPANESE: &str = "1\n00:00:01,000 --> 00:00:02,500\nKonnichiwa\n";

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

fn write(dir: &Path, name: &str, content: &str) -> String {
    let path = dir.join(name);
    std::fs::write(&path, content).unwrap();
    path.to_string_lossy().into_owned()
}

fn subtitle_mkv() -> Option<(&'static str, tempfile::TempDir)> {
    let ffmpeg = ffmpeg()?;
    let dir = tempfile::tempdir().unwrap();
    let en = write(dir.path(), "en.srt", SRT_ENGLISH);
    let jp = write(dir.path(), "jp.srt", SRT_JAPANESE);
    let ass = write(dir.path(), "a.ass", ASS_FIXTURE);
    let vtt = write(dir.path(), "w.vtt", VTT_FIXTURE);
    let out = dir.path().join("subs.mkv");
    let output = Command::new(&ffmpeg)
        .args([
            "-v",
            "error",
            "-y",
            "-f",
            "lavfi",
            "-i",
            "testsrc=size=320x180:rate=25:duration=10",
            "-f",
            "lavfi",
            "-i",
            "sine=frequency=440:duration=10",
            "-i",
            &en,
            "-i",
            &jp,
            "-i",
            &ass,
            "-i",
            &vtt,
            "-map",
            "0:v",
            "-map",
            "1:a",
            "-map",
            "2:s",
            "-map",
            "3:s",
            "-map",
            "4:s",
            "-map",
            "5:s",
            "-c:v",
            "libx264",
            "-preset",
            "ultrafast",
            "-g",
            "25",
            "-keyint_min",
            "25",
            "-sc_threshold",
            "0",
            "-c:a",
            "aac",
            "-c:s:0",
            "srt",
            "-c:s:1",
            "srt",
            "-c:s:2",
            "ass",
            "-c:s:3",
            "webvtt",
            "-disposition:s:0",
            "0",
            "-metadata:s:s:0",
            "language=eng",
            "-metadata:s:s:0",
            "title=English",
            "-disposition:s:1",
            "forced",
            "-metadata:s:s:1",
            "language=jpn",
            "-metadata:s:s:1",
            "title=Japanese",
            "-disposition:s:2",
            "0",
            "-metadata:s:s:2",
            "language=eng",
            "-metadata:s:s:2",
            "title=Styled",
            "-disposition:s:3",
            "0",
            "-metadata:s:s:3",
            "language=eng",
            "-metadata:s:s:3",
            "title=Web",
        ])
        .arg(&out)
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    Some(("subs.mkv", dir))
}

/// subtitle_mkv_early_cues is the lead's reproduction shape: an 8 s file
/// whose cue table stops at 4.0 s.
fn subtitle_mkv_early_cues() -> Option<(&'static str, tempfile::TempDir)> {
    let ffmpeg = ffmpeg()?;
    let dir = tempfile::tempdir().unwrap();
    let en = write(dir.path(), "en.srt", SRT_ENGLISH_EARLY);
    let jp = write(dir.path(), "jp.srt", SRT_JAPANESE_EARLY);
    let out = dir.path().join("early.mkv");
    let output = Command::new(&ffmpeg)
        .args([
            "-v",
            "error",
            "-y",
            "-f",
            "lavfi",
            "-i",
            "testsrc=size=320x180:rate=25:duration=8",
            "-f",
            "lavfi",
            "-i",
            "sine=frequency=440:duration=8",
            "-i",
            &en,
            "-i",
            &jp,
            "-map",
            "0:v",
            "-map",
            "1:a",
            "-map",
            "2:s",
            "-map",
            "3:s",
            "-c:v",
            "libx264",
            "-preset",
            "ultrafast",
            "-g",
            "25",
            "-keyint_min",
            "25",
            "-sc_threshold",
            "0",
            "-c:a",
            "aac",
            "-c:s",
            "srt",
            "-disposition:s:0",
            "0",
            "-metadata:s:s:0",
            "language=eng",
            "-disposition:s:1",
            "forced",
            "-metadata:s:s:1",
            "language=jpn",
        ])
        .arg(&out)
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    Some(("early.mkv", dir))
}

fn mov_text_pair() -> Option<(tempfile::TempDir, &'static str, &'static str)> {
    let ffmpeg = ffmpeg()?;
    let dir = tempfile::tempdir().unwrap();
    let en = write(dir.path(), "en.srt", MOVTEXT_ENGLISH);
    let jp = write(dir.path(), "jp.srt", MOVTEXT_JAPANESE);
    let base = [
        "-v",
        "error",
        "-y",
        "-f",
        "lavfi",
        "-i",
        "testsrc=size=320x180:rate=25:duration=4",
        "-f",
        "lavfi",
        "-i",
        "sine=frequency=440:duration=4",
        "-i",
        &en,
        "-i",
        &jp,
        "-map",
        "0:v",
        "-map",
        "1:a",
        "-map",
        "2:s",
        "-map",
        "3:s",
        "-c:v",
        "libx264",
        "-preset",
        "ultrafast",
        "-c:a",
        "aac",
        "-metadata:s:s:0",
        "language=eng",
        "-metadata:s:s:1",
        "language=jpn",
    ];
    let mp4 = dir.path().join("subs.mp4");
    let output = Command::new(&ffmpeg)
        .args(base)
        .args([
            "-c:s",
            "mov_text",
            "-disposition:s:0",
            "default",
            "-disposition:s:1",
            "forced",
        ])
        .arg(&mp4)
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let mkv = dir.path().join("subs.mkv");
    let output = Command::new(&ffmpeg)
        .args(base)
        .args([
            "-c:s",
            "srt",
            "-disposition:s:0",
            "default",
            "-disposition:s:1",
            "forced",
        ])
        .arg(&mkv)
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    Some((dir, "subs.mp4", "subs.mkv"))
}

fn engine_for(dir: &Path) -> Engine {
    new(Options {
        root: dir.to_string_lossy().into_owned(),
        ..Default::default()
    })
    .unwrap()
}

/// For tests that compare an MP4's cues with the same cues in MKV: the MP4's
/// edit list would move its set by the audio priming.
fn engine_ignoring_edit_lists(dir: &Path) -> Engine {
    new(Options {
        root: dir.to_string_lossy().into_owned(),
        ignore_edit_list: true,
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
    let content_type = response
        .headers
        .iter()
        .find(|(k, _)| k.eq_ignore_ascii_case("content-type"))
        .map(|(_, v)| v.clone())
        .unwrap_or_default();
    (response.status, content_type, response.body)
}

fn text(body: &[u8]) -> String {
    String::from_utf8_lossy(body).into_owned()
}

struct ParsedPlaylist {
    target: String,
    extinf: Vec<String>,
    segments: Vec<String>,
}

fn parse_playlist(body: &[u8]) -> ParsedPlaylist {
    let mut p = ParsedPlaylist {
        target: String::new(),
        extinf: Vec::new(),
        segments: Vec::new(),
    };
    for line in text(body).lines() {
        if let Some(rest) = line.strip_prefix("#EXT-X-TARGETDURATION:") {
            p.target = rest.into();
        } else if let Some(rest) = line.strip_prefix("#EXTINF:") {
            p.extinf.push(rest.trim_end_matches(',').into());
        } else if !line.is_empty() && !line.starts_with('#') {
            p.segments.push(line.into());
        }
    }
    p
}

fn mpd_duration(mpd: &str) -> String {
    let marker = "mediaPresentationDuration=\"";
    let Some(i) = mpd.find(marker) else {
        return String::new();
    };
    let rest = &mpd[i + marker.len()..];
    match rest.find('"') {
        Some(j) => rest[..j].into(),
        None => String::new(),
    }
}

fn vtt_cue_lines(body: &[u8]) -> Vec<String> {
    text(body)
        .lines()
        .map(|l| l.trim())
        .filter(|l| {
            !l.is_empty()
                && *l != "WEBVTT"
                && !l.starts_with("WEBVTT")
                && !l.starts_with("X-TIMESTAMP-MAP")
        })
        .map(|l| l.into())
        .collect()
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

const HOST: &str = "http://vod.test";

fn hls_uris(engine: &Engine, master_url: &str, body: &[u8]) -> (Vec<String>, Vec<String>) {
    let mut listed = Vec::new();
    let mut probes = Vec::new();
    let master = text(body);
    for line in master.lines() {
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        if let Some(start) = line.find("URI=\"") {
            let rest = &line[start + 5..];
            if let Some(end) = rest.find('"') {
                listed.push(resolve(master_url, &rest[..end]));
            }
            continue;
        }
        if !line.starts_with('#') {
            listed.push(resolve(master_url, line));
        }
    }
    let listed_copy = listed.clone();
    for url in listed_copy {
        let (status, body) = {
            let (s, _, b) = get(engine, &url.replace(HOST, ""));
            (s, b)
        };
        if status != 200 || body.is_empty() || !body.starts_with(b"#EXTM3U") {
            continue;
        }
        for line in text(&body).lines() {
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
    (listed, probes)
}

fn dash_uris(mpd_url: &str, body: &[u8]) -> (Vec<String>, Vec<String>) {
    let mut listed = Vec::new();
    let mut probes = Vec::new();
    let xml = text(body);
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
                listed.push(resolve(mpd_url, &cursor[..base_end]));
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
                    mpd_url,
                    &template_init.replace("$RepresentationID$", rep_id),
                ));
            }
            probes.push(resolve(
                mpd_url,
                &template_media
                    .replace("$RepresentationID$", rep_id)
                    .replace("$Number$", "1"),
            ));
        }
    }
    (listed, probes)
}

fn attribute<'a>(text: &'a str, name: &str) -> Option<&'a str> {
    let start = text.find(name)? + name.len();
    let rest = text[start..].strip_prefix('"')?;
    let end = rest.find('"')?;
    Some(&rest[..end])
}

fn probe(engine: &Engine, name: &str) -> MediaInfo {
    engine.probe(&Context::background(), name).unwrap()
}

#[test]
fn hls_subtitle_renditions() {
    let Some((name, dir)) = subtitle_mkv() else {
        return;
    };
    let engine = engine_for(dir.path());
    let (status, _, body) = get(&engine, &format!("/hls/{name}/master.m3u8"));
    assert_eq!(status, 200, "{}", text(&body));
    let master = text(&body);
    for want in [
        "#EXT-X-MEDIA:TYPE=SUBTITLES,GROUP-ID=\"subs\",NAME=\"English\",LANGUAGE=\"eng\"",
        "#EXT-X-MEDIA:TYPE=SUBTITLES,GROUP-ID=\"subs\",NAME=\"Japanese\",LANGUAGE=\"jpn\"",
        "URI=\"index-t1.m3u8\"",
        "URI=\"index-t2.m3u8\"",
        "URI=\"index-t3.m3u8\"",
        "URI=\"index-t4.m3u8\"",
        ",SUBTITLES=\"subs\"",
    ] {
        assert!(master.contains(want), "master missing {want:?}:\n{master}");
    }
    assert!(
        !master.contains("DEFAULT=YES"),
        "no subtitle rendition may be DEFAULT=YES without -dt:\n{master}"
    );
    assert!(master.contains(
        "NAME=\"Japanese\",LANGUAGE=\"jpn\",AUTOSELECT=YES,DEFAULT=NO,FORCED=YES,URI=\"index-t2.m3u8\""
    ));

    for n in 1..=4 {
        let path = format!("/hls/{name}/index-t{n}.m3u8");
        let (status, _, body) = get(&engine, &path);
        assert_eq!(status, 200, "{path}: {}", text(&body));
        let t = text(&body);
        assert!(t.contains(&format!("seg-1-t{n}.vtt")));
        assert!(!t.contains("#EXT-X-MAP"));
        assert!(t.ends_with("#EXT-X-ENDLIST\n"));
        assert!(t.contains("#EXT-X-TARGETDURATION:4"));
        let seg = format!("/hls/{name}/seg-1-t{n}.vtt");
        let (status, ct, seg_body) = get(&engine, &seg);
        assert_eq!(status, 200);
        assert!(!seg_body.is_empty());
        assert_eq!(ct, "text/vtt", "{seg}");
    }

    let (_, _, seg1) = get(&engine, &format!("/hls/{name}/seg-1-t1.vtt"));
    let s1 = text(&seg1);
    assert!(s1.contains("00:00:02.500 --> 00:00:04.000"));
    assert!(s1.contains("Boundary cue"));
    assert!(s1.contains("Hello <i>world</i> &amp; friends"));
    assert!(!s1.contains("Second cue"));
    let (_, _, seg2) = get(&engine, &format!("/hls/{name}/seg-2-t1.vtt"));
    assert!(text(&seg2).contains("00:00:05.000 --> 00:00:06.500"));

    let (_, _, ass) = get(&engine, &format!("/hls/{name}/seg-1-t3.vtt"));
    let ass = text(&ass);
    assert!(ass.contains("<i>Italic</i>"));
    assert!(ass.contains("next line"));

    assert_eq!(get(&engine, &format!("/hls/{name}/seg-9-t2.vtt")).0, 404);

    let (_, _, dt) = get(&engine, &format!("/hls/{name}/master-dt2.m3u8"));
    let dt = text(&dt);
    assert!(dt.contains("NAME=\"Japanese\",LANGUAGE=\"jpn\",AUTOSELECT=YES,DEFAULT=YES"));
    assert_eq!(dt.matches("TYPE=SUBTITLES").count(), 4);

    let (_, _, one) = get(&engine, &format!("/hls/{name}/master-v1-a1-t2.m3u8"));
    let one = text(&one);
    assert_eq!(one.matches("TYPE=SUBTITLES").count(), 1);
    assert!(one.contains("NAME=\"Japanese\""));

    for path in [
        format!("/hls/{name}/master-dt9.m3u8"),
        format!("/hls/{name}/master-t99.m3u8"),
        format!("/hls/{name}/master-t2.m3u8"),
    ] {
        assert_eq!(get(&engine, &path).0, 400, "{path}");
    }
    let (_, _, av) = get(&engine, &format!("/hls/{name}/index-v1-a1.m3u8"));
    assert!(!text(&av).contains(".vtt"));
}

#[test]
fn dash_subtitle_renditions() {
    // Spawns a child process (Go oracle, helper or ffmpeg): one slot from
    // the shared child pool for the test's whole body.
    let _slot = crate::test_support::child_slot();
    // A real encoder: one at a time across the whole suite, so the machine is
    // never running several ffmpeg encodes beside everything else.
    let _encoder = crate::test_support::serial_slot("real-encoder");
    let Some((name, dir)) = subtitle_mkv() else {
        return;
    };
    let engine = engine_for(dir.path());
    let (status, _, body) = get(&engine, &format!("/dash/{name}/manifest.mpd"));
    assert_eq!(status, 200, "{}", text(&body));
    let mpd = text(&body);
    for want in [
        "contentType=\"text\"",
        "mimeType=\"text/vtt\"",
        "<BaseURL>sub-t1.vtt</BaseURL>",
        "<BaseURL>sub-t2.vtt</BaseURL>",
        "<BaseURL>sub-t3.vtt</BaseURL>",
        "<BaseURL>sub-t4.vtt</BaseURL>",
        "<Role schemeIdUri=\"urn:mpeg:dash:role:2011\" value=\"subtitle\"/>",
    ] {
        assert!(mpd.contains(want), "MPD missing {want:?}:\n{mpd}");
    }
    assert_eq!(mpd.matches("contentType=\"text\"").count(), 4);

    for (path, want) in [
        (
            format!("/dash/{name}/sub-t1.vtt"),
            vec![
                "00:00:00.500 --> 00:00:02.000",
                "Hello <i>world</i> &amp; friends",
                "00:00:02.500 --> 00:00:04.000",
                "Boundary cue",
                "00:00:05.000 --> 00:00:06.500",
                "Second cue",
            ],
        ),
        (
            format!("/dash/{name}/sub-t2.vtt"),
            vec!["00:00:01.000 --> 00:00:02.500", "Konnichiwa"],
        ),
        (
            format!("/dash/{name}/sub-t3.vtt"),
            vec!["00:00:03.000 --> 00:00:04.500", "<i>Italic</i>"],
        ),
        (
            format!("/dash/{name}/sub-t4.vtt"),
            vec!["00:00:06.000 --> 00:00:07.000", "WebVTT cue one"],
        ),
    ] {
        let (status, ct, body) = get(&engine, &path);
        assert_eq!(status, 200, "{path}: {}", text(&body));
        assert_eq!(ct, "text/vtt", "{path}");
        assert!(body.starts_with(b"WEBVTT\n\n"), "{path}");
        for w in want {
            assert!(text(&body).contains(w), "{path} missing {w:?}");
        }
        if let Some(ffprobe) = ffprobe() {
            let d = tempfile::tempdir().unwrap();
            let file = d.path().join("sub.vtt");
            std::fs::write(&file, &body).unwrap();
            let out = Command::new(ffprobe)
                .args([
                    "-v",
                    "error",
                    "-show_entries",
                    "stream=codec_name",
                    "-of",
                    "csv=p=0",
                ])
                .arg(&file)
                .output()
                .unwrap();
            assert!(out.status.success(), "{path}: ffprobe failed");
            assert!(
                text(&out.stdout).contains("webvtt"),
                "{path}: ffprobe codec {:?}",
                text(&out.stdout)
            );
        }
    }

    let media_duration = mpd_duration(&mpd);
    assert!(
        media_duration.starts_with("PT10."),
        "mediaPresentationDuration = {media_duration:?}"
    );

    let (_, _, dt) = get(&engine, &format!("/dash/{name}/manifest-dt2.mpd"));
    let s = text(&dt);
    let i1 = s.find("<BaseURL>sub-t1.vtt</BaseURL>");
    let i2 = s.find("<BaseURL>sub-t2.vtt</BaseURL>");
    assert!(i1.is_some() && i2.is_some() && i2 < i1);
    assert_eq!(mpd_duration(&s), media_duration);

    let (_, _, only) = get(&engine, &format!("/dash/{name}/manifest-t2.mpd"));
    let so = text(&only);
    assert_eq!(so.matches("contentType=\"text\"").count(), 1);
    assert!(so.contains("<BaseURL>sub-t2.vtt</BaseURL>"));
    assert_eq!(mpd_duration(&so), media_duration);

    let (_, _, vo) = get(&engine, &format!("/dash/{name}/manifest-v1.mpd"));
    assert!(!text(&vo).contains("contentType=\"text\""));

    let info = probe(&engine, name);
    let mut formats = Vec::new();
    let mut subs = 0;
    for t in &info.tracks {
        if t.track_type != TRACK_SUBTITLE {
            continue;
        }
        subs += 1;
        formats.push(t.subtitle_format.clone());
    }
    assert_eq!(subs, 4);
    assert_eq!(formats.join(","), "srt,srt,ass,webvtt");
    for t in &info.tracks {
        if t.track_type == TRACK_SUBTITLE && t.number == 2 {
            assert!(t.forced && t.language == "jpn", "{t:?}");
        }
    }
}

#[test]
fn subtitle_location_conformance() {
    let Some((name, dir)) = subtitle_mkv() else {
        return;
    };
    let engine = engine_for(dir.path());
    let info = probe(&engine, name);
    let combos = [
        (1, 1, 0, true),
        (1, 1, 1, true),
        (1, 1, 2, true),
        (1, 1, 4, true),
        (1, 0, 2, true),
        (0, 0, 0, true),
        (0, 0, 1, false),
        (0, 0, 2, false),
        (0, 0, 4, false),
        (0, 1, 2, false),
    ];
    for (protocol, packager) in [
        (PROTOCOL_HLS, PACKAGER_FMP4),
        (PROTOCOL_HLS, PACKAGER_MPEGTS),
        (PROTOCOL_DASH, PACKAGER_FMP4),
    ] {
        for ((video, audio, subtitle, only), all_subtitles) in
            combos.into_iter().flat_map(|c| [(c, false), (c, true)])
        {
            let target = Target {
                protocol: protocol.into(),
                packager: packager.into(),
                video,
                audio,
                subtitle,
                only_selected: only,
                all_subtitles,
                ..Default::default()
            };
            let verdict = can_serve(&info, &target).unwrap();
            let loc = location(name, &target).unwrap();
            let (status, _) = {
                let (s, _, _) = get(&engine, &format!("/{loc}"));
                (s, ())
            };
            assert_eq!(
                status == 200,
                verdict.ok,
                "{target:?} ({loc}): handler {status}, CanServe {:?}",
                verdict.tracks
            );
        }
    }
}

#[test]
fn hls_subtitle_playlist_matches_media_grid() {
    let shapes: Vec<(&str, Option<(&'static str, tempfile::TempDir)>, i64)> = vec![
        ("late cues", subtitle_mkv(), 4),
        ("early cues", subtitle_mkv_early_cues(), 2),
    ];
    for (shape_name, fixture, subs) in shapes {
        let Some((name, dir)) = fixture else {
            continue;
        };
        let engine = engine_for(dir.path());
        for proto in ["hls", "hlsfmp4"] {
            let media_path = format!("/{proto}/{name}/index-v1-a1.m3u8");
            let (status, _, body) = get(&engine, &media_path);
            assert_eq!(status, 200, "{media_path}: {}", text(&body));
            let media = parse_playlist(&body);
            assert!(media.extinf.len() >= 2);
            assert_eq!(media.extinf.len(), media.segments.len());
            for n in 1..=subs {
                let sub_path = format!("/{proto}/{name}/index-t{n}.m3u8");
                let (status, _, body) = get(&engine, &sub_path);
                assert_eq!(status, 200, "{sub_path}: {}", text(&body));
                let sub = parse_playlist(&body);
                assert_eq!(sub.target, media.target, "{sub_path}");
                assert_eq!(sub.extinf, media.extinf, "{sub_path}");
                assert_eq!(sub.segments.len(), media.segments.len());
                for (i, seg) in sub.segments.iter().enumerate() {
                    assert_eq!(*seg, format!("seg-{}-t{n}.vtt", i + 1), "{sub_path}");
                    let seg_path = format!("/{proto}/{name}/{seg}");
                    let (status, ct, seg_body) = get(&engine, &seg_path);
                    assert_eq!(status, 200, "{seg_path}");
                    assert_eq!(ct, "text/vtt", "{seg_path}");
                    assert!(
                        seg_body.starts_with(b"WEBVTT") && seg_body.len() >= 10,
                        "{seg_path}: not WebVTT"
                    );
                }
                let next = format!("/{proto}/{name}/seg-{}-t{n}.vtt", sub.segments.len() + 1);
                assert_eq!(get(&engine, &next).0, 404, "{next}");
            }
        }
        if shape_name == "late cues" {
            let (_, _, seg1) = get(&engine, &format!("/hls/{name}/seg-1-t2.vtt"));
            assert!(!text(&seg1).contains("00:00:05.500"));
            let (status, _, seg2) = get(&engine, &format!("/hls/{name}/seg-2-t2.vtt"));
            assert_eq!(status, 200);
            assert!(text(&seg2).contains("00:00:05.500 --> 00:00:06.000"));
        } else {
            let (status, _, seg2) = get(&engine, &format!("/hls/{name}/seg-2-t1.vtt"));
            assert_eq!(status, 200);
            assert!(!text(&seg2).contains("-->"));
            assert!(seg2.starts_with(b"WEBVTT") && seg2.len() >= 10);
        }
    }
}

#[test]
fn subtitle_manifest_crawl() {
    let Some((name, dir)) = subtitle_mkv() else {
        return;
    };
    let engine = engine_for(dir.path());
    let master_url = format!("{HOST}/hls/{name}/master.m3u8");
    let (status, _, body) = get(&engine, &format!("/hls/{name}/master.m3u8"));
    assert_eq!(status, 200);
    let (listed, probes) = hls_uris(&engine, &master_url, &body);
    for want in [
        format!("{HOST}/hls/{name}/index-t1.m3u8"),
        format!("{HOST}/hls/{name}/index-t2.m3u8"),
    ] {
        assert!(
            listed.contains(&want),
            "master did not list {want}: {listed:?}"
        );
    }
    for url in listed.iter().chain(probes.iter()) {
        let (status, _, body) = get(&engine, &url.replace(HOST, ""));
        assert_eq!(status, 200, "{url}");
        assert!(!body.is_empty(), "{url}");
    }

    let mpd_url = format!("{HOST}/dash/{name}/manifest.mpd");
    let (status, _, body) = get(&engine, &format!("/dash/{name}/manifest.mpd"));
    assert_eq!(status, 200);
    let (dash_listed, dash_probes) = dash_uris(&mpd_url, &body);
    for url in dash_listed.iter().chain(dash_probes.iter()) {
        let (status, _, body) = get(&engine, &url.replace(HOST, ""));
        assert_eq!(status, 200, "{url}");
        assert!(!body.is_empty(), "{url}");
    }
}

#[test]
fn mov_text_renditions() {
    // Spawns a child process (Go oracle, helper or ffmpeg): one slot from
    // the shared child pool for the test's whole body.
    let _slot = crate::test_support::child_slot();
    // A real encoder: one at a time across the whole suite, so the machine is
    // never running several ffmpeg encodes beside everything else.
    let _encoder = crate::test_support::serial_slot("real-encoder");
    let Some((dir, mp4_name, mkv_name)) = mov_text_pair() else {
        return;
    };
    let engine = engine_ignoring_edit_lists(dir.path());

    let info = probe(&engine, mp4_name);
    assert_eq!(info.container, "mp4");
    assert_eq!(info.tracks.len(), 4);
    let want_subs = [(1, "eng", true), (2, "jpn", false)];
    let mut sub = 0;
    for t in &info.tracks {
        if t.track_type != TRACK_SUBTITLE {
            continue;
        }
        let (number, lang, def) = want_subs[sub];
        sub += 1;
        assert_eq!((t.number, t.language.as_str()), (number, lang));
        assert_eq!(
            (t.subtitle_format.as_str(), t.codec_name.as_str()),
            ("mov_text", "mov_text")
        );
        assert_eq!(t.default, def);
        assert!(!t.forced);
    }
    assert_eq!(sub, 2);

    let (status, _, body) = get(&engine, &format!("/hls/{mp4_name}/master.m3u8"));
    assert_eq!(status, 200, "{}", text(&body));
    let master = text(&body);
    for want in [
        "#EXT-X-MEDIA:TYPE=SUBTITLES,GROUP-ID=\"subs\",NAME=\"eng\",LANGUAGE=\"eng\"",
        "URI=\"index-t1.m3u8\"",
        "#EXT-X-MEDIA:TYPE=SUBTITLES,GROUP-ID=\"subs\",NAME=\"jpn\",LANGUAGE=\"jpn\"",
        "URI=\"index-t2.m3u8\"",
        ",SUBTITLES=\"subs\"",
    ] {
        assert!(master.contains(want), "master missing {want:?}:\n{master}");
    }
    assert!(!master.contains("DEFAULT=YES"));

    let (_, _, dt2) = get(&engine, &format!("/hls/{mp4_name}/master-dt2.m3u8"));
    let dt2 = text(&dt2);
    assert!(dt2.contains("NAME=\"jpn\",LANGUAGE=\"jpn\",AUTOSELECT=YES,DEFAULT=YES"));
    assert!(dt2.contains("NAME=\"eng\",LANGUAGE=\"eng\",AUTOSELECT=NO,DEFAULT=NO"));
    let (_, _, only) = get(&engine, &format!("/hls/{mp4_name}/master-v1-a1-t2.m3u8"));
    let only = text(&only);
    assert!(only.contains("URI=\"index-t2.m3u8\""));
    assert!(!only.contains("URI=\"index-t1.m3u8\""));

    for n in 1..=2 {
        let path = format!("/hls/{mp4_name}/index-t{n}.m3u8");
        let (status, _, body) = get(&engine, &path);
        assert_eq!(status, 200, "{path}: {}", text(&body));
        assert!(text(&body).contains(&format!("seg-1-t{n}.vtt")));
        assert!(!text(&body).contains("#EXT-X-MAP"));
    }

    let (status, ct, seg) = get(&engine, &format!("/hls/{mp4_name}/seg-1-t1.vtt"));
    assert_eq!(status, 200);
    assert_eq!(ct, "text/vtt");
    for want in [
        "00:00:00.500 --> 00:00:02.000",
        "Hello world",
        "00:00:02.500 --> 00:00:04.000",
        "Second cue",
    ] {
        assert!(text(&seg).contains(want), "missing {want:?}");
    }

    let (status, _, mpd) = get(&engine, &format!("/dash/{mp4_name}/manifest.mpd"));
    assert_eq!(status, 200);
    for want in [
        "contentType=\"text\"",
        "lang=\"eng\"",
        "lang=\"jpn\"",
        "<BaseURL>sub-t1.vtt</BaseURL>",
        "<BaseURL>sub-t2.vtt</BaseURL>",
    ] {
        assert!(text(&mpd).contains(want), "manifest missing {want:?}");
    }
    let (status, _, whole) = get(&engine, &format!("/dash/{mp4_name}/sub-t1.vtt"));
    assert_eq!(status, 200);
    assert!(text(&whole).contains("Second cue"));

    if let Some(ffprobe) = ffprobe() {
        for (fname, body) in [("seg-1-t1.vtt", &seg), ("sub-t1.vtt", &whole)] {
            let d = tempfile::tempdir().unwrap();
            let path = d.path().join(fname);
            std::fs::write(&path, body).unwrap();
            let out = Command::new(&ffprobe)
                .args(["-v", "error", "-f", "webvtt"])
                .arg(&path)
                .output()
                .unwrap();
            assert!(
                out.status.success(),
                "ffprobe {fname}: {}",
                text(&out.stderr)
            );
        }
    }

    for template in ["/hls/{}/seg-1-t1.vtt", "/dash/{}/sub-t1.vtt"] {
        let mp4_path = template.replace("{}", mp4_name);
        let mkv_path = template.replace("{}", mkv_name);
        let (ms, _, mb) = get(&engine, &mp4_path);
        let (ks, _, kb) = get(&engine, &mkv_path);
        assert_eq!((ms, ks), (200, 200));
        assert_eq!(
            vtt_cue_lines(&mb).join("\n"),
            vtt_cue_lines(&kb).join("\n"),
            "{template}: MP4 and MKV cue sets differ"
        );
    }
}

#[test]
fn unconverted_mp4_text_tracks_are_listed_not_served() {
    let Some(corpus) = std::env::var_os("VOD_TEST_CORPUS") else {
        return;
    };
    let data = match std::fs::read(std::path::Path::new(&corpus).join("avc_aac_movtext.mp4")) {
        Ok(d) => d,
        Err(_) => return,
    };
    for (fourcc, format) in [
        ("wvtt", "wvtt"),
        ("stpp", "ttml"),
        ("c608", "cea608"),
        ("c708", "cea608"),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let name = "m.mp4";
        let replaced: Vec<u8> = replace_all(&data, b"tx3g", fourcc.as_bytes());
        std::fs::write(dir.path().join(name), replaced).unwrap();
        let engine = engine_for(dir.path());
        let info = probe(&engine, name);
        let mut subs = 0;
        for t in &info.tracks {
            if t.track_type != TRACK_SUBTITLE {
                continue;
            }
            subs += 1;
            assert_eq!(t.subtitle_format, format, "{fourcc}");
        }
        assert_eq!(subs, 2, "{fourcc}");

        let (status, _, master) = get(&engine, &format!("/hls/{name}/master.m3u8"));
        assert_eq!(status, 200);
        assert!(
            !text(&master).contains("TYPE=SUBTITLES"),
            "master advertises {fourcc}"
        );
        let (status, _, mpd) = get(&engine, &format!("/dash/{name}/manifest.mpd"));
        assert_eq!(status, 200);
        assert!(
            !text(&mpd).contains("contentType=\"text\""),
            "MPD advertises {fourcc}"
        );
    }
}

fn replace_all(data: &[u8], from: &[u8], to: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(data.len());
    let mut i = 0;
    while i < data.len() {
        if data[i..].starts_with(from) {
            out.extend_from_slice(to);
            i += from.len();
        } else {
            out.push(data[i]);
            i += 1;
        }
    }
    out
}

#[test]
fn mov_text_probe_reads_only_subtitle_samples() {
    let Some((dir, mp4_name, _)) = mov_text_pair() else {
        return;
    };
    let size = std::fs::metadata(dir.path().join(mp4_name)).unwrap().len() as i64;
    let counting = Arc::new(crate::source::sourcetest::CountingSource::new(Arc::new(
        crate::source::DirSource::new(dir.path().to_string_lossy().into_owned()),
    )));
    let engine = new(Options {
        source: Some(counting.clone()),
        ..Default::default()
    })
    .unwrap();
    probe(&engine, mp4_name);
    assert!(
        counting.bytes_read() <= size,
        "Probe read {} bytes > file size {size}",
        counting.bytes_read()
    );
}

/// Remuxes `name` in `dir` into `out` with ffmpeg, mapping `maps` and adding
/// `extra` inputs before them. No re-encode.
fn remux_copy(dir: &Path, name: &str, extra: &[&str], maps: &[&str], out: &str) -> Option<()> {
    let ffmpeg = ffmpeg()?;
    let mut cmd = Command::new(ffmpeg);
    cmd.args(["-v", "error", "-y", "-i"]).arg(dir.join(name));
    for input in extra {
        cmd.args(["-i", input]);
    }
    for map in maps {
        cmd.args(["-map", map]);
    }
    let output = cmd.args(["-c", "copy"]).arg(dir.join(out)).output().ok()?;
    output.status.success().then_some(())
}

/// The SUBTITLES renditions of an HLS master, as (URI, DEFAULT value) pairs
/// in master order.
fn subtitle_renditions(master: &str) -> Vec<(String, String)> {
    master
        .lines()
        .filter(|l| l.starts_with("#EXT-X-MEDIA:TYPE=SUBTITLES"))
        .map(|l| {
            let default = l.split(',').find_map(|a| a.strip_prefix("DEFAULT="));
            (
                attribute(l, "URI=").unwrap_or_default().to_string(),
                default.unwrap_or_default().to_string(),
            )
        })
        .collect()
}

/// A Target with AllSubtitles answers with a master that lists every text
/// subtitle track, the selected one as the only default, on every route and
/// with a converted video. A file without subtitles still answers.
#[test]
fn all_subtitles_manifests() {
    let _slot = crate::test_support::child_slot();
    let _encoder = crate::test_support::serial_slot("real-encoder");
    let Some((name, dir)) = subtitle_mkv() else {
        return;
    };
    remux_copy(dir.path(), name, &[], &["0:v", "0:a"], "plain.mkv").unwrap();
    let engine = new(Options {
        root: dir.path().to_string_lossy().into_owned(),
        transcode: TranscodeOptions {
            ffmpeg_path: ffmpeg().unwrap(),
            storage: STORAGE_MEMORY.into(),
            ..Default::default()
        },
        ..Default::default()
    })
    .unwrap();
    let h360 = TranscodeSpec {
        video_codec: "h264".into(),
        max_height: 360,
        max_bitrate_bps: 1_000_000,
        ..Default::default()
    };
    let target = |packager: &str, subtitle, transcode: Option<TranscodeSpec>| Target {
        video: 1,
        audio: 1,
        subtitle,
        only_selected: true,
        all_subtitles: true,
        transcode,
        ..Target::new(PROTOCOL_HLS, packager)
    };
    for (label, tgt) in [
        ("fmp4", target(PACKAGER_FMP4, 2, None)),
        ("ts", target(PACKAGER_MPEGTS, 2, None)),
        ("fmp4 off", target(PACKAGER_FMP4, 0, None)),
        (
            "fmp4 converted",
            target(PACKAGER_FMP4, 2, Some(h360.clone())),
        ),
        (
            "ts converted off",
            target(PACKAGER_MPEGTS, 0, Some(h360.clone())),
        ),
    ] {
        let loc = location(name, &tgt).unwrap();
        let (status, _, body) = get(&engine, &format!("/{loc}"));
        assert_eq!(status, 200, "{label}: {loc}: {}", text(&body));
        let master = text(&body);
        let renditions = subtitle_renditions(&master);
        let uris: Vec<_> = renditions.iter().map(|(u, _)| u.as_str()).collect();
        let token = tgt
            .transcode
            .as_ref()
            .map(|s| format!("-{}", s.to_spec().token()))
            .unwrap_or_default();
        let want: Vec<_> = (1..=4).map(|n| format!("index-t{n}{token}.m3u8")).collect();
        assert_eq!(uris, want, "{label}: every text track listed:\n{master}");
        for (n, (uri, default)) in (1..=4).zip(&renditions) {
            let want = if n == tgt.subtitle { "YES" } else { "NO" };
            assert_eq!(default, want, "{label}: {uri} DEFAULT:\n{master}");
        }
    }

    // DASH has no default flag: the selected text set comes first.
    let dash = Target {
        protocol: PROTOCOL_DASH.into(),
        packager: PACKAGER_FMP4.into(),
        ..target(PACKAGER_FMP4, 3, None)
    };
    let loc = location(name, &dash).unwrap();
    let (status, _, body) = get(&engine, &format!("/{loc}"));
    assert_eq!(status, 200, "{loc}: {}", text(&body));
    let mpd = text(&body);
    assert_eq!(mpd.matches("contentType=\"text\"").count(), 4, "{mpd}");
    let first = mpd.find("<BaseURL>sub-t").unwrap();
    assert!(mpd[first..].starts_with("<BaseURL>sub-t3.vtt"), "{mpd}");

    // A default that is not a listed text track is a bad request, converted
    // or not.
    for path in [
        format!("/hlsfmp4/{name}/master-v1-a1-t-dt9.m3u8"),
        format!("/hlsfmp4/{name}/master-v1-a1-t-dt9-qh360r1000.m3u8"),
    ] {
        assert_eq!(get(&engine, &path).0, 400, "{path}");
    }

    // Without subtitle tracks the bare t selects none and the stream still
    // answers, remuxed or converted.
    for tgt in [
        target(PACKAGER_FMP4, 0, None),
        target(PACKAGER_FMP4, 0, Some(h360)),
    ] {
        let loc = location("plain.mkv", &tgt).unwrap();
        let (status, _, body) = get(&engine, &format!("/{loc}"));
        assert_eq!(status, 200, "{loc}: {}", text(&body));
        assert!(subtitle_renditions(&text(&body)).is_empty());
    }
}

/// Picture subtitles (PGS) are not in an AllSubtitles master: only the text
/// tracks are listed, beside a selected text default.
#[test]
fn all_subtitles_skips_picture_tracks() {
    let _slot = crate::test_support::child_slot();
    let _encoder = crate::test_support::serial_slot("real-encoder");
    let Some(corpus) = std::env::var_os("VOD_TEST_CORPUS") else {
        return;
    };
    let pgs = Path::new(&corpus).join("avc_aac_pgs.mkv");
    let Some((name, dir)) = subtitle_mkv() else {
        return;
    };
    remux_copy(
        dir.path(),
        name,
        &[pgs.to_str().unwrap()],
        &["0", "1:s"],
        "mixed.mkv",
    )
    .unwrap();
    let engine = engine_for(dir.path());
    let info = probe(&engine, "mixed.mkv");
    let pgs_number = info
        .tracks
        .iter()
        .find(|t| t.codec_name == "hdmv_pgs_subtitle")
        .map(|t| t.number)
        .unwrap();
    assert_eq!(pgs_number, 5);
    let target = Target {
        video: 1,
        audio: 1,
        subtitle: 2,
        only_selected: true,
        all_subtitles: true,
        ..Target::new(PROTOCOL_HLS, PACKAGER_FMP4)
    };
    assert!(can_serve(&info, &target).unwrap().ok);
    let loc = location("mixed.mkv", &target).unwrap();
    let (status, _, body) = get(&engine, &format!("/{loc}"));
    assert_eq!(status, 200, "{loc}: {}", text(&body));
    let master = text(&body);
    let uris: Vec<_> = subtitle_renditions(&master)
        .into_iter()
        .map(|(u, _)| u)
        .collect();
    assert_eq!(
        uris,
        (1..=4)
            .map(|n| format!("index-t{n}.m3u8"))
            .collect::<Vec<_>>(),
        "{master}"
    );
    // A selected picture track is still refused: it cannot be a rendition.
    let picked = Target {
        subtitle: pgs_number,
        ..target
    };
    assert!(!can_serve(&info, &picked).unwrap().ok);
}
