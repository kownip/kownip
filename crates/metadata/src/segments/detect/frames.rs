//! A strip of small pictures of a stretch of a file, for a person who sets
//! times by hand: one picture every so often, side by side in one JPEG.
//!
//! Nothing here detects anything, and nothing is stored. Only key frames are
//! decoded (as in [`super::extract`]), so a picture is the key frame nearest
//! to its moment, and a read costs little.

use std::path::{Path, PathBuf};
use std::time::Duration;

use tokio::process::Command;
use tokio_util::sync::CancellationToken;

use super::extract::{run_bounded, Error};
use super::Window;

/// The size of one picture in the strip, in pixels. A picture that does not
/// fit is shrunk, with black bars.
pub const TILE_W: u32 = 160;
pub const TILE_H: u32 = 90;
/// The most pictures in one strip: 16 000 pixels wide.
pub const MAX_TILES: u32 = 100;
/// A person waits for the answer.
const TIMEOUT: Duration = Duration::from_secs(120);

/// A JPEG of `count` pictures of `window` of the file at `path`, left to
/// right, evenly spaced in time. Dropping the read kills ffmpeg.
pub async fn read(
    ffmpeg: &Path,
    path: &Path,
    window: Window,
    count: u32,
) -> Result<Vec<u8>, Error> {
    let scratch = Scratch::new()?;
    let out = scratch.0.join("strip.jpg");
    let secs = |ms: i64| format!("{:.3}", ms as f64 / 1000.0);
    let (w, h) = (TILE_W, TILE_H);
    let filter = format!(
        "fps={count}/{len},scale={w}:{h}:force_original_aspect_ratio=decrease,\
         pad={w}:{h}:(ow-iw)/2:(oh-ih)/2,tile={count}x1",
        len = secs(window.len_ms),
    );
    let mut cmd = Command::new(ffmpeg);
    cmd.args(["-nostdin", "-hide_banner", "-loglevel", "error", "-y"]);
    cmd.args(["-skip_frame", "nokey", "-ss", &secs(window.start_ms)]);
    cmd.args(["-t", &secs(window.len_ms), "-i"]);
    cmd.arg(path);
    cmd.args(["-map", "0:v:0", "-an", "-sn", "-vf", &filter]);
    cmd.args(["-frames:v", "1", "-q:v", "5", "-f", "image2"]);
    cmd.arg(&out);
    run_bounded(
        cmd,
        TIMEOUT,
        &scratch.0.join("ffmpeg.err"),
        &CancellationToken::new(),
    )
    .await?;
    let bytes = tokio::fs::read(&out).await?;
    if bytes.is_empty() {
        return Err(Error::Ffmpeg("no pictures in the window".to_string()));
    }
    Ok(bytes)
}

/// A directory that is deleted on drop, also when the read is dropped.
struct Scratch(PathBuf);

impl Scratch {
    fn new() -> std::io::Result<Scratch> {
        let dir = std::env::temp_dir().join(format!("moss-frames-{}", moss_catalog::new_id()));
        std::fs::create_dir_all(&dir)?;
        Ok(Scratch(dir))
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A real read, when ffmpeg is installed: one JPEG of the size asked, and
    /// a file without a picture is an error.
    #[tokio::test]
    async fn read_gives_one_strip_and_refuses_a_file_without_pictures() {
        let ffmpeg = Path::new("ffmpeg");
        let make = |args: &[&str], out: &Path| {
            std::process::Command::new(ffmpeg)
                .args(["-nostdin", "-loglevel", "error", "-f", "lavfi", "-i"])
                .args(args)
                .arg(out)
                .status()
        };
        let dir = tempfile::tempdir().expect("dir");
        let video = dir.path().join("v.mkv");
        let args = ["testsrc=size=320x180:rate=10:duration=20", "-g", "10"];
        match make(&[args[0], "-c:v", "mpeg4", args[1], args[2]], &video) {
            Ok(status) => assert!(status.success()),
            Err(_) => {
                eprintln!("ffmpeg not found; skipped");
                return;
            }
        }
        let window = |start_ms, len_ms| Window {
            kind: super::super::WindowKind::Intro,
            start_ms,
            len_ms,
        };
        let jpeg = read(ffmpeg, &video, window(4_000, 10_000), 5)
            .await
            .expect("read");
        assert_eq!(&jpeg[..2], [0xff, 0xd8]);
        let size = ffprobe_size(&dir, &jpeg);
        assert_eq!(size, format!("{}x{}", TILE_W * 5, TILE_H));

        let sound = dir.path().join("s.wav");
        let made = make(&["sine=frequency=440:duration=2"], &sound);
        assert!(made.expect("ffmpeg").success());
        let got = read(ffmpeg, &sound, window(0, 1_000), 2).await;
        assert!(matches!(got, Err(Error::Ffmpeg(_))), "{got:?}");
    }

    fn ffprobe_size(dir: &tempfile::TempDir, jpeg: &[u8]) -> String {
        let file = dir.path().join("strip.jpg");
        std::fs::write(&file, jpeg).expect("write");
        let out = std::process::Command::new("ffprobe")
            .args(["-v", "error", "-show_entries", "stream=width,height"])
            .args(["-of", "csv=s=x:p=0"])
            .arg(&file)
            .output()
            .expect("ffprobe");
        String::from_utf8_lossy(&out.stdout).trim().to_string()
    }
}
