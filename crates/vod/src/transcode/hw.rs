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
/// passed by a probe report from real hardware.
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

    fn fake(stderr: &str, err: Option<Error>) -> Runner {
        let stderr = stderr.to_string();
        Arc::new(move |_ctx, _argv| (stderr.clone(), err.clone()))
    }
    fn ok_grid() -> Grid {
        Arc::new(|_ctx, _dir, _ms, _n| Ok(()))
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
}
