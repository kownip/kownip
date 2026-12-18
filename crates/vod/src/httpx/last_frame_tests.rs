//! The probe measures where each video and audio track's last frame starts
//! (`api::Track::last_frame_start`), the value a transcode of a Cues-loaded
//! Matroska file counts its segments from (`transcode_total_millis`).
//!
//! A Cues load reads the end of the file for it
//! (`MkvLazy::measure_last_frames`); a whole-file parse takes it from the
//! frame tables. The two must agree, and a Cues load that cannot read the end
//! fails the probe.
use super::*;
use crate::api::{media_info_from_asset, LastFrameStart, MediaInfo};
use crate::context::Context;
use crate::error::Error;
use crate::gotime::Time;
use crate::source::{DirSource, File, Id, Source};
use std::process::Command;
use std::sync::Arc;

fn find_bin(name: &str) -> Option<String> {
    let path = std::env::var_os("PATH")?;
    std::env::split_paths(&path)
        .map(|dir| dir.join(name))
        .find(|p| p.is_file())
        .map(|p| p.to_string_lossy().into_owned())
}

/// Runs ffmpeg in `dir` with `args`, writing `name`.
fn ffmpeg(ffmpeg: &str, dir: &std::path::Path, name: &str, args: &[&str]) {
    let out = Command::new(ffmpeg)
        .current_dir(dir)
        .args(["-v", "error", "-y"])
        .args(args)
        .arg(name)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "make {name}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
}

/// H.264 with B-frames and a key frame every `gop` frames (each a cue), and
/// an AAC track of its own length.
fn av_args(video_s: &str, audio_s: &str, gop: &str, filter: &str) -> Vec<String> {
    [
        "-f",
        "lavfi",
        "-i",
        &format!("testsrc2=size=160x90:rate=24:duration={video_s}"),
        "-f",
        "lavfi",
        "-i",
        &format!("sine=duration={audio_s}{filter}"),
        "-map",
        "0:v",
        "-map",
        "1:a",
        "-c:v",
        "libx264",
        "-preset",
        "veryfast",
        "-bf",
        "2",
        "-g",
        gop,
        "-pix_fmt",
        "yuv420p",
        "-c:a",
        "aac",
    ]
    .iter()
    .map(|s| s.to_string())
    .collect()
}

fn make(bin: &str, dir: &std::path::Path, name: &str, args: &[String]) {
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    ffmpeg(bin, dir, name, &args);
}

/// An engine whose Matroska files load through their Cues (as a file of
/// 256 MB or more does), or by a whole-file parse.
fn engine(source: Arc<dyn Source>, cues: bool) -> Engine {
    let mut engine = Engine::new(source, 4000).unwrap();
    if cues {
        engine.set_mkv_cues_min_size(0);
    } else {
        engine.set_mkv_cues_min_size(u64::MAX);
    }
    engine
}

fn probe(engine: &Engine, name: &str) -> crate::error::Result<MediaInfo> {
    let (asset, version) = engine.probe_asset(&Context::background(), name)?;
    Ok(media_info_from_asset(&asset, &version))
}

/// `(type, last_frame_start)` of each track.
fn last_frames(info: &MediaInfo) -> Vec<(String, Option<LastFrameStart>)> {
    info.tracks
        .iter()
        .map(|t| (t.track_type.clone(), t.last_frame_start))
        .collect()
}

/// The Cues load reads the end of the file and finds the same last frames
/// as the whole-file parse: a short file, the verify-kownip shape (audio past
/// the video), and audio that ends 8 s before the video, which takes the
/// measurement back across many cues.
#[test]
fn a_cues_load_measures_the_last_frames_a_whole_file_parse_has() {
    let Some(bin) = find_bin("ffmpeg") else {
        return;
    };
    let dir = tempfile::tempdir().unwrap();
    let files = [
        ("short.mkv", av_args("2", "2.02", "250", "")),
        ("late_audio.mkv", av_args("6", "6.03", "24", "")),
        ("early_audio.mkv", av_args("10", "1.5", "12", "")),
    ];
    for (name, args) in &files {
        make(&bin, dir.path(), name, args);
    }
    let source: Arc<dyn Source> = Arc::new(DirSource::new(dir.path().to_str().unwrap()));
    let (cues, whole) = (engine(source.clone(), true), engine(source, false));
    for (name, _) in &files {
        let lazy = probe(&cues, name).unwrap();
        let full = probe(&whole, name).unwrap();
        assert_eq!(last_frames(&lazy), last_frames(&full), "{name}");
        for (kind, frame) in last_frames(&full) {
            assert!(
                matches!(frame, Some(LastFrameStart::At { .. })),
                "{name} {kind}: {frame:?}"
            );
        }
    }
    // The audio of early_audio.mkv ends about 8.5 s before its video.
    let info = probe(&cues, "early_audio.mkv").unwrap();
    let at = |kind: &str| match info.tracks.iter().find(|t| t.track_type == kind) {
        Some(t) => match t.last_frame_start {
            Some(LastFrameStart::At { ticks, timescale }) => ticks * 1000 / i64::from(timescale),
            other => panic!("{kind}: {other:?}"),
        },
        None => panic!("no {kind} track"),
    };
    assert!((1400..1600).contains(&at("audio")), "audio {}", at("audio"));
    assert!(
        (9900..10000).contains(&at("video")),
        "video {}",
        at("video")
    );
}

/// A video or audio track with no frame stores `none`, on both load paths; a
/// subtitle track stores nothing.
#[test]
fn a_track_with_no_frames_has_none() {
    let Some(bin) = find_bin("ffmpeg") else {
        return;
    };
    let dir = tempfile::tempdir().unwrap();
    make(
        &bin,
        dir.path(),
        "silent.mkv",
        &av_args("3", "3", "24", ",atrim=end=0"),
    );
    let source: Arc<dyn Source> = Arc::new(DirSource::new(dir.path().to_str().unwrap()));
    for cues in [true, false] {
        let info = probe(&engine(source.clone(), cues), "silent.mkv").unwrap();
        let frames = last_frames(&info);
        assert_eq!(frames.len(), 2, "cues {cues}: {frames:?}");
        assert!(
            matches!(frames[0], (ref kind, Some(LastFrameStart::At { .. })) if kind == "video"),
            "cues {cues}: {frames:?}"
        );
        assert_eq!(
            frames[1],
            ("audio".to_string(), Some(LastFrameStart::NoFrames)),
            "cues {cues}"
        );
    }
    let json = serde_json::to_value(probe(&engine(source, true), "silent.mkv").unwrap()).unwrap();
    assert_eq!(json["tracks"][1]["last_frame_start"], "none");
}

/// A source whose files fail every read that reaches the last `tail` bytes,
/// as an on-demand file whose last articles are missing does.
struct FailingTail {
    dir: DirSource,
    tail: i64,
}

struct FailingFile {
    file: Box<dyn File>,
    from: i64,
}

impl Source for FailingTail {
    fn open(&self, ctx: &Context, id: &Id) -> crate::error::Result<Box<dyn File>> {
        let file = self.dir.open(ctx, id)?;
        let from = file.size() - self.tail;
        Ok(Box::new(FailingFile { file, from }))
    }
}

impl File for FailingFile {
    fn read_at(&self, buf: &mut [u8], off: i64) -> (usize, Option<Error>) {
        if off + buf.len() as i64 > self.from {
            return (0, Some(Error::new("the end of the file is missing")));
        }
        self.file.read_at(buf, off)
    }
    fn close(&self) -> crate::error::Result<()> {
        self.file.close()
    }
    fn size(&self) -> i64 {
        self.file.size()
    }
    fn mod_time(&self) -> Time {
        self.file.mod_time()
    }
    fn version(&self) -> String {
        self.file.version()
    }
}

/// The Cues at the front of the file, so that a Cues load reads nothing near
/// the end until the probe measures it.
fn front_cues(bin: &str, dir: &std::path::Path, name: &str) {
    let mut args = av_args("6", "6", "24", "");
    args.extend(["-reserve_index_space", "8192"].map(String::from));
    make(bin, dir, name, &args);
}

/// A read of the end of the file that fails fails the probe: no last frame
/// is stored, and the probe is tried again later. The same file still loads
/// to be served, which does not read the end.
#[test]
fn an_end_read_that_fails_fails_the_probe() {
    let Some(bin) = find_bin("ffmpeg") else {
        return;
    };
    let dir = tempfile::tempdir().unwrap();
    front_cues(&bin, dir.path(), "film.mkv");
    let root = dir.path().to_str().unwrap();
    let intact = engine(Arc::new(DirSource::new(root)), true);
    assert!(probe(&intact, "film.mkv").is_ok());

    let failing = Arc::new(engine(
        Arc::new(FailingTail {
            dir: DirSource::new(root),
            tail: 1024,
        }),
        true,
    ));
    let error = probe(&failing, "film.mkv").unwrap_err();
    assert!(
        error.to_string().contains("the end of the file is missing"),
        "{error}"
    );
    let master = failing.handle_request(&Request {
        method: "GET".into(),
        path: "/hls/film.mkv/master.m3u8".into(),
        ..Default::default()
    });
    assert_eq!(
        master.status,
        200,
        "{}",
        String::from_utf8_lossy(&master.body)
    );
}

/// A file shorter than its Matroska Segment (cut off, or still being
/// copied) fails the probe: its last cluster is not there to measure.
#[test]
fn a_cut_off_file_fails_the_probe() {
    let Some(bin) = find_bin("ffmpeg") else {
        return;
    };
    let dir = tempfile::tempdir().unwrap();
    front_cues(&bin, dir.path(), "whole.mkv");
    let bytes = std::fs::read(dir.path().join("whole.mkv")).unwrap();
    std::fs::write(dir.path().join("cut.mkv"), &bytes[..bytes.len() - 4096]).unwrap();
    let cues = engine(Arc::new(DirSource::new(dir.path().to_str().unwrap())), true);
    assert!(probe(&cues, "whole.mkv").is_ok());
    let error = probe(&cues, "cut.mkv").unwrap_err();
    assert!(error.to_string().contains("cut off"), "{error}");
    assert_eq!(status_code(&error), 404);
}
