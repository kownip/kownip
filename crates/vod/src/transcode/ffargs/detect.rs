use crate::{
    context::Context,
    error::{Error, Result},
    transcode::child::run_child,
};
use std::{
    collections::HashSet,
    process::{Command, Stdio},
    time::Duration,
};

#[derive(Clone, Debug, Default)]
pub struct Info {
    pub version: String,
    pub encoders: HashSet<String>,
    pub decoders: HashSet<String>,
    pub filters: HashSet<String>,
}
impl Info {
    pub fn require(&self) -> Result<()> {
        let mut missing = Vec::new();
        for e in ["libx264", "aac"] {
            if !self.encoders.contains(e) {
                missing.push(format!("encoder {e}"));
            }
        }
        for f in ["scale", "overlay", "format"] {
            if !self.filters.contains(f) {
                missing.push(format!("filter {f}"));
            }
        }
        if missing.is_empty() {
            Ok(())
        } else {
            Err(Error::new(format!(
                "ffargs: ffmpeg lacks {}",
                missing.join(", ")
            )))
        }
    }
    pub fn can_decode_audio(&self, codec: &str) -> bool {
        let names: &[&str] = match codec {
            "aac" => &["aac", "aac_fixed"],
            "ac3" => &["ac3", "ac3_fixed"],
            "eac3" => &["eac3"],
            "dts" => &["dca"],
            "truehd" => &["truehd"],
            "opus" => &["opus", "libopus"],
            "vorbis" => &["vorbis", "libvorbis"],
            "mp3" => &["mp3", "mp3float"],
            "mp2" => &["mp2", "mp2float"],
            "pcm" => &["pcm_s16le", "pcm_s24le", "pcm_s32le", "pcm_f32le"],
            _ => &[codec],
        };
        names.iter().any(|n| self.decoders.contains(*n))
    }
    pub fn can_encode_audio(&self, codec: &str) -> bool {
        self.encoders.contains(codec)
    }
}
pub fn names(listing: &str) -> HashSet<String> {
    listing
        .lines()
        .filter_map(|line| {
            let mut fields = line.split_whitespace();
            let flags = fields.next()?;
            let name = fields.next()?;
            if name == "="
                || flags.len() < 2
                || !flags
                    .bytes()
                    .all(|b| b.is_ascii_uppercase() || b == b'.' || b == b'|')
            {
                return None;
            }
            Some(name.to_owned())
        })
        .collect()
}
fn output(ctx: &Context, ffmpeg: &str, arg: &str) -> Result<String> {
    let fail = |msg: String| Error::new(format!("ffargs: {ffmpeg} {arg}: {msg}"));
    if let Some(e) = ctx.err() {
        return Err(fail(e.to_string()));
    }
    let done = run_child(
        ctx,
        Command::new(ffmpeg)
            .args(["-hide_banner", arg])
            .stdout(Stdio::piped())
            .stderr(Stdio::null()),
    )
    .map_err(|e| fail(e.to_string()))?;
    if let Some(e) = done.stopped {
        return Err(fail(e.to_string()));
    }
    let stdout = done.stdout.map_err(|e| fail(e.to_string()))?;
    if !done.status.success() {
        return Err(fail(format!(
            "exit status {}",
            done.status.code().unwrap_or(-1)
        )));
    }
    Ok(String::from_utf8_lossy(&stdout).into_owned())
}
pub fn detect(ctx: &Context, ffmpeg: &str) -> Result<Info> {
    let (ctx, _cancel) = ctx.with_timeout(Duration::from_secs(5));
    let version = output(&ctx, ffmpeg, "-version")?;
    let encoders = output(&ctx, ffmpeg, "-encoders")?;
    let decoders = output(&ctx, ffmpeg, "-decoders")?;
    let filters = output(&ctx, ffmpeg, "-filters")?;
    Ok(Info {
        version: version.lines().next().unwrap_or("").trim().into(),
        encoders: names(&encoders),
        decoders: names(&decoders),
        filters: names(&filters),
    })
}

#[cfg(test)]
mod tests {

    fn fake_ffmpeg(dir: &std::path::Path, script: &str) -> String {
        let path = dir.join("ffmpeg");
        crate::transcode::child::write_program(&path, script);
        path.to_string_lossy().into_owned()
    }
}
