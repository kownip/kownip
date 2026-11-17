//! The process's local UTC offset, for Go-style log timestamps.
//!
//! Go's standard library formats `time.Now()` in `time.Local`, so a slog line
//! carries the process's zone (`2026-11-15T15:13:33.123-05:00`), and the
//! standard `log` package prefixes it with the same local wall clock. Rust's
//! standard library exposes no local-zone API, and this crate forbids `unsafe`,
//! so this module reads the same zone database Go reads:
//!
//! * `TZ` unset or empty: `/etc/localtime`.
//! * `TZ` beginning with `:`: the rest is a path when it begins with `/`,
//!   otherwise a name in the zone directory.
//! * `TZ` beginning with `/`: the file itself.
//! * any other `TZ`: `/usr/share/zoneinfo/<TZ>`, then
//!   `/var/db/timezone/zoneinfo/<TZ>` (macOS).
//!
//! An unreadable, malformed or unknown zone falls back to UTC, which is what a
//! process that cannot resolve its zone should do rather than invent an offset.
//! The database is read once per process (`time.Local` is cached the same way);
//! a run that changes `TZ` after its first log line keeps the first zone.
//!
//! Only the standard-time/daylight transition table is used: a timestamp takes
//! the offset of the last transition at or before it, and a timestamp before
//! the first transition takes the first standard-time type. That is the same
//! answer `localtime_r` gives for every instant the table covers. A version 3+
//! file's trailing POSIX rule string is not evaluated, so a timestamp past the
//! last tabulated transition keeps that transition's offset (the installed
//! tables run past 2037, well beyond the timestamps vod logs).

use std::sync::OnceLock;

/// The local UTC offset in seconds at `unix_secs`.
pub fn offset_seconds(unix_secs: i64) -> i32 {
    zone().offset(unix_secs)
}

/// `(year, month, day, hour, minute, second)` for a unix second shown at
/// `offset_secs`.
pub fn civil_time(unix_secs: i64, offset_secs: i32) -> (i64, u32, u32, u32, u32, u32) {
    let local = unix_secs + i64::from(offset_secs);
    let days = local.div_euclid(86_400);
    let secs = local.rem_euclid(86_400);
    let (year, month, day) = civil_from_days(days);
    (
        year,
        month,
        day,
        (secs / 3600) as u32,
        (secs % 3600 / 60) as u32,
        (secs % 60) as u32,
    )
}

/// Go's standard `log` timestamp with `log.LstdFlags|log.Lmicroseconds`:
/// `2026/11/15 15:13:33.123456`, in the local zone.
pub fn format_std_log_time(unix_secs: i64, nanos: i32, offset_secs: i32) -> String {
    let (year, month, day, hour, minute, second) = civil_time(unix_secs, offset_secs);
    format!(
        "{year:04}/{month:02}/{day:02} {hour:02}:{minute:02}:{second:02}.{:06}",
        nanos / 1_000
    )
}

/// Days since 1970-01-01 for a proleptic Gregorian date (Howard Hinnant's
/// `days_from_civil`).
fn days_from_civil(year: i64, month: u32, day: u32) -> i64 {
    let y = if month <= 2 { year - 1 } else { year };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = (y - era * 400) as u64;
    let m = month as u64;
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + day as u64 - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe as i64 - 719_468
}

/// The inverse of [`days_from_civil`].
fn civil_from_days(days: i64) -> (i64, u32, u32) {
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let month = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (if month <= 2 { y + 1 } else { y }, month, day)
}

fn zone() -> &'static Zone {
    static ZONE: OnceLock<Zone> = OnceLock::new();
    ZONE.get_or_init(|| Zone::from_env().unwrap_or_else(Zone::utc))
}

/// One TZif time-zone table: the transitions, each with the offset in force
/// after it, plus the offset before the first transition.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Zone {
    transitions: Vec<i64>,
    offsets: Vec<i32>,
    first: i32,
}

impl Zone {
    /// A fixed zone with offset 0 (UTC).
    pub fn utc() -> Zone {
        Zone {
            transitions: Vec::new(),
            offsets: Vec::new(),
            first: 0,
        }
    }

    /// The zone `TZ` selects, or `None` when no zone file could be read or
    /// parsed.
    pub fn from_env() -> Option<Zone> {
        let tz = std::env::var("TZ").unwrap_or_default();
        let path = zone_path(&tz)?;
        let bytes = std::fs::read(path).ok()?;
        Zone::parse(&bytes)
    }

    /// The UTC offset in seconds at `unix_secs`.
    pub fn offset(&self, unix_secs: i64) -> i32 {
        let n = self.transitions.partition_point(|&t| t <= unix_secs);
        if n == 0 {
            self.first
        } else {
            self.offsets[n - 1]
        }
    }

    /// Parse a TZif file (`tzfile(5)`), version 1 or 2/3.
    pub fn parse(bytes: &[u8]) -> Option<Zone> {
        let (counts, at, wide) = read_header(bytes, 0)?;
        let mut data = at;
        if wide {
            // A v2+ file repeats the header and the data with 64-bit times
            // after the v1 block; the 64-bit block is the authoritative one.
            data += block_len(&counts, false);
            let (counts2, at2, _) = read_header(bytes, data)?;
            return parse_block(bytes, at2, &counts2, true);
        }
        parse_block(bytes, data, &counts, false)
    }
}

/// The counts in a TZif header: `(utcnt, stdcnt, leapcnt, timecnt, typecnt,
/// charcnt)`.
type Counts = [usize; 6];

/// Validate the 44-byte header at `at`; return its counts and the offset just
/// past it.
fn read_header(bytes: &[u8], at: usize) -> Option<(Counts, usize, bool)> {
    let header = bytes.get(at..at + 44)?;
    if &header[0..4] != b"TZif" {
        return None;
    }
    let wide = header[4] >= b'2';
    let mut counts = [0usize; 6];
    for (i, count) in counts.iter_mut().enumerate() {
        let word = header[20 + i * 4..24 + i * 4].try_into().ok()?;
        *count = u32::from_be_bytes(word) as usize;
    }
    Some((counts, at + 44, wide))
}

/// The size of one data block in bytes (`tzfile(5)` order: times, indices,
/// ttinfo records, abbreviations, leap seconds, standard/wall flags, UT/local
/// flags).
fn block_len(c: &Counts, wide: bool) -> usize {
    let time_size = if wide { 8 } else { 4 };
    let leap_size = if wide { 12 } else { 8 };
    c[3] * time_size + c[3] + c[4] * 6 + c[5] + c[2] * leap_size + c[1] + c[0]
}

fn parse_block(bytes: &[u8], mut at: usize, counts: &Counts, wide: bool) -> Option<Zone> {
    let timecnt = counts[3];
    let typecnt = counts[4];
    let mut transitions = Vec::with_capacity(timecnt);
    for _ in 0..timecnt {
        let t = if wide {
            let word: [u8; 8] = bytes.get(at..at + 8)?.try_into().ok()?;
            at += 8;
            i64::from_be_bytes(word)
        } else {
            let word: [u8; 4] = bytes.get(at..at + 4)?.try_into().ok()?;
            at += 4;
            i64::from(i32::from_be_bytes(word))
        };
        transitions.push(t);
    }
    let indices = bytes.get(at..at + timecnt)?;
    at += timecnt;
    let mut types = Vec::with_capacity(typecnt);
    for _ in 0..typecnt {
        let word: [u8; 4] = bytes.get(at..at + 4)?.try_into().ok()?;
        let gmt_off = i32::from_be_bytes(word);
        let is_dst = *bytes.get(at + 4)?;
        types.push((gmt_off, is_dst == 1));
        at += 6;
    }
    if transitions.is_empty() {
        // No transitions: the first standard-time type, else the first type,
        // is in force for every instant (`tzfile(5)`).
        let first = first_standard(&types);
        return Some(Zone {
            transitions,
            offsets: Vec::new(),
            first,
        });
    }
    let mut offsets = Vec::with_capacity(timecnt);
    for &index in indices {
        let (off, _) = *types.get(index as usize)?;
        offsets.push(off);
    }
    Some(Zone {
        transitions,
        offsets,
        first: first_standard(&types),
    })
}

/// The offset of the first standard-time (non-DST) type, or of the first type
/// when the table has none. A timestamp before the first transition uses it.
fn first_standard(types: &[(i32, bool)]) -> i32 {
    types
        .iter()
        .find(|(_, dst)| !dst)
        .or_else(|| types.first())
        .map_or(0, |(off, _)| *off)
}

/// The zone file `TZ` selects, or `None` when `TZ` names no readable file.
fn zone_path(tz: &str) -> Option<std::path::PathBuf> {
    use std::path::PathBuf;
    if tz.is_empty() {
        return Some(PathBuf::from("/etc/localtime"));
    }
    let name = tz.strip_prefix(':').unwrap_or(tz);
    if name.starts_with('/') {
        return Some(PathBuf::from(name));
    }
    for dir in ["/usr/share/zoneinfo", "/var/db/timezone/zoneinfo"] {
        let path = PathBuf::from(dir).join(name);
        if path.is_file() {
            return Some(path);
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::Zone;

    /// Build a version-1 TZif file with `times` transitions into `offsets` for
    /// each transition, and one standard type per offset.
    fn tzif(times: &[i32], offsets: &[i32]) -> Vec<u8> {
        let mut out = Vec::new();
        out.extend_from_slice(b"TZif1");
        out.extend_from_slice(&[0; 15]);
        let counts = [0u32, 0, 0, times.len() as u32, offsets.len() as u32, 4];
        for count in counts {
            out.extend_from_slice(&count.to_be_bytes());
        }
        for t in times {
            out.extend_from_slice(&t.to_be_bytes());
        }
        for i in 0..times.len() {
            out.push(i as u8);
        }
        for off in offsets {
            out.extend_from_slice(&off.to_be_bytes());
            out.push(0); // isdst
            out.push(0); // abbrindex
        }
        out.extend_from_slice(b"UTC\0");
        out
    }

    #[test]
    fn transitions_select_the_offset_in_force() {
        // 2020-09-13 12:26:40 UTC switches to +3600 (two transitions: the first
        // keeps 0, the second moves to the +3600 type).
        let zone = Zone::parse(&tzif(&[1_599_999_000, 1_600_000_000], &[0, 3600])).unwrap();
        assert_eq!(zone.offset(1_599_998_999), 0);
        assert_eq!(zone.offset(1_599_999_000), 0);
        assert_eq!(zone.offset(1_600_000_000), 3600);
        assert_eq!(zone.offset(1_700_000_000), 3600);
        // A timestamp before the first transition takes the first type.
        let zone = Zone::parse(&tzif(&[1_600_000_000], &[1800, 3600])).unwrap();
        assert_eq!(zone.offset(0), 1800);
    }

    #[test]
    fn a_zone_without_transitions_is_fixed() {
        let zone = Zone::parse(&tzif(&[], &[3600])).unwrap();
        assert_eq!(zone.offset(0), 3600);
        assert_eq!(zone.offset(i64::MAX), 3600);
    }

    #[test]
    fn a_version_two_file_uses_its_wide_block() {
        let mut out = Vec::new();
        out.extend_from_slice(b"TZif2");
        out.extend_from_slice(&[0; 15]);
        // v1 counts: one type, no transitions.
        for count in [0u32, 0, 0, 0, 1, 4] {
            out.extend_from_slice(&count.to_be_bytes());
        }
        out.extend_from_slice(&3600i32.to_be_bytes());
        out.push(0);
        out.push(0);
        out.extend_from_slice(b"UTC\0");
        // v2 header: one 64-bit transition at 2^40 (past a 32-bit table).
        out.extend_from_slice(b"TZif2");
        out.extend_from_slice(&[0; 15]);
        for count in [0u32, 0, 0, 1, 2, 4] {
            out.extend_from_slice(&count.to_be_bytes());
        }
        out.extend_from_slice(&(1i64 << 40).to_be_bytes());
        out.push(1);
        for off in [0i32, 7200] {
            out.extend_from_slice(&off.to_be_bytes());
            out.push(0);
            out.push(0);
        }
        out.extend_from_slice(b"UTC\0");
        let zone = Zone::parse(&out).unwrap();
        assert_eq!(zone.offset(0), 0);
        assert_eq!(zone.offset((1i64 << 40) - 1), 0);
        assert_eq!(zone.offset(1i64 << 40), 7200);
    }

    #[test]
    fn malformed_input_is_none() {
        assert!(Zone::parse(b"").is_none());
        assert!(Zone::parse(b"NOPE").is_none());
        let mut short = tzif(&[1], &[0]);
        short.truncate(short.len() - 1);
        // A truncated abbreviation table still leaves the transitions and
        // types intact, so this one parses; a truncated type table does not.
        assert!(Zone::parse(&short).is_some());
        let mut broken = tzif(&[1], &[0]);
        broken.truncate(40);
        assert!(Zone::parse(&broken).is_none());
    }

    #[test]
    fn go_log_timestamps_use_the_local_wall_clock() {
        // Go's log.LstdFlags|log.Lmicroseconds: `2026/11/15 15:13:33.123456`.
        assert_eq!(
            super::format_std_log_time(1_700_000_000, 123_456_789, 0),
            "2023/11/14 22:13:20.123456"
        );
        assert_eq!(
            super::format_std_log_time(1_700_000_000, 123_456_789, 7200),
            "2023/11/15 00:13:20.123456"
        );
        assert_eq!(
            super::format_std_log_time(1_700_000_000, 999_999_999, -19_800),
            "2023/11/14 16:43:20.999999"
        );
        // A day boundary and a leap day.
        assert_eq!(
            super::format_std_log_time(1_709_164_800, 0, 0),
            "2024/02/29 00:00:00.000000"
        );
    }

    #[test]
    fn civil_dates_round_trip() {
        // A Go time.Time can be any year; the civil-date inverse must hold for
        // dates outside the unix range too.
        for (year, month, day) in [
            (1970, 1, 1),
            (2000, 2, 29),
            (1900, 3, 1),
            (2100, 12, 31),
            (1, 1, 1),
        ] {
            assert_eq!(
                super::civil_from_days(super::days_from_civil(year, month, day)),
                (year, month, day)
            );
        }
        assert_eq!(
            super::civil_time(1_700_000_000, 0),
            (2023, 11, 14, 22, 13, 20)
        );
    }
}
