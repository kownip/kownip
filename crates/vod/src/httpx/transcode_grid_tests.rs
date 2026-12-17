//! The fixed transcode grid lists exactly the segments the encoder writes
//! ([`transcode_total_millis`]).
//!
//! The grid is measured on ffmpeg's output timeline: output 0 is the source's
//! presentation origin, and a served position is moved back by
//! `timeline_late` (and on by `start_shift`, back by `ffmpeg_skew`). A grid on
//! the served timeline listed a segment ffmpeg never wrote when a set was
//! shifted later (B-frames in Matroska): the audio-only rendition of the
//! verify-kownip film ended 84 ms later than its source, past a boundary, and
//! the last segment answered 404 ("past the end of the output").
use super::*;
use crate::media;
use crate::source::DirSource;
use proptest::prelude::*;
use std::process::Command;
use std::sync::Arc;

// ---- the rule, against a brute-force count over every frame ----

#[derive(Clone, Debug)]
struct T {
    scale: u32,
    first: u64,
    late: u64,
    shift: u64,
    skew: u64,
    /// (duration, pts_delay) in decode order.
    frames: Vec<(u32, u32)>,
}

impl T {
    fn track(&self) -> media::Track {
        let mut t = media::Track::default();
        t.media_info.timescale = self.scale;
        t.first_frame_time_offset = self.first;
        t.timeline_late = self.late;
        t.start_shift = self.shift;
        t.ffmpeg_skew = self.skew;
        t.frames = self
            .frames
            .iter()
            .map(|&(duration, pts_delay)| media::Frame {
                duration,
                pts_delay,
                ..Default::default()
            })
            .collect();
        t.total_frames_duration = self.frames.iter().map(|f| u64::from(f.0)).sum();
        t
    }

    /// Every frame's start and end on ffmpeg's output timeline, in seconds as
    /// exact fractions `(numerator, denominator)`.
    fn output_times(&self, origin_ms: u64) -> Vec<((i128, i128), (i128, i128))> {
        let den = 1000 * i128::from(self.scale);
        let at = |served: u64| {
            let source = i128::from(served) + i128::from(self.shift)
                - i128::from(self.late)
                - i128::from(self.skew);
            (
                source * 1000 - i128::from(origin_ms) * i128::from(self.scale),
                den,
            )
        };
        let mut dts = self.first;
        let mut out = Vec::new();
        for &(duration, delay) in &self.frames {
            let pts = dts + u64::from(delay);
            out.push((at(pts), at(pts + u64::from(duration))));
            dts += u64::from(duration);
        }
        out
    }
}

/// The segments the encoder cuts: one at output 0, and one at each multiple
/// k of the segment length that a frame starts at or after.
fn encoder_segments(tracks: &[T], origin_ms: u64, segment_ms: u64) -> u64 {
    let mut n = 0;
    for t in tracks {
        for ((num, den), _) in t.output_times(origin_ms) {
            if num < 0 {
                continue;
            }
            // floor(start / segment) + 1, start = num / den seconds.
            let k = (num * 1000) / (den * i128::from(segment_ms));
            n = n.max(k as u64 + 1);
        }
    }
    n
}

fn track_strategy() -> impl Strategy<Value = T> {
    (
        prop::sample::select(vec![1000u32, 90000, 48000, 44100, 24000, 12800]),
        1usize..120,
    )
        .prop_flat_map(|(scale, count)| {
            // A frame of 5 to 100 ms, and a presentation delay of up to three
            // frames (B-frames reorder within a short run).
            let unit = (scale / 200).max(1);
            let frame = unit..=(scale / 10).max(unit);
            (
                Just(scale),
                0..=u64::from(scale) * 2,
                0..=u64::from(scale) / 5,
                0..=u64::from(scale),
                0..=u64::from(unit),
                prop::collection::vec((frame, 0u32..=3), count),
            )
        })
        .prop_map(|(scale, first, late, shift, skew, frames)| {
            let frames = frames
                .into_iter()
                .map(|(duration, delay)| (duration, delay * duration))
                .collect();
            T {
                scale,
                first,
                late,
                shift,
                skew,
                frames,
            }
        })
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(2000))]

    /// The grid has as many segments as the encoder cuts, and its total ends
    /// at or before the last frame's end on the output timeline.
    #[test]
    fn the_grid_counts_the_segments_the_encoder_cuts(
        tracks in prop::collection::vec(track_strategy(), 1..3),
        origin_ms in 0u64..3000,
        segment_ms in prop::sample::select(vec![1000u64, 2000, 3000, 4000, 6000, 10000]),
    ) {
        let built: Vec<media::Track> = tracks.iter().map(T::track).collect();
        let total = transcode_total_millis(segment_ms, origin_ms, &built);
        let want = encoder_segments(&tracks, origin_ms, segment_ms);
        let got = if total == 0 {
            0
        } else {
            u64::from(transcode_durations(total, segment_ms).segment_count)
        };
        prop_assert_eq!(got, want, "total {} ms", total);
        if total > 0 {
            // The last segment is not longer than the media it covers.
            let end_ms = tracks
                .iter()
                .flat_map(|t| t.output_times(origin_ms))
                .map(|(_, (num, den))| (num * 1000 + den - 1).div_euclid(den))
                .max()
                .unwrap();
            prop_assert!(i128::from(total) <= end_ms, "total {} past the end {}", total, end_ms);
        }
    }
}

/// The verify-kownip film: E-AC-3 at 44.1 kHz in Matroska, whose video has
/// two frames of B-frame delay, so `shift_tracks` serves every track 84 ms
/// late. Its 459 frames end at 15987 ms in the source, which is 4 segments
/// of 4 s; served, they end at 16071 ms, which a served-timeline grid made 5.
#[test]
fn a_late_served_audio_track_ends_where_its_source_does() {
    let mut frames = Vec::new();
    let mut sum = 0u32;
    for i in 1..=459u32 {
        // 1536 samples at 44.1 kHz on a 1 ms clock: 34 or 35 ms.
        let end = (u64::from(i) * 1536 * 1000).div_ceil(44100) as u32;
        frames.push((end - sum, 0));
        sum = end;
    }
    let audio = T {
        scale: 1000,
        first: 84,
        late: 84,
        shift: 0,
        skew: 0,
        frames,
    }
    .track();
    assert_eq!(audio.total_frames_duration, 15987);
    let total = transcode_total_millis(4000, 0, std::slice::from_ref(&audio));
    assert_eq!(total, 15987);
    assert_eq!(transcode_durations(total, 4000).segment_count, 4);
}

// ---- end to end, with the real ffmpeg ----

fn find_bin(name: &str) -> Option<String> {
    let path = std::env::var_os("PATH")?;
    std::env::split_paths(&path)
        .map(|dir| dir.join(name))
        .find(|p| p.is_file())
        .map(|p| p.to_string_lossy().into_owned())
}

fn has_encoders(ffmpeg: &str, names: &[&str]) -> bool {
    let out = Command::new(ffmpeg)
        .args(["-hide_banner", "-encoders"])
        .output()
        .unwrap();
    let list = String::from_utf8_lossy(&out.stdout);
    names.iter().all(|n| list.contains(&format!(" {n} ")))
}

struct Rig {
    engine: Arc<Engine>,
}
impl Rig {
    fn new(root: &std::path::Path, ffmpeg: &str, segment_ms: u64) -> Rig {
        let mut engine =
            Engine::new(Arc::new(DirSource::new(root.to_str().unwrap())), segment_ms).unwrap();
        engine
            .enable_transcode(&TranscodeOptions {
                ffmpeg: ffmpeg.into(),
                storage: "memory".into(),
                ..Default::default()
            })
            .unwrap();
        Rig {
            engine: Arc::new(engine),
        }
    }
    fn get(&self, path: &str) -> (u16, String) {
        let r = self.engine.handle_request(&Request {
            method: "GET".into(),
            path: path.into(),
            ..Default::default()
        });
        let text = if r.status == 200 && !path.ends_with(".m3u8") {
            String::new()
        } else {
            String::from_utf8_lossy(&r.body).into_owned()
        };
        (r.status, text)
    }
}
impl Drop for Rig {
    fn drop(&mut self) {
        self.engine.close(Some(std::time::Duration::from_secs(5)));
        if let Some(rt) = &self.engine.transcode {
            rt.close(&crate::context::Context::background());
        }
    }
}

/// The URIs of a playlist: `URI="…"` attributes and media lines.
fn uris(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    for line in text.lines() {
        if let Some(i) = line.find("URI=\"") {
            let rest = &line[i + 5..];
            out.push(rest[..rest.find('"').unwrap()].to_string());
        } else if !line.trim().is_empty() && !line.starts_with('#') {
            out.push(line.trim().to_string());
        }
    }
    out
}

/// Every segment `playlist` lists answers 200: first the last one (a run that
/// starts at the tail, as a seek to the end does), then the rest in order.
fn every_segment_answers(rig: &Rig, base: &str, playlist: &str) -> Result<usize, String> {
    let (status, text) = rig.get(&format!("{base}{playlist}"));
    if status != 200 {
        return Err(format!("{playlist}: {status} {text}"));
    }
    let segments: Vec<String> = uris(&text)
        .into_iter()
        .filter(|u| !u.starts_with("init-"))
        .collect();
    if segments.is_empty() {
        return Err(format!("{playlist} lists no segment:\n{text}"));
    }
    let last = segments.len() - 1;
    for i in std::iter::once(last).chain(0..last) {
        let (status, body) = rig.get(&format!("{base}{}", segments[i]));
        if status != 200 {
            return Err(format!(
                "{playlist} lists {}, which answers {status}: {body}\n{text}",
                segments[i]
            ));
        }
    }
    Ok(segments.len())
}

struct Source {
    name: &'static str,
    video_s: &'static str,
    audio_s: &'static str,
    audio: &'static str,
    rate: &'static str,
    fps: &'static str,
}

/// An H.264 file with B-frames (so Matroska serves its tracks late) and one
/// audio track, each of its own length.
fn make(ffmpeg: &str, dir: &std::path::Path, s: &Source) {
    let out = Command::new(ffmpeg)
        .current_dir(dir)
        .args([
            "-v",
            "error",
            "-y",
            "-f",
            "lavfi",
            "-i",
            &format!(
                "testsrc2=size=320x180:rate={}:duration={}",
                s.fps, s.video_s
            ),
            "-f",
            "lavfi",
            "-i",
            &format!(
                "sine=frequency=440:sample_rate={}:duration={}",
                s.rate, s.audio_s
            ),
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
            "-pix_fmt",
            "yuv420p",
            "-c:a",
            s.audio,
            s.name,
        ])
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "make {}: {}",
        s.name,
        String::from_utf8_lossy(&out.stderr)
    );
}

/// The journey's film (`makeTracksMovie` in verify-kownip): 20 s sources cut
/// by -shortest to the 16 s of SRT, three audio tracks, two subtitles.
fn make_tracks_movie(ffmpeg: &str, dir: &std::path::Path) {
    for name in ["en.srt", "forced.srt"] {
        let body: String = (1..=4)
            .map(|n| {
                format!(
                    "{n}\n00:00:{:02},000 --> 00:00:{:02},000\nline {n}\n\n",
                    n * 4 - 3,
                    n * 4
                )
            })
            .collect();
        std::fs::write(dir.join(name), body).unwrap();
    }
    let tone = |hz: u32, layout: &str| {
        format!("sine=frequency={hz}:duration=20,aformat=channel_layouts={layout}")
    };
    let (a, b, c) = (tone(440, "5.1"), tone(550, "stereo"), tone(660, "stereo"));
    let out = Command::new(ffmpeg)
        .current_dir(dir)
        .args([
            "-v",
            "error",
            "-y",
            "-f",
            "lavfi",
            "-i",
            "testsrc2=size=640x360:rate=24:duration=20",
            "-f",
            "lavfi",
            "-i",
            &a,
            "-f",
            "lavfi",
            "-i",
            &b,
            "-f",
            "lavfi",
            "-i",
            &c,
            "-i",
            "en.srt",
            "-i",
            "forced.srt",
            "-map",
            "0:v",
            "-map",
            "1:a",
            "-map",
            "2:a",
            "-map",
            "3:a",
            "-map",
            "4:s",
            "-map",
            "5:s",
            "-c:v",
            "libx264",
            "-pix_fmt",
            "yuv420p",
            "-c:a:0",
            "eac3",
            "-c:a:1",
            "ac3",
            "-c:a:2",
            "aac",
            "-c:s",
            "srt",
            "-disposition:a:0",
            "default",
            "-disposition:s:1",
            "forced",
            "-shortest",
            "tracks.mkv",
        ])
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
}

/// The verify-kownip film (pc-play-end): its English E-AC-3 track, converted
/// alone (`-qa`) and with the video, lists only segments that answer. Before
/// the grid moved to the output timeline, the audio rendition listed a fifth
/// segment ffmpeg never wrote.
#[test]
fn the_tracks_movie_plays_to_its_end_transcoded() {
    let Some(ffmpeg) = find_bin("ffmpeg") else {
        return;
    };
    if !has_encoders(&ffmpeg, &["libx264", "eac3", "ac3", "aac"]) {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    make_tracks_movie(&ffmpeg, dir.path());
    let rig = Rig::new(dir.path(), &ffmpeg, 4000);
    let base = "/hlsfmp4/tracks.mkv/";
    assert_eq!(
        every_segment_answers(&rig, base, "index-a1-qaac2r160.m3u8"),
        Ok(4)
    );
    assert_eq!(
        every_segment_answers(&rig, base, "index-v1-a1-qh0r0.m3u8"),
        Ok(4)
    );
    assert_eq!(
        every_segment_answers(&rig, "/hls/tracks.mkv/", "index-v1-a1-qh0r0.m3u8"),
        Ok(4)
    );
}

/// Lengths on both sides of the 2 s boundaries, audio shorter and longer than
/// the video, 44.1 and 48 kHz, 24 and 25 fps, Matroska and MP4: every segment
/// each transcoded playlist lists answers, for a run from the start and one
/// that starts at the tail.
#[test]
fn every_listed_transcode_segment_answers() {
    let Some(ffmpeg) = find_bin("ffmpeg") else {
        return;
    };
    if !has_encoders(&ffmpeg, &["libx264", "eac3", "aac"]) {
        return;
    }
    let sources = [
        Source {
            name: "a.mkv",
            video_s: "6",
            audio_s: "5.98",
            audio: "eac3",
            rate: "44100",
            fps: "24",
        },
        Source {
            name: "b.mkv",
            video_s: "6",
            audio_s: "6.03",
            audio: "eac3",
            rate: "48000",
            fps: "24",
        },
        Source {
            name: "c.mkv",
            video_s: "5.96",
            audio_s: "6",
            audio: "aac",
            rate: "44100",
            fps: "25",
        },
        Source {
            name: "d.mkv",
            video_s: "6.04",
            audio_s: "5.95",
            audio: "aac",
            rate: "48000",
            fps: "25",
        },
        Source {
            name: "e.mp4",
            video_s: "6",
            audio_s: "5.98",
            audio: "aac",
            rate: "44100",
            fps: "24",
        },
        Source {
            name: "f.mp4",
            video_s: "5.99",
            audio_s: "6.05",
            audio: "eac3",
            rate: "48000",
            fps: "25",
        },
    ];
    let dir = tempfile::tempdir().unwrap();
    for s in &sources {
        make(&ffmpeg, dir.path(), s);
    }
    let rig = Rig::new(dir.path(), &ffmpeg, 2000);
    let mut failures = Vec::new();
    for s in &sources {
        for (proto, playlist) in [
            ("hlsfmp4", "index-a1-qaac2r160.m3u8"),
            ("hlsfmp4", "index-v1-a1-qh0r0.m3u8"),
            ("hls", "index-v1-a1-qh0r0.m3u8"),
        ] {
            if let Err(e) = every_segment_answers(&rig, &format!("/{proto}/{}/", s.name), playlist)
            {
                failures.push(format!("{} {proto}: {e}", s.name));
            }
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n\n"));
}
