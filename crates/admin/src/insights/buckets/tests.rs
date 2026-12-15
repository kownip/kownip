//! Buckets in a time zone, across summer time changes.

use super::*;

const HOUR_MS: i64 = 60 * 60 * 1000;

fn at(text: &str) -> Timestamp {
    Timestamp(
        DateTime::parse_from_rfc3339(text)
            .expect("time")
            .timestamp_millis(),
    )
}

fn date(y: i32, m: u32, d: u32) -> NaiveDate {
    NaiveDate::from_ymd_opt(y, m, d).expect("date")
}

/// Checks the invariants of [`starts`] and [`index`] for one range.
fn check(from: Timestamp, to: Timestamp, tz: Tz, bucket: Bucket) -> Vec<Timestamp> {
    let starts = starts(from, to, tz, bucket);
    assert!(!starts.is_empty());
    assert!(starts[0] <= from);
    assert!(starts.windows(2).all(|w| w[0] < w[1]));
    assert!(starts.iter().all(|s| *s < to));
    // Every hour of the range is in exactly one bucket, the one whose span
    // holds it.
    let mut t = from;
    while t < to {
        let i = index(&starts, from, to, t).expect("in range");
        assert!(starts[i] <= t);
        if let Some(next) = starts.get(i + 1) {
            assert!(t < *next);
        }
        t = Timestamp(t.0 + HOUR_MS / 2);
    }
    assert_eq!(index(&starts, from, to, to), None);
    assert_eq!(index(&starts, from, to, Timestamp(from.0 - 1)), None);
    starts
}

#[test]
fn bucket_size_follows_the_span() {
    let day = 24 * HOUR_MS;
    assert_eq!(bucket_for(1), Bucket::Hour);
    assert_eq!(bucket_for(48 * HOUR_MS), Bucket::Hour);
    assert_eq!(bucket_for(48 * HOUR_MS + 1), Bucket::Day);
    assert_eq!(bucket_for(62 * day), Bucket::Day);
    assert_eq!(bucket_for(62 * day + 1), Bucket::Week);
    assert_eq!(bucket_for(275 * day), Bucket::Week);
    assert_eq!(bucket_for(275 * day + 1), Bucket::Month);
}

#[test]
fn hours_follow_the_zones_clock() {
    // A zone half an hour off UTC: buckets start at :30 UTC, on its own whole hours.
    let tz: Tz = "Asia/Kolkata".parse().unwrap();
    let starts = check(
        at("2026-06-01T10:10:00Z"),
        at("2026-06-01T13:00:00Z"),
        tz,
        Bucket::Hour,
    );
    let local: Vec<String> = starts.iter().map(|s| format_local(*s, tz)).collect();
    assert_eq!(
        local,
        [
            "2026-06-01T15:00:00+05:30",
            "2026-06-01T16:00:00+05:30",
            "2026-06-01T17:00:00+05:30",
            "2026-06-01T18:00:00+05:30",
        ]
    );
}

#[test]
fn hours_across_the_changes_in_berlin() {
    let tz: Tz = "Europe/Berlin".parse().unwrap();
    // Spring: 02:00 does not exist.
    let spring = check(
        at("2026-03-29T00:30:00Z"),
        at("2026-03-29T02:30:00Z"),
        tz,
        Bucket::Hour,
    );
    let local: Vec<String> = spring.iter().map(|s| format_local(*s, tz)).collect();
    assert_eq!(
        local,
        [
            "2026-03-29T01:00:00+01:00",
            "2026-03-29T03:00:00+02:00",
            "2026-03-29T04:00:00+02:00"
        ]
    );
    // Autumn: 02:00 happens twice, two buckets.
    let autumn = check(
        at("2026-10-24T23:30:00Z"),
        at("2026-10-25T02:30:00Z"),
        tz,
        Bucket::Hour,
    );
    let local: Vec<String> = autumn.iter().map(|s| format_local(*s, tz)).collect();
    assert_eq!(
        local,
        [
            "2026-10-25T01:00:00+02:00",
            "2026-10-25T02:00:00+02:00",
            "2026-10-25T02:00:00+01:00",
            "2026-10-25T03:00:00+01:00"
        ]
    );
}

#[test]
fn days_across_the_spring_change_in_berlin() {
    let tz: Tz = "Europe/Berlin".parse().unwrap();
    let starts = check(
        at("2026-03-27T12:00:00Z"),
        at("2026-03-31T00:00:00Z"),
        tz,
        Bucket::Day,
    );
    let local: Vec<String> = starts.iter().map(|s| format_local(*s, tz)).collect();
    assert_eq!(
        local,
        [
            "2026-03-27T00:00:00+01:00",
            "2026-03-28T00:00:00+01:00",
            "2026-03-29T00:00:00+01:00",
            "2026-03-30T00:00:00+02:00",
            "2026-03-31T00:00:00+02:00",
        ]
    );
    // The day of the change is 23 hours long.
    assert_eq!(starts[3].0 - starts[2].0, 23 * HOUR_MS);
}

#[test]
fn days_across_the_autumn_change_in_berlin() {
    let tz: Tz = "Europe/Berlin".parse().unwrap();
    let starts = check(
        at("2026-10-24T00:00:00Z"),
        at("2026-10-27T00:00:00Z"),
        tz,
        Bucket::Day,
    );
    assert_eq!(format_local(starts[1], tz), "2026-10-25T00:00:00+02:00");
    assert_eq!(format_local(starts[2], tz), "2026-10-26T00:00:00+01:00");
    assert_eq!(starts[2].0 - starts[1].0, 25 * HOUR_MS);
    // 02:30 local happens twice on the 25th; both are in that day.
    let first = at("2026-10-25T00:30:00Z");
    let second = at("2026-10-25T01:30:00Z");
    let to = at("2026-10-27T00:00:00Z");
    assert_eq!(index(&starts, starts[0], to, first), Some(1));
    assert_eq!(index(&starts, starts[0], to, second), Some(1));
}

#[test]
fn a_skipped_midnight_starts_the_day_at_the_first_minute() {
    // Chile moves to summer time at midnight: 2026-09-06 has no 00:00.
    let tz: Tz = "America/Santiago".parse().unwrap();
    let start = day_start(date(2026, 9, 6), tz);
    assert_eq!(local_date(start, tz), date(2026, 9, 6));
    assert_eq!(format_local(start, tz), "2026-09-06T01:00:00-03:00");
    assert_eq!(start.0 - day_start(date(2026, 9, 5), tz).0, 24 * HOUR_MS);
    check(
        at("2026-09-01T00:00:00Z"),
        at("2026-09-10T00:00:00Z"),
        tz,
        Bucket::Day,
    );
}

#[test]
fn a_repeated_midnight_starts_the_day_at_the_first_one() {
    // Cuba leaves summer time at 01:00, back to 00:00: 2026-11-01 has
    // midnight twice.
    let tz: Tz = "America/Havana".parse().unwrap();
    let start = day_start(date(2026, 11, 1), tz);
    assert_eq!(format_local(start, tz), "2026-11-01T00:00:00-04:00");
    assert_eq!(day_start(date(2026, 11, 2), tz).0 - start.0, 25 * HOUR_MS);
}

#[test]
fn weeks_start_on_monday_and_months_on_the_first() {
    let tz: Tz = "Europe/Berlin".parse().unwrap();
    // Wednesday 2026-03-25 to Tuesday 2026-04-07.
    let weeks = check(
        at("2026-03-25T10:00:00Z"),
        at("2026-04-07T10:00:00Z"),
        tz,
        Bucket::Week,
    );
    let local: Vec<String> = weeks.iter().map(|s| format_local(*s, tz)).collect();
    assert_eq!(
        local,
        [
            "2026-03-23T00:00:00+01:00",
            "2026-03-30T00:00:00+02:00",
            "2026-04-06T00:00:00+02:00",
        ]
    );
    let months = check(
        at("2025-11-15T00:00:00Z"),
        at("2026-04-02T00:00:00Z"),
        tz,
        Bucket::Month,
    );
    let local: Vec<String> = months.iter().map(|s| format_local(*s, tz)).collect();
    assert_eq!(
        local,
        [
            "2025-11-01T00:00:00+01:00",
            "2025-12-01T00:00:00+01:00",
            "2026-01-01T00:00:00+01:00",
            "2026-02-01T00:00:00+01:00",
            "2026-03-01T00:00:00+01:00",
            "2026-04-01T00:00:00+02:00",
        ]
    );
}

#[test]
fn utc_starts_print_with_z() {
    let starts = check(
        at("2026-01-01T05:00:00Z"),
        at("2026-01-02T05:00:00Z"),
        Tz::UTC,
        Bucket::Day,
    );
    assert_eq!(format_local(starts[0], Tz::UTC), "2026-01-01T00:00:00Z");
    assert_eq!(starts.len(), 2);
}

#[test]
fn hours_of_the_week_are_local() {
    let tz: Tz = "Europe/Berlin".parse().unwrap();
    // Monday 2026-03-30 00:30 in Berlin is Sunday 22:30 UTC.
    assert_eq!(hour_of_week(at("2026-03-29T22:30:00Z"), tz), 0);
    assert_eq!(
        hour_of_week(at("2026-03-29T22:30:00Z"), Tz::UTC),
        6 * 24 + 22
    );
    assert_eq!(hour_of_week(at("2026-04-05T21:59:00Z"), tz), WEEK_HOURS - 1);
}
