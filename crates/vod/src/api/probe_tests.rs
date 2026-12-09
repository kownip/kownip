//! Ports of probe_test.go: the Probe mapper's corpus facts, goldens and
//! ownership contract.
use super::probe::*;
use super::types::*;
use crate::context::Context;
use crate::httpx;
use crate::media;
use crate::source::{sourcetest, DirSource, Source};
use crate::test_support::json_numbers_as_f64;
use serde::Deserialize;
use std::collections::BTreeMap;
use std::process::Command;
use std::sync::Arc;

fn corpus_dir() -> Option<String> {
    std::env::var_os("VOD_TEST_CORPUS").map(|path| path.to_string_lossy().into_owned())
}

fn golden_dir() -> std::path::PathBuf {
    std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("testdata/probe")
}

#[test]
fn probe_corpus_goldens() {
    let Some(dir) = corpus_dir() else {
        return;
    };
    let mut checked = 0;
    let mut entries: Vec<_> = std::fs::read_dir(golden_dir())
        .unwrap()
        .filter_map(|entry| entry.ok())
        .collect();
    entries.sort_by_key(|entry| entry.file_name());
    for entry in entries {
        let name = entry.file_name().to_string_lossy().into_owned();
        let Some(file) = name.strip_suffix(".json") else {
            continue;
        };
        if !std::path::Path::new(&dir).join(file).exists() {
            continue;
        }
        let engine = httpx::Engine::new(Arc::new(DirSource::new(dir.clone())), 4000).unwrap();
        let (asset, version) = engine
            .probe_asset(&Context::background(), file)
            .unwrap_or_else(|error| panic!("ProbeAsset({file}): {error}"));
        let mut info = media_info_from_asset(&asset, &version);
        // Version is the File's (size, mtime, inode) fingerprint; a golden must
        // not depend on checkout metadata.
        info.version = "normalised".into();
        let want = std::fs::read_to_string(golden_dir().join(&name)).unwrap();
        assert_eq!(
            json_numbers_as_f64(serde_json::to_value(&info).unwrap()),
            json_numbers_as_f64(serde_json::from_str(&want).unwrap()),
            "golden {name} differs"
        );
        checked += 1;
    }
    assert!(checked > 0, "VOD_TEST_CORPUS set but no golden matched");
}

/// TestProbeReturnsFileVersion: the DTO's version is the one the held File
/// reported, not a cache or mtime approximation.
#[test]
fn probe_returns_file_version() {
    let Some(dir) = corpus_dir() else {
        return;
    };
    const NAME: &str = "avc_aac.mp4";
    let source = DirSource::new(dir.clone());
    let file = source
        .open(&Context::background(), &crate::source::Id::from(NAME))
        .unwrap();
    let want = file.version();
    let _ = file.close();
    assert!(!want.is_empty(), "DirSource returned an empty version");
    let engine = httpx::Engine::new(Arc::new(DirSource::new(dir)), 4000).unwrap();
    let (_, got) = engine.probe_asset(&Context::background(), NAME).unwrap();
    assert_eq!(got, want);
}

/// TestProbeDoesNotTouchCache: a library scan must neither populate nor evict
/// the serving cache and must not advance LoadCount.
#[test]
fn probe_does_not_touch_cache() {
    let Some(dir) = corpus_dir() else {
        return;
    };
    const NAME: &str = "avc_aac.mp4";
    let engine = httpx::Engine::new(Arc::new(DirSource::new(dir)), 4000).unwrap();
    let ctx = Context::background();
    engine.probe_asset(&ctx, NAME).unwrap();
    let (hits, misses, evictions) = engine.cache.stats();
    assert_eq!(
        (hits, misses, evictions),
        (0, 0, 0),
        "cold probe touched the cache"
    );
    assert_eq!(engine.load_count(), 0, "cold probe advanced LoadCount");

    // Warm the cache through the serving path, then probe repeatedly.
    let cached = engine.load_asset(&ctx, NAME).unwrap();
    let (hits, misses, evictions) = engine.cache.stats();
    let loads = engine.load_count();
    for _ in 0..5 {
        engine.probe_asset(&ctx, NAME).unwrap();
    }
    assert_eq!(engine.cache.stats(), (hits, misses, evictions));
    assert_eq!(engine.load_count(), loads);
    let again = engine.load_asset(&ctx, NAME).unwrap();
    assert_eq!(
        again.version(),
        cached.version(),
        "probe evicted the cached asset"
    );
}

/// TestProbeClosesTheSourceFile: ProbeAsset opens one File and closes it before
/// returning.
#[test]
fn probe_closes_the_source_file() {
    let Some(dir) = corpus_dir() else {
        return;
    };
    const NAME: &str = "avc_aac.mp4";
    let tracker = Arc::new(sourcetest::CloseTracker::new(Arc::new(DirSource::new(dir))));
    let engine = httpx::Engine::new(tracker.clone(), 4000).unwrap();
    engine.probe_asset(&Context::background(), NAME).unwrap();
    assert_eq!((tracker.opens(), tracker.closes()), (1, 1));
}

/// TestProbeMKVReadsAtMostFileSize (test-plan #11): a counting File must see no
/// more bytes than the file holds, even for a cold full-range MKV parse.
#[test]
fn probe_mkv_reads_at_most_file_size() {
    let Some(dir) = corpus_dir() else {
        return;
    };
    for name in [
        "avc_aac.mkv",
        "avc_aac_nocues.mkv",
        "avc_aac_subs.mkv",
        "avc_flac.mkv",
        "vp9_opus.mkv",
    ] {
        let path = std::path::Path::new(&dir).join(name);
        let Ok(metadata) = std::fs::metadata(&path) else {
            continue;
        };
        let counting = Arc::new(sourcetest::CountingSource::new(Arc::new(DirSource::new(
            dir.clone(),
        ))));
        let engine = httpx::Engine::new(counting.clone(), 4000).unwrap();
        engine
            .probe_asset(&Context::background(), name)
            .unwrap_or_else(|error| panic!("ProbeAsset({name}): {error}"));
        let bytes = counting.bytes_read();
        assert!(
            bytes <= metadata.len() as i64,
            "{name}: Probe read {bytes} bytes, file is {}",
            metadata.len()
        );
        assert!(
            counting.read_at_calls() > 0,
            "{name}: Probe made no ReadAt calls"
        );
    }
}

/// TestProbeContainerNameWebM: the EBML DocType is retained.
#[test]
fn probe_container_name_webm() {
    let mut asset = httpx::Asset {
        id: crate::source::Id::default(),
        version: String::new(),
        file_size: 0,
        mod_time: crate::gotime::Time::zero(),
        data: Vec::new(),
        frame_window: Vec::new(),
        moov: Vec::new(),
        has_stss: false,
        format: media::FormatId::MKV,
        doc_type: Vec::new(),
        tracks: Vec::new(),
        duration_millis: 0,
        subtitle: None,
        subtitle_docs: Default::default(),
        index_presence: Default::default(),
        mkv_lazy: None,
    };
    for (format, doc, want) in [
        (media::FormatId::MP4, "", "mp4"),
        (media::FormatId::MKV, "matroska", "matroska"),
        (media::FormatId::MKV, "webm", "webm"),
        (media::FormatId::WebVTT, "", "webvtt"),
    ] {
        asset.format = format;
        asset.doc_type = doc.as_bytes().to_vec();
        assert_eq!(container_name(&asset), want);
    }
}

/// TestProbeSubtitleFormatMapping pins every subtitle codec's DTO format.
#[test]
fn probe_subtitle_format_mapping() {
    for (codec, want) in [
        (media::CodecId::WebVTT, "webvtt"),
        (media::CodecId::SRT, "srt"),
        (media::CodecId::ASS, "ass"),
        (media::CodecId::SSA, "ssa"),
        (media::CodecId::MovText, "mov_text"),
        (media::CodecId::TTML, "ttml"),
        (media::CodecId::CEA608, "cea608"),
        (media::CodecId::PGS, "pgs"),
        (media::CodecId::VobSub, "vobsub"),
        (media::CodecId::DVBSub, "dvb"),
        (media::CodecId::AAC, ""),
    ] {
        assert_eq!(probe_subtitle_format(codec), want, "{codec:?}");
    }
}

/// TestProbeRawSubtitle: an MKV PGS track names its .sup route from its 1-based
/// per-type number; every other track carries no name.
#[test]
fn probe_raw_subtitle() {
    let pgs = |index: u32| media::Track {
        index,
        media_info: media::MediaInfo {
            media_type: media::MediaType::Subtitle,
            codec_id: media::CodecId::PGS,
            ..Default::default()
        },
        ..Default::default()
    };
    let srt = media::Track {
        media_info: media::MediaInfo {
            media_type: media::MediaType::Subtitle,
            codec_id: media::CodecId::SRT,
            ..Default::default()
        },
        ..Default::default()
    };
    let avc = media::Track {
        media_info: media::MediaInfo {
            media_type: media::MediaType::Video,
            codec_id: media::CodecId::AVC,
            ..Default::default()
        },
        ..Default::default()
    };
    for (format, track, want) in [
        (media::FormatId::MKV, pgs(0), "sub-t1.sup"),
        (media::FormatId::MKV, pgs(1), "sub-t2.sup"),
        (media::FormatId::MP4, pgs(0), ""),
        (media::FormatId::MKV, srt, ""),
        (media::FormatId::MKV, avc, ""),
    ] {
        assert_eq!(
            probe_track(0, format, &track).raw_subtitle,
            want,
            "{format:?} track {}",
            track.index
        );
    }
}

/// TestProbeMP4WebVTTIsNotServable.
#[test]
fn probe_mp4_webvtt_is_not_servable() {
    let track = media::Track {
        media_info: media::MediaInfo {
            media_type: media::MediaType::Subtitle,
            codec_id: media::CodecId::WebVTT,
            ..Default::default()
        },
        ..Default::default()
    };
    assert_eq!(
        probe_track(0, media::FormatId::MP4, &track).subtitle_format,
        "wvtt"
    );
    assert_eq!(
        probe_track(0, media::FormatId::MKV, &track).subtitle_format,
        "webvtt"
    );
}

/// TestProbeEmbeddedSubtitles: the ffmpeg-generated fixture's SRT/ASS/WebVTT
/// tracks carry their format, language, title and flags.
#[test]
fn probe_embedded_subtitles() {
    // Spawns a child process (Go oracle, helper or ffmpeg): one slot from
    // the shared child pool for the test's whole body.
    let _slot = crate::test_support::child_slot();
    // A real encoder: one at a time across the whole suite, so the machine is
    // never running several ffmpeg encodes beside everything else.
    let _encoder = crate::test_support::serial_slot("real-encoder");
    use std::process::Command;
    if Command::new("ffmpeg")
        .arg("-version")
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .is_err()
    {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let write = |name: &str, content: &str| {
        let path = dir.path().join(name);
        std::fs::write(&path, content).unwrap();
        path
    };
    const SRT: &str =
        "1\n00:00:00,500 --> 00:00:02,000\nHello\n\n2\n00:00:02,500 --> 00:00:04,000\nSecond cue\n";
    const ASS: &str = "[Script Info]\nScriptType: v4.00+\nPlayResX: 640\nPlayResY: 360\n\n[V4+ Styles]\nFormat: Name, Fontname, Fontsize, PrimaryColour, SecondaryColour, OutlineColour, BackColour, Bold, Italic, Underline, StrikeOut, ScaleX, ScaleY, Spacing, Angle, BorderStyle, Outline, Shadow, Alignment, MarginL, MarginR, MarginV, Encoding\nStyle: Default,Arial,16,&Hffffff,&Hffffff,&H0,&H0,0,0,0,0,100,100,0,0,1,1,0,2,10,10,10,0\n\n[Events]\nFormat: Layer, Start, End, Style, Name, MarginL, MarginR, MarginV, Effect, Text\nDialogue: 0,0:00:00.50,0:00:02.00,Default,,0,0,0,,{\\i1}Italic{\\i0}\nDialogue: 0,0:00:02.50,0:00:04.00,Default,,0,0,0,,Second\n";
    const VTT: &str = "WEBVTT\n\n00:00:00.600 --> 00:00:02.100\nWebVTT cue one\n\n00:00:02.600 --> 00:00:04.000\nWebVTT cue two\n";
    let en = write("en.srt", SRT);
    let jp = write("jp.srt", &SRT.replace("Hello", "Konnichiwa"));
    let ass = write("a.ass", ASS);
    let vtt = write("w.vtt", VTT);
    let out = dir.path().join("subs.mkv");
    let status = Command::new("ffmpeg")
        .args([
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
        ])
        .arg(&en)
        .arg(&jp)
        .arg(&ass)
        .arg(&vtt)
        .args([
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
            "-metadata:s:s:0",
            "language=eng",
            "-metadata:s:s:1",
            "language=jpn",
            "-disposition:s:1",
            "forced",
            "-metadata:s:s:2",
            "language=eng",
            "-metadata:s:s:2",
            "title=Styled",
            "-metadata:s:s:3",
            "language=eng",
            "-metadata:s:s:3",
            "title=Web",
            "-disposition:s:0",
            "default",
        ])
        .arg(&out)
        .output()
        .unwrap();
    if !status.status.success() {
        // Go skips when ffmpeg cannot mux the fixture.
        return;
    }
    let engine = httpx::Engine::new(
        Arc::new(DirSource::new(dir.path().to_string_lossy().into_owned())),
        4000,
    )
    .unwrap();
    let (asset, version) = engine
        .probe_asset(&Context::background(), "subs.mkv")
        .unwrap();
    let info = media_info_from_asset(&asset, &version);
    assert_eq!(info.tracks.len(), 6);
    let wants = [
        ("srt", "subrip", "eng", "", false, true, 1i64),
        ("srt", "subrip", "jpn", "", true, false, 2),
        ("ass", "ass", "eng", "Styled", false, false, 3),
        ("webvtt", "webvtt", "eng", "Web", false, false, 4),
    ];
    for (i, (format, codec_name, lang, title, forced, default, number)) in wants.iter().enumerate()
    {
        let got = &info.tracks[2 + i];
        assert_eq!(got.track_type, TRACK_SUBTITLE, "track {i}");
        assert_eq!(got.subtitle_format, *format, "track {i} format");
        assert_eq!(got.codec_name, *codec_name, "track {i} codec_name");
        assert!(got.codec.is_empty(), "track {i} codec = {:?}", got.codec);
        assert_eq!(got.language, *lang, "track {i} language");
        assert_eq!(got.title, *title, "track {i} title");
        assert_eq!(
            (got.forced, got.default),
            (*forced, *default),
            "track {i} flags"
        );
        assert_eq!(got.number, *number, "track {i} number");
        assert!(got.video.is_none() && got.audio.is_none());
    }
}

/// The public Probe mapper must keep the Go DTO's pinned corpus facts; the
/// goldens above cover the same fields, and this pins the values the audit
/// recorded for the engine to read.
#[test]
fn probe_public_engine_matches_goldens() {
    let Some(dir) = corpus_dir() else {
        return;
    };
    let engine = super::engine::new(super::engine::Options {
        root: dir,
        segment_duration_ms: 4000,
        ..Default::default()
    })
    .unwrap();
    let info = engine.probe(&Context::background(), "avc_aac.mp4").unwrap();
    assert_eq!(info.id, "avc_aac.mp4");
    assert_eq!(info.container, "mp4");
    assert_eq!(info.duration_ms, 12021);
    assert_eq!(info.bitrate_bps, 2133700);
    assert!(info.extra.is_none(), "MP4 must not carry Extra");
    assert_eq!(info.tracks.len(), 2);
    let video = &info.tracks[0];
    assert_eq!(
        (
            video.track_type.as_str(),
            video.codec_name.as_str(),
            video.number
        ),
        (TRACK_VIDEO, "h264", 1)
    );
    assert_eq!(video.codec, "avc1.42c01e");
    assert_eq!(
        video
            .video
            .as_ref()
            .map(|v| (v.width, v.height, v.frame_rate)),
        Some((640, 360, 30.0))
    );
    // MKV carries Extra, never None there.
    let mkv = engine.probe(&Context::background(), "avc_aac.mkv").unwrap();
    assert_eq!(mkv.container, "matroska");
    assert!(mkv.extra.is_some());
}

/// The remaining pinned corpus rows, transcribed from audit §4.1/§4.2. These are
/// the same facts the Go table asserts; the goldens pin the full JSON.
#[test]
fn probe_corpus_pins() {
    let Some(dir) = corpus_dir() else {
        return;
    };
    let engine = httpx::Engine::new(Arc::new(DirSource::new(dir.clone())), 4000).unwrap();
    struct Want {
        name: &'static str,
        container: &'static str,
        duration_ms: u64,
        bitrate_bps: u64,
        tracks: usize,
    }
    for want in [
        Want {
            name: "avc_aac.mp4",
            container: "mp4",
            duration_ms: 12021,
            bitrate_bps: 2133700,
            tracks: 2,
        },
        Want {
            name: "avc_aac_2audio.mp4",
            container: "mp4",
            duration_ms: 12021,
            bitrate_bps: 2230791,
            tracks: 3,
        },
        Want {
            name: "avc_aac_allkey.mp4",
            container: "mp4",
            duration_ms: 12021,
            bitrate_bps: 3231494,
            tracks: 2,
        },
        Want {
            name: "avc_aac_faststart.mp4",
            container: "mp4",
            duration_ms: 12021,
            bitrate_bps: 2133700,
            tracks: 2,
        },
        Want {
            name: "avc_aac_negcts.mp4",
            container: "mp4",
            duration_ms: 12021,
            bitrate_bps: 911528,
            tracks: 2,
        },
        Want {
            name: "avc_aac_vfr.mp4",
            container: "mp4",
            duration_ms: 12021,
            bitrate_bps: 1965836,
            tracks: 2,
        },
        Want {
            name: "avc_ac3.mp4",
            container: "mp4",
            duration_ms: 12000,
            bitrate_bps: 2197263,
            tracks: 2,
        },
        Want {
            name: "hevc_aac.mp4",
            container: "mp4",
            duration_ms: 12021,
            bitrate_bps: 690131,
            tracks: 2,
        },
        Want {
            name: "tiny_3s.mp4",
            container: "mp4",
            duration_ms: 3021,
            bitrate_bps: 711962,
            tracks: 2,
        },
        Want {
            name: "vp9_opus.mp4",
            container: "mp4",
            duration_ms: 12007,
            bitrate_bps: 462200,
            tracks: 2,
        },
        Want {
            name: "bunny_qt.mov",
            container: "mp4",
            duration_ms: 10069,
            bitrate_bps: 2365517,
            tracks: 2,
        },
        Want {
            name: "avc_aac.mkv",
            container: "matroska",
            duration_ms: 12021,
            bitrate_bps: 2130951,
            tracks: 2,
        },
        Want {
            name: "avc_flac.mkv",
            container: "matroska",
            duration_ms: 12000,
            bitrate_bps: 2109197,
            tracks: 2,
        },
        Want {
            name: "vp9_opus.mkv",
            container: "matroska",
            duration_ms: 12008,
            bitrate_bps: 444428,
            tracks: 2,
        },
        Want {
            name: "avc_aac_nocues.mkv",
            container: "matroska",
            duration_ms: 12031,
            bitrate_bps: 2129893,
            tracks: 2,
        },
        Want {
            name: "avc_aac_subs.mkv",
            container: "matroska",
            duration_ms: 12021,
            bitrate_bps: 2131879,
            tracks: 5,
        },
        Want {
            name: "avc_aac_movtext.mp4",
            container: "mp4",
            duration_ms: 12021,
            bitrate_bps: 2134692,
            tracks: 4,
        },
        Want {
            name: "subs_en.vtt",
            container: "webvtt",
            duration_ms: 11000,
            bitrate_bps: 169,
            tracks: 1,
        },
    ] {
        let (asset, version, extra) = engine
            .probe_asset_extra(&Context::background(), want.name, true)
            .unwrap_or_else(|error| panic!("ProbeAsset({}): {error}", want.name));
        let info = media_info_from_asset_extra(&asset, &version, extra.as_ref());
        assert_eq!(info.container, want.container, "{}", want.name);
        assert_eq!(info.duration_ms, want.duration_ms, "{}", want.name);
        assert_eq!(info.bitrate_bps, want.bitrate_bps, "{}", want.name);
        assert_eq!(info.tracks.len(), want.tracks, "{}", want.name);
        assert!(!info.version.is_empty(), "{}", want.name);
        // The vfr fixture reports 0, never the min-frame rate (audit §4.2 #4).
        if want.name == "avc_aac_vfr.mp4" {
            assert_eq!(info.tracks[0].video.as_ref().unwrap().frame_rate, 0.0);
        }
        // MKV keeps one tick of tolerance (audit §4.2 #3).
        if want.name == "avc_aac.mkv" {
            let rate = info.tracks[0].video.as_ref().unwrap().frame_rate;
            assert!((rate - 1000.0 / 33.0).abs() < 1e-6, "{rate}");
        }
    }
}

/// ffprobe's JSON subset used by the two oracles below.
#[derive(Debug, Default, Deserialize)]
struct FfprobeOutput {
    #[serde(default)]
    streams: Vec<FfprobeStream>,
    #[serde(default)]
    format: FfprobeFormat,
}
#[derive(Debug, Default, Deserialize)]
struct FfprobeFormat {
    #[serde(default)]
    duration: Option<String>,
    #[serde(default)]
    tags: BTreeMap<String, String>,
}
#[derive(Debug, Default, Deserialize)]
struct FfprobeStream {
    #[serde(default)]
    index: i64,
    #[serde(default)]
    codec_type: String,
    #[serde(default)]
    codec_name: String,
    #[serde(default)]
    width: i64,
    #[serde(default)]
    height: i64,
    #[serde(default)]
    channels: i64,
    #[serde(default)]
    sample_rate: Option<String>,
    #[serde(default)]
    duration: Option<String>,
    #[serde(default)]
    tags: BTreeMap<String, String>,
}
#[derive(Debug, Default, Deserialize)]
struct FfprobeMeta {
    #[serde(default)]
    format: FfprobeMetaFormat,
    #[serde(default)]
    chapters: Vec<FfprobeChapter>,
    #[serde(default)]
    streams: Vec<FfprobeStream>,
}
#[derive(Debug, Default, Deserialize)]
struct FfprobeMetaFormat {
    #[serde(default)]
    tags: BTreeMap<String, String>,
}
#[derive(Debug, Default, Deserialize)]
struct FfprobeChapter {
    #[serde(default)]
    start: i64,
    #[serde(default)]
    end: i64,
    #[serde(default)]
    tags: BTreeMap<String, String>,
}

fn find_bin(name: &str) -> Option<String> {
    let path = std::env::var_os("PATH")?;
    std::env::split_paths(&path)
        .map(|dir| dir.join(name))
        .find(|p| p.is_file())
        .map(|p| p.to_string_lossy().into_owned())
}

fn ffprobe_json(ffprobe: &str, args: &[&str], path: &std::path::Path) -> String {
    let output = Command::new(ffprobe)
        .args(args)
        .arg(path)
        .output()
        .unwrap_or_else(|error| panic!("ffprobe {}: {error}", path.display()));
    assert!(
        output.status.success(),
        "ffprobe {}: {}",
        path.display(),
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout).expect("ffprobe JSON is UTF-8")
}

fn ffprobe_seconds(value: Option<&String>) -> Option<f64> {
    let value = value?;
    if value.is_empty() || value == "N/A" {
        return None;
    }
    value.parse().ok()
}

fn abs_millis(a: f64, b: f64) -> f64 {
    (a - b).abs()
}

fn edit_list_file(name: &str) -> bool {
    matches!(
        name,
        "avc_aac.mp4"
            | "avc_aac_2audio.mp4"
            | "avc_aac_allkey.mp4"
            | "avc_aac_faststart.mp4"
            | "avc_aac_negcts.mp4"
            | "avc_aac_vfr.mp4"
            | "hevc_aac.mp4"
            | "tiny_3s.mp4"
            | "vp9_opus.mp4"
            | "bunny_qt.mov"
    )
}

/// Port of `TestProbeMatchesFFprobe`: codec_name, dimensions, channels, sample
/// rate and duration against ffprobe (§4.2 methodology). ffprobe is an oracle
/// only; without it the test returns.
#[test]
fn probe_matches_ffprobe() {
    let Some(ffprobe) = find_bin("ffprobe") else {
        return;
    };
    let Some(dir) = corpus_dir() else {
        return;
    };
    let dir = std::path::PathBuf::from(dir);
    let engine = super::engine::new(super::engine::Options {
        root: dir.to_string_lossy().into_owned(),
        ..Default::default()
    })
    .unwrap();
    let ctx = Context::background();
    // The Go table is the same set as the committed probe goldens; iterate
    // those so the file list cannot silently shrink.
    let mut names: Vec<_> = std::fs::read_dir(golden_dir())
        .unwrap()
        .filter_map(|entry| entry.ok())
        .filter_map(|entry| {
            entry
                .file_name()
                .to_string_lossy()
                .strip_suffix(".json")
                .map(str::to_owned)
        })
        .collect();
    names.sort();
    for name in names {
        let path = dir.join(&name);
        if !path.exists() {
            continue;
        }
        let text = ffprobe_json(
            &ffprobe,
            &[
                "-v",
                "error",
                "-show_streams",
                "-show_format",
                "-of",
                "json",
            ],
            &path,
        );
        let probe: FfprobeOutput = serde_json::from_str(&text).unwrap();
        let av: Vec<_> = probe
            .streams
            .iter()
            .filter(|s| matches!(s.codec_type.as_str(), "video" | "audio" | "subtitle"))
            .collect();
        let info = engine
            .probe(&ctx, &name)
            .unwrap_or_else(|error| panic!("Probe({name}): {error}"));
        assert_eq!(
            av.len(),
            info.tracks.len(),
            "{name}: ffprobe streams vs Probe tracks"
        );
        for (i, stream) in av.iter().enumerate() {
            let got = &info.tracks[i];
            assert_eq!(got.codec_name, stream.codec_name, "{name} track {i} codec");
            if let Some(video) = &got.video {
                assert_eq!(
                    (video.width, video.height),
                    (stream.width, stream.height),
                    "{name} track {i} dimensions"
                );
            }
            if let Some(audio) = &got.audio {
                assert_eq!(audio.channels, stream.channels, "{name} track {i} channels");
                if let Some(rate) = ffprobe_seconds(stream.sample_rate.as_ref()) {
                    assert_eq!(
                        audio.sample_rate, rate as i64,
                        "{name} track {i} sample rate"
                    );
                }
            }
            if !matches!(stream.codec_type.as_str(), "video" | "audio") {
                continue;
            }
            if edit_list_file(&name) {
                continue;
            }
            if let Some(duration) = ffprobe_seconds(stream.duration.as_ref()) {
                assert!(
                    abs_millis(got.duration_ms as f64, duration * 1000.0) <= 100.0,
                    "{name} track {i} duration {}ms vs ffprobe {duration}s",
                    got.duration_ms
                );
            }
        }
        if let Some(duration) = ffprobe_seconds(probe.format.duration.as_ref()) {
            if info.container == "matroska" {
                assert!(
                    abs_millis(info.duration_ms as f64, duration * 1000.0) <= 100.0,
                    "{name} asset duration {}ms vs ffprobe format {duration}s",
                    info.duration_ms
                );
            }
        }
    }
}

fn meta_pairs(tags: &BTreeMap<String, String>, skip: &[&str]) -> Vec<String> {
    tags.iter()
        .filter(|(name, _)| !skip.contains(&name.as_str()))
        .map(|(name, value)| format!("{name}={value}"))
        .collect()
}

fn meta_item_pairs(tags: &[Tag], track: i64) -> Vec<String> {
    let mut out = Vec::new();
    for tag in tags {
        if tag.track_number != track {
            continue;
        }
        for item in &tag.items {
            out.push(format!("{}={}", item.name, item.value));
        }
    }
    out.sort();
    out
}

/// Port of `TestProbeMetaMatchesFFprobe`: the B1 metadata oracle, including the
/// other corpus Matroska/WebM files.
#[test]
fn probe_meta_matches_ffprobe() {
    let Some(ffprobe) = find_bin("ffprobe") else {
        return;
    };
    let Some(dir) = corpus_dir() else {
        return;
    };
    let dir = std::path::PathBuf::from(dir);
    let src = dir.parent().unwrap().join("src");
    const NAME: &str = "avc_aac_meta.mkv";
    if !dir.join(NAME).exists() {
        return;
    }
    let engine = super::engine::new(super::engine::Options {
        root: dir.to_string_lossy().into_owned(),
        ..Default::default()
    })
    .unwrap();
    let ctx = Context::background();
    let info = engine.probe(&ctx, NAME).unwrap();
    let extra = info.extra.as_ref().expect("Extra is None for Matroska");
    let text = ffprobe_json(
        &ffprobe,
        &[
            "-v",
            "error",
            "-show_format",
            "-show_chapters",
            "-show_streams",
            "-of",
            "json",
        ],
        &dir.join(NAME),
    );
    let want: FfprobeMeta = serde_json::from_str(&text).unwrap();

    assert_eq!(
        extra.title,
        want.format.tags.get("title").cloned().unwrap_or_default(),
        "Title"
    );
    assert_eq!(
        extra.writing_app,
        want.format.tags.get("encoder").cloned().unwrap_or_default(),
        "WritingApp"
    );
    assert_eq!(
        meta_item_pairs(&extra.tags, 0),
        meta_pairs(&want.format.tags, &["title", "encoder"]),
        "global tags"
    );
    for stream in &want.streams {
        if stream.tags.contains_key("filename") {
            continue;
        }
        assert_eq!(
            meta_item_pairs(&extra.tags, stream.index + 1),
            meta_pairs(&stream.tags, &["language", "title"]),
            "stream {} ({}) tags",
            stream.index,
            stream.codec_type
        );
    }
    assert!(
        meta_item_pairs(&extra.tags, 2).contains(&"COMMENT=per-stream tag".to_string()),
        "audio track tags: {:?}",
        meta_item_pairs(&extra.tags, 2)
    );

    assert_eq!(extra.chapters.len(), want.chapters.len(), "chapter count");
    for (i, chapter) in want.chapters.iter().enumerate() {
        let got = &extra.chapters[i];
        assert_eq!(
            (got.start_ms, got.end_ms),
            (
                (chapter.start / 1_000_000) as u64,
                (chapter.end / 1_000_000) as u64
            ),
            "chapter {i} times"
        );
        assert_eq!(
            got.title,
            chapter.tags.get("title").cloned().unwrap_or_default(),
            "chapter {i} title"
        );
        assert_eq!(got.edition, 1, "chapter {i} edition");
    }

    let mut want_attachments: Vec<&String> = Vec::new();
    for stream in &want.streams {
        if let Some(filename) = stream.tags.get("filename") {
            want_attachments.push(filename);
        }
    }
    assert_eq!(
        extra.attachments.len(),
        want_attachments.len(),
        "attachment count"
    );
    for (i, filename) in want_attachments.iter().enumerate() {
        let got = &extra.attachments[i];
        let mime = want
            .streams
            .iter()
            .find(|s| s.tags.get("filename") == Some(*filename))
            .and_then(|s| s.tags.get("mimetype"))
            .cloned()
            .unwrap_or_default();
        let size = std::fs::metadata(dir.parent().unwrap().join("src").join(filename))
            .unwrap()
            .len() as i64;
        assert_eq!(
            (
                got.index,
                got.name.as_str(),
                got.mime_type.as_str(),
                got.size_bytes
            ),
            (i as i64, filename.as_str(), mime.as_str(), size),
            "attachment {i}"
        );
    }

    for (i, filename) in want_attachments.iter().enumerate() {
        let mut reader = engine.read_attachment(&ctx, NAME, i as i64).unwrap();
        let got = reader.read_to_end().unwrap();
        let want_bytes = std::fs::read(src.join(filename)).unwrap();
        assert_eq!(got, want_bytes, "attachment {i} ({filename}) bytes");
    }
    for bad in [want_attachments.len() as i64, -1] {
        let error = match engine.read_attachment(&ctx, NAME, bad) {
            Ok(_) => panic!("ReadAttachment({bad}) succeeded"),
            Err(error) => error,
        };
        assert!(
            error.is(&crate::source::ERR_NOT_FOUND),
            "ReadAttachment({bad}) error {error} is not ErrNotFound"
        );
    }

    check_other_corpus_meta(&ffprobe, &engine, &dir, NAME);
}

/// Every other Matroska/WebM fixture probes and agrees with ffprobe on title,
/// chapter count and attachment count; MP4 and WebVTT fixtures leave Extra None.
fn check_other_corpus_meta(
    ffprobe: &str,
    engine: &super::engine::Engine,
    dir: &std::path::Path,
    skip: &str,
) {
    let ctx = Context::background();
    let mut entries: Vec<_> = std::fs::read_dir(dir)
        .unwrap()
        .filter_map(|entry| entry.ok())
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .collect();
    entries.sort();
    for name in entries {
        if name == skip || std::path::Path::new(&name).is_dir() {
            continue;
        }
        let ext = std::path::Path::new(&name)
            .extension()
            .map(|e| e.to_string_lossy().to_lowercase())
            .unwrap_or_default();
        if !matches!(ext.as_str(), "mkv" | "webm" | "mp4" | "vtt") {
            continue;
        }
        let info = engine
            .probe(&ctx, &name)
            .unwrap_or_else(|error| panic!("Probe({name}): {error}"));
        if ext == "mp4" || ext == "vtt" {
            assert!(info.extra.is_none(), "{name}: Extra for a {ext} file");
            continue;
        }
        let extra = info
            .extra
            .as_ref()
            .unwrap_or_else(|| panic!("{name}: Extra is None for Matroska/WebM"));
        let text = ffprobe_json(
            ffprobe,
            &[
                "-v",
                "error",
                "-show_format",
                "-show_chapters",
                "-show_streams",
                "-of",
                "json",
            ],
            &dir.join(&name),
        );
        let want: FfprobeMeta = serde_json::from_str(&text).unwrap();
        assert_eq!(
            extra.title,
            want.format.tags.get("title").cloned().unwrap_or_default(),
            "{name}: title"
        );
        assert_eq!(
            extra.chapters.len(),
            want.chapters.len(),
            "{name}: chapters"
        );
        let attachments = want
            .streams
            .iter()
            .filter(|s| s.tags.contains_key("filename"))
            .count();
        assert_eq!(extra.attachments.len(), attachments, "{name}: attachments");
    }
}

/// Matroska DateUTC counts nanoseconds from 2001-01-01T00:00:00Z. Expected
/// strings come from Go: time.Date(2001,1,1,0,0,0,0,time.UTC).Add(
/// time.Duration(n)).UTC().Format(time.RFC3339).
#[test]
fn extra_from_mkv_date_utc_uses_2001_epoch() {
    let table: [(i64, &str); 10] = [
        (0, "2001-01-01T00:00:00Z"),
        (1, "2001-01-01T00:00:00Z"),
        (-1, "2000-12-31T23:59:59Z"),
        (999_999_999, "2001-01-01T00:00:00Z"),
        (86_400_000_000_000, "2001-01-02T00:00:00Z"),
        (-86_400_000_000_000, "2000-12-31T00:00:00Z"),
        (774_000_000_000_000_000, "2025-07-12T08:00:00Z"),
        (743_640_960_000_000_000, "2024-07-25T22:56:00Z"),
        (i64::MAX, "2293-04-11T23:47:16Z"),
        (i64::MIN, "1708-09-22T00:12:43Z"),
    ];
    for (nanos, want) in table {
        let extra = crate::mkv::Extra {
            date_utc_nanos: Some(nanos),
            ..Default::default()
        };
        assert_eq!(extra_from_mkv(&extra).date_utc, want, "nanos {nanos}");
    }
    let none = crate::mkv::Extra::default();
    assert_eq!(extra_from_mkv(&none).date_utc, "");
}
