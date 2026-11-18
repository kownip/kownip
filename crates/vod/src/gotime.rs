//! A small stand-in for Go's `time.Time` (UTC instants only): enough for the
//! `ModTime` of a file, `Equal`, `IsZero` and the unix accessors.

use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// Seconds between Go's zero time (0001-01-01 UTC) and the unix epoch.
const ZERO_UNIX_SEC: i64 = -62135596800;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Time {
    sec: i64,
    nsec: i32,
}

impl Default for Time {
    /// `time.Time{}`.
    fn default() -> Time {
        Time {
            sec: ZERO_UNIX_SEC,
            nsec: 0,
        }
    }
}

impl Time {
    pub fn zero() -> Time {
        Time::default()
    }

    pub fn from_unix(sec: i64, nsec: i64) -> Time {
        let sec = sec.wrapping_add(nsec.div_euclid(1_000_000_000));
        Time {
            sec,
            nsec: nsec.rem_euclid(1_000_000_000) as i32,
        }
    }

    pub fn from_unix_nano(ns: i64) -> Time {
        Time::from_unix(0, ns)
    }

    pub fn now() -> Time {
        Time::from(SystemTime::now())
    }

    pub fn is_zero(&self) -> bool {
        *self == Time::default()
    }

    pub fn unix(&self) -> i64 {
        self.sec
    }

    pub fn nanosecond(&self) -> i32 {
        self.nsec
    }

    /// `t.UnixNano()`; wraps outside 1678..2262 as Go does.
    pub fn unix_nano(&self) -> i64 {
        self.sec
            .wrapping_mul(1_000_000_000)
            .wrapping_add(self.nsec as i64)
    }

    pub fn equal(&self, o: &Time) -> bool {
        self == o
    }

    pub fn before(&self, o: &Time) -> bool {
        self < o
    }

    pub fn after(&self, o: &Time) -> bool {
        self > o
    }

    /// `t.Add(d)` with `d` in nanoseconds (Go's `time.Duration`).
    pub fn add_nanos(&self, d: i64) -> Time {
        Time::from_unix(
            self.sec.wrapping_add(d.div_euclid(1_000_000_000)),
            self.nsec as i64 + d.rem_euclid(1_000_000_000),
        )
    }

    pub fn add(&self, d: Duration) -> Time {
        self.add_nanos(d.as_nanos() as i64)
    }

    pub fn sub_duration(&self, d: Duration) -> Time {
        self.add_nanos(-(d.as_nanos() as i64))
    }

    /// `t.Truncate(d)` for a whole-second `d` (the only form vod uses).
    pub fn truncate_secs(&self, secs: i64) -> Time {
        if secs <= 0 {
            return *self;
        }
        // Go truncates relative to the zero time, which is a whole number of
        // seconds before the epoch; for day-multiple periods this equals the
        // unix-relative result. Use the zero-time origin as Go does.
        let since_zero = self.sec - ZERO_UNIX_SEC;
        let r = since_zero.rem_euclid(secs);
        Time {
            sec: self.sec - r,
            nsec: 0,
        }
    }

    pub fn to_system_time(&self) -> SystemTime {
        if self.sec >= 0 {
            UNIX_EPOCH + Duration::new(self.sec as u64, self.nsec as u32)
        } else {
            UNIX_EPOCH - Duration::new((-self.sec) as u64, 0) + Duration::new(0, self.nsec as u32)
        }
    }
}

impl From<SystemTime> for Time {
    fn from(t: SystemTime) -> Time {
        match t.duration_since(UNIX_EPOCH) {
            Ok(d) => Time {
                sec: d.as_secs() as i64,
                nsec: d.subsec_nanos() as i32,
            },
            Err(e) => {
                let d = e.duration();
                Time::from_unix(-(d.as_secs() as i64), -(d.subsec_nanos() as i64))
            }
        }
    }
}

const MONTHS: [&str; 12] = [
    "January",
    "February",
    "March",
    "April",
    "May",
    "June",
    "July",
    "August",
    "September",
    "October",
    "November",
    "December",
];
const DAYS: [&str; 7] = [
    "Sunday",
    "Monday",
    "Tuesday",
    "Wednesday",
    "Thursday",
    "Friday",
    "Saturday",
];

/// Go's `lookup`: a case-insensitive match of a name (or its 3-letter short
/// form) at the start of `v`; returns the index and the rest.
fn lookup<'a>(tab: &[&str], v: &'a str, short: bool) -> Option<(usize, &'a str)> {
    for (i, name) in tab.iter().enumerate() {
        let name = if short { &name[..3] } else { name };
        if v.len() >= name.len() && v.as_bytes()[..name.len()].eq_ignore_ascii_case(name.as_bytes())
        {
            return Some((i, &v[name.len()..]));
        }
    }
    None
}

/// Go's `getnum`: one or two digits (exactly two when `fixed`).
fn getnum(s: &str, fixed: bool) -> Option<(i64, &str)> {
    let b = s.as_bytes();
    if b.is_empty() || !b[0].is_ascii_digit() {
        return None;
    }
    if b.len() == 1 || !b[1].is_ascii_digit() {
        if fixed {
            return None;
        }
        return Some(((b[0] - b'0') as i64, &s[1..]));
    }
    Some((((b[0] - b'0') as i64) * 10 + (b[1] - b'0') as i64, &s[2..]))
}

fn days_in(month: usize, year: i64) -> i64 {
    match month {
        1 => {
            if year % 4 == 0 && (year % 100 != 0 || year % 400 == 0) {
                29
            } else {
                28
            }
        }
        3 | 5 | 8 | 10 => 30,
        _ => 31,
    }
}

/// The inverse of [`days_from_civil`] (Howard Hinnant's algorithm), returning
/// `(year, month 1..=12, day)`.
fn civil_from_days(z: i64) -> (i64, usize, i64) {
    let z = z + 719468;
    let era = z.div_euclid(146097);
    let doe = z - era * 146097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    (if m <= 2 { y + 1 } else { y }, m as usize, d)
}

/// Go's `http.TimeFormat` (`"Mon, 02 Jan 2006 15:04:05 GMT"`), the wire form
/// of net/http's `Date` header. The instant is formatted in UTC, as
/// net/http's `time.Now().UTC()` is.
pub fn format_http_time(t: &Time) -> String {
    const SHORT_DAYS: [&str; 7] = ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"];
    const SHORT_MONTHS: [&str; 12] = [
        "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
    ];
    let days = t.sec.div_euclid(86_400);
    let secs = t.sec.rem_euclid(86_400);
    let (year, month, day) = civil_from_days(days);
    // 1970-01-01 was a Thursday; Go numbers Sunday as 0.
    let weekday = (days + 4).rem_euclid(7) as usize;
    format!(
        "{}, {:02} {} {:04} {:02}:{:02}:{:02} GMT",
        SHORT_DAYS[weekday],
        day,
        SHORT_MONTHS[month - 1],
        year,
        secs / 3600,
        (secs / 60) % 60,
        secs % 60
    )
}

fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let mp = (m + 9) % 12;
    let doy = (153 * mp + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146097 + doe - 719468
}

#[derive(Clone, Copy)]
enum Piece {
    DayShort,
    DayLong,
    ZeroDay,
    UnderDay,
    MonthShort,
    Year4,
    Year2,
    Hour,
    ZeroMinute,
    ZeroSecond,
    Lit(&'static str),
}

/// `http.ParseTime`: the three layouts of RFC 7231 §7.1.1.1 (IMF-fixdate,
/// RFC 850, ANSI C asctime), parsed with Go's `time.Parse` rules.
pub fn parse_http_time(s: &str) -> Option<Time> {
    use Piece::*;
    const TIME_FORMAT: [Piece; 15] = [
        DayShort,
        Lit(", "),
        ZeroDay,
        Lit(" "),
        MonthShort,
        Lit(" "),
        Year4,
        Lit(" "),
        Hour,
        Lit(":"),
        ZeroMinute,
        Lit(":"),
        ZeroSecond,
        Lit(" GMT"),
        Lit(""),
    ];
    const RFC850: [Piece; 15] = [
        DayLong,
        Lit(", "),
        ZeroDay,
        Lit("-"),
        MonthShort,
        Lit("-"),
        Year2,
        Lit(" "),
        Hour,
        Lit(":"),
        ZeroMinute,
        Lit(":"),
        ZeroSecond,
        Lit(" GMT"),
        Lit(""),
    ];
    const ANSIC: [Piece; 15] = [
        DayShort,
        Lit(" "),
        MonthShort,
        Lit(" "),
        UnderDay,
        Lit(" "),
        Hour,
        Lit(":"),
        ZeroMinute,
        Lit(":"),
        ZeroSecond,
        Lit(" "),
        Year4,
        Lit(""),
        Lit(""),
    ];
    for layout in [&TIME_FORMAT, &RFC850, &ANSIC] {
        if let Some(t) = parse_layout(layout, s) {
            return Some(t);
        }
    }
    None
}

fn parse_layout(layout: &[Piece], mut v: &str) -> Option<Time> {
    use Piece::*;
    let (mut year, mut month, mut day) = (0i64, 0usize, 0i64);
    let (mut hour, mut min, mut sec, mut nsec) = (0i64, 0i64, 0i64, 0i64);
    for p in layout {
        match *p {
            DayShort => v = lookup(&DAYS, v, true)?.1,
            DayLong => v = lookup(&DAYS, v, false)?.1,
            ZeroDay => {
                let (d, r) = getnum(v, true)?;
                day = d;
                v = r;
            }
            UnderDay => {
                if v.starts_with(' ') {
                    v = &v[1..];
                }
                let (d, r) = getnum(v, false)?;
                day = d;
                v = r;
            }
            MonthShort => {
                let (m, r) = lookup(&MONTHS, v, true)?;
                month = m;
                v = r;
            }
            Year4 => {
                let b = v.as_bytes();
                if b.len() < 4 || !b[..4].iter().all(u8::is_ascii_digit) {
                    return None;
                }
                year = v[..4].parse().ok()?;
                v = &v[4..];
            }
            Year2 => {
                let b = v.as_bytes();
                if b.len() < 2 || !b[..2].iter().all(u8::is_ascii_digit) {
                    return None;
                }
                year = v[..2].parse().ok()?;
                year += if year >= 69 { 1900 } else { 2000 };
                v = &v[2..];
            }
            Hour => {
                let (h, r) = getnum(v, false)?;
                if !(0..24).contains(&h) {
                    return None;
                }
                hour = h;
                v = r;
            }
            ZeroMinute => {
                let (m, r) = getnum(v, true)?;
                if !(0..60).contains(&m) {
                    return None;
                }
                min = m;
                v = r;
            }
            ZeroSecond => {
                let (s, r) = getnum(v, true)?;
                if !(0..60).contains(&s) {
                    return None;
                }
                sec = s;
                v = r;
                // A fractional second is accepted even when the layout has none.
                let b = v.as_bytes();
                if b.len() >= 2 && (b[0] == b'.' || b[0] == b',') && b[1].is_ascii_digit() {
                    let mut n = 1;
                    while n < b.len() && b[n].is_ascii_digit() {
                        n += 1;
                    }
                    let digits = &v[1..n];
                    let mut frac = digits.to_string();
                    frac.truncate(9);
                    while frac.len() < 9 {
                        frac.push('0');
                    }
                    nsec = frac.parse().ok()?;
                    v = &v[n..];
                }
            }
            Lit(l) => {
                v = v.strip_prefix(l)?;
            }
        }
    }
    if !v.is_empty() || day < 1 || day > days_in(month, year) {
        return None;
    }
    let days = days_from_civil(year, month as i64 + 1, day);
    Some(Time::from_unix(
        days * 86400 + hour * 3600 + min * 60 + sec,
        nsec,
    ))
}

#[cfg(test)]
mod tests {
    #[test]
    fn parse_http_time_forms() {
        use super::*;
        let want = Time::from_unix(1445412480, 0);
        assert_eq!(parse_http_time("Wed, 21 Oct 2015 07:28:00 GMT"), Some(want));
        assert_eq!(
            parse_http_time("Wednesday, 21-Oct-15 07:28:00 GMT"),
            Some(want)
        );
        assert_eq!(parse_http_time("Wed Oct 21 07:28:00 2015"), Some(want));
        assert_eq!(
            parse_http_time("Wed Oct  1 07:28:00 2015"),
            Some(Time::from_unix(1443684480, 0))
        );
        assert_eq!(
            parse_http_time("Wed, 21 Oct 2015 07:28:00.5 GMT")
                .unwrap()
                .nanosecond(),
            500_000_000
        );
        // Names match case-insensitively and the hour may be one digit.
        assert_eq!(parse_http_time("wed, 21 oct 2015 7:28:00 GMT"), Some(want));
        assert_eq!(parse_http_time(""), None);
        assert_eq!(parse_http_time("Wed, 31 Feb 2015 07:28:00 GMT"), None);
        assert_eq!(parse_http_time("Wed, 21 Oct 2015 07:28:00 UTC"), None);
        assert_eq!(parse_http_time("Wed, 21 Oct 2015 24:00:00 GMT"), None);
    }

    #[test]
    fn format_http_time_matches_go_time_format() {
        // Values from Go: time.Unix(sec, 0).UTC().Format(http.TimeFormat).
        for (sec, want) in [
            (0, "Thu, 01 Jan 1970 00:00:00 GMT"),
            (1_445_412_480, "Wed, 21 Oct 2015 07:28:00 GMT"),
            (951_782_400, "Tue, 29 Feb 2000 00:00:00 GMT"),
            (1_709_164_800, "Thu, 29 Feb 2024 00:00:00 GMT"),
            (-62_135_596_800, "Mon, 01 Jan 0001 00:00:00 GMT"),
            (4_102_444_800, "Fri, 01 Jan 2100 00:00:00 GMT"),
            (1_700_000_001, "Tue, 14 Nov 2023 22:13:21 GMT"),
        ] {
            assert_eq!(format_http_time(&Time::from_unix(sec, 0)), want, "{sec}");
        }
        // The sub-second part is not part of the format.
        assert_eq!(
            format_http_time(&Time::from_unix(1_445_412_480, 999_999_999)),
            "Wed, 21 Oct 2015 07:28:00 GMT"
        );
    }

    use super::*;

    #[test]
    fn zero_and_unix() {
        assert!(Time::zero().is_zero());
        let t = Time::from_unix(1_700_000_000, 5);
        assert_eq!(t.unix(), 1_700_000_000);
        assert_eq!(t.unix_nano(), 1_700_000_000_000_000_005);
        assert!(!t.is_zero());
        assert!(t.equal(&Time::from_unix_nano(1_700_000_000_000_000_005)));
        assert_eq!(t.truncate_secs(1).nanosecond(), 0);
        assert!(t.sub_duration(Duration::from_secs(3600)).before(&t));
    }
}
