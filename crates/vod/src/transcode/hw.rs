//! Port of `internal/transcode/hw`: proves which hardware encoders work on this
//! host (backlog B8, plan §7). It encodes a short generated clip with the real
//! encoder flags and checks the result lands on the segment grid, so a backend
//! that merely appears in `ffmpeg -encoders` is never trusted.
use super::child::run_child;
use super::ffargs::{self, Profile};
use super::spec;
use crate::context::Context;
use crate::error::{Error, Result};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

/// Failure reasons (plan §7.2). Empty means usable.
pub const REASON_ENCODER_MISSING: &str = "encoder_missing";
pub const REASON_DEVICE_MISSING: &str = "device_missing";
pub const REASON_PERMISSION_DENIED: &str = "permission_denied";
pub const REASON_DRIVER_ERROR: &str = "driver_error";
pub const REASON_SESSION_LIMIT: &str = "session_limit";
pub const REASON_GRID_FAILED: &str = "grid_failed";
pub const REASON_TONEMAP_FAILED: &str = "tonemap_failed";
pub const REASON_TIMEOUT: &str = "timeout";
pub const REASON_UNKNOWN: &str = "unknown";

/// Status is one row of the probe report (plan §7.4). Software has a row too.
#[derive(Clone, Debug, Default)]
pub struct Status {
    pub name: String,
    pub usable: bool,
    pub reason: String,
    pub detail: String,
    pub experimental: bool,
    pub codecs: Vec<String>,
    pub speed: f64,
    pub first_segment: f64,
    pub profile: Profile,
    pub fixed_gop: bool,
}

/// Runner runs one ffmpeg argv and returns its stderr. The production runner
/// executes the binary; tests substitute a fake (plan §11.2).
pub type Runner = Arc<dyn Fn(&Context, &[String]) -> (String, Option<Error>) + Send + Sync>;

/// Grid checks the segments a probe wrote (plan §7.2 step 2).
pub type Grid = Arc<dyn Fn(&Context, &str, u64, i64) -> Result<()> + Send + Sync>;

/// Config wires a probe.
#[derive(Clone, Default)]
pub struct Config {
    pub ffmpeg: String,
    pub run: Option<Runner>,
    pub grid: Option<Grid>,
    pub timeout: Duration,
    pub temp_dir: String,
}

pub const PROBE_SEG_MS: u64 = 4000;

/// Go's runtime.GOOS name for this build.
pub fn goos() -> &'static str {
    match std::env::consts::OS {
        "macos" => "darwin",
        other => other,
    }
}
pub const PROBE_SEGMENTS: i64 = 3;

/// Experimental says whether a backend is Tier B on goos (plan §5): not yet
/// passed by a vod hwtest report from real hardware.
pub fn experimental(backend: &str, goos: &str) -> bool {
    match backend {
        ffargs::BACKEND_VIDEOTOOLBOX if goos == "darwin" => false,
        ffargs::BACKEND_QSV | ffargs::BACKEND_VAAPI if goos == "linux" => false,
        _ => true,
    }
}

/// Probe tests one backend. A backend whose encoder the caller already knows is
/// missing should be reported by the caller as REASON_ENCODER_MISSING without
/// calling probe.
pub fn probe(ctx: &Context, c: &Config, p: &Profile) -> Status {
    let b = p.backend.as_str();
    let mut st = Status {
        name: b.to_string(),
        experimental: experimental(b, goos()),
        profile: p.clone(),
        ..Default::default()
    };
    if b == ffargs::BACKEND_SOFTWARE {
        st.name = "software".into();
        st.experimental = false;
    }
    let timeout = if c.timeout.is_zero() {
        Duration::from_secs(60)
    } else {
        c.timeout
    };
    let run = c.run.clone();

    let tmp = if c.temp_dir.is_empty() {
        std::env::temp_dir()
    } else {
        c.temp_dir.clone().into()
    };
    let dir = match tempfile::Builder::new()
        .prefix("vod-hwprobe-")
        .tempdir_in(&tmp)
    {
        Ok(d) => d,
        Err(err) => {
            st.reason = REASON_UNKNOWN.into();
            st.detail = err.to_string();
            return st;
        }
    };

    let (probe_ctx, cancel) = ctx.with_timeout(timeout);
    let argv = ffargs::probe_args(&ffargs::ProbeJob {
        ffmpeg: c.ffmpeg.clone(),
        segment_ms: PROBE_SEG_MS,
        segments: PROBE_SEGMENTS,
        encoder: p.clone(),
        out_dir: dir.path().to_string_lossy().into_owned(),
    });
    let start = Instant::now();
    let (stderr, err) = match &run {
        Some(run) => run(&probe_ctx, &argv),
        None => exec_runner(&probe_ctx, &argv),
    };
    let wall = start.elapsed().as_secs_f64();
    if err.is_some() {
        if probe_ctx.err().is_some() || ctx.err().is_some() {
            st.reason = REASON_TIMEOUT.into();
        } else {
            st.reason = classify(&stderr);
        }
        st.detail = tail(&stderr);
        cancel.cancel();
        return st;
    }
    let grid = c.grid.clone();
    let grid = match grid {
        Some(g) => Some(g),
        None => ffprobe_grid(&c.ffmpeg),
    };
    if let Some(grid) = grid {
        if let Err(err) = grid(
            &probe_ctx,
            &dir.path().to_string_lossy(),
            PROBE_SEG_MS,
            PROBE_SEGMENTS,
        ) {
            st.reason = REASON_GRID_FAILED.into();
            st.detail = err.message().to_string();
            cancel.cancel();
            return st;
        }
    } else {
        st.detail = "grid unchecked: ffprobe not found".into();
    }
    st.usable = true;
    st.codecs = vec![if p.codec.is_empty() {
        ffargs::CODEC_H264.into()
    } else {
        p.codec.clone()
    }];
    st.first_segment = wall;
    st.speed = (PROBE_SEG_MS * PROBE_SEGMENTS as u64) as f64 / 1000.0 / wall.max(0.001);
    cancel.cancel();
    st
}

/// Classify maps an ffmpeg stderr tail to a failure reason (plan §7.2 step 1).
pub fn classify(stderr: &str) -> String {
    let s = stderr.to_lowercase();
    let has = |subs: &[&str]| subs.iter().any(|x| s.contains(x));
    if has(&["permission denied", "operation not permitted"]) {
        return REASON_PERMISSION_DENIED.into();
    }
    if has(&[
        "no such file or directory",
        "cannot open display",
        "no device",
        "device not found",
        "failed to open",
        "no vaapi device",
        "cannot load libcuda",
        "no capable devices",
    ]) {
        return REASON_DEVICE_MISSING.into();
    }
    if has(&[
        "openencodesessionex failed",
        "incompatible client key",
        "out of memory",
        "too many sessions",
        "no free encoder",
        "encoder session",
    ]) {
        return REASON_SESSION_LIMIT.into();
    }
    if has(&[
        "driver",
        "unsupported",
        "not supported",
        "libva",
        "vaapi",
        "error initializing",
        "mfx",
        "hardware",
        "failed to create",
        "cannot create",
    ]) {
        return REASON_DRIVER_ERROR.into();
    }
    REASON_UNKNOWN.into()
}

/// tail keeps the last 600 bytes of s, which is where ffmpeg puts the cause.
fn tail(s: &str) -> String {
    let s = s.trim();
    if s.len() > 600 {
        let start = s.len() - 600;
        // Keep the truncation on a char boundary; ffmpeg stderr is UTF-8 in
        // practice, and Go simply slices bytes here.
        let start = (0..=start)
            .rev()
            .find(|i| s.is_char_boundary(*i))
            .unwrap_or(0);
        return format!("...{}", &s[start..]);
    }
    s.to_string()
}

fn exec_runner(ctx: &Context, argv: &[String]) -> (String, Option<Error>) {
    let done = match run_child(
        ctx,
        std::process::Command::new(&argv[0])
            .args(&argv[1..])
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::piped()),
    ) {
        Ok(done) => done,
        Err(err) => return (String::new(), Some(Error::from_io(&err))),
    };
    let text = String::from_utf8_lossy(&done.stderr.unwrap_or_default()).into_owned();
    if done.stopped.is_some() {
        return (text, done.stopped);
    }
    if done.status.success() {
        return (text, None);
    }
    let code = done.status.code().unwrap_or(-1);
    (text, Some(Error::new(format!("exit status {}", code))))
}

/// ffprobeGrid returns a Grid backed by the ffprobe that sits beside ffmpeg, or
/// None when there is none.
fn ffprobe_grid(ffmpeg: &str) -> Option<Grid> {
    let probe = if Path::new(ffmpeg).file_name().is_some_and(|n| n == ffmpeg) {
        which("ffprobe")?
    } else {
        let p = Path::new(ffmpeg)
            .parent()
            .unwrap_or(Path::new("."))
            .join("ffprobe");
        if !p.exists() {
            return None;
        }
        p
    };
    Some(Arc::new(
        move |ctx: &Context, dir: &str, seg_ms: u64, n: i64| {
            for k in 0..n {
                let path = Path::new(dir).join(format!("seg-{}.ts", k));
                let fail = |msg: &str| Error::new(format!("segment {}: ffprobe: {}", k, msg));
                let done = run_child(
                    ctx,
                    std::process::Command::new(&probe)
                        .args([
                            "-v",
                            "error",
                            "-select_streams",
                            "v:0",
                            "-show_entries",
                            "packet=pts_time,flags",
                            "-of",
                            "csv=p=0",
                        ])
                        .arg(&path)
                        .stdout(std::process::Stdio::piped())
                        .stderr(std::process::Stdio::piped()),
                )
                .map_err(|e| fail(&e.to_string()))?;
                if let Some(err) = done.stopped {
                    return Err(fail(err.message()));
                }
                if !done.status.success() {
                    let err = done.stderr.unwrap_or_default();
                    return Err(fail(String::from_utf8_lossy(&err).trim()));
                }
                let out = done.stdout.unwrap_or_default();
                check_packets(&String::from_utf8_lossy(&out), k as usize, seg_ms)?;
            }
            Ok(())
        },
    ))
}

/// CheckPackets verifies one segment's packets, given as ffprobe csv lines
/// "pts_time,flags": the first packet is a keyframe at 10 + k*D within 1 ms and
/// no other packet is a keyframe (plan §7.2 step 2, a small TG3).
pub fn check_packets(csv: &str, k: usize, seg_ms: u64) -> Result<()> {
    let (mut first, mut seen, mut keys, mut first_key) = (0.0f64, false, 0, false);
    for line in csv.trim().split('\n') {
        let line = line.trim();
        let Some((pts, flags)) = line.split_once(',') else {
            continue;
        };
        let Ok(t) = pts.parse::<f64>() else {
            continue;
        };
        let key = flags.starts_with('K');
        if !seen {
            first = t;
            first_key = key;
            seen = true;
        }
        if key {
            keys += 1;
        }
    }
    if !seen {
        return Err(Error::new(format!("segment {} has no video packets", k)));
    }
    let want = spec::BASE_OFFSET_MS as f64 / 1000.0 + k as f64 * seg_ms as f64 / 1000.0;
    if !first_key {
        return Err(Error::new(format!(
            "segment {} does not start with a keyframe",
            k
        )));
    }
    if keys != 1 {
        return Err(Error::new(format!(
            "segment {} has {} keyframes, want 1",
            k, keys
        )));
    }
    if (first - want).abs() > 0.001 {
        return Err(Error::new(format!(
            "segment {} starts at {:.3} s, want {:.3} s",
            k, first, want
        )));
    }
    Ok(())
}

/// Encoder is the ffmpeg H.264 encoder name a backend needs, "" when it has none.
pub fn encoder(backend: &str) -> String {
    Profile {
        backend: backend.into(),
        ..Default::default()
    }
    .encoder()
}

/// FS is the part of the file system enumeration reads, so tests can fake a
/// host (plan §7.1).
pub trait FS: Send + Sync {
    fn glob(&self, pattern: &str) -> Vec<String>;
    fn read_file(&self, name: &str) -> Option<String>;
}

pub struct OsFS;
impl FS for OsFS {
    fn glob(&self, pattern: &str) -> Vec<String> {
        let mut out = Vec::new();
        if let Some(dir) = Path::new(pattern).parent() {
            let name = Path::new(pattern)
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default();
            let Ok(entries) = std::fs::read_dir(if dir.as_os_str().is_empty() {
                Path::new(".")
            } else {
                dir
            }) else {
                return out;
            };
            for entry in entries.flatten() {
                let file_name = entry.file_name().to_string_lossy().into_owned();
                if glob_match(&name, &file_name) {
                    out.push(entry.path().to_string_lossy().into_owned());
                }
            }
            out.sort();
        }
        out
    }
    fn read_file(&self, name: &str) -> Option<String> {
        std::fs::read_to_string(name)
            .ok()
            .map(|s| s.trim().to_string())
    }
}

fn glob_match(pattern: &str, name: &str) -> bool {
    // Supports the simple "*" patterns the probe enumeration uses.
    fn helper(p: &[u8], n: &[u8]) -> bool {
        match (p.first(), n.first()) {
            (None, None) => true,
            (Some(b'*'), _) => helper(&p[1..], n) || (!n.is_empty() && helper(p, &n[1..])),
            (Some(a), Some(b)) if a == b => helper(&p[1..], &n[1..]),
            _ => false,
        }
    }
    helper(pattern.as_bytes(), name.as_bytes())
}

/// Candidates lists the profiles worth probing on goos (plan §7.1), cheaply and
/// without running ffmpeg. device overrides the render node or device index; ""
/// means each backend's default.
pub fn candidates(goos: &str, fsys: &dyn FS, device: &str) -> Vec<Profile> {
    match goos {
        "darwin" => vec![Profile {
            backend: ffargs::BACKEND_VIDEOTOOLBOX.into(),
            ..Default::default()
        }],
        "windows" => vec![
            Profile {
                backend: ffargs::BACKEND_QSV.into(),
                windows: true,
                ..Default::default()
            },
            Profile {
                backend: ffargs::BACKEND_NVENC.into(),
                device: device.into(),
                ..Default::default()
            },
            Profile {
                backend: ffargs::BACKEND_AMF.into(),
                ..Default::default()
            },
        ],
        "linux" => linux_candidates(fsys, device),
        _ => Vec::new(),
    }
}

fn linux_candidates(fsys: &dyn FS, device: &str) -> Vec<Profile> {
    let mut out = Vec::new();
    let nodes = fsys.glob("/dev/dri/renderD*");
    let mut node = device.to_string();
    if node.is_empty() && !nodes.is_empty() {
        node = nodes[0].clone();
    }
    let (mut intel, mut amd, mut nvidia) = (false, false, false);
    for v in fsys.glob("/sys/class/drm/card*/device/vendor") {
        match fsys.read_file(&v).as_deref() {
            Some("0x8086") => intel = true,
            Some("0x1002") => amd = true,
            Some("0x10de") => nvidia = true,
            _ => {}
        }
    }
    if intel && !node.is_empty() {
        out.push(Profile {
            backend: ffargs::BACKEND_QSV.into(),
            device: node.clone(),
            ..Default::default()
        });
        out.push(Profile {
            backend: ffargs::BACKEND_VAAPI.into(),
            device: node.clone(),
            ..Default::default()
        });
    }
    if amd && !node.is_empty() {
        out.push(Profile {
            backend: ffargs::BACKEND_VAAPI.into(),
            device: node.clone(),
            amd: true,
            ..Default::default()
        });
    }
    if nvidia || !fsys.glob("/dev/nvidia0").is_empty() {
        out.push(Profile {
            backend: ffargs::BACKEND_NVENC.into(),
            device: device.into(),
            ..Default::default()
        });
    }
    if !fsys.glob("/dev/mpp_service").is_empty() {
        out.push(Profile {
            backend: ffargs::BACKEND_RKMPP.into(),
            ..Default::default()
        });
    }
    if !fsys.glob("/dev/video*").is_empty() {
        out.push(Profile {
            backend: ffargs::BACKEND_V4L2M2M.into(),
            ..Default::default()
        });
    }
    out
}

/// SmartMinSpeed is the floor `smart` applies (plan §7.3): below it a backend
/// would start every stream behind playback.
pub const SMART_MIN_SPEED: f64 = 2.0;

/// Smart picks a status from probe results the way plan §7.3 says: usable, not
/// experimental, at least SMART_MIN_SPEED, then the first in goos order.
pub fn smart<'a>(goos: &str, statuses: &'a [Status]) -> Option<&'a Status> {
    let order: &[&str] = match goos {
        "darwin" => &[ffargs::BACKEND_VIDEOTOOLBOX],
        "linux" => &[ffargs::BACKEND_QSV, ffargs::BACKEND_VAAPI],
        _ => &[],
    };
    for b in order {
        if let Some(s) = statuses.iter().find(|s| {
            s.profile.backend == *b && s.usable && !s.experimental && s.speed >= SMART_MIN_SPEED
        }) {
            return Some(s);
        }
    }
    None
}

/// ToneMapStatus is the result of test-running one HDR to SDR chain (plan §10).
#[derive(Clone, Debug, Default)]
pub struct ToneMapStatus {
    pub chain: String,
    pub usable: bool,
    pub reason: String,
    pub detail: String,
    pub luma: f64,
    pub naive: f64,
}

/// ToneMapMinDelta is how far the chain's mean luma must sit from the control.
pub const TONE_MAP_MIN_DELTA: f64 = 5.0;
/// ToneMapMinLuma is the darkest mean luma a chain may produce on the sample.
pub const TONE_MAP_MIN_LUMA: f64 = 40.0;

/// ProbeToneMap runs the control and then the chain, both on the generated PQ
/// sample, and accepts the chain when it runs and its output is a real
/// conversion: mean luma at least TONE_MAP_MIN_DELTA from the control and
/// inside the legal range.
pub fn probe_tone_map(ctx: &Context, c: &Config, tm: &str, enc: &Profile) -> ToneMapStatus {
    let mut st = ToneMapStatus {
        chain: tm.into(),
        ..Default::default()
    };
    let timeout = if c.timeout.is_zero() {
        Duration::from_secs(60)
    } else {
        c.timeout
    };
    let run = c.run.clone();
    let tmp = if c.temp_dir.is_empty() {
        std::env::temp_dir()
    } else {
        c.temp_dir.clone().into()
    };
    let dir = match tempfile::Builder::new()
        .prefix("vod-tmprobe-")
        .tempdir_in(&tmp)
    {
        Ok(d) => d,
        Err(err) => {
            st.reason = REASON_UNKNOWN.into();
            st.detail = err.to_string();
            return st;
        }
    };
    let (probe_ctx, cancel) = ctx.with_timeout(timeout);
    let sample_path = dir.path().join("sample.mkv");
    let sample = match &run {
        Some(run) => {
            let (_, err) = run(
                &probe_ctx,
                &ffargs::tone_map_sample_args(&c.ffmpeg, &sample_path.to_string_lossy()),
            );
            if err.is_some() {
                String::new()
            } else {
                sample_path.to_string_lossy().into_owned()
            }
        }
        None => {
            let (_, err) = exec_runner(
                &probe_ctx,
                &ffargs::tone_map_sample_args(&c.ffmpeg, &sample_path.to_string_lossy()),
            );
            if err.is_some() {
                String::new()
            } else {
                sample_path.to_string_lossy().into_owned()
            }
        }
    };
    let measure = |chain: &str, name: &str| -> (f64, String, Option<Error>) {
        let file = dir.path().join(name);
        let argv =
            ffargs::tone_map_probe_args(&c.ffmpeg, chain, enc, &sample, &file.to_string_lossy());
        let (stderr, err) = match &run {
            Some(run) => run(&probe_ctx, &argv),
            None => exec_runner(&probe_ctx, &argv),
        };
        if err.is_some() {
            if probe_ctx.err().is_some() {
                return (0.0, REASON_TIMEOUT.into(), err);
            }
            return (0.0, classify(&stderr), Some(Error::new(tail(&stderr))));
        }
        let text = match std::fs::read_to_string(&file) {
            Ok(t) => t,
            Err(e) => return (0.0, REASON_UNKNOWN.into(), Some(Error::from_io(&e))),
        };
        match mean_yavg(&text) {
            Some(v) => (v, String::new(), None),
            None => (
                0.0,
                REASON_UNKNOWN.into(),
                Some(Error::new(format!("no luma statistics in {}", name))),
            ),
        }
    };
    let (naive, reason, err) = measure(ffargs::TONE_MAP_NONE, "control.txt");
    if let Some(err) = err {
        st.reason = reason;
        st.detail = format!("control run: {}", err.message());
        cancel.cancel();
        return st;
    }
    st.naive = naive;
    let (luma, reason, err) = measure(tm, "chain.txt");
    if let Some(err) = err {
        st.reason = reason;
        st.detail = err.message().to_string();
        cancel.cancel();
        return st;
    }
    st.luma = luma;
    // Kept as two comparisons, not a RangeInclusive::contains: Go's `luma <
    // ToneMapMinLuma || luma > 235` lets a NaN luma fall through.
    #[allow(clippy::manual_range_contains)]
    if luma < TONE_MAP_MIN_LUMA || luma > 235.0 {
        st.reason = REASON_TONEMAP_FAILED.into();
        st.detail = format!("mean luma {:.1} is black or outside the legal range", luma);
    } else if (luma - naive).abs() < TONE_MAP_MIN_DELTA {
        st.reason = REASON_TONEMAP_FAILED.into();
        st.detail = format!(
            "mean luma {:.1} equals the unconverted {:.1}: the chain only relabels the stream",
            luma, naive
        );
    } else {
        st.usable = true;
    }
    cancel.cancel();
    st
}

/// meanYAVG averages the lavfi.signalstats.YAVG values of a metadata=print file.
pub fn mean_yavg(s: &str) -> Option<f64> {
    let mut sum = 0.0;
    let mut n = 0;
    for line in s.split('\n') {
        let line = line.trim();
        let Some(idx) = line.find("lavfi.signalstats.YAVG=") else {
            continue;
        };
        let v = &line[idx + "lavfi.signalstats.YAVG=".len()..];
        let Ok(f) = v.parse::<f64>() else {
            continue;
        };
        sum += f;
        n += 1;
    }
    if n == 0 {
        None
    } else {
        Some(sum / n as f64)
    }
}

fn which(name: &str) -> Option<PathBuf> {
    let path = std::env::var_os("PATH")?;
    std::env::split_paths(&path)
        .map(|d| d.join(name))
        .find(|p| p.is_file())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;
    use std::sync::Mutex;

    fn fake(stderr: &str, err: Option<Error>) -> Runner {
        let stderr = stderr.to_string();
        Arc::new(move |_ctx, _argv| (stderr.clone(), err.clone()))
    }
    fn ok_grid() -> Grid {
        Arc::new(|_ctx, _dir, _ms, _n| Ok(()))
    }

    #[test]
    fn test_probe_usable() {
        let st = probe(
            &Context::background(),
            &Config {
                ffmpeg: "ffmpeg".into(),
                run: Some(fake("", None)),
                grid: Some(ok_grid()),
                ..Default::default()
            },
            &Profile {
                backend: ffargs::BACKEND_VIDEOTOOLBOX.into(),
                ..Default::default()
            },
        );
        assert!(
            st.usable && st.reason.is_empty() && !st.experimental && st.name == "videotoolbox",
            "{:?}",
            st
        );
        assert_eq!(st.codecs.len(), 1);
    }

    #[test]
    fn test_probe_reasons() {
        let cases = [
            (
                "Cannot open /dev/dri/renderD128: No such file or directory",
                REASON_DEVICE_MISSING,
            ),
            (
                "open /dev/dri/renderD128: Permission denied",
                REASON_PERMISSION_DENIED,
            ),
            (
                "OpenEncodeSessionEx failed: out of memory (10)",
                REASON_SESSION_LIMIT,
            ),
            (
                "Error initializing output stream: libva: va_getDriverName() failed",
                REASON_DRIVER_ERROR,
            ),
            ("something odd", REASON_UNKNOWN),
        ];
        for (stderr, want) in cases {
            let st = probe(
                &Context::background(),
                &Config {
                    ffmpeg: "ffmpeg".into(),
                    run: Some(fake(stderr, Some(Error::new("exit 1")))),
                    grid: Some(ok_grid()),
                    ..Default::default()
                },
                &Profile {
                    backend: ffargs::BACKEND_VAAPI.into(),
                    ..Default::default()
                },
            );
            assert!(
                !st.usable && st.reason == want && st.experimental && !st.detail.is_empty(),
                "{:?} want {}",
                st,
                want
            );
        }
    }

    #[test]
    fn test_probe_grid_failed() {
        let bad: Grid =
            Arc::new(|_ctx, _dir, _ms, _n| Err(Error::new("segment 1 starts at 14.040 s")));
        let st = probe(
            &Context::background(),
            &Config {
                ffmpeg: "ffmpeg".into(),
                run: Some(fake("", None)),
                grid: Some(bad),
                ..Default::default()
            },
            &Profile {
                backend: ffargs::BACKEND_VIDEOTOOLBOX.into(),
                ..Default::default()
            },
        );
        assert!(!st.usable && st.reason == REASON_GRID_FAILED);
        assert!(st.detail.contains("14.040"));
    }

    #[test]
    fn test_probe_timeout() {
        let ctx = Context::background();
        let (ctx, cancel) = ctx.with_cancel();
        cancel.cancel();
        let run: Runner = Arc::new(|ctx, _argv| (String::new(), ctx.err()));
        let st = probe(
            &ctx,
            &Config {
                ffmpeg: "ffmpeg".into(),
                run: Some(run),
                grid: Some(ok_grid()),
                ..Default::default()
            },
            &Profile {
                backend: ffargs::BACKEND_VIDEOTOOLBOX.into(),
                ..Default::default()
            },
        );
        assert!(!st.usable && st.reason == REASON_TIMEOUT);
    }

    #[test]
    fn test_exec_runner_results() {
        let _slot = crate::test_support::child_slot();
        let sh = |script: &str| vec!["/bin/sh".to_string(), "-c".into(), script.into()];
        let background = Context::background();

        let (stderr, err) = exec_runner(&background, &sh("echo fine >&2"));
        assert_eq!(stderr, "fine\n");
        assert!(err.is_none());

        let (stderr, err) = exec_runner(&background, &sh("echo broken >&2; exit 4"));
        assert_eq!(stderr, "broken\n");
        assert_eq!(err.unwrap().message(), "exit status 4");

        let (ctx, _cancel) = background.with_timeout(Duration::from_secs(2));
        let (stderr, err) = exec_runner(&ctx, &sh("echo hung >&2; exec sleep 1000"));
        assert_eq!(stderr, "hung\n");
        assert!(err.unwrap().is(&crate::error::DEADLINE_EXCEEDED));
    }

    #[test]
    fn test_ffprobe_grid_errors() {
        let _slot = crate::test_support::child_slot();
        let dir = tempfile::tempdir().unwrap();
        let ffprobe = dir.path().join("ffprobe");
        let fake = |script: &str| crate::transcode::child::write_program(&ffprobe, script);
        let ffmpeg = dir.path().join("ffmpeg").to_string_lossy().into_owned();
        let segments = dir.path().to_string_lossy().into_owned();

        fake("echo 'bad segment' >&2; exit 1");
        let grid = ffprobe_grid(&ffmpeg).unwrap();
        let err = grid(&Context::background(), &segments, PROBE_SEG_MS, 1).unwrap_err();
        assert_eq!(err.message(), "segment 0: ffprobe: bad segment");

        fake("exec sleep 1000");
        let (ctx, _cancel) = Context::background().with_timeout(Duration::from_millis(200));
        let err = grid(&ctx, &segments, PROBE_SEG_MS, 1).unwrap_err();
        assert_eq!(
            err.message(),
            "segment 0: ffprobe: context deadline exceeded"
        );
    }

    #[test]
    fn test_probe_uses_real_encoder_flags() {
        let got = Arc::new(Mutex::new(Vec::new()));
        let g = got.clone();
        let run: Runner = Arc::new(move |_ctx, argv| {
            *g.lock().unwrap() = argv.to_vec();
            (String::new(), None)
        });
        probe(
            &Context::background(),
            &Config {
                ffmpeg: "ffmpeg".into(),
                run: Some(run),
                grid: Some(ok_grid()),
                ..Default::default()
            },
            &Profile {
                backend: ffargs::BACKEND_VIDEOTOOLBOX.into(),
                ..Default::default()
            },
        );
        let j = got.lock().unwrap().join(" ");
        for w in [
            "-c:v h264_videotoolbox",
            "-force_key_frames expr:gte(t,n_forced*4.000)",
            "-output_ts_offset 10.000",
            "-t 12.000",
        ] {
            assert!(j.contains(w), "argv lacks {:?}: {}", w, j);
        }
    }

    #[test]
    fn test_check_packets() {
        let good = "10.000000,K__\n10.040000,___\n10.080000,___\n";
        check_packets(good, 0, 4000).unwrap();
        for (name, csv, k) in [
            ("late", "10.050000,K__\n", 0),
            ("no key", "10.000000,___\n", 0),
            ("two keys", "10.000000,K__\n10.040000,K__\n", 0),
            ("wrong seg", good, 1),
            ("empty", "", 0),
        ] {
            assert!(check_packets(csv, k, 4000).is_err(), "{}: no error", name);
        }
    }

    fn vt(speed: f64) -> Status {
        Status {
            name: "videotoolbox".into(),
            usable: true,
            speed,
            profile: Profile {
                backend: ffargs::BACKEND_VIDEOTOOLBOX.into(),
                ..Default::default()
            },
            ..Default::default()
        }
    }

    #[test]
    fn test_smart() {
        let mut exp = vt(7.9);
        exp.experimental = true;
        let bad = Status {
            name: "videotoolbox".into(),
            reason: REASON_DRIVER_ERROR.into(),
            profile: Profile {
                backend: ffargs::BACKEND_VIDEOTOOLBOX.into(),
                ..Default::default()
            },
            ..Default::default()
        };
        for (name, goos, v, want) in [
            ("works", "darwin", vec![vt(7.9)], true),
            ("too slow", "darwin", vec![vt(1.5)], false),
            ("experimental", "darwin", vec![exp], false),
            ("failed", "darwin", vec![bad], false),
            ("not probed", "darwin", vec![], false),
            ("windows none", "windows", vec![vt(7.9)], false),
        ] {
            assert_eq!(smart(goos, &v).is_some(), want, "{}", name);
        }
        let qsv = Status {
            name: "qsv".into(),
            usable: true,
            speed: 5.0,
            profile: Profile {
                backend: ffargs::BACKEND_QSV.into(),
                ..Default::default()
            },
            ..Default::default()
        };
        let va = Status {
            name: "vaapi".into(),
            usable: true,
            speed: 9.0,
            profile: Profile {
                backend: ffargs::BACKEND_VAAPI.into(),
                ..Default::default()
            },
            ..Default::default()
        };
        assert_eq!(
            smart("linux", &[va.clone(), qsv.clone()]).map(|s| s.name.clone()),
            Some("qsv".into())
        );
        assert_eq!(
            smart("linux", &[va]).map(|s| s.name.clone()),
            Some("vaapi".into())
        );
    }

    struct FakeFS(BTreeMap<String, String>);
    impl FS for FakeFS {
        fn glob(&self, pattern: &str) -> Vec<String> {
            self.0
                .keys()
                .filter(|k| glob_match(pattern, k))
                .cloned()
                .collect()
        }
        fn read_file(&self, name: &str) -> Option<String> {
            self.0.get(name).cloned()
        }
    }
    fn fs(pairs: &[(&str, &str)]) -> FakeFS {
        FakeFS(
            pairs
                .iter()
                .map(|(k, v)| ((*k).to_string(), (*v).to_string()))
                .collect(),
        )
    }

    #[test]
    fn test_candidates() {
        let names = |ps: Vec<Profile>| {
            ps.iter()
                .map(|p| {
                    let mut n = p.backend.clone();
                    if p.amd {
                        n.push_str("-amd");
                    }
                    if p.windows {
                        n.push_str("-win");
                    }
                    n
                })
                .collect::<Vec<_>>()
                .join(",")
        };
        let intel = fs(&[
            ("/dev/dri/renderD128", ""),
            ("/sys/class/drm/card0/device/vendor", "0x8086"),
        ]);
        let amd = fs(&[
            ("/dev/dri/renderD128", ""),
            ("/sys/class/drm/card0/device/vendor", "0x1002"),
        ]);
        let nv = fs(&[
            ("/sys/class/drm/card0/device/vendor", "0x10de"),
            ("/dev/nvidia0", ""),
        ]);
        let rk = fs(&[("/dev/mpp_service", "")]);
        let pi = fs(&[("/dev/video10", "")]);
        let bare = fs(&[]);
        for (name, goos, f, want) in [
            ("mac", "darwin", &bare as &dyn FS, "videotoolbox"),
            ("intel", "linux", &intel, "qsv,vaapi"),
            ("amd", "linux", &amd, "vaapi-amd"),
            ("nvidia", "linux", &nv, "nvenc"),
            ("rockchip", "linux", &rk, "rkmpp"),
            ("pi", "linux", &pi, "v4l2m2m"),
            ("bare", "linux", &bare, ""),
            ("windows", "windows", &bare, "qsv-win,nvenc,amf"),
            ("other os", "plan9", &bare, ""),
        ] {
            assert_eq!(names(candidates(goos, f, "")), want, "{}", name);
        }
        assert_eq!(
            candidates("linux", &intel, "/dev/dri/renderD129")[0].device,
            "/dev/dri/renderD129"
        );
        assert!(!experimental(ffargs::BACKEND_VIDEOTOOLBOX, "darwin"));
        assert!(experimental(ffargs::BACKEND_NVENC, "linux"));
        assert!(experimental(ffargs::BACKEND_QSV, "windows"));
        assert!(!experimental(ffargs::BACKEND_QSV, "linux"));
    }

    fn luma_runner(control: f64, chain: f64, fail: &str) -> Runner {
        let fail = fail.to_string();
        Arc::new(move |_ctx, argv| {
            let joined = argv.join(" ");
            if !fail.is_empty() && joined.contains(&fail) {
                return (
                    format!("No such filter: '{}'", fail),
                    Some(Error::new("exit status 1")),
                );
            }
            let mut file = String::new();
            for a in argv {
                if let Some(i) = a.find("file=") {
                    file = a[i + "file=".len()..].to_string();
                }
            }
            let v = if joined.contains("-vf format=yuv420p,signalstats") {
                control
            } else {
                chain
            };
            let text = format!(
                "frame:0 pts:0\nlavfi.signalstats.YAVG={:.3}\nframe:1 pts:1\nlavfi.signalstats.YAVG={:.3}\n",
                v, v
            );
            let _ = std::fs::write(file, text);
            (String::new(), None)
        })
    }

    #[test]
    fn test_probe_tone_map() {
        let mut c = Config {
            ffmpeg: "ffmpeg".into(),
            ..Default::default()
        };
        c.run = Some(luma_runner(126.6, 150.2, ""));
        let st = probe_tone_map(
            &Context::background(),
            &c,
            ffargs::TONE_MAP_ZSCALE,
            &Profile::default(),
        );
        assert!(st.usable, "{:?}", st);
        assert_eq!((st.luma, st.naive), (150.2, 126.6));

        c.run = Some(luma_runner(126.6, 126.6, ""));
        let st = probe_tone_map(
            &Context::background(),
            &c,
            ffargs::TONE_MAP_VT,
            &Profile {
                backend: ffargs::BACKEND_VIDEOTOOLBOX.into(),
                ..Default::default()
            },
        );
        assert!(!st.usable && st.reason == REASON_TONEMAP_FAILED, "{:?}", st);

        c.run = Some(luma_runner(126.6, 16.0, ""));
        let st = probe_tone_map(
            &Context::background(),
            &c,
            ffargs::TONE_MAP_VAAPI,
            &Profile {
                backend: ffargs::BACKEND_VAAPI.into(),
                ..Default::default()
            },
        );
        assert!(!st.usable, "{:?}", st);

        c.run = Some(luma_runner(126.6, 250.0, ""));
        let st = probe_tone_map(
            &Context::background(),
            &c,
            ffargs::TONE_MAP_PLACEBO,
            &Profile::default(),
        );
        assert!(!st.usable, "{:?}", st);

        c.run = Some(luma_runner(126.6, 150.0, "tonemap_vaapi"));
        let st = probe_tone_map(
            &Context::background(),
            &c,
            ffargs::TONE_MAP_VAAPI,
            &Profile {
                backend: ffargs::BACKEND_VAAPI.into(),
                ..Default::default()
            },
        );
        assert!(
            !st.usable && !st.reason.is_empty() && !st.detail.is_empty(),
            "{:?}",
            st
        );
    }

    #[test]
    fn test_mean_yavg() {
        assert_eq!(
            mean_yavg("lavfi.signalstats.YAVG=100\nlavfi.signalstats.YAVG=120\n"),
            Some(110.0)
        );
        assert_eq!(mean_yavg("nothing"), None);
    }

    /// Port of `TestRealBackend`: with VOD_HW naming a backend, the real probe
    /// must find it usable and the segment grid must check.
    #[test]
    fn test_real_backend() {
        let Ok(backend) = std::env::var("VOD_HW") else {
            return;
        };
        let ffmpeg = std::env::var("VOD_FFMPEG").unwrap_or_else(|_| "ffmpeg".into());
        let st = probe(
            &Context::background(),
            &Config {
                ffmpeg,
                ..Default::default()
            },
            &Profile {
                backend: backend.clone(),
                device: std::env::var("VOD_HW_DEVICE").unwrap_or_default(),
                ..Default::default()
            },
        );
        assert!(
            st.usable,
            "backend {backend} not usable: {}: {}",
            st.reason, st.detail
        );
        assert!(st.detail.is_empty(), "grid not checked: {}", st.detail);
    }

    /// Port of `TestRealToneMap`: with VOD_TONEMAP_FFMPEG and VOD_TONEMAP_DIR
    /// set, zscale really converts HDR to SDR and `build`'s argv produces an
    /// SDR BT.709 stream. Without them it returns, like Go's skip.
    #[test]
    fn test_real_tone_map() {
        // Spawns a child process (ffmpeg): one slot from the shared child pool
        // for the test's whole body.
        let _slot = crate::test_support::child_slot();
        // A real encoder: one at a time across the whole suite, so the machine is
        // never running several ffmpeg encodes beside everything else.
        let _encoder = crate::test_support::serial_slot("real-encoder");
        let Ok(ffmpeg) = std::env::var("VOD_TONEMAP_FFMPEG") else {
            return;
        };
        let Ok(dir) = std::env::var("VOD_TONEMAP_DIR") else {
            return;
        };
        let dir = std::path::PathBuf::from(dir);
        let config = Config {
            ffmpeg: ffmpeg.clone(),
            temp_dir: dir.to_string_lossy().into_owned(),
            ..Default::default()
        };
        let st = probe_tone_map(
            &Context::background(),
            &config,
            ffargs::TONE_MAP_ZSCALE,
            &Profile::default(),
        );
        assert!(st.usable, "zscale chain: {st:?}");

        let hdr = dir.join("vod-hdr-src.mp4");
        let out = dir.join("vod-hdr-out");
        let _ = std::fs::remove_dir_all(&out);
        std::fs::create_dir_all(&out).unwrap();
        let gen = std::process::Command::new(&ffmpeg)
            .args([
                "-hide_banner",
                "-loglevel",
                "error",
                "-y",
                "-f",
                "lavfi",
                "-i",
                "testsrc2=s=1280x720:r=25:d=6",
                "-vf",
                "format=yuv420p10le,setparams=color_primaries=bt2020:color_trc=smpte2084:colorspace=bt2020nc",
                "-c:v",
                "libx265",
                "-x265-params",
                "log-level=error",
                "-pix_fmt",
                "yuv420p10le",
                "-color_primaries",
                "bt2020",
                "-color_trc",
                "smpte2084",
                "-colorspace",
                "bt2020nc",
            ])
            .arg(&hdr)
            .output()
            .unwrap();
        assert!(
            gen.status.success(),
            "generate HDR source: {}",
            String::from_utf8_lossy(&gen.stderr)
        );
        let argv = ffargs::build(&ffargs::Job {
            ffmpeg: ffmpeg.clone(),
            input_url: hdr.to_string_lossy().into_owned(),
            segment_ms: 2000,
            video_pos: 0,
            audio_pos: -1,
            burn_pos: -1,
            src_width: 1280,
            src_height: 720,
            spec: crate::transcode::spec::Spec {
                video_codec: "h264".into(),
                max_height: 720,
                ..Default::default()
            },
            preset: "veryfast".into(),
            tone_map: ffargs::TONE_MAP_ZSCALE.into(),
            output_base: format!("file://{}", out.display()),
            ..Default::default()
        });
        let mut args = Vec::new();
        let mut i = 0;
        while i < argv.len() {
            match argv[i].as_str() {
                "-reconnect"
                | "-reconnect_on_network_error"
                | "-reconnect_delay_max"
                | "-method"
                | "-http_persistent" => i += 1,
                "-hls_segment_filename" => {
                    args.push(argv[i].clone());
                    args.push(out.join("seg-%d.ts").to_string_lossy().into_owned());
                    i += 1;
                }
                _ => args.push(argv[i].clone()),
            }
            i += 1;
        }
        *args.last_mut().unwrap() = out.join("ffmpeg.m3u8").to_string_lossy().into_owned();
        let run = std::process::Command::new(&args[0])
            .args(&args[1..])
            .output()
            .unwrap();
        assert!(
            run.status.success(),
            "run: {}\nargv: {}",
            String::from_utf8_lossy(&run.stderr),
            args.join(" ")
        );
        let seg = out.join("seg-0.ts");
        let decoded = std::process::Command::new(&ffmpeg)
            .args(["-hide_banner", "-i"])
            .arg(&seg)
            .args(["-f", "null", "-"])
            .output()
            .unwrap();
        assert!(
            decoded.status.success(),
            "decode {}: {}",
            seg.display(),
            String::from_utf8_lossy(&decoded.stderr)
        );
        let log = String::from_utf8_lossy(&decoded.stderr);
        for want in ["bt709", "yuv420p"] {
            assert!(log.contains(want), "output stream lacks {want}:\n{log}");
        }
        assert!(
            !log.contains("smpte2084") && !log.contains("bt2020"),
            "output is still tagged HDR:\n{log}"
        );
    }
}
