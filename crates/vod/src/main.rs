//! The vod server binary: flags, startup, graceful shutdown, and the `hwtest`
//! subcommand. All request logic lives in the library; this file mirrors
//! cmd/vod/main.go and cmd/vod/hwtest.go.
use bytes::Bytes;
use http_body_util::combinators::BoxBody;
use http_body_util::{BodyExt, Full};
use hyper::body::{Frame, Incoming};
use hyper::service::service_fn;
use hyper_util::rt::TokioIo;
use std::{
    convert::Infallible,
    path::Path,
    pin::Pin,
    sync::{
        atomic::{AtomicUsize, Ordering},
        Arc, Mutex,
    },
    task::{Context as TaskContext, Poll},
    time::Duration,
};
use vod::api::{
    engine::{new, Options, Revalidate, TranscodeOptions},
    types::{Authorizer, IndexDialect},
    HWTestReport, Handler,
};
use vod::httpx::Request;
use vod::transcode::log::{Level, Logger};

mod transport;
use transport::Verdict;

/// The global allocator: jemalloc, so freed segment buffers go back to the OS.
#[cfg(not(target_env = "msvc"))]
#[global_allocator]
static ALLOC: tikv_jemallocator::Jemalloc = tikv_jemallocator::Jemalloc;

/// Rewrites the pre-stage-2b URL grammar
/// `/local/<proto>/content/<id>/<artifact>` to `/<proto>/<id>/<artifact>`.
///
/// Go's `rewriteLegacyPath` removes exactly one leading slash before splitting
/// (`strings.TrimPrefix`, not `TrimLeft`), so `//local/hls/content/...` has six
/// segments and is left alone. `strip_prefix` keeps that: a second leading
/// slash makes `parts[0]` empty and the shape does not match.
fn legacy_path(path: &str) -> String {
    let parts: Vec<_> = path.strip_prefix('/').unwrap_or(path).split('/').collect();
    if parts.len() == 5
        && parts[0] == "local"
        && parts[2] == "content"
        && parts.iter().all(|part| !part.is_empty())
    {
        format!("/{}/{}/{}", parts[1], parts[3], parts[4])
    } else {
        path.to_string()
    }
}

/// Build the library request for one served request: the legacy path rewrite,
/// the raw query (Go's `r.URL.RawQuery`, which an Authorizer reads), the
/// headers and the request's own context. Kept out of the connection closure so
/// a test can pin the mapping.
///
/// `context` is Go's `r.Context()`: the connection's disconnect watcher cancels
/// it (see `watch_disconnect`), and the engine resolves a transcode wait with
/// its error instead of answering an HTTP status.
///
/// `target` is present when the front end had to rewrite the request target
/// for hyper; it carries what Go's `url.ParseRequestURI` produced instead. Go
/// deletes the promoted `Host` header before the handler runs
/// (`delete(req.Header, "Host")`), so the Authorizer sees the same map here:
/// `Headers::from_wire` is the same mutation set, and it is public so an
/// embedding server can share it.
///
/// Header values stay bytes (net/http accepts obs-text) and keep wire order:
/// `Headers::get` is Go's `Header.Get`, which returns the **first** value of a
/// repeated name, not the last.
///
/// `Headers::from_wire` is fallible because it applies `readTransfer`'s
/// smuggling checks. Behind [`transport::plan`] none of them can fire — the
/// same checks already ran on these exact lines before hyper saw the head — so
/// an error here means a caller built its own front end. It is answered the
/// way net/http answers them: a plain 400 before any handler.
fn library_request_context<B>(
    request: &hyper::Request<B>,
    target: Option<&transport::Target>,
    exact_headers: Option<&[(Vec<u8>, Vec<u8>)]>,
    context: vod::api::Context,
) -> Result<Request, vod::api::WireError> {
    let http10 = request.version() == hyper::Version::HTTP_10;
    let headers = match exact_headers {
        Some(values) => vod::api::Headers::from_wire(
            http10,
            values
                .iter()
                .map(|(name, value)| (name.as_slice(), value.as_slice())),
        )?,
        None => {
            // No transport entry (an embedding server, or a hyper-parsed head
            // we did not see): use hyper's view, which trims trailing OWS.
            vod::api::Headers::from_wire(
                http10,
                request
                    .headers()
                    .iter()
                    .map(|(name, value)| (name.as_str().as_bytes(), value.as_bytes())),
            )?
        }
    };
    let (path, query) = match target {
        Some(target) => (target.path.clone(), target.query.clone()),
        None => (
            request.uri().path().to_owned(),
            request
                .uri()
                .query()
                .unwrap_or_default()
                .as_bytes()
                .to_vec(),
        ),
    };
    Ok(Request {
        method: request.method().as_str().to_owned(),
        path: legacy_path(&path),
        query,
        headers,
        context,
    })
}

/// The mapping above with `context.Background()`, for the tests that pin it:
/// the binary always tracks a client disconnect.
#[cfg(test)]
fn library_request<B>(
    request: &hyper::Request<B>,
    target: Option<&transport::Target>,
    exact_headers: Option<&[(Vec<u8>, Vec<u8>)]>,
) -> Result<Request, vod::api::WireError> {
    library_request_context(
        request,
        target,
        exact_headers,
        vod::api::Context::background(),
    )
}

/// Go's time.ParseDuration, including compound forms like "1h30m" and the
/// units vod-test passes ("50ms", "-1s"). The sign is returned separately: a
/// negative revalidate interval means "re-check every request".
///
/// The error texts are `time.ParseDuration`'s (`time: invalid duration`,
/// `time: missing unit`, `time: unknown unit`). `flag`'s `durationValue.Set`
/// discards them and reports `parse error`, so a flag error never shows them;
/// they are kept verbatim for direct callers and the unit tests. The
/// arithmetic is the existing floating-point one, not Go's exact
/// integer/fraction split, so a value at the edge of int64 nanoseconds can
/// round; recorded in the notes.
fn parse_duration(s: &str) -> Result<(bool, Duration), String> {
    let invalid = || format!("time: invalid duration {}", vod::gofmt::quote(s));
    let mut rest = s;
    let mut negative = false;
    if let Some(r) = rest.strip_prefix('-') {
        negative = true;
        rest = r;
    } else if let Some(r) = rest.strip_prefix('+') {
        rest = r;
    }
    if rest == "0" {
        return Ok((negative, Duration::ZERO));
    }
    if rest.is_empty() {
        return Err(invalid());
    }
    let mut total = 0f64;
    while !rest.is_empty() {
        let bytes = rest.as_bytes();
        // The next character must be [0-9.].
        if bytes[0] != b'.' && !bytes[0].is_ascii_digit() {
            return Err(invalid());
        }
        let mut end = 0;
        while end < bytes.len() && bytes[end].is_ascii_digit() {
            end += 1;
        }
        let pre = end > 0;
        let mut number_end = end;
        let mut post = false;
        if end < bytes.len() && bytes[end] == b'.' {
            let mut after = end + 1;
            while after < bytes.len() && bytes[after].is_ascii_digit() {
                after += 1;
            }
            post = after > end + 1;
            number_end = after;
        }
        if !pre && !post {
            return Err(invalid());
        }
        let n: f64 = rest[..number_end].parse().map_err(|_| invalid())?;
        rest = &rest[number_end..];
        // The unit runs until the next digit or '.', as Go's parse loop does.
        let unit_end = rest
            .find(|c: char| c == '.' || c.is_ascii_digit())
            .unwrap_or(rest.len());
        if unit_end == 0 {
            return Err(format!(
                "time: missing unit in duration {}",
                vod::gofmt::quote(s)
            ));
        }
        let unit = &rest[..unit_end];
        rest = &rest[unit_end..];
        let scale = match unit {
            "ns" => 1e-9,
            "us" | "µs" => 1e-6,
            "ms" => 1e-3,
            "s" => 1.0,
            "m" => 60.0,
            "h" => 3600.0,
            _ => {
                return Err(format!(
                    "time: unknown unit {} in duration {}",
                    vod::gofmt::quote(unit),
                    vod::gofmt::quote(s)
                ))
            }
        };
        total += n * scale;
    }
    Ok((negative, Duration::from_secs_f64(total)))
}

fn parse_log_level(s: &str) -> Result<Level, String> {
    Level::parse(s).ok_or_else(|| format!("-log-level {s:?}: want debug, info, warn or error"))
}

/// Go's `log.New(os.Stderr, "vod: ", log.LstdFlags|log.Lmicroseconds)` line:
/// `vod: 2026/11/15 15:13:33.123456 <message>`, in the process's local zone.
/// `-log-level` does not filter these lines in Go (the standard logger has no
/// level), so a startup or shutdown line always appears.
fn std_log(message: &str) {
    let now = vod::gotime::Time::now();
    let offset = vod::localtime::offset_seconds(now.unix());
    eprintln!(
        "vod: {} {message}",
        vod::localtime::format_std_log_time(now.unix(), now.nanosecond(), offset)
    );
}

fn look_path(name: &str) -> Option<String> {
    if name.contains('/') {
        return Path::new(name).is_file().then(|| name.to_string());
    }
    let path = std::env::var_os("PATH")?;
    std::env::split_paths(&path)
        .map(|d| d.join(name))
        .find(|p| p.is_file())
        .map(|p| p.to_string_lossy().into_owned())
}

/// Port of `cmd/vod`'s `transcodeOptions`: an empty `-ffmpeg` disables
/// transcoding and leaves every other field as given; a non-empty value is
/// resolved through PATH here, so a typo fails at startup rather than on the
/// first play.
// The argument list is the Go function's parameter list, kept 1:1.
#[allow(clippy::too_many_arguments)]
fn transcode_options(
    ffmpeg: &str,
    storage: &str,
    work_dir: &str,
    cache_bytes: i64,
    max_concurrent: i64,
    hwaccel: &str,
    hwaccel_device: &str,
    hwaccel_decode: &str,
    hwaccel_max: i64,
    hwaccel_prefer: &str,
) -> Result<TranscodeOptions, String> {
    let mut options = TranscodeOptions {
        storage: storage.into(),
        work_dir: work_dir.into(),
        cache_bytes,
        max_concurrent,
        hw_accel: hwaccel.into(),
        hw_device: hwaccel_device.into(),
        hw_decode: hwaccel_decode.into(),
        hw_max_sessions: hwaccel_max,
        hw_prefer: hwaccel_prefer.into(),
        ..Default::default()
    };
    if ffmpeg.is_empty() {
        return Ok(options);
    }
    let Some(path) = look_path(ffmpeg) else {
        // exec.LookPath's two texts: a bare name searched on PATH, and a path
        // whose stat failed.
        let detail = if ffmpeg.contains('/') {
            format!("stat {ffmpeg}: no such file or directory")
        } else {
            "executable file not found in $PATH".to_string()
        };
        return Err(format!(
            "-ffmpeg {}: exec: {}: {detail}",
            vod::gofmt::quote(ffmpeg),
            vod::gofmt::quote(ffmpeg)
        ));
    };
    options.ffmpeg_path = path;
    Ok(options)
}

/// Port of `cmd/vod`'s `openIndexDB`: a path becomes a usable SQLite handle,
/// and an unusable path is an error rather than a silent memory-only start.
fn open_index_db(path: &str) -> Result<vod::database::Database, String> {
    let db = vod::database::Database::sqlite(path).map_err(|error| error.to_string())?;
    if let Err(error) = db.ping() {
        db.close();
        return Err(error.to_string());
    }
    Ok(db)
}

/// One `flag` definition, rendered by [`usage`] the way Go's
/// `FlagSet.PrintDefaults` renders it (cmd/vod/main.go registers these with
/// the standard `flag` package, so `-h` is its generated list, not a
/// hand-written one).
struct FlagDef {
    name: &'static str,
    /// Go's `UnquoteUsage` type name: `""` for a bool, otherwise the flag
    /// type's name. `auth-token` overrides it with the backquoted name in its
    /// usage text, exactly as `UnquoteUsage` does.
    kind: &'static str,
    usage: &'static str,
    /// Go's `DefValue` when it is not the type's zero value, already in the
    /// form `%v` prints (strings are quoted at render time).
    default: Option<&'static str>,
}

/// The flags in `FlagSet.PrintDefaults` order (`VisitAll` sorts by name).
const FLAGS: &[FlagDef] = &[
    FlagDef {
        name: "auth-token",
        kind: "string",
        usage: "test/dev only: when set, every request must carry `Authorization: Bearer <token>` (401 without, 403 for a wrong token)",
        default: None,
    },
    FlagDef {
        name: "cache-validate",
        kind: "",
        usage: "deprecated: accepted and ignored; cache validation is always on (see -revalidate)",
        default: None,
    },
    FlagDef {
        name: "close-timeout",
        kind: "duration",
        usage: "how long shutdown waits for in-flight requests before force-closing their files",
        default: Some("30s"),
    },
    FlagDef {
        name: "ffmpeg",
        kind: "string",
        usage: "ffmpeg binary for transcoding (empty disables it; a bare name is resolved through PATH)",
        default: None,
    },
    FlagDef {
        name: "hwaccel",
        kind: "string",
        usage: "hardware encoding: none, smart (probe, use when it works and is fast enough) or a backend name such as videotoolbox",
        default: None,
    },
    FlagDef {
        name: "hwaccel-decode",
        kind: "string",
        usage: "hardware decode: on or off (default on where supported)",
        default: None,
    },
    FlagDef {
        name: "hwaccel-device",
        kind: "string",
        usage: "device for the hardware backend, e.g. /dev/dri/renderD128 or a CUDA index (default: the backend's own)",
        default: None,
    },
    FlagDef {
        name: "hwaccel-max",
        kind: "int",
        usage: "maximum concurrent hardware streams; more fall to software (0 = unlimited)",
        default: None,
    },
    FlagDef {
        name: "hwaccel-prefer",
        kind: "string",
        usage: "efficiency (default: use hardware to save CPU) or speed (use whichever encoder measured fastest)",
        default: None,
    },
    FlagDef {
        name: "ignore-edit-list",
        kind: "",
        usage: "ignore MP4 edit lists (vod_ignore_edit_list); by default they are honoured",
        default: None,
    },
    FlagDef {
        name: "index-db",
        kind: "string",
        usage: "path to a SQLite database for the persistent MKV index (empty = memory tier only)",
        default: None,
    },
    FlagDef {
        name: "listen",
        kind: "string",
        usage: "listen address",
        default: Some("127.0.0.1:8080"),
    },
    FlagDef {
        name: "log-level",
        kind: "string",
        usage: "minimum level of vod's own log: debug, info, warn or error (debug logs every request)",
        default: Some("info"),
    },
    FlagDef {
        name: "pprof",
        kind: "string",
        usage: "serve net/http/pprof on this address (e.g. 127.0.0.1:6060); off by default (backlog C3)",
        default: None,
    },
    FlagDef {
        name: "revalidate",
        kind: "duration",
        usage: "re-check a cached file's File.Version after this interval; negative = every request",
        default: Some("2s"),
    },
    FlagDef {
        name: "root",
        kind: "string",
        usage: "content root serving the source files",
        default: Some("tests/corpus/files"),
    },
    FlagDef {
        name: "segment-duration",
        kind: "uint",
        usage: "segment duration in milliseconds (vod_segment_duration)",
        default: Some("4000"),
    },
    FlagDef {
        name: "transcode-cache",
        kind: "int",
        usage: "segment cache cap in bytes (0 = 4 GiB from disk, 512 MiB in memory)",
        default: None,
    },
    FlagDef {
        name: "transcode-dir",
        kind: "string",
        usage: "work directory for disk segment storage (empty = os.TempDir()/vod-transcode)",
        default: None,
    },
    FlagDef {
        name: "transcode-max",
        kind: "int",
        usage: "maximum concurrent ffmpeg processes (0 = unlimited)",
        default: None,
    },
    FlagDef {
        name: "transcode-storage",
        kind: "string",
        usage: "where transcoded segments live: disk or memory (empty = disk)",
        default: None,
    },
];

/// Go's `UnquoteUsage`: a backquoted word in the usage text replaces the type
/// name and is unquoted in the description; otherwise the flag type names it.
fn unquote_usage(flag: &FlagDef) -> (String, String) {
    if let Some(open) = flag.usage.find('`') {
        if let Some(length) = flag.usage[open + 1..].find('`') {
            let name = &flag.usage[open + 1..open + 1 + length];
            let usage = format!(
                "{}{}{}",
                &flag.usage[..open],
                name,
                &flag.usage[open + 1 + length + 1..]
            );
            return (name.to_string(), usage);
        }
    }
    (flag.kind.to_string(), flag.usage.to_string())
}

/// Go's `flag.CommandLine.Usage` for this binary: `Usage of <os.Args[0]>:`
/// and `PrintDefaults`, to stderr. The invoked name is used verbatim.
fn usage(program: &str) -> String {
    let mut out = format!("Usage of {program}:\n");
    for flag in FLAGS {
        let (type_name, text) = unquote_usage(flag);
        out.push_str("  -");
        out.push_str(flag.name);
        let mut width = 2 + 1 + flag.name.len();
        if !type_name.is_empty() {
            out.push(' ');
            out.push_str(&type_name);
            width += 1 + type_name.len();
        }
        // Boolean flags of one ASCII letter sit on the same line; every flag
        // here is longer, so this is PrintDefaults' newline branch.
        if width <= 4 {
            out.push('\t');
        } else {
            out.push_str("\n    \t");
        }
        out.push_str(&text.replace('\n', "\n    \t"));
        if let Some(default) = flag.default {
            if flag.kind == "string" {
                out.push_str(&format!(" (default {})", vod::gofmt::quote(default)));
            } else {
                out.push_str(&format!(" (default {default})"));
            }
        }
        out.push('\n');
    }
    out
}

/// Why `parse_args` stopped without options: `-h`/`-help` (exit 0) or a flag
/// error, which Go's `flag` package reports after the message and exits 2.
#[derive(Debug)]
enum ParseOutcome {
    Help,
    Error(String),
}

/// Go's `strconv.ParseBool`, which is what `flag`'s boolValue.Set accepts.
fn parse_go_bool(s: &str) -> Option<bool> {
    match s {
        "1" | "t" | "T" | "true" | "TRUE" | "True" => Some(true),
        "0" | "f" | "F" | "false" | "FALSE" | "False" => Some(false),
        _ => None,
    }
}

/// Go's base-0 integer prefix (`flag`'s numeric Set methods pass base 0).
fn go_base(s: &str) -> (&str, u32) {
    if let Some(rest) = s.strip_prefix("0x").or_else(|| s.strip_prefix("0X")) {
        (rest, 16)
    } else if let Some(rest) = s.strip_prefix("0o").or_else(|| s.strip_prefix("0O")) {
        (rest, 8)
    } else if let Some(rest) = s.strip_prefix("0b").or_else(|| s.strip_prefix("0B")) {
        (rest, 2)
    } else if s.len() > 1 && s.starts_with('0') {
        (&s[1..], 8)
    } else {
        (s, 10)
    }
}

/// `flag`'s `uintValue.Set` (`strconv.ParseUint(s, 0, 64)`) with its two error
/// texts. Base-0 underscores are not accepted (Go's `ParseUint` would with
/// base 0; no vod-test or documented invocation uses one).
fn parse_go_uint(s: &str) -> Result<u64, &'static str> {
    if s.starts_with('-') || s.starts_with('+') {
        return Err("parse error");
    }
    let (digits, radix) = go_base(s);
    if digits.is_empty() {
        return Err("parse error");
    }
    u64::from_str_radix(digits, radix).map_err(|error| match error.kind() {
        std::num::IntErrorKind::PosOverflow => "value out of range",
        _ => "parse error",
    })
}

/// `flag`'s `intValue`/`int64Value` Set (`strconv.ParseInt(s, 0, 64)`) with its
/// two error texts.
fn parse_go_int(s: &str) -> Result<i64, &'static str> {
    let (negative, rest) = match s.as_bytes().first() {
        Some(b'-') => (true, &s[1..]),
        Some(b'+') => (false, &s[1..]),
        _ => (false, s),
    };
    let (digits, radix) = go_base(rest);
    if digits.is_empty() {
        return Err("parse error");
    }
    let magnitude = u64::from_str_radix(digits, radix).map_err(|error| match error.kind() {
        std::num::IntErrorKind::PosOverflow => "value out of range",
        _ => "parse error",
    })?;
    if negative {
        // -2^63 is expressible; anything larger is out of range.
        if magnitude > 1u64 << 63 {
            return Err("value out of range");
        }
        Ok((magnitude as i64).wrapping_neg())
    } else {
        i64::try_from(magnitude).map_err(|_| "value out of range")
    }
}

fn invalid_flag_value(name: &str, value: &str, detail: &str) -> ParseOutcome {
    ParseOutcome::Error(format!(
        "invalid value {} for flag -{name}: {detail}",
        vod::gofmt::quote(value)
    ))
}

struct OptionsFlags {
    root: String,
    listen: String,
    segment_duration: u64,
    cache_validate: bool,
    ignore_edit_list: bool,
    revalidate: Revalidate,
    index_db: String,
    close_timeout: Duration,
    auth_token: String,
    ffmpeg: String,
    transcode: TranscodeOptions,
    log_level: String,
    /// Go serves `net/http/pprof` on this address; this build does not port
    /// profiling. The value is kept so the flag parses and the warning can
    /// name the address (see `main`).
    pprof: String,
}

/// Parse `os.Args[1:]` with the same shape as Go's `flag` package: one or two
/// leading dashes, `-name=value`, `-name value` for non-bools, a bool's
/// implicit `true`, `--` terminating the list, and parsing stopping at the
/// first non-flag. Errors are the flag package's messages; the caller prints
/// `usage` after them and exits 2 (0 for `-h`/`-help`).
fn parse_args(args: &[String]) -> Result<OptionsFlags, ParseOutcome> {
    let mut o = OptionsFlags {
        root: "tests/corpus/files".into(),
        listen: "127.0.0.1:8080".into(),
        segment_duration: 4000,
        cache_validate: false,
        ignore_edit_list: false,
        revalidate: Revalidate::Default,
        index_db: String::new(),
        close_timeout: Duration::from_secs(30),
        auth_token: String::new(),
        ffmpeg: String::new(),
        transcode: TranscodeOptions::default(),
        log_level: "info".into(),
        pprof: String::new(),
    };
    let mut index = 0;
    while index < args.len() {
        let arg = &args[index];
        index += 1;
        // Go stops at "--" and at the first argument that is not a flag.
        if arg.len() < 2 || !arg.starts_with('-') {
            break;
        }
        let mut body = &arg[1..];
        if let Some(rest) = body.strip_prefix('-') {
            body = rest;
        }
        if body.is_empty() {
            // "--" terminates the flag list.
            break;
        }
        if body.starts_with('-') || body.starts_with('=') {
            return Err(ParseOutcome::Error(format!("bad flag syntax: {arg}")));
        }
        let (name, inline) = match body.split_once('=') {
            Some((name, value)) => (name, Some(value.to_string())),
            None => (body, None),
        };
        if name == "help" || name == "h" {
            return Err(ParseOutcome::Help);
        }
        let Some(flag) = FLAGS.iter().find(|flag| flag.name == name) else {
            return Err(ParseOutcome::Error(format!(
                "flag provided but not defined: -{name}"
            )));
        };
        let value = if flag.kind.is_empty() || inline.is_some() {
            // A bool's implicit value is `true` (None here); any other flag's
            // inline `=value`.
            inline.clone()
        } else if index < args.len() {
            let value = args[index].clone();
            index += 1;
            Some(value)
        } else {
            return Err(ParseOutcome::Error(format!(
                "flag needs an argument: -{name}"
            )));
        };
        if flag.kind.is_empty() {
            let on = match value.as_deref() {
                None => true,
                Some(raw) => parse_go_bool(raw)
                    .ok_or_else(|| invalid_flag_value(name, raw, "parse error"))?,
            };
            if name == "ignore-edit-list" {
                o.ignore_edit_list = on;
            } else {
                o.cache_validate = on;
            }
            continue;
        }
        let raw = value.expect("a non-bool flag has a value");
        match name {
            "root" => o.root = raw,
            "listen" => o.listen = raw,
            "segment-duration" => {
                o.segment_duration =
                    parse_go_uint(&raw).map_err(|e| invalid_flag_value(name, &raw, e))?
            }
            "revalidate" => {
                // flag's durationValue.Set replaces time.ParseDuration's error
                // with the bare `parse error`, so the detail is not shown.
                let (negative, d) = parse_duration(&raw)
                    .map_err(|_| invalid_flag_value(name, &raw, "parse error"))?;
                o.revalidate = if negative && !d.is_zero() {
                    Revalidate::Every
                } else if d.is_zero() {
                    Revalidate::Default
                } else {
                    Revalidate::After(d)
                };
            }
            "index-db" => o.index_db = raw,
            "close-timeout" => {
                o.close_timeout = parse_duration(&raw)
                    .map_err(|e| invalid_flag_value(name, &raw, &e))?
                    .1
            }
            "auth-token" => o.auth_token = raw,
            "ffmpeg" => o.ffmpeg = raw,
            "transcode-storage" => o.transcode.storage = raw,
            "transcode-dir" => o.transcode.work_dir = raw,
            "transcode-cache" => {
                o.transcode.cache_bytes =
                    parse_go_int(&raw).map_err(|e| invalid_flag_value(name, &raw, e))?
            }
            "transcode-max" => {
                o.transcode.max_concurrent =
                    parse_go_int(&raw).map_err(|e| invalid_flag_value(name, &raw, e))?
            }
            "hwaccel" => o.transcode.hw_accel = raw,
            "hwaccel-device" => o.transcode.hw_device = raw,
            "hwaccel-decode" => o.transcode.hw_decode = raw,
            "hwaccel-max" => {
                o.transcode.hw_max_sessions =
                    parse_go_int(&raw).map_err(|e| invalid_flag_value(name, &raw, e))?
            }
            "hwaccel-prefer" => o.transcode.hw_prefer = raw,
            "log-level" => o.log_level = raw,
            "pprof" => o.pprof = raw,
            other => unreachable!("no parser arm for flag -{other}"),
        }
    }
    Ok(o)
}

/// A fixed-token Authorizer for tests and local runs. A missing or malformed
/// Authorization header is 401; a wrong token is 403.
///
/// Go's `subtle.ConstantTimeCompare` compares the whole token; the length check
/// fits in a branch in Go too. The header value is bytes (net/http keeps
/// obs-text), so a non-UTF-8 token is a wrong token (403), not a missing header
/// (401).
fn bearer_authorizer(token: &str) -> Option<Authorizer> {
    if token.is_empty() {
        return None;
    }
    let token = token.as_bytes().to_vec();
    Some(Arc::new(move |request, _id| {
        let Some(header) = request.headers.get("authorization") else {
            return Err(vod::verr::ERR_UNAUTHORIZED.clone());
        };
        let Some(got) = header.strip_prefix(b"Bearer ") else {
            return Err(vod::verr::ERR_UNAUTHORIZED.clone());
        };
        if got.is_empty() {
            return Err(vod::verr::ERR_UNAUTHORIZED.clone());
        }
        if !constant_time_eq(got, &token) {
            return Err(vod::verr::ERR_FORBIDDEN.clone());
        }
        Ok(())
    }))
}

/// Go's `subtle.ConstantTimeCompare`: unequal lengths are a fast no (Go
/// branches on the length too), an equal-length compare touches every byte and
/// only branches once, at the end.
fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (left, right) in a.iter().zip(b) {
        diff |= left ^ right;
    }
    diff == 0
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<String> = std::env::args().collect();
    if args.len() > 1 && args[1] == "hwtest" {
        std::process::exit(hwtest_main(&args[2..]));
    }
    // Go's `flag.CommandLine.Usage` names os.Args[0]; `-h` prints it to
    // stderr and exits 0, and a flag error prints the message, then the same
    // usage, and exits 2.
    let program = args.first().map(String::as_str).unwrap_or("vod");
    let flags = match parse_args(&args[1..]) {
        Ok(flags) => flags,
        Err(ParseOutcome::Help) => {
            eprint!("{}", usage(program));
            std::process::exit(0);
        }
        Err(ParseOutcome::Error(message)) => {
            eprintln!("{message}");
            eprint!("{}", usage(program));
            std::process::exit(2);
        }
    };
    // Go validates -log-level after flag.Parse and exits through
    // logger.Fatalf (the standard log prefix, exit 1), not flag's usage path.
    let level = match parse_log_level(&flags.log_level) {
        Ok(level) => level,
        Err(error) => {
            std_log(&error);
            std::process::exit(1);
        }
    };
    if flags.cache_validate {
        std_log("-cache-validate is deprecated: cache validation is always on (see -revalidate)");
    }
    // Profiling is not ported (decision V4): the flag stays for command-line
    // compatibility, but it must never look like it took effect. Go would log
    // `pprof on http://<addr>` and start a second listener here.
    if !flags.pprof.is_empty() {
        std_log(&format!(
            "-pprof: profiling is not available in this build; no pprof listener started at {}",
            flags.pprof
        ));
    }
    let index_db = if flags.index_db.is_empty() {
        None
    } else {
        match open_index_db(&flags.index_db) {
            Ok(db) => Some(Arc::new(db)),
            Err(error) => {
                std_log(&format!("index database {:?}: {error}", flags.index_db));
                std::process::exit(1);
            }
        }
    };
    // Go's `transcodeOptions` runs after flag.Parse and a failure is
    // logger.Fatalf (standard-log line, exit 1), not a flag error.
    let transcode = match transcode_options(
        &flags.ffmpeg,
        &flags.transcode.storage,
        &flags.transcode.work_dir,
        flags.transcode.cache_bytes,
        flags.transcode.max_concurrent,
        &flags.transcode.hw_accel,
        &flags.transcode.hw_device,
        &flags.transcode.hw_decode,
        flags.transcode.hw_max_sessions,
        &flags.transcode.hw_prefer,
    ) {
        Ok(transcode) => transcode,
        Err(error) => {
            std_log(&error);
            std::process::exit(1);
        }
    };
    // Go passes a slog TextHandler at the parsed level to vod.New; the CLI's
    // own startup/shutdown lines stay on the standard logger (unfiltered).
    let logger = Logger::text(level);
    let engine = match new(Options {
        root: flags.root.clone(),
        segment_duration_ms: flags.segment_duration,
        revalidate_after: flags.revalidate,
        index_db,
        index_dialect: IndexDialect::Sqlite,
        authorizer: bearer_authorizer(&flags.auth_token),
        logger: Some(logger.clone()),
        close_timeout: flags.close_timeout,
        ignore_edit_list: flags.ignore_edit_list,
        transcode,
        ..Default::default()
    }) {
        Ok(engine) => Arc::new(engine),
        Err(error) => {
            std_log(&error.to_string());
            std::process::exit(1);
        }
    };
    let listener = match tokio::net::TcpListener::bind(&flags.listen).await {
        Ok(listener) => listener,
        Err(error) => {
            std_log(&format!("listen: {error}"));
            std::process::exit(1);
        }
    };
    std_log(&format!(
        "listening on http://{} serving {} (segment {}ms)",
        flags.listen, flags.root, flags.segment_duration
    ));
    let (shutdown_tx, shutdown_rx) = tokio::sync::watch::channel(false);
    let connections = Arc::new(Connections::default());
    loop {
        tokio::select! {
            accepted = listener.accept() => {
                let (stream, _) = accepted?;
                let handler: Handler = engine.handler();
                let connections = connections.clone();
                let shutdown = shutdown_rx.clone();
                connections.add();
                tokio::spawn(async move {
                    serve_connection(stream, handler, Some(shutdown)).await;
                    connections.remove();
                });
            }
            result = shutdown_signal() => { result?; break; }
        }
    }
    std_log("shutting down");
    // Go's `http.Server.Shutdown`: stop accepting, close idle keep-alive
    // connections, and let requests that are in flight finish for a fixed
    // 10 s. `-close-timeout` is the engine's own close budget (it was passed
    // to vod.New), not this drain.
    drop(listener);
    let _ = shutdown_tx.send(true);
    if !connections.drain(SHUTDOWN_DRAIN).await {
        // Go's `logger.Fatalf("shutdown: %v", err)` for the context deadline:
        // exit 1 without closing the engine and without "stopped".
        std_log("shutdown: context deadline exceeded");
        std::process::exit(1);
    }
    let closer = engine.clone();
    // Go logs a close error and carries on (`logger.Printf("close: %v", err)`
    // before "stopped"): a shutdown timeout or the transcode manager giving up
    // is reported, never fatal.
    let closed = tokio::task::spawn_blocking(move || closer.close()).await;
    if let Ok(Err(err)) = &closed {
        std_log(&format!("close: {err}"));
    }
    std_log("stopped");
    Ok(())
}

/// Go's `http.Server.Shutdown` deadline is a fixed 10 s in `cmd/vod/main.go`
/// (`context.WithTimeout(context.Background(), 10*time.Second)`), independent
/// of `-close-timeout`.
const SHUTDOWN_DRAIN: Duration = Duration::from_secs(10);

/// The accepted connections shutdown has to wait for.
///
/// Go's `Shutdown` closes connections that are idle between keep-alive
/// requests at once and waits only for the ones with a request in flight; a
/// plain "open connection count" would hang on an idle keep-alive client for
/// the whole deadline. Each connection task below watches the shutdown flag
/// and calls hyper's `graceful_shutdown`, which closes an idle connection
/// immediately and finishes a response in flight first; a connection with no
/// request yet first gets Go's five-second `StateNew` grace, so the count
/// reaches zero at Go's moment.
#[derive(Default)]
struct Connections {
    live: AtomicUsize,
    idle: tokio::sync::Notify,
}

impl Connections {
    fn add(&self) {
        self.live.fetch_add(1, Ordering::SeqCst);
    }

    fn remove(&self) {
        if self.live.fetch_sub(1, Ordering::SeqCst) == 1 {
            // `notify_one` remembers a permit when no waiter is registered, so
            // a connection that ends between the count check below and the
            // wait cannot be missed.
            self.idle.notify_one();
        }
    }

    /// Wait until every connection has ended, or `drain` elapses. The
    /// parameter is the test seam: the binary always passes
    /// [`SHUTDOWN_DRAIN`], a test can pass milliseconds and get the same
    /// decision deterministically.
    async fn drain(&self, drain: Duration) -> bool {
        let deadline = tokio::time::Instant::now() + drain;
        loop {
            if self.live.load(Ordering::SeqCst) == 0 {
                return true;
            }
            let notified = self.idle.notified();
            if self.live.load(Ordering::SeqCst) == 0 {
                return true;
            }
            let now = tokio::time::Instant::now();
            if now >= deadline {
                return false;
            }
            if tokio::time::timeout(deadline - now, notified)
                .await
                .is_err()
            {
                return false;
            }
        }
    }
}

/// A response body that reports the request's completion when hyper releases
/// it. Go fires `OnRequest` and writes the request line after
/// `writeResponse`, so the completion carries both: `duration` covers the
/// write and a failed write is Warn. Hyper drops the body after its write
/// attempt, and the connection's recorded `poll_write` error tells the
/// completion whether the body reached the transport.
type ResponseBody = BoxBody<Bytes, Infallible>;

struct LoggedBody {
    inner: Full<Bytes>,
    /// `None` only for a response net/http answered before the route parser,
    /// which has no hook event and no line.
    completion: Option<vod::httpx::RequestCompletion>,
    /// The connection's last socket write error; `None` means the body reached
    /// the transport intact. Hyper releases the body after its write attempt,
    /// so this is the port's `w.Write` result.
    write_error: Arc<Mutex<Option<String>>>,
    /// Body bytes the engine built (hyper reports no partial count).
    intended: i64,
    /// Body bytes handed to hyper. When all of them were (and no socket write
    /// error is recorded) the transport took the whole body; a body that
    /// stopped short never fully reached it.
    handed: i64,
    /// Report no exact length so hyper frames the body the way net/http's
    /// `chunkWriter` does: chunked on HTTP/1.1, close-delimited on HTTP/1.0.
    /// Set for an `http.Error` page over the 2048-byte pre-chunk buffer.
    unknown_length: bool,
}

impl hyper::body::Body for LoggedBody {
    type Data = Bytes;
    type Error = Infallible;
    fn poll_frame(
        self: Pin<&mut Self>,
        cx: &mut TaskContext<'_>,
    ) -> Poll<Option<Result<Frame<Self::Data>, Self::Error>>> {
        let this = self.get_mut();
        let polled = Pin::new(&mut this.inner).poll_frame(cx);
        if let Poll::Ready(Some(Ok(frame))) = &polled {
            if let Some(data) = frame.data_ref() {
                this.handed += data.len() as i64;
            }
        }
        polled
    }

    // `is_end_stream` stays the trait default (false). hyper drops a body as
    // soon as it reports end-of-stream after a frame, which can be before the
    // socket write that fails, so the connection's recorded error would never
    // reach `Drop`. Keeping it false makes hyper poll one more time and end
    // the body through the ordinary path.

    fn size_hint(&self) -> hyper::body::SizeHint {
        if self.unknown_length {
            hyper::body::SizeHint::default()
        } else {
            self.inner.size_hint()
        }
    }
}

impl Drop for LoggedBody {
    fn drop(&mut self) {
        let Some(completion) = self.completion.take() else {
            return;
        };
        let write_error = self.write_error.lock().unwrap().take();
        let outcome = match write_error {
            // Go's `n, err` from `ResponseWriter.Write`; hyper exposes the
            // error but not how many bytes it accepted, so `bytes` is 0.
            Some(text) => vod::httpx::WriteOutcome::failed(0, vod::error::Error::new(text)),
            None if self.handed >= self.intended => {
                vod::httpx::WriteOutcome::written(self.intended)
            }
            // The connection went away before the body's last bytes reached
            // the transport: nothing of the unwritten tail is reported.
            None => vod::httpx::WriteOutcome::failed(
                0,
                vod::error::Error::new(
                    "write: connection closed before the response body was written",
                ),
            ),
        };
        completion.complete_with(outcome);
    }
}

fn boxed(body: Full<Bytes>) -> ResponseBody {
    body.map_err(|never| match never {}).boxed()
}

/// A zero-length body that hyper does not collapse to "no body". hyper writes
/// an explicit `Content-Length: 0` in the header's own position only when the
/// body reports a length; an end-of-stream body is normalised away and the
/// header is appended after `Date`/`Connection`. net/http's
/// `globalOptionsHandler` sets it on the header map, so it comes first.
struct NoDataBody;

impl hyper::body::Body for NoDataBody {
    type Data = Bytes;
    type Error = Infallible;
    fn poll_frame(
        self: Pin<&mut Self>,
        _cx: &mut TaskContext<'_>,
    ) -> Poll<Option<Result<Frame<Self::Data>, Self::Error>>> {
        Poll::Ready(None)
    }

    fn is_end_stream(&self) -> bool {
        false
    }

    fn size_hint(&self) -> hyper::body::SizeHint {
        hyper::body::SizeHint::with_exact(0)
    }
}

/// Whether an HTTP status can carry a body at all (Go's
/// `bodyAllowedForStatus`: no 1xx, 204 or 304).
fn body_allowed_for_status(status: u16) -> bool {
    !(100..200).contains(&status) && status != 204 && status != 304
}

/// Whether hyper writes this response's body at all. Go's `writeResponse`
/// writes nothing for HEAD and its 304 has no body; hyper suppresses a body on
/// 1xx/204/304. Those lines are written at service return instead of by the
/// body, because nothing would poll it.
fn writes_body(method: &str, status: u16, len: usize) -> bool {
    method != "HEAD" && len > 0 && body_allowed_for_status(status)
}

/// Serves one accepted connection: the library handler behind hyper's HTTP/1
/// front end, with Go's request parsing restored by `transport`.
///
/// `shutdown` is the server-wide flag: when it turns true (Go's
/// `http.Server.Shutdown`), the connection is asked to close, which ends an
/// idle keep-alive connection at once and lets a response already in flight
/// finish first. A connection that has not sent a request yet gets Go's
/// `StateNew` grace (see [`wait_for_new_connection_grace`]) before it is
/// closed. `None` is the unit tests' always-open server.
async fn serve_connection(
    stream: tokio::net::TcpStream,
    handler: Handler,
    shutdown: Option<tokio::sync::watch::Receiver<bool>>,
) {
    let accepted_at = tokio::time::Instant::now();
    let served_request = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let verdicts = transport::Verdicts::default();
    let exact_headers = transport::ExactHeaders::default();
    let write_error: Arc<Mutex<Option<String>>> = Arc::new(Mutex::new(None));
    // One duplicate of the socket per connection for net/http's background
    // read (see `watch_disconnect`): the clone only peeks, so hyper keeps
    // owning every byte. A socket that cannot be duplicated (not expected for
    // TCP) serves without disconnect detection rather than failing.
    let watch_socket = watch_clone(&stream);
    let service_verdicts = verdicts.clone();
    let service_headers = exact_headers.clone();
    let service_write_error = write_error.clone();
    let service_served = served_request.clone();
    let service = service_fn(move |request: hyper::Request<Incoming>| {
        let handler = handler.clone();
        let write_error = service_write_error.clone();
        let watch_socket = watch_socket.as_ref().and_then(watch_clone);
        let verdict = service_verdicts.pop().unwrap_or_default();
        // The transport queued Go's exact header bytes for every served
        // request; hyper's own view trims a folded trailing space.
        let exact = match &verdict {
            Verdict::AsSent | Verdict::Target(_) => service_headers.pop(),
            Verdict::OptionsStar | Verdict::Reject(_) => None,
        };
        let served_request = service_served.clone();
        async move {
            // A parsed request head: Go moves the connection out of StateNew,
            // so shutdown no longer gives it the 5 s grace.
            served_request.store(true, Ordering::SeqCst);
            // Go's finishRequest consumes an unread body (bounded) before the
            // response is written, and turns some cases into `Connection:
            // close`. Only a request the engine actually serves has a body
            // hyper can read; a refused request's bytes are swallowed by the
            // transport, and `OPTIONS *` is handled above.
            let served = matches!(&verdict, Verdict::AsSent | Verdict::Target(_));
            let body = if served {
                body_policy(&request)
            } else {
                BodyPolicy::Nothing
            };
            let mut response = match verdict {
                // net/http's transport errors are answered before any handler
                // runs; the body and status are Go's.
                Verdict::Reject(reject) => protocol_response(reject).map(boxed),
                // `OPTIONS *`: net/http's globalOptionsHandler answers 200 and
                // reads up to 4 KiB of the body (SIP reserves it); anything
                // over closes the connection. The transport forwards the body
                // for this artificial request so the interim 100 and the bound
                // behave like Go's handler.
                Verdict::OptionsStar => {
                    let close = discard_options_body(request.into_body()).await;
                    // `globalOptionsHandler` sets Content-Length explicitly;
                    // net/http then adds Date, and Connection: close follows
                    // it when the body was too big. No content type.
                    let mut response = hyper::Response::builder()
                        .status(200)
                        .header("content-length", "0")
                        .header("date", go_date())
                        .body(NoDataBody.map_err(|never| match never {}).boxed())
                        .unwrap();
                    if close {
                        response.headers_mut().insert(
                            hyper::header::CONNECTION,
                            hyper::header::HeaderValue::from_static("close"),
                        );
                    }
                    return Ok::<_, Infallible>(response);
                }
                Verdict::AsSent => {
                    engine_response(
                        handler,
                        &request,
                        None,
                        exact.as_deref(),
                        &write_error,
                        watch_socket,
                    )
                    .await
                }
                Verdict::Target(target) => {
                    engine_response(
                        handler,
                        &request,
                        Some(&target),
                        exact.as_deref(),
                        &write_error,
                        watch_socket,
                    )
                    .await
                }
            };
            // `finishRequest` runs before the response hits the wire, so a
            // body that arrives late is drained before the answer: the client
            // is not racing the connection for its next request.
            let close = match body {
                BodyPolicy::Nothing => false,
                BodyPolicy::Close => true,
                BodyPolicy::Drain => drain_request_body(request.into_body()).await,
            };
            if close {
                response.headers_mut().insert(
                    hyper::header::CONNECTION,
                    hyper::header::HeaderValue::from_static("close"),
                );
            }
            Ok::<_, Infallible>(response)
        }
    });
    // hyper's defaults differ from net/http in ways that change which requests
    // are served at all; `transport` covers the parsing, these cover framing.
    //
    // A connection-level error writes no line: Go is silent for a read or
    // parse failure, and a failed body write was already recorded by the body
    // (`LoggedBody::drop` reads `write_error` and logs Go's Warn line), which
    // is closer to `ResponseWriter.Write` returning the error than anything
    // hyper exposes per response.
    let connection = hyper::server::conn::http1::Builder::new()
        .title_case_headers(true)
        // Go's net/http adds `Date:` itself (except on the early raw error
        // path); the responses carry Go's header explicitly so the Date lands
        // where net/http's `extraHeader` puts it — before the implicit
        // Content-Length, Content-Type, Connection and Transfer-Encoding.
        .auto_date_header(false)
        // net/http answers a client that shuts down its write side right after
        // the request; hyper's default discards the in-flight response.
        .half_close(true)
        // net/http has no header count limit, only the 1 MiB byte budget, so
        // raise hyper's 100-header default; the scratch cost is per request,
        // hence the bound in `transport::MAX_HEADERS`.
        .max_headers(transport::MAX_HEADERS)
        // The head hyper parses is the one `transport` rebuilt: the client's
        // head plus a rewritten target, never more than these.
        .max_header_size(transport::MAX_HEAD_SIZE)
        .max_buf_size(transport::MAX_BUF_SIZE)
        .serve_connection(
            TokioIo::new(
                transport::GoTargetStream::new(stream, verdicts, exact_headers)
                    .record_write_errors(write_error),
            ),
            service,
        );
    let mut connection = std::pin::pin!(connection);
    let served = tokio::select! {
        served = connection.as_mut() => served,
        () = wait_for_shutdown(shutdown) => {
            // Go's `Shutdown` uses `closeIdleConns`: a connection that has
            // served a request is idle and closes now; one still in
            // `StateNew` (no request head read yet) is closed only after the
            // five-second grace (issue 22682), so a silent client cannot hold
            // the drain. A request that starts during the grace is finished
            // first, exactly as `graceful_shutdown` does.
            wait_for_new_connection_grace(accepted_at, &served_request, STATE_NEW_GRACE).await;
            connection.as_mut().graceful_shutdown();
            connection.await
        }
    };
    let _ = served;
}

/// Go's `StateNew` grace in `closeIdleConns` (`net/http/server.go`, issue
/// 22682): a connection accepted but with no request head read yet is treated
/// as idle once it is over five seconds old and is then closed. Go polls every
/// 500 ms, so its real close lands between five and six seconds.
const STATE_NEW_GRACE: Duration = Duration::from_secs(5);

/// Wait out Go's `StateNew` grace for a connection that has not served a
/// request yet. A connection that already served one returns immediately (it
/// is `StateIdle`), and a request that starts during the wait ends it so the
/// response is allowed to finish under `graceful_shutdown`. `grace` is the
/// bounded test seam; the binary passes [`STATE_NEW_GRACE`].
async fn wait_for_new_connection_grace(
    accepted: tokio::time::Instant,
    served_request: &std::sync::atomic::AtomicBool,
    grace: Duration,
) {
    if served_request.load(Ordering::SeqCst) {
        return;
    }
    let deadline = accepted + grace;
    loop {
        if served_request.load(Ordering::SeqCst) {
            return;
        }
        let now = tokio::time::Instant::now();
        if now >= deadline {
            return;
        }
        tokio::time::sleep((deadline - now).min(Duration::from_millis(50))).await;
    }
}

/// Resolve when the server is shutting down. `None` never resolves: the unit
/// tests own their listener and close the engine directly.
async fn wait_for_shutdown(mut shutdown: Option<tokio::sync::watch::Receiver<bool>>) {
    match shutdown.as_mut() {
        Some(shutdown) => {
            let _ = shutdown.wait_for(|shutting_down| *shutting_down).await;
        }
        None => std::future::pending().await,
    }
}

/// A duplicate handle to the connection's socket, for [`watch_disconnect`].
///
/// tokio's `TcpStream` has no `try_clone`, so this `dup(2)`s the descriptor
/// through rustix. The duplicate is registered with the reactor, so peeking
/// from it cannot take readiness or bytes away from hyper's own reads.
#[cfg(unix)]
fn watch_clone(stream: &tokio::net::TcpStream) -> Option<tokio::net::TcpStream> {
    use std::os::fd::AsFd;
    let duplicate = rustix::io::dup(stream.as_fd()).ok()?;
    let clone = std::net::TcpStream::from(duplicate);
    clone.set_nonblocking(true).ok()?;
    tokio::net::TcpStream::from_std(clone).ok()
}

/// No fd duplication on this platform; the connection serves without the
/// background read, which only costs the early release of a transcode wait.
#[cfg(not(unix))]
fn watch_clone(_stream: &tokio::net::TcpStream) -> Option<tokio::net::TcpStream> {
    None
}

/// Port of net/http's `connReader.backgroundRead`: while a handler runs,
/// net/http keeps one read going on the connection. A read that returns EOF or
/// an error means the client went away — a reset, a close, or a half-close
/// once the request head was read — so `cancelCtx` runs and the request's
/// context is done. Data is *not* a disconnect: Go consumes the byte and lets
/// the normal read path take over (a pipelined request no longer cancels a
/// context since Go 1.11), and this port only peeks, because the bytes belong
/// to hyper.
///
/// What this cannot see, exactly like Go's one-shot background read: a client
/// that sends a pipelined request and then closes is noticed on the next write
/// attempt, not here. Go accepts that too (`server.go:720-727`).
///
/// The watcher exists per request and is aborted when the handler returns.
async fn watch_disconnect(socket: tokio::net::TcpStream, cancel: vod::api::CancelFunc) {
    let mut probe = [0u8; 1];
    loop {
        match socket.peek(&mut probe).await {
            // Empty receive buffer plus FIN: the client closed (or half-closed)
            // and nothing is pending. This is `n == 0, err == io.EOF` in Go.
            Ok(0) => {
                cancel.cancel();
                return;
            }
            // A pipelined request: the client is there, which is what Go's
            // `hasByte` means.
            Ok(_) => return,
            // Readiness raced another reader; ask again.
            Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => continue,
            // ECONNRESET and friends: `handleReadErrorLocked`.
            Err(_) => {
                cancel.cancel();
                return;
            }
        }
    }
}

/// Run the engine for one request and convert its response.
async fn engine_response<B>(
    handler: Handler,
    request: &hyper::Request<B>,
    target: Option<&transport::Target>,
    exact_headers: Option<&[(Vec<u8>, Vec<u8>)]>,
    write_error: &Arc<Mutex<Option<String>>>,
    watch_socket: Option<tokio::net::TcpStream>,
) -> hyper::Response<ResponseBody> {
    let method = request.method().as_str().to_owned();
    // Go's `r.Context()`: a child of the connection's context, cancelled here
    // when the client goes away and again when the request is done
    // (`w.cancelCtx()` after `ServeHTTP`). The engine only acts on it where Go
    // does — the transcode wait and the "is this error the context's" test —
    // so a remux request is unaffected by a client that half-closes.
    let (context, cancel) = vod::api::Context::background().with_cancel();
    let request = match library_request_context(request, target, exact_headers, context) {
        Ok(request) => request,
        // net/http's answer for a request its own header map could not be
        // built from: the same bare 400 the transport writes, before any
        // handler. Behind `transport::plan` this cannot fire; an embedder's
        // own front end is what it guards.
        Err(_) => return protocol_response(transport::Reject::BadRequest).map(boxed),
    };
    // net/http's `connReader.startBackgroundRead`: one read watches the
    // connection while the handler runs. The watcher is per request and dies
    // with it, because after `ServeHTTP` returns there is nothing left for a
    // cancellation to change.
    let watcher = watch_socket.map(|socket| tokio::spawn(watch_disconnect(socket, cancel.clone())));
    let served = tokio::task::spawn_blocking(move || handler.serve(&request)).await;
    if let Some(watcher) = watcher {
        watcher.abort();
    }
    cancel.cancel();
    let (response, completion) = match served {
        Ok(served) => served,
        Err(_) => return plain(500, "internal server error").map(boxed),
    };
    let status = response.status;
    let len = response.body.len();
    let writes = writes_body(&method, status, len);
    // A HEAD error page's body was suppressed by `serve` (Go writes none), but
    // net/http's implicit Content-Length is computed from the page it built
    // before suppression. The completion carries that wire length. It is not
    // always the event's byte count: a route that never parsed reports 0 event
    // bytes (Go's logRequest) while still writing and framing its page.
    let intended = completion
        .as_ref()
        .map_or(len as i64, |completion| completion.intended_bytes())
        .max(0) as usize;
    let page_len = if method == "HEAD" {
        intended.max(len)
    } else {
        len
    };
    // net/http's implicit framing. `http.Error` deletes Content-Length; then
    // `chunkWriter` computes one when the body fits its 2048-byte pre-chunk
    // buffer (for HEAD too, when the page is non-empty), chunks a larger
    // HTTP/1.1 body, and close-delimits a larger HTTP/1.0 body.
    let has_length = response.headers.contains_key("content-length");
    let framing = go_framing(&method, status, page_len, has_length);
    let chunked = framing == Framing::Streamed;
    let has_date = response.headers.contains_key("date");
    let mut builder = hyper::Response::builder().status(status);
    // `Response.headers` is a BTreeMap: Go's `Header.WriteSubset` sorts the
    // handler's keys, and the map iteration order here is hyper's wire order.
    // Date goes after them (net/http's `extraHeader` writes it first among its
    // own headers, ahead of the implicit Content-Length and Connection), and
    // the automatic Content-Length after that.
    for (name, value) in response.headers {
        builder = builder.header(name, value);
    }
    if !has_date {
        builder = builder.header("date", go_date());
    }
    if let Framing::Length(length) = framing {
        builder = builder.header("content-length", length.to_string());
    }
    let body: ResponseBody = match completion {
        Some(completion) if writes => {
            // A stale error from an earlier request must not turn this
            // completion into a failed write: every response starts clean.
            *write_error.lock().unwrap() = None;
            LoggedBody {
                inner: Full::new(Bytes::from(response.body)),
                completion: Some(completion),
                write_error: write_error.clone(),
                intended: len as i64,
                handed: 0,
                unknown_length: chunked,
            }
            .boxed()
        }
        Some(completion) => {
            // Nothing will poll this body (HEAD, 304, 204, empty): Go reports
            // the response as written at this point, with no body bytes. The
            // body is empty rather than merely suppressed because hyper would
            // otherwise derive a Content-Length from it, which Go's HEAD
            // error page (no CL) and 304 (no CL) do not carry.
            completion.complete();
            if framing == Framing::Length(0) {
                // A 200 with no body at all (a request its own context
                // cancelled) is the one bodiless answer that carries Go's
                // `Content-Length: 0`: `chunkWriter` computes it in
                // `extraHeader` position, before `Connection`. A zero-length
                // `Full` body is "no body" to hyper, which skips the header and
                // appends its own after `Connection`; `NoDataBody` reports a
                // known length without ending the stream, so hyper writes the
                // header in place, exactly like the `OPTIONS *` stand-in.
                NoDataBody.map_err(|never| match never {}).boxed()
            } else {
                boxed(Full::new(Bytes::new()))
            }
        }
        // A response net/http answered before the route parser still has a
        // body (the 405 page, the preflight's empty one); it has no hook and
        // no line, so only the body's framing is the transport's business.
        None if writes => LoggedBody {
            inner: Full::new(Bytes::from(response.body)),
            completion: None,
            write_error: write_error.clone(),
            intended: page_len as i64,
            handed: 0,
            unknown_length: chunked,
        }
        .boxed(),
        None => boxed(Full::new(Bytes::new())),
    };
    let mut built = builder.body(body).unwrap();
    // hyper's canonical reason for 416 is "Range Not Satisfiable"; Go writes
    // http.StatusText, "Requested Range Not Satisfiable". Spell Go's table.
    let text = vod::httpx::status_text(status);
    if !text.is_empty() {
        built
            .extensions_mut()
            .insert(hyper::ext::ReasonPhrase::from_static(text.as_bytes()));
    }
    built
}

/// net/http's `bufferBeforeChunkingSize`: the handler write buffer above
/// which `chunkWriter` stops buffering and frames the body instead of
/// computing a Content-Length.
const GO_CHUNK_BUFFER: usize = 2048;

/// net/http's implicit response framing for a handler header map that has no
/// `Content-Length`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Framing {
    /// The handler set `Content-Length` (every success response and the 416).
    Explicit,
    /// No length: hyper frames the body as unknown, so a 2048+ page is
    /// chunked on HTTP/1.1 and close-delimited on HTTP/1.0.
    Streamed,
    /// net/http's buffered body: `Content-Length: <n>`.
    Length(usize),
    /// No body, and no length header (HEAD over the buffer, 304, 204, 1xx).
    Empty,
}

/// Port of `chunkWriter`'s framing decision for a response whose handler did
/// not set `Content-Length`. `page_len` is the page the handler built (for
/// HEAD the suppressed body's length): a page that fits
/// `bufferBeforeChunkingSize` is written from the buffer at `finishRequest`,
/// which computes a `Content-Length` (HEAD included, when non-empty); a larger
/// page passed through the writer before `handlerDone`, so it is chunked
/// (HTTP/1.1) or close-delimited (HTTP/1.0), and a HEAD page over the buffer
/// carries neither header.
fn go_framing(method: &str, status: u16, page_len: usize, has_length: bool) -> Framing {
    if has_length {
        return Framing::Explicit;
    }
    if !body_allowed_for_status(status) {
        return Framing::Empty;
    }
    let buffered = page_len <= GO_CHUNK_BUFFER;
    match (method == "HEAD", buffered) {
        (false, false) => Framing::Streamed,
        // A HEAD over the buffer has no Content-Length because the handler's
        // write went straight to `chunkWriter` before `handlerDone` was set.
        (true, _) if page_len == 0 || !buffered => Framing::Empty,
        _ => Framing::Length(page_len),
    }
}

/// net/http's `Date` header: `time.Now().UTC().Format(http.TimeFormat)`.
fn go_date() -> String {
    vod::gotime::format_http_time(&vod::gotime::Time::now())
}

/// What net/http's `finishRequest` does with a request body the handler never
/// read, before the response is written.
enum BodyPolicy {
    /// No body to consider (empty body, or a request the transport answered
    /// without handing a body to hyper).
    Nothing,
    /// Read up to [`transport::MAX_POST_HANDLER_READ_BYTES`] so the connection
    /// can be reused; close if the body is larger or malformed.
    Drain,
    /// Go closes without reading: a declared body at/over the drain budget, or
    /// an unread `Expect: 100-continue` body.
    Close,
}

/// Port of the body branch of `response.finishRequest`.
///
/// `net/http` drains a bounded amount (`maxPostHandlerReadBytes` = 256 KiB) of
/// an unread body so the next pipelined request starts at a known offset. It
/// does not do that for `Expect: 100-continue`: the body is wrapped in
/// `expectContinueReader`, and because the handler never finished reading it,
/// `closeAfterReply` is set and the answer carries `Connection: close` with no
/// `100 Continue` sent. A body already known to exceed the budget closes
/// without being read.
fn body_policy<B: hyper::body::Body>(request: &hyper::Request<B>) -> BodyPolicy {
    let expect = request.headers().get("expect").map(|v| v.as_bytes());
    let expects_continue = expect.is_some_and(|v| transport::has_token(v, b"100-continue"));
    let size = request.body().size_hint();
    // hyper only enters Continue for a non-empty body on HTTP/1.1+; net/http
    // only wraps the body when `ProtoAtLeast(1,1) && ContentLength != 0`. For
    // an HTTP/1.0 `Expect`, Go ignores it here and drains normally.
    let has_body = size.exact().is_none_or(|length| length != 0);
    if expects_continue && request.version() != hyper::Version::HTTP_10 && has_body {
        return BodyPolicy::Close;
    }
    if !has_body {
        return BodyPolicy::Nothing;
    }
    match size.exact() {
        Some(length) if length >= transport::MAX_POST_HANDLER_READ_BYTES => BodyPolicy::Close,
        _ => BodyPolicy::Drain,
    }
}

/// Read a request body to EOF, stopping once `maxPostHandlerReadBytes + 1`
/// bytes have been seen. `true` means the connection must close (too much
/// data, a read error, or a malformed chunked body), `false` means the body
/// was fully consumed and the connection can be reused.
async fn drain_request_body(body: Incoming) -> bool {
    use http_body_util::BodyExt;
    let mut body = std::pin::pin!(body);
    let limit = transport::MAX_POST_HANDLER_READ_BYTES + 1;
    let mut read = 0u64;
    loop {
        match body.frame().await {
            None => return false,
            Some(Ok(frame)) => {
                if let Some(data) = frame.data_ref() {
                    read += data.len() as u64;
                    // Go's io.CopyN(limit) reports "there is more" when it
                    // filled the budget without reaching EOF.
                    if read >= limit {
                        return true;
                    }
                }
            }
            // A read timeout or corrupt chunked framing: never parse whatever
            // remains as another request.
            Some(Err(_)) => return true,
        }
    }
}

/// `globalOptionsHandler`'s body bound: net/http's handler reads at most 4 KiB
/// of an `OPTIONS *` body and closes when the body is larger. `true` means the
/// connection must close (over the bound or a read error).
async fn discard_options_body(body: Incoming) -> bool {
    use http_body_util::BodyExt;
    /// `MaxBytesReader(w, r.Body, 4<<10)`.
    const OPTIONS_BODY_LIMIT: u64 = 4 << 10;
    let mut body = std::pin::pin!(body);
    let mut read = 0u64;
    loop {
        match body.frame().await {
            None => return false,
            Some(Ok(frame)) => {
                if let Some(data) = frame.data_ref() {
                    read += data.len() as u64;
                    // The 4097th byte errors MaxBytesReader; exactly 4096 and
                    // EOF is fine and keeps the connection.
                    if read > OPTIONS_BODY_LIMIT {
                        return true;
                    }
                }
            }
            Some(Err(_)) => return true,
        }
    }
}

/// The response net/http writes for a request it refuses before the handler:
/// the status's reason phrase (with net/http's detail for a `statusError`),
/// `text/plain` (except for the 417, which has no content type), and Go's
/// exact body. Go writes these bytes straight to the socket, so they carry no
/// `Date` or `Content-Length`; only the 417 goes through the response writer,
/// which adds `Date` before the implicit `Content-Length: 0`. hyper still
/// frames the body with a `Content-Length`, which is the one difference left
/// on this path (recorded in the notes).
fn protocol_response(reject: transport::Reject) -> hyper::Response<Full<Bytes>> {
    let mut builder = hyper::Response::builder().status(reject.status());
    if let Some(content_type) = reject.content_type() {
        builder = builder.header("content-type", content_type);
    }
    if reject == transport::Reject::ExpectationFailed {
        // `sendExpectationFailed` writes through the normal response writer:
        // Connection (the header Go sets), then Date, then an implicit
        // Content-Length: 0. There is no Content-Type.
        builder = builder
            .header("connection", "close")
            .header("date", go_date())
            .header("content-length", "0");
    } else {
        // Go's errorHeaders: Content-Type, then Connection: close. hyper still
        // frames the body with a Content-Length; that extra line is the one
        // difference left on the early-error path.
        builder = builder.header("connection", "close");
    }
    let mut response = builder
        .body(Full::new(Bytes::from_static(reject.body())))
        .unwrap();
    response
        .extensions_mut()
        .insert(hyper::ext::ReasonPhrase::from_static(reject.reason()));
    response
}

/// `vod hwtest`: probe the hardware encoders of this host and print a table that
/// can be pasted into an issue (backlog B8, plan §11.2). Returns 0 when every
/// probed backend passed, 1 when one failed, 2 for a usage or ffmpeg error.
fn hwtest_main(args: &[String]) -> i32 {
    let mut ffmpeg = "ffmpeg".to_string();
    let mut backend = String::new();
    let mut device = String::new();
    let mut args = args.iter();
    while let Some(arg) = args.next() {
        let (name, inline) = arg
            .split_once('=')
            .map_or((arg.as_str(), None), |(n, v)| (n, Some(v.to_string())));
        let mut value = || match inline.clone() {
            Some(value) => Ok(value),
            None => args
                .next()
                .cloned()
                .ok_or_else(|| format!("missing value for {name}")),
        };
        match name {
            "-ffmpeg" | "--ffmpeg" => match value() {
                Ok(v) => ffmpeg = v,
                Err(error) => {
                    eprintln!("{error}");
                    return 2;
                }
            },
            "-hwaccel" | "--hwaccel" => match value() {
                Ok(v) => backend = v,
                Err(error) => {
                    eprintln!("{error}");
                    return 2;
                }
            },
            "-hwaccel-device" | "--hwaccel-device" => match value() {
                Ok(v) => device = v,
                Err(error) => {
                    eprintln!("{error}");
                    return 2;
                }
            },
            _ => {
                eprintln!("flag provided but not defined: {name}");
                return 2;
            }
        }
    }
    let ctx = vod::context::Context::background();
    let (ctx, _cancel) = ctx.with_timeout(Duration::from_secs(600));
    let report = match vod::api::hwaccel::hw_test(&ctx, &ffmpeg, &backend, &device) {
        Ok(report) => report,
        Err(error) => {
            eprintln!("{error}");
            return 2;
        }
    };
    print!("{}", format_hw_report(&report));
    if report.backends.iter().any(|b| !b.usable) {
        return 1;
    }
    0
}

/// formatHWReport renders the report as plain text.
fn format_hw_report(report: &HWTestReport) -> String {
    let mut out = format!(
        "vod hwtest  {}/{}\n{}\n\n",
        report.os, report.arch, report.ffmpeg
    );
    out.push_str(&format!(
        "{:<14} {:<7} {:<12} {:<18} {:>8} {:>8}  {}\n",
        "backend", "usable", "tier", "reason", "speed", "first", "codecs"
    ));
    for backend in &report.backends {
        let tier = if backend.experimental {
            "experimental"
        } else {
            "A"
        };
        out.push_str(&format!(
            "{:<14} {:<7} {:<12} {:<18} {:>7.1}x {:>7.2}s  {}\n",
            backend.name,
            backend.usable,
            tier,
            backend.reason,
            backend.speed,
            backend.first_segment,
            backend.codecs.join(",")
        ));
        if !backend.detail.is_empty() {
            out.push_str("    ");
            out.push_str(&backend.detail);
            out.push('\n');
        }
    }
    if !report.tone_maps.is_empty() {
        out.push_str(&format!(
            "\n{:<24} {:<7} {}\n",
            "tone-map chain", "usable", "reason"
        ));
        for tone_map in &report.tone_maps {
            out.push_str(&format!(
                "{:<24} {:<7} {}\n",
                tone_map.chain, tone_map.usable, tone_map.reason
            ));
        }
    }
    out
}

fn plain(status: u16, text: &str) -> hyper::Response<Full<Bytes>> {
    hyper::Response::builder()
        .status(status)
        .header("content-type", "text/plain; charset=utf-8")
        .header("x-content-type-options", "nosniff")
        .header("date", go_date())
        .body(Full::new(Bytes::from(format!("{text}\n"))))
        .unwrap()
}

async fn shutdown_signal() -> Result<(), Box<dyn std::error::Error>> {
    #[cfg(unix)]
    {
        let mut term = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())?;
        tokio::select! {
            _ = tokio::signal::ctrl_c() => {}
            _ = term.recv() => {}
        }
    }
    #[cfg(not(unix))]
    {
        tokio::signal::ctrl_c().await?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use vod::api::HWBackendStatus;

    #[test]
    fn parse_log_level_test() {
        for (input, want) in [
            ("debug", Level::Debug),
            ("DEBUG", Level::Debug),
            (" Info ", Level::Info),
            ("warn", Level::Warn),
            ("WARN", Level::Warn),
            ("error", Level::Error),
        ] {
            assert_eq!(parse_log_level(input), Ok(want), "{input}");
        }
        assert!(parse_log_level("trace").is_err());
    }

    #[test]
    fn response_framing_follows_the_chunk_writer_buffer() {
        // `http.Error` deletes Content-Length; net/http's chunkWriter restores
        // it for a page of at most 2048 bytes and frames a larger page.
        assert_eq!(go_framing("GET", 404, 26, false), Framing::Length(26));
        assert_eq!(go_framing("GET", 404, 2048, false), Framing::Length(2048));
        assert_eq!(go_framing("GET", 404, 2049, false), Framing::Streamed);
        assert_eq!(go_framing("GET", 404, 4096, false), Framing::Streamed);
        assert_eq!(go_framing("GET", 404, 0, false), Framing::Length(0));
        // A handler-set length is never overridden (success, 416).
        assert_eq!(go_framing("GET", 200, 3000, true), Framing::Explicit);
        assert_eq!(go_framing("GET", 416, 197, true), Framing::Explicit);
        // HEAD: net/http computes a length from the buffered page, but a page
        // over the buffer was written through `chunkWriter` before
        // `handlerDone`, so it carries neither header.
        assert_eq!(go_framing("HEAD", 404, 2048, false), Framing::Length(2048));
        assert_eq!(go_framing("HEAD", 404, 2049, false), Framing::Empty);
        assert_eq!(go_framing("HEAD", 404, 0, false), Framing::Empty);
        // Bodiless statuses never get one.
        assert_eq!(go_framing("GET", 304, 0, false), Framing::Empty);
        assert_eq!(go_framing("HEAD", 200, 300, true), Framing::Explicit);
    }

    #[test]
    fn request_lines_are_written_only_when_hyper_polls_a_body() {
        // Go writes a body for a GET with bytes; HEAD and 304/204 have none, so
        // their line is written at service return instead of by the body.
        assert!(writes_body("GET", 200, 1));
        assert!(writes_body("GET", 206, 10));
        assert!(writes_body("GET", 404, 5));
        assert!(!writes_body("GET", 200, 0));
        assert!(!writes_body("HEAD", 200, 10));
        assert!(!writes_body("GET", 304, 0));
        assert!(!writes_body("GET", 204, 0));
    }

    #[test]
    fn a_failed_body_write_completes_the_request_at_warn() {
        // Go's requestLevel: a success status whose body write failed is Warn
        // (the transport's `write_error` cell is `w.Write`'s error); a clean
        // write stays Debug, and a body dropped before hyper polled it never
        // reached the socket. `LoggedBody::drop` is the only emission point.
        let Some(corpus) = std::env::var_os("VOD_TEST_CORPUS") else {
            return;
        };
        let lines = Arc::new(Mutex::new(Vec::new()));
        let sink = lines.clone();
        let logger = Logger::new(Arc::new(move |level: &str, message: &str| {
            sink.lock()
                .unwrap()
                .push((level.to_string(), message.to_string()));
        }));
        let engine = Arc::new(
            new(Options {
                root: corpus.to_string_lossy().into_owned(),
                logger: Some(logger),
                close_timeout: Duration::from_millis(50),
                ..Default::default()
            })
            .unwrap(),
        );
        let request = Request {
            method: "GET".into(),
            path: "/hls/avc_aac.mp4/master.m3u8".into(),
            ..Default::default()
        };
        for (index, (write_error, handed, wanted_level)) in [
            (Some("write: broken pipe"), 0, "WARN"),
            (None, 0, "DEBUG"), // replaced below with the body length
            (None, 0, "WARN"),
        ]
        .into_iter()
        .enumerate()
        {
            let (response, completion) = engine.handler().serve(&request);
            assert_eq!(response.status, 200);
            let len = response.body.len() as i64;
            let handed = if handed == 0 && write_error.is_none() && wanted_level == "DEBUG" {
                len
            } else {
                handed
            };
            let cell = Arc::new(Mutex::new(write_error.map(str::to_string)));
            drop(LoggedBody {
                inner: Full::new(Bytes::from(response.body)),
                completion,
                write_error: cell,
                intended: len,
                handed,
                unknown_length: false,
            });
            let lines = lines.lock().unwrap();
            assert_eq!(lines.len(), index + 1, "one line per request: {lines:?}");
            let (level, message) = lines.last().unwrap();
            assert_eq!(level, wanted_level, "{message}");
            assert!(message.contains(&format!("bytes={handed}")), "{message}");
            if wanted_level == "WARN" {
                assert!(message.contains("err=\"write:"), "{message}");
            }
        }
        let _ = engine.close();
    }

    #[test]
    fn format_hw_report_test() {
        let report = HWTestReport {
            os: "linux".into(),
            arch: "amd64".into(),
            ffmpeg: "ffmpeg version 8".into(),
            backends: vec![
                HWBackendStatus {
                    name: "qsv".into(),
                    usable: true,
                    speed: 6.5,
                    first_segment: 1.2,
                    ..Default::default()
                },
                HWBackendStatus {
                    name: "nvenc".into(),
                    experimental: true,
                    reason: "device_missing".into(),
                    detail: "No such file".into(),
                    ..Default::default()
                },
                HWBackendStatus {
                    name: "software".into(),
                    usable: true,
                    speed: 13.0,
                    ..Default::default()
                },
            ],
            ..Default::default()
        };
        let got = format_hw_report(&report);
        for want in [
            "linux/amd64",
            "ffmpeg version 8",
            "qsv",
            "6.5x",
            "experimental",
            "device_missing",
            "No such file",
        ] {
            assert!(got.contains(want), "report lacks {want:?}:\n{got}");
        }
    }

    #[test]
    fn hwtest_usage_test() {
        assert_eq!(
            hwtest_main(&["-ffmpeg".into(), "/nonexistent/ffmpeg".into()]),
            2
        );
        assert_eq!(hwtest_main(&["-bogus".into()]), 2);
    }

    #[test]
    fn rewrite_legacy_path_test() {
        for (input, want) in [
            (
                "/local/hls/content/a.mp4/master.m3u8",
                "/hls/a.mp4/master.m3u8",
            ),
            (
                "/local/hlsfmp4/content/a.mp4/seg-1-v1-a1.m4s",
                "/hlsfmp4/a.mp4/seg-1-v1-a1.m4s",
            ),
            (
                "/local/dash/content/a.mp4/manifest.mpd",
                "/dash/a.mp4/manifest.mpd",
            ),
            (
                "/local/hls/content/a%20b.mp4/master.m3u8",
                "/hls/a%20b.mp4/master.m3u8",
            ),
        ] {
            assert_eq!(legacy_path(input), want, "{input}");
        }
        // Go's rewriteLegacyPath reports no rewrite for these; the Rust helper
        // returns the input unchanged, which the handler then serves as-is.
        for input in [
            "/hls/a.mp4/master.m3u8",
            "/local/hls/a.mp4/master.m3u8",
            "/local/hls/content/a.mp4/master.m3u8/extra",
            "/local/hls/content/a.mp4/",
            // strings.TrimPrefix removes ONE slash, so a second one is a real
            // (empty) first segment and the shape is not the legacy grammar.
            "//local/hls/content/a.mp4/master.m3u8",
            "///local/hls/content/a.mp4/master.m3u8",
        ] {
            assert_eq!(legacy_path(input), input, "{input}");
        }
    }

    /// The raw query must survive the transport: Go hands the Authorizer the
    /// whole `*http.Request`, and `r.URL.RawQuery` is not decoded at parse
    /// time (a malformed escape or `+` is for the Authorizer to handle).
    #[test]
    fn library_request_passes_the_raw_query() {
        for (target, path, query) in [
            (
                "http://vod.test/hls/a.mp4/master.m3u8?token=s3cret&x=1",
                "/hls/a.mp4/master.m3u8",
                "token=s3cret&x=1",
            ),
            (
                "http://vod.test/local/hls/content/a.mp4/seg-1-v1.m4s?token=a+b%20c",
                "/hls/a.mp4/seg-1-v1.m4s",
                "token=a+b%20c",
            ),
            (
                "http://vod.test/hls/a.mp4/master.m3u8",
                "/hls/a.mp4/master.m3u8",
                "",
            ),
        ] {
            let request = hyper::Request::builder().uri(target).body(()).unwrap();
            let got = library_request(&request, None, None).unwrap();
            assert_eq!(got.path, path, "{target}");
            assert_eq!(got.query, query.as_bytes(), "{target}");
            assert_eq!(got.method, "GET");
        }
    }

    /// A target hyper cannot carry (a raw `#`, a non-UTF-8 byte, or one over
    /// 65534 bytes) reaches the handler through the transport's verdict, with
    /// Go's exact path and `RawQuery` bytes. Go deletes the `Host` header
    /// before the handler runs, so the Authorizer must not see it either.
    #[test]
    fn library_request_uses_the_transport_target() {
        let request = hyper::Request::builder()
            .uri("/")
            .header("host", "vod.test")
            .header("authorization", "Bearer s3cret")
            .body(())
            .unwrap();
        let target = transport::Target {
            path: "/hls/a.mp4/master.m3u8%23frag".into(),
            query: b"a=b#c\xff".to_vec(),
        };
        let got = library_request(&request, Some(&target), None).unwrap();
        assert_eq!(got.path, "/hls/a.mp4/master.m3u8%23frag");
        assert_eq!(got.query, b"a=b#c\xff");
        assert!(!got.headers.contains_key("host"), "{:?}", got.headers);
        assert_eq!(
            got.headers.get("authorization"),
            Some(&b"Bearer s3cret"[..])
        );

        // The legacy grammar rewrite applies to the reconstructed path too.
        let target = transport::Target {
            path: "/local/hls/content/a.mp4/master.m3u8".into(),
            query: Vec::new(),
        };
        let got = library_request(&request, Some(&target), None).unwrap();
        assert_eq!(got.path, "/hls/a.mp4/master.m3u8");
    }

    /// Port of `TestTranscodeOptions`: no `-ffmpeg` disables transcoding, a
    /// bare name is resolved through PATH, a bad path is an error, and
    /// `-ffmpeg` alone leaves every other option at its documented default.
    #[test]
    fn transcode_options_test() {
        let off = transcode_options("", "memory", "/tmp/vod-work", 1 << 20, 3, "", "", "", 0, "")
            .unwrap();
        assert_eq!(off.storage, "memory");
        assert_eq!(off.work_dir, "/tmp/vod-work");
        assert_eq!(off.cache_bytes, 1 << 20);
        assert_eq!(off.max_concurrent, 3);
        assert_eq!(off.ffmpeg_path, "", "empty -ffmpeg must disable");

        assert!(
            transcode_options("/nonexistent/ffmpeg", "", "", 0, 0, "", "", "", 0, "").is_err(),
            "a missing ffmpeg path did not fail"
        );

        let Some(path) = look_path("ffmpeg") else {
            return;
        };
        let on = transcode_options("ffmpeg", "", "", 0, 0, "", "", "", 0, "").unwrap();
        assert_eq!(on.ffmpeg_path, path);
        assert!(
            on.storage.is_empty()
                && on.work_dir.is_empty()
                && on.cache_bytes == 0
                && on.max_concurrent == 0
                && on.hw_accel.is_empty()
                && on.hw_device.is_empty()
                && on.hw_decode.is_empty()
                && on.hw_max_sessions == 0
                && on.hw_prefer.is_empty(),
            "-ffmpeg alone set other fields: {on:?}"
        );
    }

    /// Port of `TestOpenIndexDB`: a path becomes a usable SQLite handle, and an
    /// unusable path is an error.
    #[test]
    fn open_index_db_test() {
        let dir = tempfile::tempdir().unwrap();
        let db = open_index_db(&dir.path().join("index.db").to_string_lossy()).unwrap();
        db.ping().unwrap();
        db.close();
        assert!(
            open_index_db(&dir.path().join("missing/dir/index.db").to_string_lossy()).is_err(),
            "open_index_db on a nonexistent directory succeeded"
        );
    }

    /// Port of `TestLegacyGrammarHandler`: a legacy escaped path is rewritten
    /// before the next handler sees it, and a path already in the new grammar
    /// passes through untouched.
    #[test]
    fn legacy_grammar_handler_test() {
        let next = |path: &str| -> u16 {
            assert_eq!(path, "/hls/a%20b.mp4/master.m3u8");
            204
        };
        let request = hyper::Request::builder()
            .uri("http://vod.test/local/hls/content/a%20b.mp4/master.m3u8")
            .body(())
            .unwrap();
        let got = library_request(&request, None, None).unwrap();
        assert_eq!(next(&got.path), 204, "legacy request status");

        // A path already in the new grammar passes through untouched.
        let request = hyper::Request::builder()
            .uri("http://vod.test/hls/a%20b.mp4/master.m3u8")
            .body(())
            .unwrap();
        let got = library_request(&request, None, None).unwrap();
        assert_eq!(next(&got.path), 204, "passthrough request status");
    }

    #[test]
    fn bearer_authorizer_test() {
        assert!(bearer_authorizer("").is_none());
        let authorizer = bearer_authorizer("s3cret").unwrap();
        let mk = |header: &str| {
            let mut headers = vod::api::Headers::new();
            if !header.is_empty() {
                headers.insert("authorization", header);
            }
            vod::httpx::AuthorizerRequest {
                method: "GET".into(),
                path: b"/hls/x/master.m3u8".to_vec(),
                query: Vec::new(),
                headers,
            }
        };
        for (header, want) in [
            ("", Some(&vod::verr::ERR_UNAUTHORIZED)),
            ("Basic abc", Some(&vod::verr::ERR_UNAUTHORIZED)),
            ("Bearer ", Some(&vod::verr::ERR_UNAUTHORIZED)),
            ("Bearer wrong", Some(&vod::verr::ERR_FORBIDDEN)),
            ("Bearer s3cret", None),
        ] {
            let got = authorizer(&mk(header), &"x".into());
            match (got, want) {
                (Ok(()), None) => {}
                (Err(err), Some(want)) => assert!(err.is(want), "header {header:?}: {err}"),
                (got, want) => panic!("header {header:?}: got {got:?}, want {want:?}"),
            }
        }

        // The compare is byte-wise and length-aware like Go's
        // subtle.ConstantTimeCompare: a non-UTF-8 or different-length token is
        // forbidden, never a panic or a missing-header 401.
        let mut headers = vod::api::Headers::new();
        headers.insert("authorization", &b"Bearer s3cr\xfft"[..]);
        let request = vod::httpx::AuthorizerRequest {
            method: "GET".into(),
            path: Vec::new(),
            query: Vec::new(),
            headers,
        };
        let error = authorizer(&request, &"x".into()).unwrap_err();
        assert!(error.is(&vod::verr::ERR_FORBIDDEN), "{error}");
        assert!(constant_time_eq(b"", b""));
        assert!(!constant_time_eq(b"a", b"a "));
        assert!(!constant_time_eq(b"a", b"b"));
    }

    // -----------------------------------------------------------------------
    // The transport, end to end: a real listener, raw sockets, and the bytes
    // Go 1.26.2 sends for the same request lines (captured over a socket from
    // `go build ./cmd/vod` over an empty root, which makes every target reach
    // the router before any file is opened).
    // -----------------------------------------------------------------------
    //
    // Every row was captured by replaying the same raw bytes at
    // `go build ./cmd/vod -root <empty dir>` (Go 1.26.2) and keeping its status
    // and body. One header-level difference is known and deliberately not
    // asserted: net/http writes its pre-handler errors straight to the socket
    // (no `Content-Length`; no `Date` either, which the port now also omits)
    // while hyper frames the same body with a `Content-Length`. The status
    // line, including Go's reason-phrase detail, and the other headers match
    // (`response_framing.rs` pins that, and the framing rows).
    // -----------------------------------------------------------------------

    struct Server {
        addr: std::net::SocketAddr,
        task: tokio::task::JoinHandle<()>,
        engine: Arc<vod::api::engine::Engine>,
        _dir: tempfile::TempDir,
        // Dropped last: the tasks above run on it.
        _runtime: tokio::runtime::Runtime,
    }

    fn start_server() -> Server {
        start_server_with(Options::default())
    }

    fn start_server_with(mut options: Options) -> Server {
        let dir = tempfile::tempdir().unwrap();
        options.root = dir.path().to_string_lossy().into_owned();
        options.close_timeout = Duration::from_millis(50);
        // The engine's own logger writes the request line, so a test run keeps
        // it quiet unless the test supplies a capturing one.
        if options.logger.is_none() {
            options.logger = Some(Logger::discard());
        }
        let engine = Arc::new(new(options).unwrap());
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .enable_io()
            .build()
            .unwrap();
        let (addr, task) = runtime.block_on(async {
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let addr = listener.local_addr().unwrap();
            let handler = engine.handler();
            let task = tokio::spawn(async move {
                while let Ok((stream, _)) = listener.accept().await {
                    tokio::spawn(serve_connection(stream, handler.clone(), None));
                }
            });
            (addr, task)
        });
        Server {
            addr,
            task,
            engine,
            _dir: dir,
            _runtime: runtime,
        }
    }

    impl Drop for Server {
        fn drop(&mut self) {
            self.task.abort();
            let _ = self.engine.close();
        }
    }

    /// Read until the server closes, keeping whatever arrived if it resets
    /// the connection (a refusal can arrive while the client is still writing
    /// a head net/http would never read).
    fn read_until_close(stream: &mut std::net::TcpStream) -> std::io::Result<Vec<u8>> {
        use std::io::Read;
        let mut out = Vec::new();
        let mut chunk = [0u8; 16384];
        loop {
            match stream.read(&mut chunk) {
                Ok(0) => return Ok(out),
                Ok(n) => out.extend_from_slice(&chunk[..n]),
                Err(error) if error.kind() == std::io::ErrorKind::ConnectionReset => {
                    return Ok(out)
                }
                Err(error) => return Err(error),
            }
        }
    }

    fn raw_exchange(addr: std::net::SocketAddr, requests: &[&[u8]]) -> std::io::Result<Vec<u8>> {
        use std::io::Write;
        let mut stream = std::net::TcpStream::connect(addr)?;
        stream.set_read_timeout(Some(Duration::from_secs(10)))?;
        for request in requests {
            if let Err(error) = stream.write_all(request) {
                if !matches!(
                    error.kind(),
                    std::io::ErrorKind::BrokenPipe | std::io::ErrorKind::ConnectionReset
                ) {
                    return Err(error);
                }
                break;
            }
        }
        read_until_close(&mut stream)
    }

    /// Write the request one byte at a time: every state-machine transition in
    /// `transport` must survive a read boundary anywhere, not just at the
    /// boundaries hyper's buffer happens to pick.
    fn raw_exchange_split(addr: std::net::SocketAddr, request: &[u8]) -> std::io::Result<Vec<u8>> {
        use std::io::Write;
        let mut stream = std::net::TcpStream::connect(addr)?;
        stream.set_read_timeout(Some(Duration::from_secs(10)))?;
        for byte in request {
            stream.write_all(&[*byte])?;
        }
        read_until_close(&mut stream)
    }

    /// Send the given writes with a pause between them, so a body can arrive
    /// after the head the way a slow client's does.
    fn raw_exchange_paced(
        addr: std::net::SocketAddr,
        writes: &[(Duration, &[u8])],
    ) -> std::io::Result<Vec<u8>> {
        use std::io::Write;
        let mut stream = std::net::TcpStream::connect(addr)?;
        stream.set_read_timeout(Some(Duration::from_secs(10)))?;
        for (delay, bytes) in writes {
            std::thread::sleep(*delay);
            if let Err(error) = stream.write_all(bytes) {
                if !matches!(
                    error.kind(),
                    std::io::ErrorKind::BrokenPipe | std::io::ErrorKind::ConnectionReset
                ) {
                    return Err(error);
                }
                break;
            }
        }
        read_until_close(&mut stream)
    }

    /// A client that shuts down its write side right after the request, as
    /// `curl --no-buffer` and many HTTP libraries do. hyper's default HTTP/1
    /// server used to discard the response here.
    fn raw_exchange_half_close(
        addr: std::net::SocketAddr,
        request: &[u8],
    ) -> std::io::Result<Vec<u8>> {
        use std::io::Write;
        let mut stream = std::net::TcpStream::connect(addr)?;
        stream.set_read_timeout(Some(Duration::from_secs(10)))?;
        stream.write_all(request)?;
        stream.shutdown(std::net::Shutdown::Write)?;
        read_until_close(&mut stream)
    }

    /// Parse one HTTP/1 response off the front of `response`: status, headers
    /// (lower-case names) and body, plus the remaining bytes.
    type ParsedResponse = (u16, Vec<(String, String)>, Vec<u8>);

    fn take_response(response: &[u8]) -> (ParsedResponse, Vec<u8>) {
        let end = response
            .windows(4)
            .position(|window| window == b"\r\n\r\n")
            .expect("response head");
        let head = String::from_utf8_lossy(&response[..end]).into_owned();
        let mut lines = head.split("\r\n");
        let status: u16 = lines
            .next()
            .and_then(|line| line.split(' ').nth(1))
            .and_then(|code| code.parse().ok())
            .expect("status line");
        let mut headers = Vec::new();
        let mut length = 0usize;
        for line in lines {
            if let Some((name, value)) = line.split_once(':') {
                let name = name.trim().to_ascii_lowercase();
                let value = value.trim().to_owned();
                if name == "content-length" {
                    length = value.parse().expect("content-length");
                }
                headers.push((name, value));
            }
        }
        let body = response[end + 4..end + 4 + length].to_vec();
        (
            (status, headers, body),
            response[end + 4 + length..].to_vec(),
        )
    }

    fn header<'a>(headers: &'a [(String, String)], name: &str) -> Option<&'a str> {
        headers
            .iter()
            .find(|(key, _)| key == name)
            .map(|(_, value)| value.as_str())
    }

    #[test]
    fn transport_matches_go_request_handling() {
        let server = start_server();
        let addr = server.addr;

        // Target bytes, request-line and head errors, `Host`, asterisk-form,
        // version handling and framing: Go's status and body for the same
        // request bytes.
        let rows: &[(&[u8], u16, &[u8])] = &[
            // Go keeps a literal '#' in the path (it never splits a fragment)
            // and quotes the bytes it accepted when the router rejects them.
            (
                b"GET /hls/avc_aac.mp4/master.m3u8#frag HTTP/1.1\r\nHost: x\r\nConnection: close\r\n\r\n",
                400,
                b"unidentified request \"master.m3u8#frag\"\n",
            ),
            (
                b"GET /hls/avc_aac.mp4/master.m3u8#frag?x=1 HTTP/1.1\r\nHost: x\r\nConnection: close\r\n\r\n",
                400,
                b"unidentified request \"master.m3u8#frag\"\n",
            ),
            (
                b"GET /hls/avc_aac.mp4/master.m3u8?a=b#frag HTTP/1.1\r\nHost: x\r\nConnection: close\r\n\r\n",
                404,
                b"failed to open \"avc_aac.mp4\"\n",
            ),
            (
                b"GET /hls/caf\xff.mp4/master.m3u8 HTTP/1.1\r\nHost: x\r\nConnection: close\r\n\r\n",
                404,
                b"failed to open \"caf\\xff.mp4\"\n",
            ),
            (
                b"GET /hls/avc_aac.mp4/master\xff.m3u8 HTTP/1.1\r\nHost: x\r\nConnection: close\r\n\r\n",
                400,
                b"did not consume the whole name \"\\xff\"\n",
            ),
            (
                b"GET /hls/a.mp4/master%23x.m3u8 HTTP/1.1\r\nHost: x\r\nConnection: close\r\n\r\n",
                400,
                b"did not consume the whole name \"#x\"\n",
            ),
            // A backslash is valid in Go's path grammar (hyper's is not).
            (
                b"GET /hls/a\\b.mp4/master.m3u8 HTTP/1.1\r\nHost: x\r\nConnection: close\r\n\r\n",
                404,
                b"failed to open \"a\\\\b.mp4\"\n",
            ),
            // net/http rejects leading empty lines; hyper used to skip them.
            (
                b"\r\nGET /hls/avc_aac.mp4/master.m3u8 HTTP/1.1\r\nHost: x\r\nConnection: close\r\n\r\n",
                400,
                b"400 Bad Request",
            ),
            // HTTP/1.1 needs a Host; an empty Host value is fine.
            (
                b"GET /hls/avc_aac.mp4/master.m3u8 HTTP/1.1\r\nConnection: close\r\n\r\n",
                400,
                b"400 Bad Request: missing required Host header",
            ),
            (
                b"GET /hls/avc_aac.mp4/master.m3u8 HTTP/1.1\r\nHost:\r\nConnection: close\r\n\r\n",
                404,
                b"failed to open \"avc_aac.mp4\"\n",
            ),
            (
                b"GET /hls/avc_aac.mp4/master.m3u8 HTTP/1.1\r\nHost: a\r\nHost: b\r\nConnection: close\r\n\r\n",
                400,
                b"400 Bad Request",
            ),
            (
                b"GET /hls/avc_aac.mp4/master.m3u8 HTTP/1.1\r\nHost: a b\r\nConnection: close\r\n\r\n",
                400,
                b"400 Bad Request: malformed Host header",
            ),
            // net/http answers `OPTIONS *` itself.
            (
                b"OPTIONS * HTTP/1.1\r\nHost: x\r\nConnection: close\r\n\r\n",
                200,
                b"",
            ),
            (
                b"OPTIONS * HTTP/1.1\r\nConnection: close\r\n\r\n",
                400,
                b"400 Bad Request: missing required Host header",
            ),
            // Asterisk-form on other methods reaches the engine with path `*`.
            (
                b"GET * HTTP/1.1\r\nHost: x\r\nConnection: close\r\n\r\n",
                404,
                b"no location for \"/*\"\n",
            ),
            // CONNECT is exempt from the Host rule.
            (
                b"CONNECT example.test:443 HTTP/1.1\r\nConnection: close\r\n\r\n",
                405,
                b"method not allowed\n",
            ),
            // Absolute-form and CONNECT authorities are validated like Go's.
            (
                b"GET http://example.test:bad/hls/avc_aac.mp4/master.m3u8 HTTP/1.1\r\nHost: x\r\nConnection: close\r\n\r\n",
                400,
                b"400 Bad Request",
            ),
            (
                b"CONNECT example.test:bad HTTP/1.1\r\nConnection: close\r\n\r\n",
                400,
                b"400 Bad Request",
            ),
            (
                b"GET http://user:pw@example.test/hls/avc_aac.mp4/master.m3u8 HTTP/1.1\r\nHost: x\r\nConnection: close\r\n\r\n",
                404,
                b"failed to open \"avc_aac.mp4\"\n",
            ),
            // The h2c preface is passed to the handler in net/http; with no
            // headers at all it is an upgrade and the reply closes.
            (
                b"PRI * HTTP/2.0\r\nHost: x\r\nConnection: close\r\n\r\n",
                405,
                b"method not allowed\n",
            ),
            (
                b"PRI * HTTP/2.0\r\n\r\n",
                405,
                b"method not allowed\n",
            ),
            // HTTP/1.x is served (1.2 is transport as 1.1); other versions 505.
            (
                b"GET /hls/avc_aac.mp4/master.m3u8 HTTP/1.2\r\nHost: x\r\nConnection: close\r\n\r\n",
                404,
                b"failed to open \"avc_aac.mp4\"\n",
            ),
            (
                b"GET /hls/avc_aac.mp4/master.m3u8 HTTP/2.0\r\nHost: x\r\nConnection: close\r\n\r\n",
                505,
                b"505 HTTP Version Not Supported: unsupported protocol version",
            ),
            // Header syntax and framing rules.
            (
                b"GET /hls/avc_aac.mp4/master.m3u8 HTTP/1.1\r\nHost: x\r\nX-Bad\r\nConnection: close\r\n\r\n",
                400,
                b"400 Bad Request",
            ),
            (
                b"GET /hls/avc_aac.mp4/master.m3u8 HTTP/1.1\r\nHost: x\r\nX Y: v\r\nConnection: close\r\n\r\n",
                400,
                b"400 Bad Request: invalid header name",
            ),
            (
                b"GET /hls/avc_aac.mp4/master.m3u8 HTTP/1.1\r\nHost: x\r\nX-Fold: a\r\n b\r\nConnection: close\r\n\r\n",
                404,
                b"failed to open \"avc_aac.mp4\"\n",
            ),
            (
                b"GET /hls/avc_aac.mp4/master.m3u8 HTTP/1.1\r\nHost: x\r\nContent-Length: 0\r\nContent-Length: 5\r\nConnection: close\r\n\r\n",
                400,
                b"400 Bad Request",
            ),
            (
                b"GET /hls/avc_aac.mp4/master.m3u8 HTTP/1.1\r\nHost: x\r\nContent-Length: x\r\nConnection: close\r\n\r\n",
                400,
                b"400 Bad Request",
            ),
            (
                b"GET /hls/avc_aac.mp4/master.m3u8 HTTP/1.1\r\nHost: x\r\nTransfer-Encoding: gzip\r\nConnection: close\r\n\r\n",
                501,
                b"Unsupported transfer encoding",
            ),
            (
                b"GET /hls/avc_aac.mp4/master.m3u8 HTTP/1.1\r\nHost: x\r\nTransfer-Encoding: chunked\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\n",
                501,
                b"Unsupported transfer encoding",
            ),
            // `scheme:/path` is not opaque: Go's URL keeps the path after the
            // colon (OmitHost), so the router sees /hls/... .
            (
                b"GET scheme:/hls/avc_aac.mp4/master.m3u8 HTTP/1.1\r\nHost: x\r\nConnection: close\r\n\r\n",
                404,
                b"failed to open \"avc_aac.mp4\"\n",
            ),
            (
                b"GET scheme:/hls/caf\xff.mp4/master.m3u8 HTTP/1.1\r\nHost: x\r\nConnection: close\r\n\r\n",
                404,
                b"failed to open \"caf\\xff.mp4\"\n",
            ),
            // A rootless absolute URI is opaque in Go: no path at all.
            (
                b"GET scheme:path/x HTTP/1.1\r\nHost: x\r\nConnection: close\r\n\r\n",
                404,
                b"no location for \"/\"\n",
            ),
            // The legacy rewrite trims exactly one leading slash
            // (strings.TrimPrefix), so a second one leaves six segments and
            // the path is served as-is.
            (
                b"GET //local/hls/content/avc_aac.mp4/master.m3u8 HTTP/1.1\r\nHost: x\r\nConnection: close\r\n\r\n",
                404,
                b"no location for \"//local/hls/content/avc_aac.mp4/master.m3u8\"\n",
            ),
            (
                b"GET ///local/hls/content/avc_aac.mp4/master.m3u8 HTTP/1.1\r\nHost: x\r\nConnection: close\r\n\r\n",
                404,
                b"no location for \"///local/hls/content/avc_aac.mp4/master.m3u8\"\n",
            ),
            // net/http's sendExpectationFailed: 417, empty body, no content
            // type, Connection: close, before the handler runs.
            (
                b"GET /hls/avc_aac.mp4/master.m3u8 HTTP/1.1\r\nHost: x\r\nExpect: bogus\r\nConnection: close\r\n\r\n",
                417,
                b"",
            ),
            (
                b"GET /hls/avc_aac.mp4/master.m3u8 HTTP/1.0\r\nExpect: bogus\r\n\r\n",
                417,
                b"",
            ),
            // 100-continue is not a 417; the handler runs and the reply closes
            // without a 100 (the handler never read the body).
            (
                b"GET /hls/avc_aac.mp4/master.m3u8 HTTP/1.1\r\nHost: x\r\nExpect: 100-continue\r\nContent-Length: 5\r\nConnection: close\r\n\r\n",
                404,
                b"failed to open \"avc_aac.mp4\"\n",
            ),
            // readTransfer (parseTransferEncoding, then fixLength) runs before
            // serve()'s 505, so a bad Content-Length wins on HTTP/2.0.
            (
                b"GET /hls/avc_aac.mp4/master.m3u8 HTTP/2.0\r\nHost: x\r\nContent-Length: x\r\nConnection: close\r\n\r\n",
                400,
                b"400 Bad Request",
            ),
            (
                b"GET /hls/avc_aac.mp4/master.m3u8 HTTP/2.0\r\nHost: x\r\nContent-Length: 0\r\nContent-Length: 5\r\nConnection: close\r\n\r\n",
                400,
                b"400 Bad Request",
            ),
        ];
        for (request, want_status, want_body) in rows {
            let response = raw_exchange(addr, &[request]).expect("raw exchange");
            assert!(
                !response.is_empty(),
                "no response for {:?}",
                String::from_utf8_lossy(request)
            );
            let ((status, headers, body), rest) = take_response(&response);
            assert_eq!(
                (status, body.as_slice()),
                (*want_status, *want_body),
                "{}",
                String::from_utf8_lossy(request)
            );
            assert!(
                rest.is_empty(),
                "trailing bytes after {}: {:?}",
                String::from_utf8_lossy(request),
                rest
            );
            if *want_status >= 400 && header(&headers, "connection") == Some("close") {
                if *want_status == 417 {
                    // sendExpectationFailed writes no content type at all.
                    assert_eq!(
                        header(&headers, "content-type"),
                        None,
                        "{}",
                        String::from_utf8_lossy(request)
                    );
                } else {
                    // The pre-handler errors carry no X-Content-Type-Options;
                    // the engine's own 4xx do.
                    assert!(
                        header(&headers, "content-type") == Some("text/plain; charset=utf-8"),
                        "{}",
                        String::from_utf8_lossy(request)
                    );
                }
            }
        }

        // `OPTIONS *` is a 200 with `Content-Length: 0` and no content type,
        // exactly like net/http's globalOptionsHandler.
        let response = raw_exchange(
            addr,
            &[b"OPTIONS * HTTP/1.1\r\nHost: x\r\nConnection: close\r\n\r\n"],
        )
        .expect("raw exchange");
        let ((status, headers, body), _rest) = take_response(&response);
        assert_eq!(status, 200);
        assert!(body.is_empty());
        assert_eq!(header(&headers, "content-length"), Some("0"));
        assert_eq!(header(&headers, "content-type"), None);

        // net/http has no header-count limit; hyper's default is 100.
        let mut request = String::from("GET /hls/avc_aac.mp4/master.m3u8 HTTP/1.1\r\nHost: x\r\n");
        for index in 0..200 {
            request.push_str(&format!("X-Pad-{index}: v\r\n"));
        }
        request.push_str("Connection: close\r\n\r\n");
        let response = raw_exchange(addr, &[request.as_bytes()]).expect("raw exchange");
        let ((status, _headers, body), _rest) = take_response(&response);
        assert_eq!(status, 404);
        assert_eq!(body, b"failed to open \"avc_aac.mp4\"\n");

        // net/http's head budget is 1 MiB + 4 KiB (`initialReadLimitSize`):
        // a head at the limit is served, and one over it is Go's 431. (Go
        // measures bytes read from the socket with the slop included; this
        // front end measures the head, which matches for these shapes.)
        let at_limit = transport::GO_HEAD_LIMIT
            - "GET /hls/avc_aac.mp4/master.m3u8 HTTP/1.1\r\nHost: x\r\nX-Pad: ".len()
            - "\r\nConnection: close\r\n\r\n".len();
        for (pad, want_status) in [(at_limit, 404), (at_limit + 8, 431)] {
            let mut request =
                String::from("GET /hls/avc_aac.mp4/master.m3u8 HTTP/1.1\r\nHost: x\r\nX-Pad: ");
            request.push_str(&"v".repeat(pad));
            request.push_str("\r\nConnection: close\r\n\r\n");
            let response = raw_exchange(addr, &[request.as_bytes()]).expect("raw exchange");
            let ((status, _headers, body), _rest) = take_response(&response);
            assert_eq!(status, want_status, "head {} bytes", request.len());
            if want_status == 431 {
                assert_eq!(body, b"431 Request Header Fields Too Large");
            } else {
                assert_eq!(body, b"failed to open \"avc_aac.mp4\"\n");
            }
        }

        // hyper caps a request target at 65534 bytes; net/http only caps the
        // whole head. A 1 MB query must still reach the engine, and a 2 MB one
        // must be Go's 431.
        for length in [70_000usize, 1_000_000] {
            let request = format!(
                "GET /hls/avc_aac.mp4/master.m3u8?q={} HTTP/1.1\r\nHost: x\r\nConnection: close\r\n\r\n",
                "z".repeat(length)
            );
            let response = raw_exchange(addr, &[request.as_bytes()]).expect("raw exchange");
            let ((status, _headers, body), _rest) = take_response(&response);
            assert_eq!(status, 404, "{length}-byte query");
            assert_eq!(body, b"failed to open \"avc_aac.mp4\"\n");
        }
        let request = format!(
            "GET /hls/avc_aac.mp4/master.m3u8?q={} HTTP/1.1\r\nHost: x\r\nConnection: close\r\n\r\n",
            "z".repeat(2_000_000)
        );
        let response = raw_exchange(addr, &[request.as_bytes()]).expect("raw exchange");
        let ((status, _headers, body), _rest) = take_response(&response);
        assert_eq!(status, 431);
        assert_eq!(body, b"431 Request Header Fields Too Large");

        // Keep-alive: the second request line on a reused connection is
        // rewritten too, and the first is untouched.
        let response = raw_exchange(
            addr,
            &[
                b"GET /hls/avc_aac.mp4/master.m3u8 HTTP/1.1\r\nHost: x\r\n\r\n",
                b"GET /hls/a.mp4/master#z HTTP/1.1\r\nHost: x\r\nConnection: close\r\n\r\n",
            ],
        )
        .expect("raw exchange");
        let ((first_status, _headers, first_body), rest) = take_response(&response);
        assert_eq!(first_status, 404);
        assert_eq!(first_body, b"failed to open \"avc_aac.mp4\"\n");
        let ((second_status, _headers, second_body), rest) = take_response(&rest);
        assert_eq!(second_status, 400);
        assert_eq!(second_body, b"unidentified request \"master#z\"\n");
        assert!(rest.is_empty());

        // A request body that looks like a request line is not rewritten: the
        // POST gets Go's 405 and the next request still gets its own answer.
        let response = raw_exchange(
            addr,
            &[
                b"POST /hls/a.mp4/master.m3u8 HTTP/1.1\r\nHost: x\r\nContent-Length: 39\r\n\r\nGET /hls/x.mp4/master#frag HTTP/1.1\r\n\r\n",
                b"GET /hls/a.mp4/master#q HTTP/1.1\r\nHost: x\r\nConnection: close\r\n\r\n",
            ],
        )
        .expect("raw exchange");
        let ((post_status, _headers, post_body), rest) = take_response(&response);
        assert_eq!(post_status, 405);
        assert_eq!(post_body, b"method not allowed\n");
        let ((get_status, _headers, get_body), rest) = take_response(&rest);
        assert_eq!(get_status, 400);
        assert_eq!(get_body, b"unidentified request \"master#q\"\n");
        assert!(rest.is_empty());

        // Chunked wins over Content-Length on a request (RFC 9112's smuggling
        // rule), so the chunked POST is answered and the next request is found
        // after the terminating chunk, not inside it.
        let response = raw_exchange(
            addr,
            &[
                b"POST /hls/a.mp4/master.m3u8 HTTP/1.1\r\nHost: x\r\nContent-Length: 5\r\nTransfer-Encoding: chunked\r\n\r\n5\r\nhello\r\n0\r\n\r\n",
                b"GET /hls/a.mp4/master.m3u8 HTTP/1.1\r\nHost: x\r\nConnection: close\r\n\r\n",
            ],
        )
        .expect("raw exchange");
        let ((first_status, _headers, first_body), rest) = take_response(&response);
        assert_eq!(
            (first_status, first_body.as_slice()),
            (405, &b"method not allowed\n"[..])
        );
        let ((second_status, _headers, second_body), rest) = take_response(&rest);
        assert_eq!(
            (second_status, second_body.as_slice()),
            (404, &b"failed to open \"a.mp4\"\n"[..])
        );
        assert!(rest.is_empty());

        // `OPTIONS *` with a body: net/http's globalOptionsHandler consumes the
        // body and keeps the connection alive for the next request.
        let response = raw_exchange(
            addr,
            &[
                b"OPTIONS * HTTP/1.1\r\nHost: x\r\nContent-Length: 5\r\n\r\nhello",
                b"GET /hls/avc_aac.mp4/master.m3u8 HTTP/1.1\r\nHost: x\r\nConnection: close\r\n\r\n",
            ],
        )
        .expect("raw exchange");
        let ((first_status, first_headers, first_body), rest) = take_response(&response);
        assert_eq!(first_status, 200);
        assert!(first_body.is_empty());
        assert_eq!(header(&first_headers, "content-length"), Some("0"));
        let ((second_status, _headers, second_body), rest) = take_response(&rest);
        assert_eq!(
            (second_status, second_body.as_slice()),
            (404, &b"failed to open \"avc_aac.mp4\"\n"[..])
        );
        assert!(rest.is_empty());

        // A target hyper cannot carry is replaced by `/`; the verdict keeps
        // the queue aligned with the pipelined request that follows.
        let first = format!(
            "GET /hls/avc_aac.mp4/master.m3u8?q={} HTTP/1.1\r\nHost: x\r\n\r\n",
            "z".repeat(70_000)
        );
        let response = raw_exchange(
            addr,
            &[
                first.as_bytes(),
                b"GET /hls/avc_aac.mp4/master#next HTTP/1.1\r\nHost: x\r\nConnection: close\r\n\r\n",
            ],
        )
        .expect("raw exchange");
        let ((first_status, _headers, first_body), rest) = take_response(&response);
        assert_eq!(
            (first_status, first_body.as_slice()),
            (404, &b"failed to open \"avc_aac.mp4\"\n"[..])
        );
        let ((second_status, _headers, second_body), rest) = take_response(&rest);
        assert_eq!(
            (second_status, second_body.as_slice()),
            (400, &b"unidentified request \"master#next\"\n"[..])
        );
        assert!(rest.is_empty());

        // Absolute-form is a Target verdict too; Go's path is the one after
        // the authority.
        let response = raw_exchange(
            addr,
            &[
                b"GET http://example.test/hls/avc_aac.mp4/master.m3u8?q=1 HTTP/1.1\r\nHost: x\r\n\r\n",
                b"GET /hls/avc_aac.mp4/master.m3u8 HTTP/1.1\r\nHost: x\r\nConnection: close\r\n\r\n",
            ],
        )
        .expect("raw exchange");
        let ((first_status, _headers, first_body), rest) = take_response(&response);
        assert_eq!(
            (first_status, first_body.as_slice()),
            (404, &b"failed to open \"avc_aac.mp4\"\n"[..])
        );
        let ((second_status, _headers, second_body), rest) = take_response(&rest);
        assert_eq!(
            (second_status, second_body.as_slice()),
            (404, &b"failed to open \"avc_aac.mp4\"\n"[..])
        );
        assert!(rest.is_empty());

        // A refused request's body is swallowed: the request line inside it
        // must not be answered as a second request.
        let response = raw_exchange(
            addr,
            &[b"GET /hls/avc_aac.mp4/master.m3u8 HTTP/1.1\r\nContent-Length: 39\r\n\r\nGET /hls/x.mp4/master#frag HTTP/1.1\r\n\r\n"],
        )
        .expect("raw exchange");
        let ((status, headers, body), rest) = take_response(&response);
        assert_eq!(status, 400);
        assert_eq!(body, b"400 Bad Request: missing required Host header");
        assert_eq!(header(&headers, "connection"), Some("close"));
        assert_eq!(header(&headers, "x-content-type-options"), None);
        assert!(
            rest.is_empty(),
            "a refused request must close the connection"
        );

        // The reported bug: a client that half-closes right after the request
        // still gets its response.
        let response = raw_exchange_half_close(
            addr,
            b"GET /hls/avc_aac.mp4/master.m3u8 HTTP/1.1\r\nHost: x\r\nConnection: close\r\n\r\n",
        )
        .expect("half-close exchange");
        let ((status, _headers, body), rest) = take_response(&response);
        assert_eq!(
            (status, body.as_slice()),
            (404, &b"failed to open \"avc_aac.mp4\"\n"[..])
        );
        assert!(rest.is_empty());
    }

    /// Go's `Header.Get` reads the first value of a repeated header. The
    /// bearer Authorizer and the If-None-Match/Range checks all use it, so a
    /// second Authorization or Range line must never win.
    #[test]
    fn duplicate_headers_use_go_first_value() {
        let server = start_server_with(Options {
            authorizer: bearer_authorizer("s3cret"),
            ..Default::default()
        });
        let addr = server.addr;
        // Wrong first: Go answers 403 (the first value is compared).
        let response = raw_exchange(
            addr,
            &[b"GET /hls/avc_aac.mp4/master.m3u8 HTTP/1.1\r\nHost: x\r\nAuthorization: Bearer wrong\r\nAuthorization: Bearer s3cret\r\nConnection: close\r\n\r\n"],
        )
        .expect("raw exchange");
        let ((status, _headers, body), _rest) = take_response(&response);
        assert_eq!((status, body.as_slice()), (403, &b"Forbidden\n"[..]));

        // Correct first: the later wrong value is not consulted.
        let response = raw_exchange(
            addr,
            &[b"GET /hls/avc_aac.mp4/master.m3u8 HTTP/1.1\r\nHost: x\r\nAuthorization: Bearer s3cret\r\nAuthorization: Bearer wrong\r\nConnection: close\r\n\r\n"],
        )
        .expect("raw exchange");
        let ((status, _headers, body), _rest) = take_response(&response);
        assert_eq!(
            (status, body.as_slice()),
            (404, &b"failed to open \"avc_aac.mp4\"\n"[..])
        );

        // A header value is bytes: net/http keeps obs-text, so the wrong
        // token is a 403, not a dropped header (401). This is the difference
        // that matters for an Authorizer.
        let response = raw_exchange(
            addr,
            &[b"GET /hls/avc_aac.mp4/master.m3u8 HTTP/1.1\r\nHost: x\r\nAuthorization: Bearer s3cr\xfft\r\nConnection: close\r\n\r\n"],
        )
        .expect("raw exchange");
        let ((status, _headers, body), _rest) = take_response(&response);
        assert_eq!((status, body.as_slice()), (403, &b"Forbidden\n"[..]));
        // A folded trailing space is part of Go's value: the token is
        // "s3cret ", so ConstantTimeCompare fails and the answer is 403. hyper
        // trims that space from its parsed view; the transport's exact header
        // list is what the Authorizer sees.
        let response = raw_exchange(
            addr,
            &[b"GET /hls/avc_aac.mp4/master.m3u8 HTTP/1.1\r\nHost: x\r\nAuthorization: Bearer s3cret\r\n \r\nConnection: close\r\n\r\n"],
        )
        .expect("raw exchange");
        let ((status, _headers, body), _rest) = take_response(&response);
        assert_eq!((status, body.as_slice()), (403, &b"Forbidden\n"[..]));
    }

    /// The library request mapping keeps every value, in wire order, and
    /// `get` returns the first one (Go's `Header.Get`).
    #[test]
    fn library_request_keeps_duplicate_header_order() {
        let request = hyper::Request::builder()
            .uri("/hls/a.mp4/master.m3u8")
            .header("range", "bytes=0-0")
            .header("range", "bytes=1-1")
            .header("x-raw", &b"caf\xff.mp4"[..])
            .body(())
            .unwrap();
        let got = library_request(&request, None, None).unwrap();
        assert_eq!(got.headers.get("range"), Some(&b"bytes=0-0"[..]));
        let all: Vec<&[u8]> = got.headers.get_all("range").collect();
        assert_eq!(all, vec![&b"bytes=0-0"[..], &b"bytes=1-1"[..]]);
        assert_eq!(got.headers.get("x-raw"), Some(&b"caf\xff.mp4"[..]));

        // The transport's exact list wins: hyper trims trailing OWS, Go keeps
        // the folded trailing space, and Host stays deleted.
        let request = hyper::Request::builder()
            .uri("/")
            .header("host", "example.test")
            .header("x-fold", "a")
            .body(())
            .unwrap();
        let exact = vec![
            (b"Host".to_vec(), b"example.test".to_vec()),
            (b"X-Fold".to_vec(), b"a ".to_vec()),
        ];
        let got = library_request(&request, None, Some(&exact)).unwrap();
        assert_eq!(got.headers.get("x-fold"), Some(&b"a "[..]));
        assert!(!got.headers.contains_key("host"));
    }

    /// Chunked trailers and chunk-size lines: the transport reframes the body
    /// with net/http's rules, so a request after a body whose framing Go
    /// accepts is answered with its own path and credentials, and one Go
    /// refuses closes the connection without serving anything after it.
    ///
    /// Go's behaviour here was measured with `go build ./cmd/vod` from this
    /// tree (go1.26.2) over the same raw bytes; the rows are what net/http
    /// answered.
    #[test]
    fn trailer_and_chunk_framing_match_go() {
        let server = start_server_with(Options {
            authorizer: bearer_authorizer("s3cret"),
            ..Default::default()
        });
        let addr = server.addr;

        let head = b"POST /hls/a.mp4/master.m3u8 HTTP/1.1\r\nHost: x\r\nAuthorization: Bearer s3cret\r\nTransfer-Encoding: chunked\r\n\r\n5\r\nhello\r\n0\r\n";
        let after = b"GET /hls/b.mp4/master.m3u8 HTTP/1.1\r\nHost: x\r\nAuthorization: Bearer wrong\r\nConnection: close\r\n\r\n";

        // Accepted trailers: net/http's textproto takes a bare-LF line, an
        // obs-fold continuation and a space before the colon; the pipelined
        // request keeps its own credentials (403, not a 404 served under the
        // previous request's verdict).
        let accepted: &[(&[u8], &str)] = &[
            (b"X-T: v\r\n\r\n", "CRLF field"),
            (b"X-T: v\n\n", "bare-LF field and terminator"),
            (b"\n", "bare-LF empty trailer"),
            (b"X-T: a\r\n b\r\n\r\n", "obs-fold"),
            (b"X-T : v\r\n\r\n", "space before the colon"),
            (b"X-T: v\xff\r\n\r\n", "obs-text value"),
            (b"X:\r\n\r\n", "empty value"),
        ];
        for (trailer, name) in accepted {
            let mut request = head.to_vec();
            request.extend_from_slice(trailer);
            request.extend_from_slice(after);
            let response = raw_exchange(addr, &[&request]).expect("raw exchange");
            let ((first_status, first_headers, first_body), rest) = take_response(&response);
            assert_eq!(
                (first_status, first_body.as_slice()),
                (405, &b"method not allowed\n"[..]),
                "{name}"
            );
            assert_eq!(header(&first_headers, "connection"), None, "{name}");
            let ((second_status, _headers, second_body), rest) = take_response(&rest);
            assert_eq!(
                (second_status, second_body.as_slice()),
                (403, &b"Forbidden\n"[..]),
                "{name}"
            );
            assert!(rest.is_empty(), "{name}");
        }

        // Refused trailers: a name or value byte net/http rejects, or a field
        // line that is not a field. The POST is answered with
        // `Connection: close` and the pipelined request is not served.
        let refused: &[(&[u8], &str)] = &[
            (b"X\x01T: v\r\n\r\n", "control byte in name"),
            (b"X-T: a\x01b\r\n\r\n", "control byte in value"),
            (b"X-Tv\r\n\r\n", "no colon"),
            (b" b\r\n\r\n", "continuation first"),
            (b": v\r\n\r\n", "empty name"),
            (b"X-T\t: v\r\n\r\n", "tab before the colon"),
            (b"X-T: v\x7f\r\n\r\n", "DEL in value"),
        ];
        for (trailer, name) in refused {
            let mut request = head.to_vec();
            request.extend_from_slice(trailer);
            request.extend_from_slice(after);
            let response = raw_exchange(addr, &[&request]).expect("raw exchange");
            let ((status, headers, body), rest) = take_response(&response);
            assert_eq!(
                (status, body.as_slice()),
                (405, &b"method not allowed\n"[..]),
                "{name}"
            );
            assert_eq!(header(&headers, "connection"), Some("close"), "{name}");
            assert!(rest.is_empty(), "{name}");
        }

        // Reserved keys in the `Trailer` header: net/http's `fixTrailer`
        // refuses `Content-Length`, `Trailer` and `Transfer-Encoding` with a
        // plain 400 — body `400 Bad Request`, `Connection: close` — before any
        // handler runs, after `fixLength` and before `serve`'s version and
        // `Host` checks. Housekeeping-wise this is the same 400 the port's
        // `Reject::BadRequest` writes; the port served all of these before.
        // Recorded from net/http 1.26 over a raw socket.
        let trailer_head = |extra: &[u8]| {
            let mut request = b"POST /hls/a.mp4/master.m3u8 HTTP/1.1\r\nHost: x\r\n\
                                 Authorization: Bearer s3cret\r\nTransfer-Encoding: chunked\r\n"
                .to_vec();
            request.extend_from_slice(extra);
            request.extend_from_slice(b"\r\n0\r\n\r\n");
            request.extend_from_slice(after);
            request
        };
        for (extra, name) in [
            (&b"Trailer: Content-Length\r\n"[..], "Content-Length"),
            (b"Trailer: content-length\r\n", "lower-case Content-Length"),
            (b"Trailer: Trailer\r\n", "Trailer"),
            (b"Trailer: Transfer-Encoding\r\n", "Transfer-Encoding"),
            (
                b"Trailer: X-Ok, Content-Length\r\n",
                "reserved second element",
            ),
            (
                b"Trailer: Content-Length, X-Ok\r\n",
                "reserved first element",
            ),
            (
                b"Trailer: X-Ok,\r\n Content-Length\r\n",
                "reserved key in a folded value",
            ),
            (
                b"Trailer: X-Ok\r\nTrailer: Trailer\r\n",
                "reserved key in a later Trailer header",
            ),
        ] {
            let response = raw_exchange(addr, &[&trailer_head(extra)]).expect("raw exchange");
            let ((status, headers, body), rest) = take_response(&response);
            assert_eq!(
                (status, body.as_slice()),
                (400, &b"400 Bad Request"[..]),
                "{name}"
            );
            assert_eq!(header(&headers, "connection"), Some("close"), "{name}");
            assert!(rest.is_empty(), "{name}: a refused head must close");
        }

        // Not reserved: the request is served (405 for a POST), the connection
        // stays open and the pipelined request is answered with its own
        // credentials.
        for (extra, name) in [
            (&b"Trailer: X-Ok\r\n"[..], "an ordinary key"),
            (b"Trailer:\r\n", "an empty value"),
            (b"Trailer: X-Ok,\r\n", "a trailing comma"),
            (b"Trailer: Content-LengthX\r\n", "a longer name"),
        ] {
            let response = raw_exchange(addr, &[&trailer_head(extra)]).expect("raw exchange");
            let ((status, headers, body), rest) = take_response(&response);
            assert_eq!(
                (status, body.as_slice()),
                (405, &b"method not allowed\n"[..]),
                "{name}"
            );
            assert_eq!(header(&headers, "connection"), None, "{name}");
            let ((second, _headers, second_body), rest) = take_response(&rest);
            assert_eq!(
                (second, second_body.as_slice()),
                (403, &b"Forbidden\n"[..]),
                "{name}"
            );
            assert!(rest.is_empty(), "{name}");
        }

        // `readTransfer` runs before `serve`'s version check and Host
        // requirement, so both of these are the bare 400 and not 505 or
        // "missing required Host header" (Go's bodies differ, so the order is
        // visible on the wire).
        for (request, name) in [
            (
                &b"POST /hls/a.mp4/master.m3u8 HTTP/2.0\r\nHost: x\r\n\
                  Transfer-Encoding: chunked\r\nTrailer: Content-Length\r\n\r\n"[..],
                "a bad trailer key beats 505",
            ),
            (
                b"POST /hls/a.mp4/master.m3u8 HTTP/1.1\r\n\
                  Transfer-Encoding: chunked\r\nTrailer: Content-Length\r\n\r\n",
                "a bad trailer key beats a missing Host",
            ),
        ] {
            let response = raw_exchange(addr, &[request]).expect("raw exchange");
            let ((status, headers, body), rest) = take_response(&response);
            assert_eq!(
                (status, body.as_slice()),
                (400, &b"400 Bad Request"[..]),
                "{name}"
            );
            assert_eq!(header(&headers, "connection"), Some("close"), "{name}");
            assert!(rest.is_empty(), "{name}");
        }

        // net/http's trailer bound: the `\r\n\r\n` must end inside its
        // 4096-byte read buffer. 4096 is served (and the next request too),
        // 4097 closes.
        for (size, accepted) in [(4096usize, true), (4097, false)] {
            let mut request = head.to_vec();
            request.extend_from_slice(b"X-Big: ");
            // `X-Big: ` (7) + pad + `\r\n\r\n` (4) == size.
            request.extend(std::iter::repeat_n(b'v', size - 11));
            request.extend_from_slice(b"\r\n\r\n");
            request.extend_from_slice(after);
            assert_eq!(request.len(), head.len() + size + after.len());
            let response = raw_exchange(addr, &[&request]).expect("raw exchange");
            let ((status, headers, body), rest) = take_response(&response);
            assert_eq!(
                (status, body.as_slice()),
                (405, &b"method not allowed\n"[..])
            );
            if accepted {
                assert_eq!(header(&headers, "connection"), None, "{size}");
                let ((second, _headers, second_body), rest) = take_response(&rest);
                assert_eq!((second, second_body.as_slice()), (403, &b"Forbidden\n"[..]));
                assert!(rest.is_empty());
            } else {
                assert_eq!(header(&headers, "connection"), Some("close"), "{size}");
                assert!(rest.is_empty(), "a refused trailer must close");
            }
        }

        // Chunk-size lines: Go trims trailing OWS, cuts the extension at ';'
        // and then parses at most sixteen hex digits. `5 ;x` (trailing space
        // already removed, so "5 " is left for the parser), a 17-digit size
        // and a bare LF are net/http errors even though hyper accepts them;
        // `5;x` and `5   ` are fine.
        let chunked = |line: &[u8]| {
            let mut request = b"POST /hls/a.mp4/master.m3u8 HTTP/1.1\r\nHost: x\r\nAuthorization: Bearer s3cret\r\nTransfer-Encoding: chunked\r\n\r\n".to_vec();
            request.extend_from_slice(line);
            request.extend_from_slice(b"hello\r\n0\r\n\r\n");
            request.extend_from_slice(after);
            request
        };
        for (line, accepted) in [
            (&b"5;x\r\n"[..], true),
            (&b"5   \r\n"[..], true),
            (&b"5 ;x\r\n"[..], false),
            (&b"5\t;x\r\n"[..], false),
            (&b"5\n"[..], false),
            (&b" 5\r\n"[..], false),
            (&b"00000000000000005\r\n"[..], false),
        ] {
            let response = raw_exchange(addr, &[&chunked(line)]).expect("raw exchange");
            let ((status, headers, body), rest) = take_response(&response);
            assert_eq!(
                (status, body.as_slice()),
                (405, &b"method not allowed\n"[..]),
                "{line:?}"
            );
            if accepted {
                assert_eq!(header(&headers, "connection"), None, "{line:?}");
                let ((second, _headers, second_body), rest) = take_response(&rest);
                assert_eq!(
                    (second, second_body.as_slice()),
                    (403, &b"Forbidden\n"[..]),
                    "{line:?}"
                );
                assert!(rest.is_empty(), "{line:?}");
            } else {
                assert_eq!(header(&headers, "connection"), Some("close"), "{line:?}");
                assert!(rest.is_empty(), "{line:?} must close");
            }
        }

        // The queue must stay aligned through all of it: three pipelined
        // requests after a bare-LF trailer, each answered from its own verdict
        // and header list (404 for the allowed path, 403 for the wrong token,
        // and the escaped `#` target's 400).
        let request = [
            &head[..],
            &b"X-T: v\n\n"[..],
            &b"GET /hls/b.mp4/master.m3u8 HTTP/1.1\r\nHost: x\r\nAuthorization: Bearer s3cret\r\n\r\n"[..],
            &b"GET /hls/c.mp4/master.m3u8 HTTP/1.1\r\nHost: x\r\nAuthorization: Bearer wrong\r\n\r\n"[..],
            &b"GET /hls/d.mp4/master.m3u8#frag HTTP/1.1\r\nHost: x\r\nAuthorization: Bearer s3cret\r\nConnection: close\r\n\r\n"[..],
        ]
        .concat();
        let response = raw_exchange(addr, &[&request]).expect("raw exchange");
        let ((status, _headers, body), rest) = take_response(&response);
        assert_eq!(
            (status, body.as_slice()),
            (405, &b"method not allowed\n"[..])
        );
        let ((status, _headers, body), rest) = take_response(&rest);
        assert_eq!(
            (status, body.as_slice()),
            (404, &b"failed to open \"b.mp4\"\n"[..])
        );
        let ((status, _headers, body), rest) = take_response(&rest);
        assert_eq!((status, body.as_slice()), (403, &b"Forbidden\n"[..]));
        let ((status, _headers, body), rest) = take_response(&rest);
        assert_eq!(
            (status, body.as_slice()),
            (400, &b"unidentified request \"master.m3u8#frag\"\n"[..])
        );
        assert!(rest.is_empty());

        // ... and when the client dribbles the bytes in one at a time.
        let mut request = head.to_vec();
        request.extend_from_slice(b"X-T: a\r\n b\n\n");
        request.extend_from_slice(after);
        let response = raw_exchange_split(addr, &request).expect("split exchange");
        let ((status, _headers, body), rest) = take_response(&response);
        assert_eq!(
            (status, body.as_slice()),
            (405, &b"method not allowed\n"[..])
        );
        let ((status, _headers, body), rest) = take_response(&rest);
        assert_eq!((status, body.as_slice()), (403, &b"Forbidden\n"[..]));
        assert!(rest.is_empty());
    }

    /// Go's `readRequest` mutates the header map before the handler: `Host` and
    /// `Transfer-Encoding` are deleted, a chunked request also loses
    /// `Content-Length` and `Trailer`, and agreeing duplicate
    /// `Content-Length` values collapse to the trimmed first.
    #[test]
    fn library_request_applies_go_header_mutations() {
        let request = hyper::Request::builder()
            .uri("/hls/a.mp4/master.m3u8")
            .body(())
            .unwrap();
        let exact = vec![
            (b"Transfer-Encoding".to_vec(), b"chunked".to_vec()),
            (b"Content-Length".to_vec(), b"5".to_vec()),
            (b"Trailer".to_vec(), b"X-T".to_vec()),
            (b"X-Keep".to_vec(), b"v".to_vec()),
        ];
        let got = library_request(&request, None, Some(&exact)).unwrap();
        assert!(!got.headers.contains_key("transfer-encoding"));
        assert!(!got.headers.contains_key("content-length"));
        assert!(!got.headers.contains_key("trailer"));
        assert_eq!(got.headers.get("x-keep"), Some(&b"v"[..]));

        // A lone Content-Length keeps its folded trailing bytes; duplicates
        // collapse to the trimmed first.
        let exact = vec![(b"Content-Length".to_vec(), b"5 ".to_vec())];
        let got = library_request(&request, None, Some(&exact)).unwrap();
        assert_eq!(got.headers.get("content-length"), Some(&b"5 "[..]));
        let exact = vec![
            (b"Content-Length".to_vec(), b"5 ".to_vec()),
            (b"Content-Length".to_vec(), b"5".to_vec()),
        ];
        let got = library_request(&request, None, Some(&exact)).unwrap();
        assert_eq!(got.headers.get("content-length"), Some(&b"5"[..]));
        assert_eq!(got.headers.get_all("content-length").count(), 1);

        // `fixPragmaCacheControl` (readRequest) and the non-chunked `Trailer`
        // view: a leading `Pragma: no-cache` adds `Cache-Control: no-cache`
        // when the request has none, and a message that is not chunked keeps
        // its `Trailer` header, exactly as net/http hands it to a handler.
        let exact = vec![
            (b"Pragma".to_vec(), b"no-cache".to_vec()),
            (b"Trailer".to_vec(), b"X-T".to_vec()),
        ];
        let got = library_request(&request, None, Some(&exact)).unwrap();
        assert_eq!(got.headers.get("cache-control"), Some(&b"no-cache"[..]));
        assert_eq!(got.headers.get("trailer"), Some(&b"X-T"[..]));
        let exact = vec![
            (b"Pragma".to_vec(), b"no-cache".to_vec()),
            (b"Cache-Control".to_vec(), b"max-age=5".to_vec()),
        ];
        let got = library_request(&request, None, Some(&exact)).unwrap();
        assert_eq!(got.headers.get("cache-control"), Some(&b"max-age=5"[..]));

        // HTTP/1.0 ignores Transfer-Encoding: Content-Length survives, the
        // Transfer-Encoding header is still deleted.
        let request = hyper::Request::builder()
            .version(hyper::Version::HTTP_10)
            .uri("/hls/a.mp4/master.m3u8")
            .body(())
            .unwrap();
        let exact = vec![
            (b"Content-Length".to_vec(), b"5".to_vec()),
            (b"Transfer-Encoding".to_vec(), b"chunked".to_vec()),
        ];
        let got = library_request(&request, None, Some(&exact)).unwrap();
        assert_eq!(got.headers.get("content-length"), Some(&b"5"[..]));
        assert!(!got.headers.contains_key("transfer-encoding"));
    }

    /// Go's finishRequest drains an unread body up to 256 KiB so the next
    /// request can be served, and answers `Connection: close` (without
    /// reading) when the body is at or over the budget.
    #[test]
    fn unread_bodies_are_drained_or_closed_like_go() {
        let server = start_server();
        let addr = server.addr;

        // 256 KiB - 1: drained, the pipelined request is answered.
        let body = vec![b'x'; (transport::MAX_POST_HANDLER_READ_BYTES - 1) as usize];
        let mut request = format!(
            "POST /hls/a.mp4/master.m3u8 HTTP/1.1\r\nHost: x\r\nContent-Length: {}\r\n\r\n",
            body.len()
        )
        .into_bytes();
        request.extend_from_slice(&body);
        let response = raw_exchange(
            addr,
            &[
                &request,
                b"GET /hls/a.mp4/master.m3u8 HTTP/1.1\r\nHost: x\r\nConnection: close\r\n\r\n",
            ],
        )
        .expect("raw exchange");
        let ((first_status, first_headers, first_body), rest) = take_response(&response);
        assert_eq!(
            (first_status, first_body.as_slice()),
            (405, &b"method not allowed\n"[..])
        );
        assert_eq!(header(&first_headers, "connection"), None);
        let ((second_status, second_headers, second_body), rest) = take_response(&rest);
        assert_eq!(
            (second_status, second_body.as_slice()),
            (404, &b"failed to open \"a.mp4\"\n"[..])
        );
        assert_eq!(header(&second_headers, "connection"), Some("close"));
        assert!(rest.is_empty());

        // Exactly the budget, and over it: Go does not read the body and
        // closes; the pipelined request must not be answered.
        for length in [
            transport::MAX_POST_HANDLER_READ_BYTES,
            transport::MAX_POST_HANDLER_READ_BYTES + 1024,
        ] {
            let body = vec![b'x'; length as usize];
            let mut request = format!(
                "POST /hls/a.mp4/master.m3u8 HTTP/1.1\r\nHost: x\r\nContent-Length: {length}\r\n\r\n"
            )
            .into_bytes();
            request.extend_from_slice(&body);
            let response = raw_exchange(
                addr,
                &[
                    &request,
                    b"GET /hls/a.mp4/master.m3u8 HTTP/1.1\r\nHost: x\r\nConnection: close\r\n\r\n",
                ],
            )
            .expect("raw exchange");
            let ((status, headers, body), rest) = take_response(&response);
            assert_eq!(
                (status, body.as_slice()),
                (405, &b"method not allowed\n"[..]),
                "{length}"
            );
            assert_eq!(header(&headers, "connection"), Some("close"), "{length}");
            assert!(rest.is_empty(), "{length}");
        }

        // A small chunked body is drained too: the next request is answered.
        let response = raw_exchange(
            addr,
            &[
                b"POST /hls/a.mp4/master.m3u8 HTTP/1.1\r\nHost: x\r\nTransfer-Encoding: chunked\r\n\r\n5\r\nhello\r\n0\r\n\r\n",
                b"GET /hls/a.mp4/master.m3u8 HTTP/1.1\r\nHost: x\r\nConnection: close\r\n\r\n",
            ],
        )
        .expect("raw exchange");
        let ((first_status, _headers, _first_body), rest) = take_response(&response);
        assert_eq!(first_status, 405);
        let ((second_status, _headers, second_body), rest) = take_response(&rest);
        assert_eq!(
            (second_status, second_body.as_slice()),
            (404, &b"failed to open \"a.mp4\"\n"[..])
        );
        assert!(rest.is_empty());

        // A body that arrives after the head is drained before the response:
        // the client's next request still gets its own answer.
        let response = raw_exchange_paced(
            addr,
            &[
                (
                    Duration::ZERO,
                    b"POST /hls/a.mp4/master.m3u8 HTTP/1.1\r\nHost: x\r\nContent-Length: 5\r\n\r\n",
                ),
                (Duration::from_millis(200), b"hello"),
                (
                    Duration::ZERO,
                    b"GET /hls/a.mp4/master.m3u8 HTTP/1.1\r\nHost: x\r\nConnection: close\r\n\r\n",
                ),
            ],
        )
        .expect("paced exchange");
        let ((first_status, _headers, _first_body), rest) = take_response(&response);
        assert_eq!(first_status, 405);
        let ((second_status, _headers, second_body), rest) = take_response(&rest);
        assert_eq!(
            (second_status, second_body.as_slice()),
            (404, &b"failed to open \"a.mp4\"\n"[..])
        );
        assert!(rest.is_empty());

        // The same for a chunked body.
        let response = raw_exchange_paced(
            addr,
            &[
                (
                    Duration::ZERO,
                    b"POST /hls/a.mp4/master.m3u8 HTTP/1.1\r\nHost: x\r\nTransfer-Encoding: chunked\r\n\r\n",
                ),
                (Duration::from_millis(200), b"5\r\nhello\r\n0\r\n\r\n"),
                (
                    Duration::ZERO,
                    b"GET /hls/a.mp4/master.m3u8 HTTP/1.1\r\nHost: x\r\nConnection: close\r\n\r\n",
                ),
            ],
        )
        .expect("paced exchange");
        let ((first_status, _headers, _first_body), rest) = take_response(&response);
        assert_eq!(first_status, 405);
        let ((second_status, _headers, second_body), rest) = take_response(&rest);
        assert_eq!(
            (second_status, second_body.as_slice()),
            (404, &b"failed to open \"a.mp4\"\n"[..])
        );
        assert!(rest.is_empty());
    }

    /// `Expect: 100-continue` on an unread HTTP/1.1 body closes without a 100;
    /// an HTTP/1.0 Expect is ignored by net/http, so the body is drained and
    /// the connection survives.
    #[test]
    fn expect_continue_follows_go() {
        let server = start_server();
        let addr = server.addr;

        let response = raw_exchange(
            addr,
            &[b"POST /hls/a.mp4/master.m3u8 HTTP/1.1\r\nHost: x\r\nExpect: 100-continue\r\nContent-Length: 5\r\n\r\n"],
        )
        .expect("raw exchange");
        assert!(
            !response.starts_with(b"HTTP/1.1 100"),
            "no interim response: {:?}",
            String::from_utf8_lossy(&response)
        );
        let ((status, headers, body), rest) = take_response(&response);
        assert_eq!(
            (status, body.as_slice()),
            (405, &b"method not allowed\n"[..])
        );
        assert_eq!(header(&headers, "connection"), Some("close"));
        assert!(rest.is_empty());

        // HTTP/1.0: net/http's `expectsContinue` body wrapper needs 1.1, so
        // the body is drained and keep-alive works.
        let response = raw_exchange_paced(
            addr,
            &[
                (
                    Duration::ZERO,
                    b"POST /hls/a.mp4/master.m3u8 HTTP/1.0\r\nConnection: keep-alive\r\nExpect: 100-continue\r\nContent-Length: 5\r\n\r\n",
                ),
                (Duration::from_millis(200), b"hello"),
                (
                    Duration::ZERO,
                    b"GET /hls/a.mp4/master.m3u8 HTTP/1.0\r\nConnection: close\r\n\r\n",
                ),
            ],
        )
        .expect("paced exchange");
        let ((first_status, _headers, _first_body), rest) = take_response(&response);
        assert_eq!(first_status, 405);
        let ((second_status, _headers, second_body), rest) = take_response(&rest);
        assert_eq!(
            (second_status, second_body.as_slice()),
            (404, &b"failed to open \"a.mp4\"\n"[..])
        );
        assert!(rest.is_empty());
    }

    /// `globalOptionsHandler` reads at most 4 KiB of an `OPTIONS *` body and
    /// closes above that; `Expect: 100-continue` still gets its interim 100
    /// when the handler reads.
    #[test]
    fn options_star_body_bound_follows_go() {
        let server = start_server();
        let addr = server.addr;

        for (length, expect_close) in [(0usize, false), (4096, false), (4097, true), (20000, true)]
        {
            let mut request =
                format!("OPTIONS * HTTP/1.1\r\nHost: x\r\nContent-Length: {length}\r\n\r\n")
                    .into_bytes();
            request.extend(std::iter::repeat_n(b'x', length));
            let response = raw_exchange(
                addr,
                &[
                    &request,
                    b"GET /hls/a.mp4/master.m3u8 HTTP/1.1\r\nHost: x\r\nConnection: close\r\n\r\n",
                ],
            )
            .expect("raw exchange");
            let ((status, headers, body), rest) = take_response(&response);
            assert_eq!((status, body.as_slice()), (200, &b""[..]), "{length}");
            assert_eq!(header(&headers, "content-length"), Some("0"), "{length}");
            assert_eq!(
                header(&headers, "connection"),
                if expect_close { Some("close") } else { None },
                "{length}"
            );
            if expect_close {
                assert!(rest.is_empty(), "no second response for {length}");
            } else {
                let ((second_status, _headers, second_body), rest) = take_response(&rest);
                assert_eq!(
                    (second_status, second_body.as_slice()),
                    (404, &b"failed to open \"a.mp4\"\n"[..]),
                    "{length}"
                );
                assert!(rest.is_empty(), "{length}");
            }
        }

        // Chunked bodies use the same 4 KiB handler bound.
        let response = raw_exchange(
            addr,
            &[
                b"OPTIONS * HTTP/1.1\r\nHost: x\r\nTransfer-Encoding: chunked\r\n\r\n2000\r\n",
                &[b'x'; 8192],
                b"\r\n0\r\n\r\nGET /hls/a.mp4/master.m3u8 HTTP/1.1\r\nHost: x\r\nConnection: close\r\n\r\n",
            ],
        )
        .expect("raw exchange");
        let ((status, headers, body), rest) = take_response(&response);
        assert_eq!((status, body.as_slice()), (200, &b""[..]));
        assert_eq!(header(&headers, "connection"), Some("close"));
        assert!(rest.is_empty());

        // A small chunked body keeps the connection.
        let response = raw_exchange(
            addr,
            &[
                b"OPTIONS * HTTP/1.1\r\nHost: x\r\nTransfer-Encoding: chunked\r\n\r\n5\r\nhello\r\n0\r\n\r\n",
                b"GET /hls/a.mp4/master.m3u8 HTTP/1.1\r\nHost: x\r\nConnection: close\r\n\r\n",
            ],
        )
        .expect("raw exchange");
        let ((status, _headers, body), rest) = take_response(&response);
        assert_eq!((status, body.as_slice()), (200, &b""[..]));
        let ((second_status, _headers, second_body), rest) = take_response(&rest);
        assert_eq!(
            (second_status, second_body.as_slice()),
            (404, &b"failed to open \"a.mp4\"\n"[..])
        );
        assert!(rest.is_empty());

        // Expect: 100-continue on OPTIONS *: the handler's read sends the
        // interim 100 (net/http wraps the body), then the 200 keeps alive.
        let response = raw_exchange_paced(
            addr,
            &[
                (
                    Duration::ZERO,
                    b"OPTIONS * HTTP/1.1\r\nHost: x\r\nExpect: 100-continue\r\nContent-Length: 5\r\n\r\n",
                ),
                (Duration::from_millis(200), b"hello"),
                (
                    Duration::ZERO,
                    b"GET /hls/a.mp4/master.m3u8 HTTP/1.1\r\nHost: x\r\nConnection: close\r\n\r\n",
                ),
            ],
        )
        .expect("paced exchange");
        assert!(
            response.starts_with(b"HTTP/1.1 100 Continue\r\n\r\n"),
            "expected the interim response: {:?}",
            String::from_utf8_lossy(&response[..80.min(response.len())])
        );
        let ((status, headers, body), rest) = take_response(&response);
        assert_eq!((status, body.as_slice()), (100, &b""[..]));
        assert_eq!(header(&headers, "content-length"), None);
        let ((status, headers, body), rest) = take_response(&rest);
        assert_eq!((status, body.as_slice()), (200, &b""[..]));
        assert_eq!(header(&headers, "connection"), None);
        let ((third_status, _headers, third_body), rest) = take_response(&rest);
        assert_eq!(
            (third_status, third_body.as_slice()),
            (404, &b"failed to open \"a.mp4\"\n"[..])
        );
        assert!(rest.is_empty());
    }

    /// A read boundary anywhere in a pipelined pair keeps both requests in
    /// order, including the transport's target rewrite.
    #[test]
    fn byte_split_pipelines_keep_request_order() {
        let server = start_server();
        let addr = server.addr;
        let request = b"GET /hls/a.mp4/master#one HTTP/1.1\r\nHost: x\r\n\r\nGET scheme:/hls/b.mp4/master.m3u8 HTTP/1.1\r\nHost: x\r\nConnection: close\r\n\r\n";
        let response = raw_exchange_split(addr, request).expect("split exchange");
        let ((first_status, _headers, first_body), rest) = take_response(&response);
        assert_eq!(
            (first_status, first_body.as_slice()),
            (400, &b"unidentified request \"master#one\"\n"[..])
        );
        let ((second_status, _headers, second_body), rest) = take_response(&rest);
        assert_eq!(
            (second_status, second_body.as_slice()),
            (404, &b"failed to open \"b.mp4\"\n"[..])
        );
        assert!(rest.is_empty());
    }

    /// A FIN in the middle of a head is Go's 400, before any handler runs; a
    /// FIN between requests is a silent close.
    #[test]
    fn truncated_heads_get_go_bad_request() {
        let server = start_server();
        let addr = server.addr;
        for partial in [
            &b"GET /hls/a.mp4/master.m3u8 HTTP/1.1\r\nHost: x"[..],
            &b"GET /hls/a.mp4/master.m3u8"[..],
            &b"GET /hls/a.mp4/master.m3u8 HTTP/1.1\r\n"[..],
        ] {
            let response = raw_exchange_half_close(addr, partial).expect("half-close exchange");
            let ((status, headers, body), rest) = take_response(&response);
            assert_eq!((status, body.as_slice()), (400, &b"400 Bad Request"[..]));
            assert_eq!(header(&headers, "connection"), Some("close"));
            assert!(rest.is_empty());
        }

        // The first request is served; the truncated second gets the 400.
        let response = raw_exchange_half_close(
            addr,
            b"GET /hls/a.mp4/master.m3u8 HTTP/1.1\r\nHost: x\r\n\r\nGET /hls/a.mp4/ma",
        )
        .expect("half-close exchange");
        let ((first_status, _headers, first_body), rest) = take_response(&response);
        assert_eq!(
            (first_status, first_body.as_slice()),
            (404, &b"failed to open \"a.mp4\"\n"[..])
        );
        let ((second_status, _headers, second_body), rest) = take_response(&rest);
        assert_eq!(
            (second_status, second_body.as_slice()),
            (400, &b"400 Bad Request"[..])
        );
        assert!(rest.is_empty());
    }

    // -----------------------------------------------------------------------
    // CLI flag rendering and parsing (Go's `flag` package).
    // -----------------------------------------------------------------------

    fn args(values: &[&str]) -> Vec<String> {
        values.iter().map(|value| value.to_string()).collect()
    }

    /// The shape `-h` prints: Go's `PrintDefaults` order, type names, the
    /// backquoted `auth-token` name and only non-zero defaults. The
    /// integration test compares this with a live Go binary; this pin does not
    /// need a toolchain.
    #[test]
    fn usage_is_go_flag_defaults() {
        let text = usage("vod");
        assert!(text.starts_with("Usage of vod:\n"), "{text}");
        let names: Vec<&str> = text
            .lines()
            .filter_map(|line| line.strip_prefix("  -"))
            .map(|line| line.split([' ', '\t']).next().unwrap())
            .collect();
        let expected: Vec<&str> = FLAGS.iter().map(|flag| flag.name).collect();
        assert_eq!(names, expected, "PrintDefaults visits flags by name");
        for line in [
            "  -auth-token Authorization: Bearer <token>\n    \ttest/dev only: when set, every request must carry Authorization: Bearer <token> (401 without, 403 for a wrong token)\n",
            "  -cache-validate\n    \tdeprecated: accepted and ignored; cache validation is always on (see -revalidate)\n",
            "  -close-timeout duration\n    \thow long shutdown waits for in-flight requests before force-closing their files (default 30s)\n",
            "  -revalidate duration\n    \tre-check a cached file's File.Version after this interval; negative = every request (default 2s)\n",
            "  -root string\n    \tcontent root serving the source files (default \"tests/corpus/files\")\n",
            "  -segment-duration uint\n    \tsegment duration in milliseconds (vod_segment_duration) (default 4000)\n",
            "  -log-level string\n    \tminimum level of vod's own log: debug, info, warn or error (debug logs every request) (default \"info\")\n",
        ] {
            assert!(text.contains(line), "usage lacks {line:?}:\n{text}");
        }
        assert!(
            !text.contains("hwtest"),
            "Go's flag usage lists flags only, not the subcommand"
        );
    }

    /// Go's flag errors: the message text, the exit path (`Help` is 0, every
    /// `Error` is 2) and the forms accepted.
    #[test]
    fn flag_errors_are_go_flag_messages() {
        for help in [&["-h"][..], &["-help"][..], &["--help"][..]] {
            assert!(
                matches!(parse_args(&args(help)), Err(ParseOutcome::Help)),
                "{help:?}"
            );
        }
        for (input, want) in [
            (vec!["-bogus"], "flag provided but not defined: -bogus"),
            (vec!["--bogus"], "flag provided but not defined: -bogus"),
            (vec!["-root"], "flag needs an argument: -root"),
            (
                vec!["-segment-duration", "nope"],
                "invalid value \"nope\" for flag -segment-duration: parse error",
            ),
            (
                vec!["-revalidate", "nope"],
                "invalid value \"nope\" for flag -revalidate: parse error",
            ),
            (
                vec!["-revalidate", "5"],
                "invalid value \"5\" for flag -revalidate: parse error",
            ),
            (
                vec!["-revalidate", "5x"],
                "invalid value \"5x\" for flag -revalidate: parse error",
            ),
            (
                vec!["-cache-validate=maybe"],
                "invalid value \"maybe\" for flag -cache-validate: parse error",
            ),
        ] {
            match parse_args(&args(&input)) {
                Err(ParseOutcome::Error(got)) => assert_eq!(got, want, "{input:?}"),
                _ => panic!("{input:?} did not fail"),
            }
        }
        assert!(
            parse_args(&args(&["-root=one", "two", "-bogus"])).is_ok(),
            "flag parsing stops at the first non-flag argument, as Go's does"
        );
    }

    #[test]
    fn flags_parse_go_forms() {
        let parsed = parse_args(&args(&[
            "-root=/tmp/x",
            "--listen",
            "127.0.0.1:1",
            "-segment-duration",
            "0x10",
            "-cache-validate=false",
            "-transcode-max",
            "010",
            "--",
            "-bogus",
        ]))
        .unwrap_or_else(|error| panic!("valid flags: {error:?}"));
        assert_eq!(parsed.root, "/tmp/x");
        assert_eq!(parsed.listen, "127.0.0.1:1");
        assert_eq!(parsed.segment_duration, 16);
        assert!(!parsed.cache_validate);
        assert_eq!(parsed.transcode.max_concurrent, 8);
    }

    #[test]
    fn base_zero_integers_match_flag() {
        assert_eq!(parse_go_uint("0x10"), Ok(16));
        assert_eq!(parse_go_uint("010"), Ok(8));
        assert_eq!(parse_go_uint("0b101"), Ok(5));
        assert_eq!(parse_go_uint("-1"), Err("parse error"));
        assert_eq!(
            parse_go_uint("18446744073709551616"),
            Err("value out of range")
        );
        assert_eq!(parse_go_int("-9223372036854775808"), Ok(i64::MIN));
        assert_eq!(
            parse_go_int("9223372036854775808"),
            Err("value out of range")
        );
        assert_eq!(parse_go_int("0o17"), Ok(15));
    }

    #[test]
    fn durations_match_go_parse_duration() {
        for (input, want, negative) in [
            ("50ms", Duration::from_millis(50), false),
            ("-1s", Duration::from_secs(1), true),
            ("1h30m", Duration::from_secs(5400), false),
            ("0", Duration::ZERO, false),
            (".5s", Duration::from_millis(500), false),
        ] {
            assert_eq!(parse_duration(input), Ok((negative, want)), "{input:?}");
        }
        for (input, want) in [
            ("", "time: invalid duration \"\""),
            ("nope", "time: invalid duration \"nope\""),
            ("5", "time: missing unit in duration \"5\""),
            ("5x", "time: unknown unit \"x\" in duration \"5x\""),
            (".", "time: invalid duration \".\""),
        ] {
            assert_eq!(parse_duration(input), Err(want.to_string()), "{input:?}");
        }
    }

    /// Go's `closeIdleConns` grace: a `StateNew` connection waits five seconds,
    /// a connection that served a request is idle at once, and a request that
    /// starts during the wait ends it. The parameter is the bounded seam.
    #[tokio::test]
    async fn new_connection_grace_is_go_state_new() {
        let never = std::sync::atomic::AtomicBool::new(false);
        let started = std::time::Instant::now();
        wait_for_new_connection_grace(
            tokio::time::Instant::now(),
            &never,
            Duration::from_millis(60),
        )
        .await;
        let waited = started.elapsed();
        assert!(waited >= Duration::from_millis(60), "{waited:?}");
        assert!(waited < Duration::from_secs(2), "{waited:?}");

        never.store(true, Ordering::SeqCst);
        let started = std::time::Instant::now();
        wait_for_new_connection_grace(tokio::time::Instant::now(), &never, Duration::from_secs(30))
            .await;
        assert!(started.elapsed() < Duration::from_secs(1));

        // A request that arrives during the grace releases the wait at once.
        let served = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let set = served.clone();
        let task = tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(20)).await;
            set.store(true, Ordering::SeqCst);
        });
        let started = std::time::Instant::now();
        wait_for_new_connection_grace(
            tokio::time::Instant::now(),
            &served,
            Duration::from_secs(30),
        )
        .await;
        task.await.unwrap();
        assert!(started.elapsed() < Duration::from_secs(2));
    }

    /// Go's `Shutdown` wait: every connection, then the deadline. The
    /// parameter is the deterministic seam; the binary passes the fixed 10 s.
    #[tokio::test]
    async fn connection_drain_is_bounded_and_woken_by_the_last_close() {
        let connections = Arc::new(Connections::default());
        connections.add();
        let started = std::time::Instant::now();
        assert!(!connections.drain(Duration::from_millis(40)).await);
        let waited = started.elapsed();
        assert!(waited >= Duration::from_millis(40), "{waited:?}");
        assert!(waited < Duration::from_secs(2), "{waited:?}");
        connections.remove();
        assert!(connections.drain(Duration::from_millis(50)).await);

        // A connection that ends while the wait is running wakes it at once,
        // not at the deadline.
        let connections = Arc::new(Connections::default());
        connections.add();
        let release = connections.clone();
        let waiter = tokio::spawn(async move { connections.drain(Duration::from_secs(30)).await });
        tokio::time::sleep(Duration::from_millis(20)).await;
        release.remove();
        let started = std::time::Instant::now();
        assert!(waiter.await.unwrap());
        assert!(started.elapsed() < Duration::from_secs(2));
    }
}
