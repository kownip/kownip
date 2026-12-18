//! Cutting a range into hour, day, week or month buckets in a time zone, and the
//! hour-of-week grid. No I/O; every function is a function of its arguments.

use chrono::{
    DateTime, Datelike, Duration as ChronoDuration, NaiveDate, NaiveDateTime, NaiveTime,
    SecondsFormat, TimeZone, Timelike,
};
use chrono_tz::Tz;

use moss_platform::timestamp::Timestamp;

const HOUR_MS: i64 = 60 * 60 * 1000;
const DAY_MS: i64 = 24 * HOUR_MS;
/// The longest range cut into hours (48 hours).
pub const HOUR_MAX_MS: i64 = 48 * HOUR_MS;
/// The longest range cut into days.
pub const DAY_MAX_MS: i64 = 62 * DAY_MS;
/// The longest range cut into weeks; longer ones are cut into months.
pub const WEEK_MAX_MS: i64 = 275 * DAY_MS;
/// The longest range a request may ask for.
pub const RANGE_MAX_MS: i64 = 3660 * DAY_MS;
/// Hours in a week: the length of the hour-of-week grid.
pub const WEEK_HOURS: usize = 7 * 24;

/// The size of a bucket.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Bucket {
    /// One hour of the zone's clock.
    Hour,
    /// One calendar day.
    Day,
    /// One week, Monday to Sunday.
    Week,
    /// One calendar month.
    Month,
}

impl Bucket {
    /// The wire name.
    pub fn as_str(self) -> &'static str {
        match self {
            Bucket::Hour => "hour",
            Bucket::Day => "day",
            Bucket::Week => "week",
            Bucket::Month => "month",
        }
    }
}

/// The bucket size for a range `span_ms` long: hours up to
/// [`HOUR_MAX_MS`], days up to [`DAY_MAX_MS`], weeks up to [`WEEK_MAX_MS`],
/// else months.
pub fn bucket_for(span_ms: i64) -> Bucket {
    if span_ms <= HOUR_MAX_MS {
        Bucket::Hour
    } else if span_ms <= DAY_MAX_MS {
        Bucket::Day
    } else if span_ms <= WEEK_MAX_MS {
        Bucket::Week
    } else {
        Bucket::Month
    }
}

/// `at` in `tz`.
fn local(at: Timestamp, tz: Tz) -> DateTime<Tz> {
    // Every instant has exactly one local time.
    tz.timestamp_millis_opt(at.0)
        .single()
        .unwrap_or_else(|| tz.timestamp_millis_opt(0).unwrap())
}

/// The calendar date of `at` in `tz`.
pub fn local_date(at: Timestamp, tz: Tz) -> NaiveDate {
    local(at, tz).date_naive()
}

/// The instant `date` begins in `tz`: its local midnight; the earlier one
/// when midnight happens twice; the first second of the day that exists when
/// the zone skips midnight (a change to summer time at 00:00, or Monrovia's
/// change from -00:44:30 to GMT on 1972-01-07, which made 00:44:30 the first).
///
/// Invariant, for a date with an instant in `tz`:
/// `day_start(d, tz) < day_start(d + 1, tz)`, and
/// `local_date(day_start(d, tz), tz) == d`.
pub fn day_start(date: NaiveDate, tz: Tz) -> Timestamp {
    let midnight = date.and_time(NaiveTime::MIN);
    let earliest = |local: NaiveDateTime| {
        tz.from_local_datetime(&local)
            .earliest()
            .map(|at| Timestamp(at.timestamp_millis()))
    };
    // Offsets and their changes are whole seconds: find the first minute that
    // exists, then the first second before it that does.
    let Some((minute, at)) = (0..24 * 60)
        .map(|m| midnight + ChronoDuration::minutes(m))
        .find_map(|local| earliest(local).map(|at| (local, at)))
    else {
        // No zone skips a whole day's minutes but one that moved across the
        // date line; such a day has no instant, and the next day's start
        // stands in.
        return day_start(date.succ_opt().unwrap_or(date), tz);
    };
    (1..60)
        .rev()
        .map(|s| minute - ChronoDuration::seconds(s))
        .filter(|local| *local >= midnight)
        .find_map(earliest)
        .unwrap_or(at)
}

/// The first day of the bucket that holds `date`: the day itself, the
/// Monday of its week, or the first of its month.
pub fn bucket_date(date: NaiveDate, bucket: Bucket) -> NaiveDate {
    match bucket {
        Bucket::Hour | Bucket::Day => date,
        Bucket::Week => {
            date - ChronoDuration::days(i64::from(date.weekday().num_days_from_monday()))
        }
        Bucket::Month => date.with_day(1).unwrap_or(date),
    }
}

/// The first day of the bucket after the one that starts on `date`.
fn next_date(date: NaiveDate, bucket: Bucket) -> NaiveDate {
    match bucket {
        Bucket::Hour | Bucket::Day => date + ChronoDuration::days(1),
        Bucket::Week => date + ChronoDuration::days(7),
        Bucket::Month => {
            let (year, month) = if date.month() == 12 {
                (date.year() + 1, 1)
            } else {
                (date.year(), date.month() + 1)
            };
            NaiveDate::from_ymd_opt(year, month, 1).unwrap_or(date)
        }
    }
}

/// The starts of every bucket of `[from, to)` in `tz`, oldest first. The
/// first bucket holds `from` and may start before it.
///
/// Invariants (for `from < to`): the list is non-empty and strictly
/// increasing; `starts[0] ≤ from`; every start is `< to`; the bucket `i`
/// spans `[starts[i], starts[i + 1])` (the last one up to `to`), so each
/// instant of `[from, to)` is in exactly one bucket.
pub fn starts(from: Timestamp, to: Timestamp, tz: Tz, bucket: Bucket) -> Vec<Timestamp> {
    if bucket == Bucket::Hour {
        return hour_starts(from, to, tz);
    }
    let mut out = Vec::new();
    // from is a local time of its own date, so that date's first instant,
    // and the bucket's, is at or before it.
    let mut date = bucket_date(local_date(from, tz), bucket);
    let mut start = day_start(date, tz);
    while start < to {
        out.push(start);
        // A date with no instant (a zone that moved across the date line)
        // starts where the next date does: move on to a later start.
        let mut next = start;
        while next <= start {
            date = next_date(date, bucket);
            next = day_start(date, tz);
        }
        start = next;
    }
    out
}

/// Milliseconds since the zone's last full hour at `at`: 0 exactly when the
/// local clock reads a whole hour.
fn since_local_hour(at: i64, tz: Tz) -> i64 {
    let local = local(Timestamp(at), tz);
    i64::from(local.minute()) * 60_000
        + i64::from(local.second()) * 1000
        + i64::from(local.timestamp_subsec_millis())
}

/// The hour buckets of `[from, to)`: each starts where the zone's clock reads
/// a whole hour. An hour that a clock change shortens or lengthens is one
/// bucket of its real length, and the repeated hour of a change back to
/// winter time is two buckets.
fn hour_starts(from: Timestamp, to: Timestamp, tz: Tz) -> Vec<Timestamp> {
    let mut start = from.0;
    // Back to the last whole hour; a change of offset in between needs more
    // than one step.
    while since_local_hour(start, tz) != 0 {
        start -= since_local_hour(start, tz);
    }
    let mut out = Vec::new();
    while start < to.0 {
        out.push(Timestamp(start));
        let mut next = start + HOUR_MS;
        while since_local_hour(next, tz) != 0 {
            next += HOUR_MS - since_local_hour(next, tz);
        }
        start = next;
    }
    out
}

/// The bucket of `starts` that holds `at`, `None` when `at` is outside
/// `[from, to)`.
///
/// Invariant: `Some(i)` means `starts[i] ≤ at` and `at < starts[i + 1]` (or
/// `at < to` for the last bucket).
pub fn index(starts: &[Timestamp], from: Timestamp, to: Timestamp, at: Timestamp) -> Option<usize> {
    if at < from || at >= to {
        return None;
    }
    match starts.partition_point(|start| *start <= at) {
        0 => None,
        n => Some(n - 1),
    }
}

/// The hour of the week `at` falls in, in `tz`: Monday 00:00–01:00 is 0,
/// Sunday 23:00–24:00 is 167.
///
/// Invariant: the result is `< WEEK_HOURS`.
pub fn hour_of_week(at: Timestamp, tz: Tz) -> usize {
    let local = local(at, tz);
    local.weekday().num_days_from_monday() as usize * 24 + local.hour() as usize
}

/// `at` as RFC 3339 text with `tz`'s offset at that instant (`Z` for UTC),
/// to the second.
pub fn format_local(at: Timestamp, tz: Tz) -> String {
    local(at, tz).to_rfc3339_opts(SecondsFormat::Secs, true)
}

#[cfg(test)]
mod tests;
