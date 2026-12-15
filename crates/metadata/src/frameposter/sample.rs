//! The two ffmpeg passes: one that reads a file's candidate frames, one that
//! writes the poster and backdrop from the winner.
//!
//! Each candidate time is its own input (`-ss` before `-i`, with
//! `-noaccurate_seek`): ffmpeg seeks with the container index to the
//! keyframe at or before the time and decodes only that keyframe
//! (`-skip_frame nokey`), so a pass reads about one keyframe per candidate.
//! [`render`] seeks the same way, so it decodes the same frame at full size.
//!
//! Frames are made square-pixelled (the sample aspect ratio applied; ffmpeg
//! has already turned a rotated video upright) and scaled to a long side of
//! [`ANALYSIS_LONG`]. They come back as PPM, whose header gives the size. A
//! frame equal to the one before it (two times before one keyframe) is
//! dropped. On request each frame is also written as a bigger JPEG to look
//! at (`poster-dev`).

use std::path::{Path, PathBuf};
use std::time::Duration;

use tokio::process::Command;
use tokio_util::sync::CancellationToken;

use super::pick::{Candidate, Fit, Rect};
use crate::segments::detect::extract::{run_bounded, Decode, Error};

/// The long side of a frame that is measured.
pub const ANALYSIS_LONG: usize = 320;
/// The long side of a frame written to look at.
pub const VIEW_LONG: usize = 640;
/// The poster's largest height; its width is two thirds of it.
pub const POSTER_HEIGHT: u32 = 1170;
/// The backdrop's largest width.
pub const BACKDROP_WIDTH: u32 = 1920;

const TIMEOUT_BASE: Duration = Duration::from_secs(60);
/// Extra time per candidate: one seek and one keyframe, on a slow mount.
const TIMEOUT_PER_CANDIDATE: Duration = Duration::from_secs(3);

/// Square pixels, even sides.
const SQUARE: &str = "scale='trunc(iw*sar/2)*2':'trunc(ih/2)*2',setsar=1";

fn secs(ms: i64) -> String {
    format!("{:.3}", ms as f64 / 1000.0)
}

/// Runs a pass in software when the hardware decode fails.
async fn with_fallback<T, F, Fut>(decode: &Decode, path: &Path, mut pass: F) -> Result<T, Error>
where
    F: FnMut(Decode) -> Fut,
    Fut: std::future::Future<Output = Result<T, Error>>,
{
    let result = pass(decode.clone()).await;
    if let (Err(Error::Ffmpeg(e)), true) = (&result, decode.hwaccel.is_some()) {
        tracing::warn!(error = %e, path = %path.display(), "frame posters: hardware decode failed, retrying in software");
        return pass(Decode::default()).await;
    }
    result
}

/// A scratch directory that is removed when dropped.
struct Scratch(PathBuf);

impl Scratch {
    fn new() -> Result<Scratch, Error> {
        let dir = std::env::temp_dir().join(format!("moss-frameposter-{}", moss_catalog::new_id()));
        std::fs::create_dir_all(&dir)?;
        Ok(Scratch(dir))
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Reads the frames at `times` (ms) of the file at `path`. A time past the
/// last keyframe gives no frame. With `view`, each frame is also written to
/// `view/<index>.jpg`. An ffmpeg that runs too long, or is still running
/// when `cancel` fires, is killed.
pub async fn sample(
    ffmpeg: &Path,
    path: &Path,
    times: &[i64],
    decode: &Decode,
    view: Option<&Path>,
    cancel: &CancellationToken,
) -> Result<Vec<Candidate>, Error> {
    if times.is_empty() {
        return Ok(Vec::new());
    }
    let scratch = Scratch::new()?;
    let dir = scratch.0.as_path();
    with_fallback(decode, path, |decode| async move {
        let timeout = TIMEOUT_BASE + TIMEOUT_PER_CANDIDATE * times.len() as u32;
        let cmd = sample_command(ffmpeg, path, times, &decode, view, dir);
        run_bounded(cmd, timeout, &dir.join("ffmpeg.err"), cancel).await?;
        let mut out: Vec<Candidate> = Vec::with_capacity(times.len());
        for (n, &at_ms) in times.iter().enumerate() {
            let Ok(bytes) = std::fs::read(dir.join(format!("{n}.ppm"))) else {
                continue;
            };
            let Some(c) = parse_ppm(at_ms, &bytes) else {
                continue;
            };
            if out.last().is_some_and(|last| last.rgb == c.rgb) {
                continue;
            }
            out.push(c);
        }
        Ok(out)
    })
    .await
}

fn sample_command(
    ffmpeg: &Path,
    path: &Path,
    times: &[i64],
    decode: &Decode,
    view: Option<&Path>,
    dir: &Path,
) -> Command {
    let long = |l: usize| format!("scale='if(gte(iw,ih),{l},-2)':'if(gte(iw,ih),-2,{l})'");
    let mut cmd = Command::new(ffmpeg);
    cmd.args(["-nostdin", "-hide_banner", "-loglevel", "error", "-y"]);
    for &t in times {
        cmd.args(decode.input_args());
        cmd.args(["-noaccurate_seek", "-ss", &secs(t), "-i"]);
        cmd.arg(path);
    }
    let graph: Vec<String> = (0..times.len())
        .map(|n| {
            let analysis = format!("{}:flags=area,format=rgb24[a{n}]", long(ANALYSIS_LONG));
            match view {
                Some(_) => format!(
                    "[{n}:v:0]{SQUARE},split=2[s{n}][t{n}];[s{n}]{analysis};\
                     [t{n}]{}:flags=lanczos:out_range=full,format=yuvj420p[v{n}]",
                    long(VIEW_LONG)
                ),
                None => format!("[{n}:v:0]{SQUARE},{analysis}"),
            }
        })
        .collect();
    cmd.args(["-filter_complex", &graph.join(";")]);
    for n in 0..times.len() {
        cmd.args([
            "-map",
            &format!("[a{n}]"),
            "-frames:v",
            "1",
            "-c:v",
            "ppm",
            "-f",
            "image2",
        ]);
        cmd.arg(dir.join(format!("{n}.ppm")));
        if let Some(view) = view {
            cmd.args(["-map", &format!("[v{n}]"), "-frames:v", "1", "-q:v", "3"]);
            cmd.arg(view.join(format!("{n}.jpg")));
        }
    }
    cmd
}

/// A binary PPM (P6, 8 bits) as a candidate.
pub fn parse_ppm(at_ms: i64, bytes: &[u8]) -> Option<Candidate> {
    // Header: "P6", width, height, maxval, each after whitespace (and
    // comments, which ffmpeg does not write), then one whitespace byte.
    let mut fields = Vec::with_capacity(4);
    let mut i = 0;
    while fields.len() < 4 {
        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        if bytes.get(i) == Some(&b'#') {
            while i < bytes.len() && bytes[i] != b'\n' {
                i += 1;
            }
            continue;
        }
        let start = i;
        while i < bytes.len() && !bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        if start == i {
            return None;
        }
        fields.push(std::str::from_utf8(&bytes[start..i]).ok()?);
    }
    let body = bytes.get(i + 1..)?;
    let (w, h): (usize, usize) = (fields[1].parse().ok()?, fields[2].parse().ok()?);
    if fields[0] != "P6" || fields[3] != "255" || body.len() != w * h * 3 {
        return None;
    }
    Some(Candidate {
        at_ms,
        width: w,
        height: h,
        rgb: body.to_vec(),
    })
}

/// A part of a frame as fractions of its size, for ffmpeg's `crop`.
fn crop(r: Rect, w: usize, h: usize) -> String {
    let f = |v: usize, of: usize| v as f64 / of.max(1) as f64;
    format!(
        "crop='trunc(iw*{:.6}/2)*2':'trunc(ih*{:.6}/2)*2':'iw*{:.6}':'ih*{:.6}'",
        f(r.w, w),
        f(r.h, h),
        f(r.x, w),
        f(r.y, h)
    )
}

/// What [`render`] makes from the winning frame.
#[derive(Clone, Copy, Debug)]
pub struct Plan<'a> {
    /// The candidate's time.
    pub at_ms: i64,
    /// The candidate frame's size (the pick's coordinates are in it).
    pub width: usize,
    pub height: usize,
    /// The picture area inside any black bars.
    pub area: Rect,
    pub fit: Fit,
    /// Where the poster JPEG goes.
    pub poster: &'a Path,
    /// Where the backdrop JPEG (the picture area) goes.
    pub backdrop: &'a Path,
}

/// Writes the poster and the backdrop of `plan` from the file at `path` in
/// one ffmpeg pass. The poster is 2:3, at most [`POSTER_HEIGHT`] high (less
/// when the crop is smaller); a [`Fit::Fill`] poster is the picture area
/// over a blurred, darkened copy of itself. The backdrop is the picture
/// area, at most [`BACKDROP_WIDTH`] wide.
pub async fn render(
    ffmpeg: &Path,
    path: &Path,
    plan: &Plan<'_>,
    decode: &Decode,
    cancel: &CancellationToken,
) -> Result<(), Error> {
    let scratch = Scratch::new()?;
    let dir = scratch.0.as_path();
    with_fallback(decode, path, |decode| async move {
        let cmd = render_command(ffmpeg, path, plan, &decode);
        run_bounded(cmd, TIMEOUT_BASE, &dir.join("ffmpeg.err"), cancel).await
    })
    .await
}

fn render_command(ffmpeg: &Path, path: &Path, plan: &Plan<'_>, decode: &Decode) -> Command {
    let (w, h) = (plan.width, plan.height);
    let area = crop(plan.area, w, h);
    // JPEG wants full-range YUV.
    let jpeg = "scale=out_range=full,format=yuvj420p";
    let ph = format!("trunc(min(ih,{POSTER_HEIGHT})/2)*2");
    let poster = match plan.fit {
        Fit::Crop(r) => format!(
            "[p]{},scale='trunc({ph}*2/3/2)*2':'{ph}':flags=lanczos,{jpeg}[poster]",
            crop(r, w, h)
        ),
        Fit::Fill => {
            let (pw, ph) = (POSTER_HEIGHT * 2 / 3, POSTER_HEIGHT);
            format!(
                "[p]{area},split=2[bg0][fg0];\
                 [bg0]scale={pw}:{ph}:force_original_aspect_ratio=increase,crop={pw}:{ph},\
                 boxblur=30:2,eq=brightness=-0.12[bg];\
                 [fg0]scale={pw}:-2:flags=lanczos[fg];\
                 [bg][fg]overlay=0:'(H-h)/2',{jpeg}[poster]"
            )
        }
    };
    let graph = format!(
        "[0:v:0]{SQUARE},split=2[p][b];{poster};\
         [b]{area},scale='min(iw,{BACKDROP_WIDTH})':-2:flags=lanczos,{jpeg}[backdrop]"
    );
    let mut cmd = Command::new(ffmpeg);
    cmd.args(["-nostdin", "-hide_banner", "-loglevel", "error", "-y"]);
    cmd.args(decode.input_args());
    cmd.args(["-noaccurate_seek", "-ss", &secs(plan.at_ms), "-i"]);
    cmd.arg(path);
    cmd.args(["-filter_complex", &graph]);
    for (label, out) in [("[poster]", plan.poster), ("[backdrop]", plan.backdrop)] {
        cmd.args(["-map", label, "-frames:v", "1", "-q:v", "3", "-f", "image2"]);
        cmd.arg(out);
    }
    cmd
}
