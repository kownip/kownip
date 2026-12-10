//! A port of Go's `time.Duration`: a signed count of nanoseconds that parses
//! the Go duration syntax (`1h30m`, `-5ms`, `1.5h`) and formats itself the way
//! `time.Duration.String` does (`1h30m0s`, `1.5s`, `1µs`).
//!
//! Config values, job ages and the settings registry take Go duration syntax in
//! the environment and store the canonical Go text form, so moss needs the
//! exact parser and formatter rather than `humantime`.

use std::fmt;
use std::time::Duration as StdDuration;

use thiserror::Error;

/// One nanosecond, the base unit.
pub const NANOSECOND: Duration = Duration(1);
/// One microsecond.
pub const MICROSECOND: Duration = Duration(1_000);
/// One millisecond.
pub const MILLISECOND: Duration = Duration(1_000_000);
/// One second.
pub const SECOND: Duration = Duration(1_000_000_000);
/// One minute.
pub const MINUTE: Duration = Duration(60 * 1_000_000_000);
/// One hour.
pub const HOUR: Duration = Duration(60 * MINUTE.0);
/// A day.
pub const DAY: Duration = Duration(24 * HOUR.0);

/// A signed span of nanoseconds, as Go's `time.Duration`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Duration(pub i64);

/// Why a duration string could not be parsed. The messages match Go's.
#[derive(Debug, Error, PartialEq, Eq)]
pub enum ParseDurationError {
    /// The input is not a sequence of `number unit` terms.
    #[error("time: invalid duration {0:?}")]
    Invalid(String),
    /// A term has no unit.
    #[error("time: missing unit in duration {0:?}")]
    MissingUnit(String),
    /// A term has a unit Go does not know.
    #[error("time: unknown unit {0:?} in duration {1:?}")]
    UnknownUnit(String, String),
}

impl Duration {
    /// Zero.
    pub const ZERO: Duration = Duration(0);

    /// The duration in nanoseconds.
    pub const fn nanos(self) -> i64 {
        self.0
    }

    /// The duration in whole seconds, truncated toward zero like Go's
    /// `d / time.Second`.
    pub const fn seconds(self) -> i64 {
        self.0 / SECOND.0
    }

    /// The duration as floating-point seconds.
    pub fn seconds_f64(self) -> f64 {
        self.0 as f64 / SECOND.0 as f64
    }

    /// The duration as a standard library duration. Negative durations cannot
    /// be represented and clamp to zero.
    pub fn std(self) -> StdDuration {
        StdDuration::from_nanos(u64::try_from(self.0).unwrap_or(0))
    }

    /// A standard library duration as a Go duration.
    pub fn from_std(d: StdDuration) -> Duration {
        Duration(i64::try_from(d.as_nanos()).unwrap_or(i64::MAX))
    }

    /// Parses Go duration syntax: `[-+]?([0-9]*(\.[0-9]*)?[a-z]+)+`, with the
    /// units `ns`, `us`, `µs`, `μs`, `ms`, `s`, `m` and `h`.
    pub fn parse(s: &str) -> Result<Duration, ParseDurationError> {
        let orig = s;
        let mut rest = s;
        let mut d: u64 = 0;
        let mut neg = false;

        if let Some(first) = rest.as_bytes().first() {
            match first {
                b'-' | b'+' => {
                    neg = *first == b'-';
                    rest = &rest[1..];
                }
                _ => {}
            }
        }
        if rest == "0" {
            return Ok(Duration::ZERO);
        }
        if rest.is_empty() {
            return Err(ParseDurationError::Invalid(orig.to_string()));
        }

        while !rest.is_empty() {
            let mut v: u64;
            let mut f: u64 = 0;
            let mut scale: f64 = 1.0;

            let bytes = rest.as_bytes();
            if !(bytes[0] == b'.' || bytes[0].is_ascii_digit()) {
                return Err(ParseDurationError::Invalid(orig.to_string()));
            }
            let pre_len = rest.len();
            let (parsed, next) =
                leading_int(rest).ok_or_else(|| ParseDurationError::Invalid(orig.to_string()))?;
            v = parsed;
            rest = next;
            let pre = pre_len != rest.len();

            let mut post = false;
            if rest.starts_with('.') {
                rest = &rest[1..];
                let post_len = rest.len();
                let (pf, ps, next) = leading_fraction(rest);
                f = pf;
                scale = ps;
                rest = next;
                post = post_len != rest.len();
            }
            if !pre && !post {
                return Err(ParseDurationError::Invalid(orig.to_string()));
            }

            let mut i = 0;
            for (idx, b) in rest.bytes().enumerate() {
                if b == b'.' || b.is_ascii_digit() {
                    i = idx;
                    break;
                }
                i = idx + 1;
            }
            if i == 0 {
                return Err(ParseDurationError::MissingUnit(orig.to_string()));
            }
            let unit_name = &rest[..i];
            rest = &rest[i..];
            let unit = unit_map(unit_name).ok_or_else(|| {
                ParseDurationError::UnknownUnit(unit_name.to_string(), orig.to_string())
            })?;

            if v > (1u64 << 63) / unit {
                return Err(ParseDurationError::Invalid(orig.to_string()));
            }
            v *= unit;
            if f > 0 {
                // float64 is needed to be nanosecond accurate for fractions of
                // hours. v >= 0 && (f*unit/scale) <= 3.6e+12 (ns/h).
                v = v.wrapping_add((f as f64 * (unit as f64 / scale)) as u64);
                if v > 1 << 63 {
                    return Err(ParseDurationError::Invalid(orig.to_string()));
                }
            }
            d = d.wrapping_add(v);
            if d > 1 << 63 {
                return Err(ParseDurationError::Invalid(orig.to_string()));
            }
        }

        if neg {
            return Ok(Duration((d as i64).wrapping_neg()));
        }
        if d > (1 << 63) - 1 {
            return Err(ParseDurationError::Invalid(orig.to_string()));
        }
        Ok(Duration(d as i64))
    }
}

/// The unit table of Go's `time.ParseDuration`.
fn unit_map(unit: &str) -> Option<u64> {
    match unit {
        "ns" => Some(1),
        "us" | "µs" | "μs" => Some(1_000),
        "ms" => Some(1_000_000),
        "s" => Some(1_000_000_000),
        "m" => Some(60 * 1_000_000_000),
        "h" => Some(3600 * 1_000_000_000),
        _ => None,
    }
}

/// Parses a leading run of decimal digits, saturating on overflow the way Go
/// reports an overflow error (`None`).
fn leading_int(s: &str) -> Option<(u64, &str)> {
    let mut x: u64 = 0;
    for (i, b) in s.bytes().enumerate() {
        if !b.is_ascii_digit() {
            return Some((x, &s[i..]));
        }
        if x > ((1 << 63) - 1) / 10 {
            return None;
        }
        let y = x * 10 + u64::from(b - b'0');
        if y > 1 << 63 {
            return None;
        }
        x = y;
    }
    Some((x, ""))
}

/// Parses a leading run of decimal digits as a fraction: the digits and the
/// power of ten they were divided by.
fn leading_fraction(s: &str) -> (u64, f64, &str) {
    let mut x: u64 = 0;
    let mut scale: f64 = 1.0;
    let mut overflow = false;
    let mut end = 0;
    for (i, b) in s.bytes().enumerate() {
        if !b.is_ascii_digit() {
            end = i;
            break;
        }
        end = i + 1;
        if overflow {
            continue;
        }
        if x > ((1 << 63) - 1) / 10 {
            overflow = true;
            continue;
        }
        let y = x * 10 + u64::from(b - b'0');
        if y > 1 << 63 {
            overflow = true;
            continue;
        }
        x = y;
        scale *= 10.0;
    }
    (x, scale, &s[end..])
}

impl fmt::Display for Duration {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let d = self.0;
        let mut out = String::new();
        let mut u = d.unsigned_abs();
        let neg = d < 0;

        if u < SECOND.0 as u64 {
            if u == 0 {
                return f.write_str("0s");
            }
            let (prec, unit) = if u < MICROSECOND.0 as u64 {
                (0, "ns")
            } else if u < MILLISECOND.0 as u64 {
                (3, "µs")
            } else {
                (6, "ms")
            };
            let (frac, rest) = format_frac(u, prec);
            out.push_str(&format!("{}{}", rest, frac));
            out.push_str(unit);
        } else {
            let (frac, rest) = format_frac(u, 9);
            u = rest;
            out.push_str(&format!("{}{}", u % 60, frac));
            out.push('s');
            u /= 60;
            if u > 0 {
                out = format!("{}m{}", u % 60, out);
                u /= 60;
                if u > 0 {
                    out = format!("{}h{}", u, out);
                }
            }
        }
        if neg {
            out.insert(0, '-');
        }
        f.write_str(&out)
    }
}

/// Formats the fractional part of `v` with at most `prec` digits, trimming
/// trailing zeros. Returns `(".digits" | "", v / 10^prec)`.
fn format_frac(mut v: u64, prec: u32) -> (String, u64) {
    let mut digits = String::new();
    let mut print = false;
    for _ in 0..prec {
        let digit = v % 10;
        print = print || digit != 0;
        if print {
            digits.insert(0, char::from(b'0' + digit as u8));
        }
        v /= 10;
    }
    if print {
        (format!(".{digits}"), v)
    } else {
        (String::new(), v)
    }
}

impl From<StdDuration> for Duration {
    fn from(d: StdDuration) -> Self {
        Duration::from_std(d)
    }
}

impl std::ops::Mul<i64> for Duration {
    type Output = Duration;

    fn mul(self, rhs: i64) -> Duration {
        Duration(self.0.saturating_mul(rhs))
    }
}

impl std::ops::Mul<Duration> for i64 {
    type Output = Duration;

    fn mul(self, rhs: Duration) -> Duration {
        Duration(self.saturating_mul(rhs.0))
    }
}

impl std::ops::Add for Duration {
    type Output = Duration;

    fn add(self, rhs: Duration) -> Duration {
        Duration(self.0.saturating_add(rhs.0))
    }
}

impl std::ops::Sub for Duration {
    type Output = Duration;

    fn sub(self, rhs: Duration) -> Duration {
        Duration(self.0.saturating_sub(rhs.0))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_go_durations() {
        for (input, want) in [
            ("0", 0),
            ("1ns", 1),
            ("1us", 1_000),
            ("1µs", 1_000),
            ("1μs", 1_000),
            ("1ms", 1_000_000),
            ("1s", 1_000_000_000),
            ("1m", 60 * 1_000_000_000),
            ("1h", 3600 * 1_000_000_000),
            ("1h30m", 5400 * 1_000_000_000),
            ("-1h", -3600 * 1_000_000_000),
            ("+1.5h", 5400 * 1_000_000_000),
            ("2h45m30.5s", 9_930_500_000_000),
            ("300ms", 300_000_000),
            (".5s", 500_000_000),
            ("1.s", 1_000_000_000),
        ] {
            assert_eq!(Duration::parse(input).unwrap().0, want, "{input}");
        }
    }

    #[test]
    fn rejects_invalid_durations_like_go() {
        // Captured from Go's time.ParseDuration.
        for (input, message) in [
            ("", "time: invalid duration \"\""),
            ("long", "time: invalid duration \"long\""),
            ("1", "time: missing unit in duration \"1\""),
            ("1d", "time: unknown unit \"d\" in duration \"1d\""),
            ("1x", "time: unknown unit \"x\" in duration \"1x\""),
            ("1h30", "time: missing unit in duration \"1h30\""),
            ("-", "time: invalid duration \"-\""),
        ] {
            assert_eq!(
                Duration::parse(input).unwrap_err().to_string(),
                message,
                "{input}"
            );
        }
    }

    #[test]
    fn formats_like_go() {
        for (nanos, want) in [
            (0, "0s"),
            (1, "1ns"),
            (1_000, "1µs"),
            (1_500, "1.5µs"),
            (1_000_000, "1ms"),
            (1_000_000_000, "1s"),
            (1_500_000_000, "1.5s"),
            (60 * 1_000_000_000, "1m0s"),
            (90 * 60 * 1_000_000_000, "1h30m0s"),
            (6 * 3600 * 1_000_000_000, "6h0m0s"),
            (720 * 3600 * 1_000_000_000, "720h0m0s"),
            (3600 * 3600 * 1_000_000_000, "3600h0m0s"),
            (-1_000_000_000, "-1s"),
            (1_000_000_001, "1.000000001s"),
        ] {
            assert_eq!(Duration(nanos).to_string(), want, "{nanos}");
        }
    }

    #[test]
    fn parses_then_formats_canonically() {
        assert_eq!(Duration::parse("90m").unwrap().to_string(), "1h30m0s");
        assert_eq!(Duration::parse("12h").unwrap().to_string(), "12h0m0s");
        assert_eq!(Duration::parse("48h").unwrap().to_string(), "48h0m0s");
        assert_eq!(Duration::parse("2160h").unwrap().to_string(), "2160h0m0s");
    }
}

// --- wall-clock timestamps ---------------------------------------------
//
// moss stores times as epoch milliseconds and Go marshals `time.Time` as
// RFC 3339 with the fraction's trailing zeros trimmed (RFC3339Nano). The port
// keeps the same integer millisecond representation and formats it the same
// way, so response bytes match.

use serde::{Deserialize, Serialize};

/// An instant, as epoch milliseconds since the Unix epoch in UTC. Zero means
/// "not set", which Go models as `time.Time{}`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Deserialize)]
pub struct Timestamp(pub i64);

impl Timestamp {
    /// The not-set value.
    pub const ZERO: Timestamp = Timestamp(0);

    /// The current time.
    pub fn now() -> Timestamp {
        match std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH) {
            Ok(d) => Timestamp(d.as_millis() as i64),
            Err(e) => Timestamp(-(e.duration().as_millis() as i64)),
        }
    }

    /// Whether this is the not-set value.
    pub fn is_zero(self) -> bool {
        self.0 == 0
    }

    /// This instant `d` later. Go's `Add`; the name is kept and the `Add`
    /// trait is not implemented, hence the allow.
    #[allow(clippy::should_implement_trait)]
    pub fn add(self, d: Duration) -> Timestamp {
        Timestamp(self.0.saturating_add(d.0 / MILLISECOND.0))
    }

    /// This instant `d` earlier. Go's `Sub`, kept for the same reason as
    /// [`Timestamp::add`].
    #[allow(clippy::should_implement_trait)]
    pub fn sub(self, d: Duration) -> Timestamp {
        Timestamp(self.0.saturating_sub(d.0 / MILLISECOND.0))
    }

    /// Whether `self` is at most `max_ms` before `now`. A time after `now` (a
    /// clock set back, or a bad row) is not within: it would otherwise stay
    /// young until the clock caught up.
    pub fn within_ms_before(self, now: Timestamp, max_ms: i64) -> bool {
        (0..=max_ms).contains(&now.since_ms(self))
    }

    /// Milliseconds from `self` to `other` (positive when `other` is later),
    /// as a Go duration.
    pub fn since_ms(self, other: Timestamp) -> i64 {
        self.0 - other.0
    }

    /// The time as Go's RFC3339Nano text, in UTC.
    pub fn rfc3339_nano(self) -> String {
        let (y, m, d, h, mi, s, ms) = self.parts();
        let mut out = format!("{y:04}-{m:02}-{d:02}T{h:02}:{mi:02}:{s:02}");
        if ms != 0 {
            let frac = format!("{ms:03}");
            out.push('.');
            out.push_str(frac.trim_end_matches('0'));
        }
        out.push('Z');
        out
    }

    /// The time as Go's RFC3339 text, in UTC: no fractional seconds, as
    /// `time.RFC3339` formats a `time.Time`.
    pub fn rfc3339(self) -> String {
        let (y, m, d, h, mi, s, _) = self.parts();
        format!("{y:04}-{m:02}-{d:02}T{h:02}:{mi:02}:{s:02}Z")
    }

    /// The time as the fixed `"2006-01-02T15:04:05.000Z07:00"` layout: RFC3339
    /// with exactly three fractional digits.
    pub fn rfc3339_millis(self) -> String {
        let (y, m, d, h, mi, s, ms) = self.parts();
        format!("{y:04}-{m:02}-{d:02}T{h:02}:{mi:02}:{s:02}.{ms:03}Z")
    }

    /// Reads RFC 3339 text in UTC (`2026-11-20T10:00:00Z`, with optional
    /// fractional seconds, `Z` or `+00:00`). Other offsets are refused.
    pub fn parse_rfc3339(text: &str) -> Option<Timestamp> {
        let b = text.as_bytes();
        if b.len() < 20 || b[4] != b'-' || b[7] != b'-' || !matches!(b[10], b'T' | b't') {
            return None;
        }
        if b[13] != b':' || b[16] != b':' {
            return None;
        }
        let num = |range: std::ops::Range<usize>| -> Option<i64> {
            let part = text.get(range)?;
            if !part.bytes().all(|c| c.is_ascii_digit()) {
                return None;
            }
            part.parse().ok()
        };
        let (y, m, d) = (num(0..4)?, num(5..7)?, num(8..10)?);
        let (h, mi, s) = (num(11..13)?, num(14..16)?, num(17..19)?);
        if !(1..=12).contains(&m) || !(1..=31).contains(&d) || h > 23 || mi > 59 || s > 60 {
            return None;
        }
        let mut rest = &text[19..];
        let mut ms = 0;
        if let Some(frac) = rest.strip_prefix('.') {
            let digits = frac.bytes().take_while(u8::is_ascii_digit).count();
            if digits == 0 {
                return None;
            }
            let padded = format!("{:0<3}", &frac[..digits.min(3)]);
            ms = padded.parse().ok()?;
            rest = &frac[digits..];
        }
        if !matches!(rest, "Z" | "z" | "+00:00" | "-00:00") {
            return None;
        }
        let days = days_from_civil(y, m as u32, d as u32);
        Some(Timestamp(
            ((days * 86_400 + h * 3600 + mi * 60 + s) * 1000) + ms,
        ))
    }

    /// Reads an RFC 2822 date as RSS feeds write it (`Sun, 22 Nov 2026
    /// 10:00:00 +0100`). The weekday and the seconds are optional; the zone is
    /// a `+hhmm` / `-hhmm` offset, `GMT`, `UTC`, `UT`, `Z` or one of the US
    /// names (`EST`, `PDT`, ...).
    pub fn parse_rfc2822(text: &str) -> Option<Timestamp> {
        let text = text.trim();
        let text = match text.split_once(',') {
            Some((_, rest)) => rest,
            None => text,
        };
        let mut parts = text.split_whitespace();
        let d: i64 = parts.next()?.parse().ok()?;
        let month = parts.next()?.get(..3)?.to_ascii_lowercase();
        let m = [
            "jan", "feb", "mar", "apr", "may", "jun", "jul", "aug", "sep", "oct", "nov", "dec",
        ]
        .iter()
        .position(|n| *n == month)? as u32
            + 1;
        let mut y: i64 = parts.next()?.parse().ok()?;
        if y < 100 {
            y += if y < 50 { 2000 } else { 1900 };
        }
        let mut clock = parts.next()?.split(':');
        let h: i64 = clock.next()?.parse().ok()?;
        let mi: i64 = clock.next()?.parse().ok()?;
        let s: i64 = match clock.next() {
            Some(s) => s.parse().ok()?,
            None => 0,
        };
        if !(1..=31).contains(&d) || h > 23 || mi > 59 || s > 60 {
            return None;
        }
        let offset_minutes: i64 = match parts.next().unwrap_or("+0000") {
            "GMT" | "UTC" | "UT" | "Z" | "z" => 0,
            "EST" => -300,
            "EDT" => -240,
            "CST" => -360,
            "CDT" => -300,
            "MST" => -420,
            "MDT" => -360,
            "PST" => -480,
            "PDT" => -420,
            zone => {
                let (sign, digits) = match zone.as_bytes().first()? {
                    b'+' => (1, &zone[1..]),
                    b'-' => (-1, &zone[1..]),
                    _ => return None,
                };
                let digits = digits.replace(':', "");
                if digits.len() != 4 || !digits.bytes().all(|c| c.is_ascii_digit()) {
                    return None;
                }
                let hh: i64 = digits[..2].parse().ok()?;
                let mm: i64 = digits[2..].parse().ok()?;
                sign * (hh * 60 + mm)
            }
        };
        let days = days_from_civil(y, m, d as u32);
        let secs = days * 86_400 + h * 3600 + mi * 60 + s - offset_minutes * 60;
        Some(Timestamp(secs * 1000))
    }

    /// The civil date and time in UTC.
    fn parts(self) -> (i64, i64, i64, i64, i64, i64, i64) {
        let millis = self.0;
        let days = millis.div_euclid(86_400_000);
        let rem_ms = millis.rem_euclid(86_400_000);
        let (y, m, d) = civil_from_days(days);
        let secs = rem_ms / 1000;
        let ms = rem_ms % 1000;
        (
            y,
            m as i64,
            d as i64,
            secs / 3600,
            (secs % 3600) / 60,
            secs % 60,
            ms,
        )
    }
}

/// Go's `http.TimeFormat`: `Mon, 02 Jan 2006 15:04:05 GMT`.
pub fn http_time(at: Timestamp) -> String {
    const DAYS: [&str; 7] = ["Thu", "Fri", "Sat", "Sun", "Mon", "Tue", "Wed"];
    const MONTHS: [&str; 12] = [
        "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
    ];
    let (y, m, d, h, mi, s, _) = at.parts();
    let weekday = DAYS[at.0.div_euclid(86_400_000).rem_euclid(7) as usize];
    format!(
        "{weekday}, {d:02} {} {y:04} {h:02}:{mi:02}:{s:02} GMT",
        MONTHS[(m - 1) as usize]
    )
}

impl fmt::Display for Timestamp {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.rfc3339_nano())
    }
}

impl Serialize for Timestamp {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&self.rfc3339_nano())
    }
}

/// Converts days since the Unix epoch to a proleptic Gregorian date
/// (Howard Hinnant's `civil_from_days`).
fn civil_from_days(z: i64) -> (i64, u32, u32) {
    let z = z + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64; // [0, 146096]
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146_096) / 365; // [0, 399]
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100); // [0, 365]
    let mp = (5 * doy + 2) / 153; // [0, 11]
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32; // [1, 31]
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32; // [1, 12]
    (if m <= 2 { y + 1 } else { y }, m, d)
}

/// Converts a proleptic Gregorian date to days since the Unix epoch (Howard
/// Hinnant's `days_from_civil`).
fn days_from_civil(y: i64, m: u32, d: u32) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = (y - era * 400) as u64; // [0, 399]
    let mp = if m > 2 { m - 3 } else { m + 9 } as u64; // [0, 11]
    let doy = (153 * mp + 2) / 5 + d as u64 - 1; // [0, 365]
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy; // [0, 146096]
    era * 146_097 + doe as i64 - 719_468
}

#[cfg(test)]
mod timestamp_tests {
    use super::*;

    #[test]
    fn parse_rfc2822_reads_feed_dates() {
        // 2023-11-14T22:13:20Z is 1_700_000_000 s.
        let want = Some(Timestamp(1_700_000_000_000));
        for text in [
            "Tue, 14 Nov 2023 22:13:20 +0000",
            "Tue, 14 Nov 2023 22:13:20 GMT",
            "14 Nov 2023 22:13:20 UTC",
            "Tue, 14 Nov 2023 23:13:20 +0100",
            "Tue, 14 Nov 2023 23:13:20 +01:00",
            "Tue, 14 Nov 2023 17:13:20 EST",
            "Tue, 14 November 2023 22:13:20 +0000",
            "  Tue, 14 Nov 23 22:13:20 +0000 ",
        ] {
            assert_eq!(Timestamp::parse_rfc2822(text), want, "{text}");
        }
        assert_eq!(
            Timestamp::parse_rfc2822("Tue, 14 Nov 2023 22:13 +0000"),
            Some(Timestamp(1_700_000_000_000 - 20_000))
        );
        for bad in [
            "",
            "Tue, 14 Foo 2023 22:13:20 +0000",
            "Tue, 32 Nov 2023 22:13:20 +0000",
            "Tue, 14 Nov 2023 24:00:00 +0000",
            "Tue, 14 Nov 2023 22:13:20 +01",
            "2023-11-14T22:13:20Z",
        ] {
            assert_eq!(Timestamp::parse_rfc2822(bad), None, "{bad}");
        }
    }

    #[test]
    fn parse_rfc3339_round_trips() {
        for ms in [0, 1_700_000_000_000, 1_700_000_000_123, 951_782_400_000] {
            let t = Timestamp(ms);
            assert_eq!(Timestamp::parse_rfc3339(&t.rfc3339_millis()), Some(t));
            assert_eq!(Timestamp::parse_rfc3339(&t.rfc3339_nano()), Some(t));
        }
        assert_eq!(
            Timestamp::parse_rfc3339("2023-11-14T22:13:20+00:00"),
            Some(Timestamp(1_700_000_000_000))
        );
        for bad in [
            "",
            "2023-11-14",
            "2023-11-14T22:13:20+02:00",
            "2023-13-01T00:00:00Z",
        ] {
            assert_eq!(Timestamp::parse_rfc3339(bad), None, "{bad}");
        }
    }

    #[test]
    fn rfc3339_nano_matches_go() {
        // Captured from Go: time.UnixMilli(ms).UTC().MarshalJSON().
        for (ms, want) in [
            (0, "1970-01-01T00:00:00Z"),
            (1_700_000_000_000, "2023-11-14T22:13:20Z"),
            (1_700_000_000_123, "2023-11-14T22:13:20.123Z"),
            (1_700_000_000_100, "2023-11-14T22:13:20.1Z"),
            (1_700_000_000_010, "2023-11-14T22:13:20.01Z"),
            (-1, "1969-12-31T23:59:59.999Z"),
            (951_782_400_000, "2000-02-29T00:00:00Z"),
        ] {
            assert_eq!(Timestamp(ms).rfc3339_nano(), want, "{ms}");
        }
    }

    #[test]
    fn add_and_sub_use_whole_milliseconds() {
        let t = Timestamp(1_000);
        assert_eq!(t.add(SECOND), Timestamp(2_000));
        assert_eq!(t.sub(SECOND), Timestamp(0));
        assert_eq!(t.add(Duration(1_500_000)), Timestamp(1_001));
    }
}
