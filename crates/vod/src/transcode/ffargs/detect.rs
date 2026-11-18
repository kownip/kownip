use crate::{
    context::Context,
    error::{Error, Result},
};
use std::{
    collections::HashSet,
    io::Read,
    process::{Command, Stdio},
    thread,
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
    let mut child = Command::new(ffmpeg)
        .args(["-hide_banner", arg])
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| fail(e.to_string()))?;
    let mut stdout = child.stdout.take().unwrap();
    let reader = thread::spawn(move || {
        let mut data = Vec::new();
        let result = stdout.read_to_end(&mut data);
        (result, data)
    });
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break Ok(status),
            Ok(None) if ctx.is_done() => {
                let _ = child.kill();
                let _ = child.wait();
                break Err(fail(ctx.err().unwrap().to_string()));
            }
            Ok(None) => thread::sleep(Duration::from_millis(5)),
            Err(e) => {
                let _ = child.kill();
                let _ = child.wait();
                break Err(fail(e.to_string()));
            }
        }
    };
    let (read, bytes) = reader
        .join()
        .map_err(|_| fail("failed to read process output".into()))?;
    let status = status?;
    read.map_err(|e| fail(e.to_string()))?;
    if !status.success() {
        return Err(fail(format!("exit status {}", status.code().unwrap_or(-1))));
    }
    Ok(String::from_utf8_lossy(&bytes).into_owned())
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
    use super::*;
    #[test]
    fn listing_without_separator() {
        let n = names("Filters:\n T.. = Timeline support\n A = Audio input/output\n | = Source or sink filter\n TSC aap AA->A Apply\n ..C scale V->V Scale\n");
        assert_eq!(n, HashSet::from(["aap".into(), "scale".into()]));
        assert_eq!(
            names("Encoders:\n V..... = Video\n ------\n V....D libx264 H.264\n"),
            HashSet::from(["libx264".into()])
        );
    }
    #[test]
    fn required_and_audio_components() {
        let i = Info {
            encoders: HashSet::from(["aac".into()]),
            decoders: ["eac3", "dca", "flac", "mp3float"]
                .into_iter()
                .map(str::to_owned)
                .collect(),
            filters: HashSet::from(["scale".into()]),
            ..Default::default()
        };
        let err = i.require().unwrap_err().to_string();
        assert_eq!(
            err,
            "ffargs: ffmpeg lacks encoder libx264, filter overlay, filter format"
        );
        for c in ["eac3", "dts", "flac", "mp3"] {
            assert!(i.can_decode_audio(c));
        }
        for c in ["ac3", "truehd", "wmapro"] {
            assert!(!i.can_decode_audio(c));
        }
        assert!(i.can_encode_audio("aac"));
        assert!(!i.can_encode_audio("eac3"));
    }
    #[test]
    fn installed_ffmpeg() {
        // Spawns a child process (Go oracle, helper or ffmpeg): one slot from
        // the shared child pool for the test's whole body.
        let _slot = crate::test_support::child_slot();
        if Command::new("ffmpeg")
            .arg("-version")
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .is_err()
        {
            return;
        }
        let i = detect(&Context::background(), "ffmpeg").unwrap();
        assert!(!i.version.is_empty());
        assert!(i.encoders.contains("libx264"));
        i.require().unwrap();
    }
}
