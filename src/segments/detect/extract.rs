//! One ffmpeg pass over a file's windows, kept as [`Features`].
//!
//! Each window is its own input (`-ss`/`-t` before `-i`, so ffmpeg seeks with
//! the container index and reads only that span). Per window ffmpeg writes
//! mono 11025 Hz PCM, 2 fps 9x8 grey thumbnails and 2 fps 64x36 grey frames
//! to a scratch directory; [`features`] turns those into Chromaprint items,
//! loudness, frame hashes and dark-pixel shares, and the raw data is deleted.
//!
//! Only keyframes are decoded (`-skip_frame nokey`): the thumbnails only find
//! cuts and black frames, and audio does the matching. That cuts decode CPU
//! about tenfold, so the read, not the decode, sets the pace. Hardware decode
//! is optional ([`Decode::hwaccel`]); frames come back to system memory for
//! the software scaler, and a failed hardware run is retried in software.

use std::path::Path;
use std::process::{Command, Stdio};
use std::time::Duration;

use wait_timeout::ChildExt;

use rusty_chromaprint::{Configuration, Fingerprinter};

use super::score::{FrameScorer, StatsFrame};
use super::{
    Features, Frame, Window, WindowKind, DARK_LUMA, FPS, LOUDNESS_STEP_MS, SAMPLE_RATE, STATS_H,
    STATS_W,
};

/// Thumbnail size: 9 columns give 8 left-right differences per row.
const THUMB_W: usize = 9;
const THUMB_H: usize = 8;

/// An extraction problem.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("ffmpeg: {0}")]
    Ffmpeg(String),
    #[error("extract: {0}")]
    Io(#[from] std::io::Error),
}

/// The fixed part of the time one ffmpeg pass may take.
const TIMEOUT_BASE: Duration = Duration::from_secs(60);
/// Extra time per second of window read: a slow network or FUSE mount reads
/// well below real time.
const TIMEOUT_PER_WINDOW_SECOND: u32 = 4;

/// How long one pass over `windows` may run before ffmpeg is killed.
fn timeout_for(windows: &[Window]) -> Duration {
    let total_ms: u64 = windows.iter().map(|w| w.len_ms.max(0) as u64).sum();
    TIMEOUT_BASE + Duration::from_millis(total_ms) * TIMEOUT_PER_WINDOW_SECOND
}

/// Runs `cmd` for at most `timeout`. A child still running then is killed and
/// reaped, and the error says so. Its stderr goes to `stderr_file`.
fn run_bounded(mut cmd: Command, timeout: Duration, stderr_file: &Path) -> Result<(), Error> {
    cmd.stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(std::fs::File::create(stderr_file)?);
    let mut child = cmd.spawn()?;
    let status = match child.wait_timeout(timeout)? {
        Some(status) => status,
        None => {
            let _ = child.kill();
            let _ = child.wait();
            return Err(Error::Ffmpeg(format!(
                "timed out after {} s",
                timeout.as_secs()
            )));
        }
    };
    if status.success() {
        return Ok(());
    }
    let msg = std::fs::read_to_string(stderr_file).unwrap_or_default();
    let msg = msg.trim();
    Err(Error::Ffmpeg(if msg.is_empty() {
        format!("exit {status}")
    } else {
        msg.lines().take(5).collect::<Vec<_>>().join("; ")
    }))
}

/// How video is decoded.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Decode {
    /// An ffmpeg `-hwaccel` name (`qsv`, `vaapi`, `videotoolbox`, ...);
    /// `None` decodes in software.
    pub hwaccel: Option<String>,
    /// The `-hwaccel_device` (a render node such as `/dev/dri/renderD128`).
    pub device: Option<String>,
}

impl Decode {
    /// The input options before each `-i`.
    pub fn input_args(&self) -> Vec<String> {
        let mut out = vec!["-skip_frame".to_string(), "nokey".to_string()];
        if let Some(h) = self.hwaccel.as_deref().filter(|h| !h.is_empty()) {
            out.extend(["-hwaccel".to_string(), h.to_string()]);
            if let Some(d) = self.device.as_deref().filter(|d| !d.is_empty()) {
                out.extend(["-hwaccel_device".to_string(), d.to_string()]);
            }
        }
        out
    }

    fn is_hardware(&self) -> bool {
        self.hwaccel.as_deref().is_some_and(|h| !h.is_empty())
    }
}

/// Reads `windows` of the file at `path` with the ffmpeg binary `ffmpeg`.
/// A hardware decode that fails is retried in software. Blocking: run it on
/// a blocking thread. An ffmpeg that runs past [`timeout_for`] is killed and
/// the pass fails with [`Error::Ffmpeg`].
pub fn extract(
    ffmpeg: &Path,
    path: &Path,
    windows: &[Window],
    decode: &Decode,
    scorer: Option<&dyn FrameScorer>,
) -> Result<Vec<Features>, Error> {
    extract_with_subs(ffmpeg, path, windows, decode, scorer, None).map(|(f, _)| f)
}

/// Dialogue cues as `(start_ms, end_ms)`.
pub type Cues = Vec<(i64, i64)>;

/// [`extract`], also reading the dialogue cues of subtitle track `subs`
/// (ffmpeg's `s:N`, [`super::subs::pick_track`]) inside the windows. The
/// cues are `None` when no track was asked for or reading it failed (the
/// windows are then read without it).
pub fn extract_with_subs(
    ffmpeg: &Path,
    path: &Path,
    windows: &[Window],
    decode: &Decode,
    scorer: Option<&dyn FrameScorer>,
    subs: Option<usize>,
) -> Result<(Vec<Features>, Option<Cues>), Error> {
    let dir = std::env::temp_dir().join(format!("moss-segments-{}", crate::catalog::new_id()));
    std::fs::create_dir_all(&dir)?;
    let mut subs = subs;
    let mut result = run(ffmpeg, path, windows, decode, scorer, subs, &dir);
    if let (Err(Error::Ffmpeg(e)), Some(_)) = (&result, subs) {
        tracing::debug!(error = %e, path = %path.display(), "segments: subtitle read failed, retrying without");
        subs = None;
        result = run(ffmpeg, path, windows, decode, scorer, None, &dir);
    }
    if let (Err(Error::Ffmpeg(e)), true) = (&result, decode.is_hardware()) {
        tracing::warn!(error = %e, path = %path.display(), "segments: hardware decode failed, retrying in software");
        subs = None;
        result = run(
            ffmpeg,
            path,
            windows,
            &Decode::default(),
            scorer,
            None,
            &dir,
        );
    }
    let cues = match (&result, subs) {
        (Ok(_), Some(_)) => {
            let mut all = Vec::new();
            for (n, w) in windows.iter().enumerate() {
                if let Ok(text) = std::fs::read_to_string(dir.join(format!("{n}.srt"))) {
                    all.extend(super::subs::parse_srt(&text, w.start_ms));
                }
            }
            // Windows overlap on short files: a cue may come twice.
            all.sort_unstable();
            all.dedup();
            Some(all)
        }
        _ => None,
    };
    let _ = std::fs::remove_dir_all(&dir);
    result.map(|f| (f, cues))
}

fn run(
    ffmpeg: &Path,
    path: &Path,
    windows: &[Window],
    decode: &Decode,
    scorer: Option<&dyn FrameScorer>,
    subs: Option<usize>,
    dir: &Path,
) -> Result<Vec<Features>, Error> {
    let secs = |ms: i64| format!("{:.3}", ms as f64 / 1000.0);
    let mut cmd = Command::new(ffmpeg);
    cmd.args(["-nostdin", "-hide_banner", "-loglevel", "error", "-y"]);
    for w in windows {
        cmd.args(decode.input_args());
        cmd.args(["-ss", &secs(w.start_ms), "-t", &secs(w.len_ms), "-i"]);
        cmd.arg(path);
    }
    // One decode per window, split into the hash thumbnail and the bigger
    // frame the dark share is measured on.
    let graph: Vec<String> = (0..windows.len())
        .map(|n| {
            format!(
                "[{n}:v:0]fps={FPS},split=2[a{n}][b{n}];\
                 [a{n}]scale={THUMB_W}:{THUMB_H}:flags=area,format=gray[t{n}];\
                 [b{n}]scale={STATS_W}:{STATS_H}:flags=area,format=gray[s{n}]"
            )
        })
        .collect();
    cmd.args(["-filter_complex", &graph.join(";")]);
    for (n, _) in windows.iter().enumerate() {
        cmd.args(["-map", &format!("{n}:a:0"), "-ac", "1", "-ar"]);
        cmd.arg(SAMPLE_RATE.to_string());
        cmd.args(["-f", "s16le"]);
        cmd.arg(dir.join(format!("{n}.pcm")));
        cmd.args(["-map", &format!("[t{n}]"), "-f", "rawvideo"]);
        cmd.arg(dir.join(format!("{n}.gray")));
        cmd.args(["-map", &format!("[s{n}]"), "-f", "rawvideo"]);
        cmd.arg(dir.join(format!("{n}.stats")));
        if let Some(k) = subs {
            cmd.args(["-map", &format!("{n}:s:{k}"), "-c:s", "srt", "-f", "srt"]);
            cmd.arg(dir.join(format!("{n}.srt")));
        }
    }
    run_bounded(cmd, timeout_for(windows), &dir.join("ffmpeg.err"))?;
    windows
        .iter()
        .enumerate()
        .map(|(n, w)| {
            let pcm = std::fs::read(dir.join(format!("{n}.pcm")))?;
            let gray = std::fs::read(dir.join(format!("{n}.gray")))?;
            let stats = std::fs::read(dir.join(format!("{n}.stats")))?;
            let pcm: Vec<i16> = pcm
                .as_chunks::<2>()
                .0
                .iter()
                .map(|c| i16::from_le_bytes(*c))
                .collect();
            let mut f = features(*w, &pcm, &gray, &stats);
            if let (Some(s), WindowKind::End) = (scorer, w.kind) {
                apply_scores(&mut f, s, &stats);
            }
            Ok(f)
        })
        .collect()
}

/// Scores the end window's frames with `scorer` (see [`super::score`]). A
/// result of the wrong length leaves the window unscored.
pub fn apply_scores(f: &mut Features, scorer: &dyn FrameScorer, stats: &[u8]) {
    let frames: &[StatsFrame] = stats.as_chunks::<{ STATS_W * STATS_H }>().0;
    let frames = &frames[..frames.len().min(f.frames.len())];
    if frames.len() != f.frames.len() {
        return;
    }
    let scores = scorer.score(frames);
    if scores.len() != f.frames.len() {
        tracing::warn!(
            scorer = scorer.id(),
            "segments: scorer returned the wrong number of scores"
        );
        return;
    }
    for (fr, s) in f.frames.iter_mut().zip(scores) {
        fr.score = s;
    }
    f.scorer = scorer.id().to_string();
}

/// Features of one window from mono PCM at [`SAMPLE_RATE`], 9x8 grey
/// thumbnails and [`STATS_W`]x[`STATS_H`] grey frames, both at [`FPS`]. A
/// thumbnail without its bigger frame gets a dark share of 0.
pub fn features(window: Window, pcm: &[i16], gray: &[u8], stats: &[u8]) -> Features {
    let mut fp = Fingerprinter::new(&Configuration::default());
    let prints = if fp.start(SAMPLE_RATE, 1).is_ok() {
        fp.consume(pcm);
        fp.finish();
        fp.fingerprint().to_vec()
    } else {
        Vec::new()
    };
    Features {
        window,
        prints,
        loudness: loudness(pcm),
        // With keyframes only, the fps filter can run a little past the end
        // of the window or stop short of it; times line up from the start.
        frames: {
            let big = stats.as_chunks::<{ STATS_W * STATS_H }>().0;
            gray.as_chunks::<{ THUMB_W * THUMB_H }>()
                .0
                .iter()
                .take((window.len_ms * FPS / 1000) as usize)
                .enumerate()
                .map(|(i, c)| frame(c, big.get(i).map(|b| b.as_slice())))
                .collect()
        },
        scorer: String::new(),
    }
}

/// dBFS per [`LOUDNESS_STEP_MS`].
fn loudness(pcm: &[i16]) -> Vec<i8> {
    let step =
        |k: usize| (k as u64 * u64::from(SAMPLE_RATE) * LOUDNESS_STEP_MS as u64 / 1000) as usize;
    let mut out = Vec::new();
    let mut k = 0;
    while step(k + 1) <= pcm.len() {
        let chunk = &pcm[step(k)..step(k + 1)];
        let sum: f64 = chunk.iter().map(|s| f64::from(*s) * f64::from(*s)).sum();
        let rms = (sum / chunk.len().max(1) as f64).sqrt();
        let db = if rms < 1.0 {
            -100.0
        } else {
            20.0 * (rms / 32768.0).log10()
        };
        out.push(db.round().clamp(-100.0, 0.0) as i8);
        k += 1;
    }
    out
}

fn frame(px: &[u8], big: Option<&[u8]>) -> Frame {
    let mut hash = 0u64;
    for r in 0..THUMB_H {
        for c in 0..THUMB_W - 1 {
            hash <<= 1;
            if px[r * THUMB_W + c] > px[r * THUMB_W + c + 1] {
                hash |= 1;
            }
        }
    }
    let sum: u32 = px.iter().map(|p| u32::from(*p)).sum();
    Frame {
        hash,
        luma: (sum / px.len() as u32) as u8,
        peak: px.iter().copied().max().unwrap_or(0),
        dark: big.map_or(0, |b| {
            let n = b.iter().filter(|p| **p < DARK_LUMA).count();
            (n * 255 / b.len().max(1)) as u8
        }),
        score: 0,
    }
}

#[cfg(all(test, unix))]
mod timeout_tests {
    use super::*;
    use crate::segments::detect::WindowKind;
    use std::os::unix::fs::PermissionsExt;

    fn script(dir: &Path, body: &str) -> std::path::PathBuf {
        let path = dir.join("fake-ffmpeg");
        std::fs::write(&path, format!("#!/bin/sh\n{body}\n")).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
        path
    }

    #[test]
    fn the_timeout_is_sixty_seconds_plus_four_times_the_windows() {
        let ws = [
            Window {
                kind: WindowKind::Intro,
                start_ms: 0,
                len_ms: 10_000,
            },
            Window {
                kind: WindowKind::End,
                start_ms: 50_000,
                len_ms: 5_000,
            },
        ];
        assert_eq!(timeout_for(&ws), Duration::from_secs(60 + 4 * 15));
        assert_eq!(timeout_for(&[]), Duration::from_secs(60));
    }

    #[test]
    fn a_stalled_ffmpeg_is_killed_and_reported() {
        let dir = tempfile::tempdir().unwrap();
        let pid_file = dir.path().join("pid");
        let fake = script(
            dir.path(),
            &format!("echo $$ > {}\nexec sleep 30", pid_file.display()),
        );
        let started = std::time::Instant::now();
        let err = run_bounded(
            Command::new(&fake),
            Duration::from_secs(1),
            &dir.path().join("err"),
        )
        .unwrap_err();
        assert!(started.elapsed() < Duration::from_secs(10));
        assert_eq!(err.to_string(), "ffmpeg: timed out after 1 s");
        let pid = std::fs::read_to_string(&pid_file).unwrap();
        let alive = Command::new("kill")
            .args(["-0", pid.trim()])
            .stderr(Stdio::null())
            .status()
            .unwrap()
            .success();
        assert!(!alive, "ffmpeg {} still runs", pid.trim());
    }

    #[test]
    fn a_failing_ffmpeg_reports_its_stderr() {
        let dir = tempfile::tempdir().unwrap();
        let fake = script(dir.path(), "echo 'bad input' >&2\nexit 3");
        let err = run_bounded(
            Command::new(&fake),
            Duration::from_secs(10),
            &dir.path().join("err"),
        )
        .unwrap_err();
        assert_eq!(err.to_string(), "ffmpeg: bad input");
    }
}
