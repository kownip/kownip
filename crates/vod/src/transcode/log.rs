//! A small level-plus-message logger shared by the engine and the transcode
//! stack.
//!
//! [`Logger::default`] writes lines at Info and above to stderr, as
//! `time=<RFC3339 millis in the local zone> level=INFO msg="…" key=value …`.
//! [`Logger::text`] takes another threshold, and [`Logger::discard`] drops
//! every line.
//!
//! An embedder gives its own sink to [`Logger::new`]. It receives every line:
//! the level name (`DEBUG`, `INFO`, `WARN`) and one string with the message
//! and, after one space, the attributes.
//!
//! The attribute helpers ([`attr`], [`attr_bytes`], [`attr_int`],
//! [`attr_bool`], [`attr_duration`]) quote a value only when it needs it.
use std::ffi::OsStr;
use std::os::unix::ffi::OsStrExt;
use std::sync::Arc;
use std::time::Duration;

/// The threshold of [`Logger::text`]: a record below it is dropped.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Level {
    Debug,
    Info,
    Warn,
    Error,
}

impl Level {
    /// The level name as a sink sees it (`DEBUG`, `INFO`, `WARN`, `ERROR`).
    pub fn name(self) -> &'static str {
        match self {
            Level::Debug => "DEBUG",
            Level::Info => "INFO",
            Level::Warn => "WARN",
            Level::Error => "ERROR",
        }
    }

    /// Whether a record at `level` reaches a handler with this threshold.
    fn allows(self, level: &str) -> bool {
        match level {
            "DEBUG" => self <= Level::Debug,
            "WARN" => self <= Level::Warn,
            "ERROR" => self <= Level::Error,
            _ => self <= Level::Info,
        }
    }
}

#[derive(Clone)]
enum Sink {
    /// Lines at `level` and above on stderr.
    Text { level: Level },
    /// An embedder's handler: every level, message and attributes as one pair.
    Custom(Arc<dyn Fn(&str, &str) + Send + Sync>),
    /// `io.Discard`.
    Discard,
}

#[derive(Clone)]
pub struct Logger {
    sink: Sink,
}

impl Default for Logger {
    /// Info and above on stderr.
    fn default() -> Logger {
        Logger::text(Level::Info)
    }
}

impl std::fmt::Debug for Logger {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self.sink {
            Sink::Text { .. } => f.write_str("Logger::default"),
            Sink::Discard => f.write_str("Logger::discard"),
            Sink::Custom(_) => f.write_str("Logger::custom"),
        }
    }
}

impl Logger {
    /// An embedder's handler. It sees every level and one string: the message,
    /// then a space and the attributes when there are any.
    pub fn new(sink: Arc<dyn Fn(&str, &str) + Send + Sync>) -> Logger {
        Logger {
            sink: Sink::Custom(sink),
        }
    }
    /// One line on stderr per record at or above `level`.
    pub fn text(level: Level) -> Logger {
        Logger {
            sink: Sink::Text { level },
        }
    }
    /// A logger that drops every line.
    pub fn discard() -> Logger {
        Logger {
            sink: Sink::Discard,
        }
    }
    fn emit(&self, level: &str, message: &str, attrs: &str) {
        match &self.sink {
            Sink::Discard => {}
            Sink::Custom(sink) => {
                if attrs.is_empty() {
                    sink(level, message);
                } else {
                    sink(level, &format!("{message} {attrs}"));
                }
            }
            Sink::Text { level: threshold } => {
                if !threshold.allows(level) {
                    return;
                }
                let now = crate::gotime::Time::now();
                let offset = crate::localtime::offset_seconds(now.unix());
                eprintln!("{}", text_line_at(level, message, attrs, &now, offset));
            }
        }
    }
    pub fn debug(&self, message: &str, attrs: &str) {
        self.emit("DEBUG", message, attrs);
    }
    pub fn info(&self, message: &str, attrs: &str) {
        self.emit("INFO", message, attrs);
    }
    pub fn warn(&self, message: &str, attrs: &str) {
        self.emit("WARN", message, attrs);
    }
    pub fn error(&self, message: &str, attrs: &str) {
        self.emit("ERROR", message, attrs);
    }
}

/// One line of the default handler. The callers' [`attr`] helpers already
/// formatted the attributes. `offset_secs` is the local zone offset at `now`.
pub(crate) fn text_line_at(
    level: &str,
    message: &str,
    attrs: &str,
    now: &crate::gotime::Time,
    offset_secs: i32,
) -> String {
    let mut line = format!(
        "time={} level={} msg={}",
        format_time(now, offset_secs),
        level,
        text_value(message.as_bytes())
    );
    if !attrs.is_empty() {
        line.push(' ');
        line.push_str(attrs);
    }
    line
}

/// RFC3339 with millisecond precision, in the process's local zone. A zero
/// offset prints `Z`.
fn format_time(t: &crate::gotime::Time, offset_secs: i32) -> String {
    format_rfc3339_millis(t.unix(), t.nanosecond(), offset_secs)
}

/// The pieces of `format_time` that do not need a clock, exposed for tests.
fn format_rfc3339_millis(unix_secs: i64, nanos: i32, offset_secs: i32) -> String {
    let (year, month, day, hour, minute, second) =
        crate::localtime::civil_time(unix_secs, offset_secs);
    let millis = nanos / 1_000_000;
    let zone = if offset_secs == 0 {
        "Z".to_string()
    } else {
        let sign = if offset_secs < 0 { '-' } else { '+' };
        let abs = offset_secs.unsigned_abs();
        format!("{sign}{:02}:{:02}", abs / 3600, abs % 3600 / 60)
    };
    format!("{year:04}-{month:02}-{day:02}T{hour:02}:{minute:02}:{second:02}.{millis:03}{zone}")
}

/// The value of a `key=value` pair, in quotes and escaped unless it is one word
/// that needs no escape.
pub fn text_value(value: &[u8]) -> String {
    let quoted = format!("{:?}", OsStr::from_bytes(value));
    let inner = &quoted[1..quoted.len() - 1];
    if inner.is_empty() || inner.as_bytes() != value || inner.contains([' ', '=']) {
        quoted
    } else {
        inner.to_owned()
    }
}

/// One `key=value` attribute with a string value.
pub fn attr(key: &str, value: &str) -> String {
    attr_bytes(key, value.as_bytes())
}

/// One `key=value` attribute with an arbitrary byte string (a non-UTF-8 source
/// ID is a real value on Unix).
pub fn attr_bytes(key: &str, value: &[u8]) -> String {
    format!("{key}={}", text_value(value))
}

/// One `key=value` attribute with an integer value (never quoted).
pub fn attr_int(key: &str, value: i64) -> String {
    format!("{key}={value}")
}

/// One `key=value` attribute with a boolean value (never quoted).
pub fn attr_bool(key: &str, value: bool) -> String {
    format!("{key}={value}")
}

/// One `key=value` attribute with a duration, for example `duration=1.234ms`.
pub fn attr_duration(key: &str, value: Duration) -> String {
    format!("{key}={value:?}")
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    // The local zone comes from the process, so the tests pin the formatter
    // with an explicit offset.
    use super::{format_rfc3339_millis, text_line_at, text_value, Level};

    #[test]
    fn default_logger_is_info_and_above_on_stderr() {
        let now = crate::gotime::Time::from_unix(1_700_000_000, 123_456_789);
        assert!(!Level::Info.allows("DEBUG"));
        assert!(Level::Info.allows("INFO"));
        assert!(Level::Info.allows("WARN"));
        assert!(Level::Info.allows("ERROR"));
        assert_eq!(
            text_line_at("INFO", "transcode enabled", "", &now, 0),
            format!(
                "time={} level=INFO msg=\"transcode enabled\"",
                super::format_time(&now, 0)
            )
        );
        assert_eq!(
            text_line_at(
                "WARN",
                "vod: subtitle track dropped",
                "track=7 reason=\"over the cue cap\" limit=20000",
                &now,
                0
            ),
            format!(
                "time={} level=WARN msg=\"vod: subtitle track dropped\" track=7 reason=\"over the cue cap\" limit=20000",
                super::format_time(&now, 0)
            )
        );
    }

    #[test]
    fn log_level_thresholds_match_go() {
        let cases = [
            (Level::Debug, [true, true, true, true]),
            (Level::Info, [false, true, true, true]),
            (Level::Warn, [false, false, true, true]),
            (Level::Error, [false, false, false, true]),
        ];
        for (level, want) in cases {
            for (name, want) in ["DEBUG", "INFO", "WARN", "ERROR"].iter().zip(want) {
                assert_eq!(level.allows(name), want, "{level:?} allows {name}");
            }
        }
    }

    #[test]
    fn the_default_time_uses_the_process_zone() {
        // `Logger::text` formats `Time::now()` with the local offset; this
        // pins that it does not silently print UTC (`Z`) on a host that is not
        // in UTC. /etc/localtime is a real zone file in any normal container
        // or workstation, so the offset need not be zero.
        let now = crate::gotime::Time::now();
        let offset = crate::localtime::offset_seconds(now.unix());
        let line = text_line_at("INFO", "zone", "", &now, offset);
        let want_suffix = if offset == 0 {
            "Z".to_string()
        } else {
            let sign = if offset < 0 { '-' } else { '+' };
            let abs = offset.unsigned_abs();
            format!("{sign}{:02}:{:02}", abs / 3600, abs % 3600 / 60)
        };
        assert!(
            line.contains(&want_suffix),
            "line = {line}, want offset {want_suffix}"
        );
    }

    #[test]
    fn default_time_is_rfc3339_with_milliseconds() {
        assert_eq!(format_rfc3339_millis(0, 0, 0), "1970-01-01T00:00:00.000Z");
        // Milliseconds are truncated, never rounded.
        assert_eq!(
            format_rfc3339_millis(0, 123_456_789, 0),
            "1970-01-01T00:00:00.123Z"
        );
        assert_eq!(
            format_rfc3339_millis(0, 999_999_999, 0),
            "1970-01-01T00:00:00.999Z"
        );
        // A day boundary and a leap day.
        assert_eq!(
            format_rfc3339_millis(1_700_000_000, 0, 0),
            "2023-11-14T22:13:20.000Z"
        );
        assert_eq!(
            format_rfc3339_millis(1_709_164_800, 0, 0),
            "2024-02-29T00:00:00.000Z"
        );
        assert_eq!(format_rfc3339_millis(-1, 0, 0), "1969-12-31T23:59:59.000Z");
        // A negative half-hour zone and a day rollover.
        assert_eq!(
            format_rfc3339_millis(1_700_000_000, 123_456_789, 7200),
            "2023-11-15T00:13:20.123+02:00"
        );
        assert_eq!(
            format_rfc3339_millis(1_700_000_000, 0, -19_800),
            "2023-11-14T16:43:20.000-05:30"
        );
        assert_eq!(
            format_rfc3339_millis(0, 0, 3600),
            "1970-01-01T01:00:00.000+01:00"
        );
        // The round trip itself lives in `localtime`; this pins a few calendar
        // answers.
        for (unix, offset, want) in [
            (0, 0, (1970, 1, 1, 0, 0, 0)),
            (1_709_164_800, 0, (2024, 2, 29, 0, 0, 0)),
            (1_700_000_000, 7200, (2023, 11, 15, 0, 13, 20)),
        ] {
            assert_eq!(crate::localtime::civil_time(unix, offset), want);
        }
    }

    #[test]
    fn values_are_escaped_and_quoted_when_needed() {
        for plain in ["abc", "a.b-c_d", "héllo", "it's"] {
            assert_eq!(text_value(plain.as_bytes()), plain);
        }
        for (value, want) in [
            (&b""[..], r#""""#),
            (b"a b", r#""a b""#),
            (b"a=b", r#""a=b""#),
            (b"a\"b", r#""a\"b""#),
            (b"a\\b", r#""a\\b""#),
            (b"a\r\nb\tc", r#""a\r\nb\tc""#),
            (b"\x1b[31m\0\x7f", r#""\u{1b}[31m\0\u{7f}""#),
            (b"caf\xff", r#""caf\xFF""#),
            (
                "a\u{85}\u{a0}\u{2028}b".as_bytes(),
                r#""a\u{85}\u{a0}\u{2028}b""#,
            ),
        ] {
            assert_eq!(text_value(value), want);
        }
    }

    #[test]
    fn attributes_match_slog_text_pairs() {
        assert_eq!(
            super::attr("reason", "over the cue cap"),
            "reason=\"over the cue cap\""
        );
        assert_eq!(super::attr("kind", "segment"), "kind=segment");
        assert_eq!(super::attr_int("status", 404), "status=404");
        assert_eq!(super::attr_int("bytes", -1), "bytes=-1");
        assert_eq!(super::attr_bool("range", true), "range=true");
        assert_eq!(
            super::attr_duration("duration", std::time::Duration::from_micros(1234)),
            "duration=1.234ms"
        );
        assert_eq!(
            super::attr_duration("duration", std::time::Duration::from_secs(0)),
            "duration=0ns"
        );
        assert_eq!(
            super::attr_duration("duration", std::time::Duration::from_millis(1500)),
            "duration=1.5s"
        );
        assert_eq!(super::attr_bytes("id", b"caf\xff"), "id=\"caf\\xFF\"");
    }

    #[test]
    fn explicit_sinks_see_every_level() {
        let seen = Arc::new(std::sync::Mutex::new(Vec::new()));
        let sink = seen.clone();
        let logger = super::Logger::new(Arc::new(move |level: &str, message: &str| {
            sink.lock().unwrap().push(format!("{level} {message}"));
        }));
        logger.debug("d", "");
        logger.info("i", "k=v");
        logger.warn("w", "");
        assert_eq!(
            *seen.lock().unwrap(),
            vec!["DEBUG d", "INFO i k=v", "WARN w"]
        );
        let silent = super::Logger::discard();
        silent.info("dropped", "");
    }

    /// One default-handler line for a fully populated request record, with the
    /// time and zone the recorded Go line pins.
    fn go_comparison_line() -> String {
        let attrs = format!(
            "{} {} {} {} {} {} {} {} {}",
            super::attr("method", "GET"),
            super::attr_bytes("id", b"a.mp4"),
            super::attr("kind", "segment"),
            super::attr_int("status", 206),
            super::attr_int("bytes", 1234),
            super::attr_duration("duration", std::time::Duration::from_micros(1500)),
            super::attr_int("segment", 1),
            super::attr_bool("range", true),
            super::attr("err", "write tcp: broken pipe")
        );
        text_line_at(
            "INFO",
            "vod: request",
            &attrs,
            &crate::gotime::Time::from_unix(1_700_000_000, 123_456_789),
            7200,
        )
    }

    /// The port's line is byte-identical to Go's `slog.TextHandler` for the
    /// same record: same local offset, same millisecond truncation, same
    /// quoting, same attribute order. The expected text was recorded from Go
    /// (git tag `go-final`).
    #[test]
    fn text_line_matches_go_slog() {
        let want = "time=2023-11-15T00:13:20.123+02:00 level=INFO msg=\"vod: request\" method=GET id=a.mp4 kind=segment status=206 bytes=1234 duration=1.5ms segment=1 range=true err=\"write tcp: broken pipe\"";
        assert_eq!(go_comparison_line(), want);
    }
}
