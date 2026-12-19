//! The insights arithmetic on generated inputs (verify-playback-history):
//! buckets in every time zone, plays per bucket, the rankings, and the rows
//! the range read loads. Each test checks the real functions.

use std::collections::{BTreeMap, HashSet};

use chrono::{Datelike as _, NaiveDate, NaiveTime, TimeZone as _};
use chrono_tz::Tz;
use proptest::prelude::*;

use moss_platform::timestamp::Timestamp;
use moss_playback::history::logic::{self, Row, MODE_REMUX, MODE_TRANSCODE, VIEWING_GAP_MS};

use crate::insights::buckets::{self, Bucket, RANGE_MAX_MS, WEEK_HOURS};
use crate::insights::compute::{self, Filter, Play, Sort, Stat};

const MIN: i64 = 60_000;
const HOUR: i64 = 60 * MIN;
const DAY: i64 = 24 * HOUR;
/// 1970-01-01 and 2100-01-01.
const YEAR_1970: i64 = 0;
const YEAR_2100: i64 = 4_102_444_800_000;
/// A fixed epoch for the history rows (2027-01-15).
const T0: i64 = 1_800_000_000_000;

/// `cases` per test, or `PROPTEST_CASES` when it is set (proptest reads it
/// only for its default config). The rejects allowed grow with the cases, so
/// a long run of a test that rejects inputs does not stop early.
fn config(cases: u32) -> ProptestConfig {
    let cases = std::env::var("PROPTEST_CASES")
        .ok()
        .and_then(|n| n.parse().ok())
        .unwrap_or(cases);
    ProptestConfig {
        cases,
        max_global_rejects: 1024.max(2 * cases),
        // Findings are kept as tests in the source, not in files beside it.
        failure_persistence: None,
        ..ProptestConfig::default()
    }
}

fn at(text: &str) -> Timestamp {
    Timestamp(
        chrono::DateTime::parse_from_rfc3339(text)
            .expect("time")
            .timestamp_millis(),
    )
}

// --- buckets ----------------------------------------------------------------------

/// Zones and instants where the calendar does something odd: a skipped
/// date (Apia and Fakaofo 2011, Kwajalein 1993), midnight changes (Santiago,
/// Cairo, Beirut, Havana), half-hour and 2-hour changes (Lord Howe, Troll),
/// large jumps (Casey, and Vostok's 7 hours back as January 1994 ended), a
/// change of seconds at midnight (Monrovia 1972).
const ODD_ZONES: [&str; 14] = [
    "Pacific/Apia",
    "Pacific/Fakaofo",
    "Pacific/Kwajalein",
    "America/Santiago",
    "Africa/Cairo",
    "Asia/Beirut",
    "America/Havana",
    "Australia/Lord_Howe",
    "Antarctica/Troll",
    "Antarctica/Casey",
    "Antarctica/Vostok",
    "Africa/Monrovia",
    "America/Sao_Paulo",
    "Europe/Berlin",
];

const ODD_TIMES: [&str; 7] = [
    "1972-01-07T00:00:00Z",
    "2011-12-29T00:00:00Z",
    "1993-08-20T00:00:00Z",
    "2011-12-30T00:00:00Z",
    "2009-10-18T00:00:00Z",
    "2016-03-26T00:00:00Z",
    "2026-10-25T00:00:00Z",
];

fn tz() -> impl Strategy<Value = Tz> {
    prop_oneof![
        proptest::sample::select(chrono_tz::TZ_VARIANTS.to_vec()),
        proptest::sample::select(ODD_ZONES.to_vec()).prop_map(|name| name.parse::<Tz>().unwrap()),
    ]
}

/// An instant from 1970 to 2100, often near an odd day.
fn instant() -> impl Strategy<Value = Timestamp> {
    prop_oneof![
        (YEAR_1970..YEAR_2100).prop_map(Timestamp),
        (
            proptest::sample::select(ODD_TIMES.to_vec()),
            -70 * DAY..10 * DAY
        )
            .prop_map(|(text, offset)| Timestamp(at(text).0 + offset)),
    ]
}

/// A span for each bucket size, as `parse_range` accepts it.
fn span() -> impl Strategy<Value = i64> {
    prop_oneof![
        1..=buckets::HOUR_MAX_MS,
        buckets::HOUR_MAX_MS + 1..=buckets::DAY_MAX_MS,
        buckets::DAY_MAX_MS + 1..=buckets::WEEK_MAX_MS,
        buckets::WEEK_MAX_MS + 1..=RANGE_MAX_MS,
    ]
}

/// The first date of the bucket after the one that starts on `date`: the
/// next day, the next Monday or the first of the next month, or the first
/// date after it that has an instant when the zone skipped it.
fn next_bucket_date(date: NaiveDate, bucket: Bucket, tz: Tz) -> NaiveDate {
    let mut next = match bucket {
        Bucket::Hour | Bucket::Day => date + chrono::Days::new(1),
        Bucket::Week => date + chrono::Days::new(7),
        Bucket::Month => date + chrono::Months::new(1),
    };
    while !has_instants(next, tz) {
        next = next.succ_opt().unwrap();
    }
    next
}

/// Checks every invariant of `starts` and `index` for one range; `Err`
/// names the first one broken.
fn check_range(
    from: Timestamp,
    to: Timestamp,
    tz: Tz,
    probes: &[i64],
) -> Result<(), TestCaseError> {
    let bucket = buckets::bucket_for(to.0 - from.0);
    let starts = buckets::starts(from, to, tz, bucket);
    prop_assert!(!starts.is_empty(), "no bucket");
    prop_assert!(starts[0] <= from, "the first bucket starts after from");
    prop_assert!(
        starts.windows(2).all(|w| w[0] < w[1]),
        "starts not strictly increasing"
    );
    prop_assert!(starts.iter().all(|s| *s < to), "a start at or after to");
    for start in &starts {
        if bucket == Bucket::Hour {
            // An hour bucket starts at a whole hour of the zone's clock,
            // except the first one, which starts at the last whole hour
            // before `from` (a whole hour too).
            let local = chrono::DateTime::parse_from_rfc3339(&buckets::format_local(*start, tz))
                .expect("local time");
            prop_assert!(
                chrono::Timelike::minute(&local) == 0 && chrono::Timelike::second(&local) == 0,
                "an hour bucket starts at {}",
                local
            );
        }
        let date = buckets::local_date(*start, tz);
        prop_assert_eq!(
            buckets::bucket_date(date, bucket),
            date,
            "a {} bucket starts on {}, not the first day of its {}",
            bucket.as_str(),
            date,
            bucket.as_str()
        );
    }
    // Covered: each bucket ends where the next day, week or month begins on
    // the zone's clock, however much the clock moved inside it (Vostok went
    // back 7 hours in 1994), and the last one holds the rest of the range.
    let mut ends: Vec<Timestamp> = starts[1..].to_vec();
    ends.push(to);
    for (i, (start, end)) in starts.iter().zip(&ends).enumerate() {
        if bucket == Bucket::Hour {
            // The clock reads a whole hour again within two hours, an offset
            // change of part of an hour (Lord Howe) included.
            prop_assert!(
                end.0 - start.0 <= 2 * HOUR,
                "hour bucket {} of {} ({} in {}) is {} min long",
                i,
                starts.len(),
                buckets::format_local(*start, tz),
                tz.name(),
                (end.0 - start.0) / MIN
            );
            continue;
        }
        let next = next_bucket_date(buckets::local_date(*start, tz), bucket, tz);
        if i + 1 < starts.len() {
            prop_assert_eq!(
                buckets::local_date(*end, tz),
                next,
                "bucket {} of {} ({} in {}) is not followed by the next {}",
                i,
                starts.len(),
                buckets::format_local(*start, tz),
                tz.name(),
                bucket.as_str()
            );
        } else {
            prop_assert!(
                buckets::local_date(Timestamp(to.0 - 1), tz) < next,
                "the last bucket ({} in {}) runs into {}: the list stops before the range ends",
                buckets::format_local(*start, tz),
                tz.name(),
                next
            );
        }
    }
    let span = to.0 - from.0;
    let mut instants: Vec<Timestamp> = probes
        .iter()
        .map(|p| Timestamp(from.0 + p.rem_euclid(span)))
        .collect();
    instants.extend([from, Timestamp(to.0 - 1)]);
    for at in instants {
        let i = buckets::index(&starts, from, to, at);
        prop_assert!(i.is_some(), "an instant of the range in no bucket");
        let i = i.unwrap();
        prop_assert!(starts[i] <= at && at < ends[i]);
    }
    prop_assert_eq!(buckets::index(&starts, from, to, to), None);
    prop_assert_eq!(
        buckets::index(&starts, from, to, Timestamp(from.0 - 1)),
        None
    );
    Ok(())
}

/// Whether some minute of `date` exists in `tz`.
fn has_instants(date: NaiveDate, tz: Tz) -> bool {
    (0..24 * 60).any(|m| {
        let time = NaiveTime::MIN + chrono::Duration::minutes(m);
        !matches!(
            tz.from_local_datetime(&date.and_time(time)),
            chrono::LocalResult::None
        )
    })
}

proptest! {
    #![proptest_config(config(1024))]

    /// The bucket starts of any range in any zone, a skipped date included, are strictly increasing, cover the whole range, and put each instant in exactly one bucket.
    #[test]
    fn prop_starts_cover_the_range_in_any_zone(
        tz in tz(),
        from in instant(),
        span in span(),
        probes in proptest::collection::vec(any::<i64>(), 16),
    ) {
        let to = Timestamp(from.0 + span);
        check_range(from, to, tz, &probes)?;
    }

    /// A date that has any instant starts on that date, before the next date starts.
    #[test]
    fn prop_day_start_is_the_dates_first_instant(tz in tz(), at in instant()) {
        let date = buckets::local_date(at, tz);
        let start = buckets::day_start(date, tz);
        prop_assert!(start <= at, "the day of an instant starts after it");
        prop_assert_eq!(buckets::local_date(start, tz), date);
        let next = date.succ_opt().unwrap();
        if has_instants(next, tz) {
            prop_assert!(start < buckets::day_start(next, tz));
        }
    }

    /// The hour of the week is one of the 168.
    #[test]
    fn prop_hour_of_week_is_in_the_grid(tz in tz(), at in instant()) {
        prop_assert!(buckets::hour_of_week(at, tz) < WEEK_HOURS);
    }
}

/// The local dates of `year` on which `tz` changes its offset (the UTC
/// offset at local noon differs from the day before), and the dates
/// around them.
fn change_dates(tz: Tz, year: i32) -> Vec<NaiveDate> {
    use chrono::Offset as _;
    let offset = |date: NaiveDate| {
        let noon = date.and_hms_opt(12, 0, 0).unwrap().and_utc();
        tz.offset_from_utc_datetime(&noon.naive_utc())
            .fix()
            .local_minus_utc()
    };
    let mut out = Vec::new();
    let mut date = NaiveDate::from_ymd_opt(year, 1, 2).unwrap();
    while date.year() == year {
        let before = date.pred_opt().unwrap();
        if offset(date) != offset(before) {
            out.extend([
                before.pred_opt().unwrap(),
                before,
                date,
                date.succ_opt().unwrap(),
            ]);
        }
        date = date.succ_opt().unwrap();
    }
    out
}

proptest! {
    #![proptest_config(config(512))]

    /// On and around the days a zone changes its offset, a date that has any instant starts at its first instant: the start is on that date, the instant before it is on an earlier date, and the next date starts later.
    #[test]
    fn prop_day_start_on_change_days(
        tz in tz(),
        year in 1970..2100i32,
        pick in any::<proptest::sample::Index>(),
    ) {
        let dates = change_dates(tz, year);
        prop_assume!(!dates.is_empty());
        let date = dates[pick.index(dates.len())];
        prop_assume!(has_instants(date, tz));
        let start = buckets::day_start(date, tz);
        prop_assert_eq!(buckets::local_date(start, tz), date, "{} in {}", date, tz.name());
        prop_assert!(
            buckets::local_date(Timestamp(start.0 - 1), tz) < date,
            "{} in {} starts at {}, after its first instant",
            date,
            tz.name(),
            buckets::format_local(start, tz)
        );
        let next = date.succ_opt().unwrap();
        if has_instants(next, tz) {
            prop_assert!(start < buckets::day_start(next, tz));
        }
    }
}

/// Pacific/Apia skipped 2011-12-30: a day range over it still has a bucket
/// for every day that exists (`starts` used to stop at the skipped date and
/// put the rest of the range in its last bucket).
#[test]
fn prop_starts_cover_a_skipped_date() {
    let tz: Tz = "Pacific/Apia".parse().unwrap();
    let from = at("2011-12-28T12:00:00Z");
    let to = Timestamp(from.0 + 10 * DAY);
    check_range(from, to, tz, &[]).unwrap();
}

/// Antarctica/Vostok set its clock back 7 hours, from +07 to -00, as January
/// 1994 ended: that month is 751 hours long, and a month range over it has
/// one bucket per month all the same.
#[test]
fn prop_starts_cover_a_seven_hour_change_back() {
    let tz: Tz = "Antarctica/Vostok".parse().unwrap();
    let from = at("1993-08-20T00:00:00Z");
    let to = Timestamp(from.0 + buckets::WEEK_MAX_MS + 1);
    let starts = buckets::starts(from, to, tz, Bucket::Month);
    let january = starts
        .iter()
        .position(|s| *s == at("1994-01-01T00:00:00+07:00"))
        .expect("January 1994 starts at its local midnight");
    assert_eq!(
        starts[january + 1],
        at("1994-02-01T00:00:00Z"),
        "February 1994 starts at its local midnight"
    );
    check_range(from, to, tz, &[]).unwrap();
}

/// Africa/Monrovia moved from -00:44:30 to GMT at local midnight as 1972-01-07
/// began, so that date's first instant is 00:44:30, not a whole minute.
#[test]
fn prop_day_start_on_a_change_of_seconds() {
    let tz: Tz = "Africa/Monrovia".parse().unwrap();
    let date = NaiveDate::from_ymd_opt(1972, 1, 7).unwrap();
    assert_eq!(buckets::day_start(date, tz), at("1972-01-07T00:44:30Z"));
}

// --- plays and series ----------------------------------------------------------------

/// A history row; times on a half-hour grid over a few days so sessions of
/// one user and title overlap, follow each other and cross the 24-hour gap.
fn history_row() -> impl Strategy<Value = Row> {
    (
        (0..2usize, 0..2usize, 0..2usize, 0..2usize),
        0..(5 * 48i64),
        0..(30 * 2i64),
        0..8i64,
        any::<bool>(),
        any::<bool>(),
    )
        .prop_map(
            |((user, kind, owner, library), start, length, watch, completed, remux)| {
                // A 15-second grid: the 30-second threshold and ties happen.
                let watch_ms = watch * 15_000;
                let started_at = Timestamp(T0 + start * 30 * MIN);
                let last_seen_at = Timestamp(started_at.0 + length * 30 * MIN);
                let episode = kind == 1;
                Row {
                    user_id: format!("u{user}"),
                    owner_kind: if episode { "episode" } else { "movie" }.to_string(),
                    owner_id: format!("o{owner}"),
                    series_id: if episode {
                        format!("s{owner}")
                    } else {
                        String::new()
                    },
                    library_id: format!("l{library}"),
                    mode: if remux { MODE_REMUX } else { MODE_TRANSCODE }.to_string(),
                    started_at,
                    last_seen_at,
                    ended_at: Some(last_seen_at),
                    watch_ms,
                    completed,
                    ..Row::default()
                }
            },
        )
}

fn history() -> impl Strategy<Value = Vec<Row>> {
    proptest::collection::vec(history_row(), 0..24).prop_map(|mut rows| {
        for (i, row) in rows.iter_mut().enumerate() {
            row.session_id = format!("s{i:02}");
        }
        rows
    })
}

/// Sessions of one user on one title: overlaps and 24-hour gaps are common.
fn one_title() -> impl Strategy<Value = Vec<Row>> {
    proptest::collection::vec(history_row(), 2..8).prop_map(|mut rows| {
        for (i, row) in rows.iter_mut().enumerate() {
            row.session_id = format!("s{i:02}");
            row.user_id = "u0".to_string();
            row.owner_kind = "movie".to_string();
            row.owner_id = "o0".to_string();
            row.series_id = String::new();
        }
        rows
    })
}

/// A filter over the history's days, sometimes for one library or user.
fn filter() -> impl Strategy<Value = Filter> {
    (
        0..(6 * 48i64),
        1..(6 * 48i64),
        proptest::option::of(0..2usize),
        proptest::option::of(0..2usize),
    )
        .prop_map(|(from, span, library, user)| {
            let from = Timestamp(T0 - DAY + from * 30 * MIN);
            Filter {
                from,
                to: Timestamp(from.0 + span * 30 * MIN),
                library_id: library.map(|l| format!("l{l}")),
                user_id: user.map(|u| format!("u{u}")),
            }
        })
}

proptest! {
    #![proptest_config(config(1024))]

    /// Every play of the range counts in exactly one bucket, the per-bucket plays add up to the total both ways, and each viewing gives at most one play.
    #[test]
    fn prop_plays_add_up_per_bucket(rows in history(), filter in filter(), tz in tz()) {
        let plays = compute::plays(&rows, &filter);
        let expected = logic::viewings(&rows)
            .iter()
            .filter(|v| v.play && filter.admits(&rows[v.first()]))
            .count();
        prop_assert_eq!(plays.len(), expected);
        let bucket = buckets::bucket_for(filter.to.0 - filter.from.0);
        let starts = buckets::starts(filter.from, filter.to, tz, bucket);
        for play in &plays {
            prop_assert!(filter.from <= play.started_at && play.started_at < filter.to);
            prop_assert!(buckets::index(&starts, filter.from, filter.to, play.started_at).is_some());
        }
        let series = compute::playback_series(&plays, &starts, filter.from, filter.to);
        prop_assert_eq!(series.len(), starts.len());
        let by_kind: i64 = series.iter().map(|p| p.movie_plays + p.episode_plays).sum();
        let by_method: i64 = series.iter().map(|p| p.direct_plays + p.direct_stream_plays + p.transcode_plays).sum();
        prop_assert_eq!(by_kind, plays.len() as i64);
        prop_assert_eq!(by_method, plays.len() as i64);
        let watch: i64 = plays.iter().map(|p| p.watch_ms).sum();
        let by_kind_watch: i64 = series.iter().map(|p| p.movie_watch_ms + p.episode_watch_ms).sum();
        let by_method_watch: i64 = series.iter().map(|p| p.direct_watch_ms + p.transcode_watch_ms).sum();
        prop_assert_eq!(by_kind_watch, watch);
        prop_assert_eq!(by_method_watch, watch);
        let hours = compute::hours(&plays, tz);
        prop_assert_eq!(hours.len(), WEEK_HOURS);
        prop_assert_eq!(hours.iter().sum::<i64>(), plays.len() as i64);
    }

    /// Per-title stats count each keyed play once, the rankings are orderings of them, and `unfinished` keeps exactly the titles with enough plays.
    #[test]
    fn prop_stats_and_rankings(rows in history(), filter in filter(), min in 0..4i64) {
        let plays = compute::plays(&rows, &filter);
        let stats = compute::stats(&plays, Play::title);
        let keyed = plays.iter().filter(|p| p.title().is_some()).count() as i64;
        prop_assert_eq!(stats.values().map(|s| s.plays).sum::<i64>(), keyed);
        for (key, stat) in &stats {
            let of_key: Vec<&Play> = plays.iter().filter(|p| p.title().as_ref() == Some(key)).collect();
            let users: HashSet<&str> = of_key.iter().map(|p| p.user_id.as_str()).collect();
            prop_assert_eq!(stat.plays, of_key.len() as i64);
            prop_assert_eq!(stat.watch_ms, of_key.iter().map(|p| p.watch_ms).sum::<i64>());
            prop_assert_eq!(stat.completed, of_key.iter().filter(|p| p.completed).count() as i64);
            prop_assert_eq!(stat.viewers, users.len() as i64);
            prop_assert!(stat.viewers >= 1 && stat.viewers <= stat.plays);
        }
        for sort in [Sort::Plays, Sort::Watch, Sort::Viewers] {
            let ranked = compute::ranked(&stats, sort);
            prop_assert_eq!(ranked.len(), stats.len());
            let keys: HashSet<_> = ranked.iter().map(|(k, _)| k.clone()).collect();
            prop_assert_eq!(keys.len(), stats.len());
            let key = |s: &Stat| match sort {
                Sort::Plays => (s.plays, s.watch_ms, s.viewers),
                Sort::Watch => (s.watch_ms, s.plays, s.viewers),
                Sort::Viewers => (s.viewers, s.plays, s.watch_ms),
            };
            for pair in ranked.windows(2) {
                let (a, b) = (key(&pair[0].1), key(&pair[1].1));
                prop_assert!(a > b || (a == b && pair[0].0 < pair[1].0));
            }
        }
        let unfinished = compute::unfinished(&stats, min);
        let wanted: BTreeMap<_, _> = stats.iter().filter(|(_, s)| s.plays >= min).collect();
        prop_assert_eq!(unfinished.len(), wanted.len());
        for pair in unfinished.windows(2) {
            let (a, b) = (&pair[0].1, &pair[1].1);
            // a's share of unfinished plays is at least b's.
            prop_assert!((a.plays - a.completed) * b.plays >= (b.plays - b.completed) * a.plays);
        }
    }

    /// The median lies between the smallest and largest value and is the middle of the sorted list.
    #[test]
    fn prop_median_is_the_middle(mut values in proptest::collection::vec(-DAY..DAY, 0..16)) {
        let mut sorted = values.clone();
        sorted.sort();
        let median = compute::median(&mut values);
        match sorted.len() {
            0 => prop_assert_eq!(median, None),
            n => {
                let m = median.unwrap();
                prop_assert!(sorted[0] <= m && m <= sorted[n - 1]);
                let expected = if n % 2 == 1 {
                    sorted[n / 2]
                } else {
                    (sorted[n / 2 - 1] + sorted[n / 2]) / 2
                };
                prop_assert_eq!(m, expected);
            }
        }
    }
}

// --- the range read ----------------------------------------------------------------------

/// The rows `history::Store::range` selects, as its SQL reads: the sessions
/// that started in the range, and for each user and title with one of them,
/// the last session that started before the range.
fn loaded(rows: &[Row], from: Timestamp, to: Timestamp, user: Option<&str>) -> Vec<Row> {
    let title = |r: &Row| (r.user_id.clone(), r.owner_kind.clone(), r.owner_id.clone());
    let key = |r: &Row| (r.started_at, r.session_id.clone());
    let wanted = |r: &Row| user.is_none_or(|u| r.user_id == u);
    rows.iter()
        .filter(|r| wanted(r) && r.started_at < to)
        .filter(|r| {
            if r.started_at >= from {
                return true;
            }
            let in_range = rows
                .iter()
                .any(|o| title(o) == title(r) && o.started_at >= from && o.started_at < to);
            let later_before = rows
                .iter()
                .any(|o| title(o) == title(r) && o.started_at < from && key(o) > key(r));
            in_range && !later_before
        })
        .cloned()
        .collect()
}

/// The plays of `filter` from the rows the range read loads, and from the
/// whole history up to `to`.
fn plays_both_ways(rows: &[Row], filter: &Filter) -> (Vec<Play>, Vec<Play>) {
    let subset = loaded(rows, filter.from, filter.to, filter.user_id.as_deref());
    let whole: Vec<Row> = rows
        .iter()
        .filter(|r| r.started_at < filter.to)
        .cloned()
        .collect();
    (
        compute::plays(&subset, filter),
        compute::plays(&whole, filter),
    )
}

proptest! {
    #![proptest_config(config(2048))]

    /// The rows the range read loads give the same plays as the whole history (the promise of `history::Store::range`).
    #[test]
    fn prop_range_read_groups_like_the_whole_history(
        rows in prop_oneof![history(), one_title()],
        filter in filter(),
    ) {
        let (subset, whole) = plays_both_ways(&rows, &filter);
        prop_assert_eq!(subset, whole);
    }
}

/// The counterexample of finding F6 (fixed: the range read keeps the last
/// session before the range), as steps: Q plays a film from
/// T−2h to T+1min, P plays it inside Q from T−1h to T−1min, X plays it from
/// T+24h. The whole history has X follow P by more than 24 h, a new
/// viewing; the read for a range from T+24h skips P, so X follows Q and is
/// no play of the range.
#[test]
fn prop_range_read_keeps_the_previous_session() {
    let t = T0;
    let row = |id: &str, start: i64, last: i64| Row {
        session_id: id.to_string(),
        user_id: "u".to_string(),
        owner_kind: "movie".to_string(),
        owner_id: "m".to_string(),
        library_id: "l".to_string(),
        mode: MODE_REMUX.to_string(),
        started_at: Timestamp(start),
        last_seen_at: Timestamp(last),
        ended_at: Some(Timestamp(last)),
        watch_ms: 10 * MIN,
        ..Row::default()
    };
    let rows = vec![
        row("q", t - 2 * HOUR, t + MIN),
        row("p", t - HOUR, t - MIN),
        row("x", t + DAY, t + DAY + HOUR),
    ];
    let filter = Filter {
        from: Timestamp(t + DAY),
        to: Timestamp(t + 2 * DAY),
        ..Filter::default()
    };
    let (subset, whole) = plays_both_ways(&rows, &filter);
    assert_eq!(whole.len(), 1, "the whole history has X as a play");
    assert_eq!(subset, whole);
}

proptest! {
    #![proptest_config(config(48))]

    /// The SQL of `history::Store::range` selects exactly the rows the rule above describes, at its boundaries too.
    #[test]
    fn prop_range_sql_selects_the_rule(
        rows in history(),
        filter in filter(),
        edges in proptest::option::of((any::<proptest::sample::Index>(), any::<proptest::sample::Index>())),
    ) {
        // Often a range whose ends fall on the rows' own times: `from` at a
        // row's last request plus the 24-hour gap, `to` at a row's start.
        let filter = match edges {
            Some((a, b)) if !rows.is_empty() => {
                let from = Timestamp(rows[a.index(rows.len())].last_seen_at.0 + VIEWING_GAP_MS);
                let to = rows[b.index(rows.len())].started_at;
                if from < to { Filter { from, to, ..filter } } else { Filter { from: to, to: from, ..filter } }
            }
            _ => filter,
        };
        let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        runtime.block_on(async {
            let db = moss_platform::db::dbtest::open_test_db().await;
            let store = moss_playback::history::Store::new(db.db().clone());
            for row in &rows {
                store.save(row).await.expect("save");
            }
            let got = store
                .range(filter.from, filter.to, filter.user_id.as_deref())
                .await
                .expect("range");
            let mut expected = loaded(&rows, filter.from, filter.to, filter.user_id.as_deref());
            expected.sort_by(|a, b| (a.started_at, &a.session_id).cmp(&(b.started_at, &b.session_id)));
            let ids = |rows: &[Row]| rows.iter().map(|r| r.session_id.clone()).collect::<Vec<_>>();
            prop_assert_eq!(ids(&got), ids(&expected));
            prop_assert_eq!(got, expected);
            Ok(())
        })?;
    }
}

// --- the range parameters ----------------------------------------------------------

/// An RFC 3339 query value for `at`.
fn rfc3339(at: i64) -> String {
    chrono::DateTime::from_timestamp_millis(at)
        .expect("time")
        .to_rfc3339_opts(chrono::SecondsFormat::Millis, true)
}

proptest! {
    #![proptest_config(config(512))]

    /// `parse_range` accepts exactly the ranges `InsightsRange` allows: `to` cut to now (now when absent), `from` 30 days before `to` when absent, `from < to`, at most 3660 days, a known zone (UTC when absent), and the bucket of the span.
    #[test]
    fn prop_parse_range_follows_the_rules(
        now in YEAR_1970 + crate::insights::http::DEFAULT_SPAN_MS..YEAR_2100,
        from in proptest::option::of(prop_oneof![
            4 => -RANGE_MAX_MS - DAY..RANGE_MAX_MS + DAY,
            // The edges: an empty range and the longest one, each side.
            1 => prop::sample::select(vec![-1, 0, 1, RANGE_MAX_MS - 1, RANGE_MAX_MS, RANGE_MAX_MS + 1]),
        ]),
        to in proptest::option::of(prop_oneof![3 => -DAY..DAY, 1 => -1i64..=1]),
        tz in proptest::option::of(prop_oneof![
            4 => (0..chrono_tz::TZ_VARIANTS.len()).prop_map(|i| chrono_tz::TZ_VARIANTS[i].name().to_string()),
            1 => Just("Mars/Olympus".to_string()),
            1 => Just(" ".to_string()),
        ]),
    ) {
        use crate::insights::http::{parse_range, DEFAULT_SPAN_MS};
        // Times near `now`: `to` within a day of it, `from` within the
        // longest range (and a day) before `to`.
        let to_at = to.map(|d| now + d);
        let from_at = from.map(|d| to_at.unwrap_or(now) - d);
        let mut query = Vec::new();
        if let Some(at) = from_at { query.push(format!("from={}", rfc3339(at))); }
        if let Some(at) = to_at { query.push(format!("to={}", rfc3339(at))); }
        if let Some(name) = &tz { query.push(format!("tz={}", name.replace(' ', "%20").replace('+', "%2B"))); }
        let parsed = moss_platform::api::Query::parse(&query.join("&")).expect("query");
        let got = parse_range(&parsed, Timestamp(now));

        let want_to = to_at.map_or(now, |at| at.min(now));
        let want_from = from_at.unwrap_or(want_to - DEFAULT_SPAN_MS);
        let name = tz.as_deref().map(str::trim).filter(|n| !n.is_empty()).unwrap_or("UTC");
        let zone_ok = name.parse::<Tz>().is_ok();
        let valid = zone_ok && want_from < want_to && want_to - want_from <= RANGE_MAX_MS;
        match got {
            Ok(range) => {
                prop_assert!(valid, "accepted an invalid range");
                prop_assert_eq!(range.to, Timestamp(want_to));
                prop_assert_eq!(range.from, Timestamp(want_from));
                prop_assert!(range.from < range.to && range.to.0 <= now);
                prop_assert!(range.to.0 - range.from.0 <= RANGE_MAX_MS);
                prop_assert_eq!(range.bucket, buckets::bucket_for(range.to.0 - range.from.0));
                prop_assert_eq!(range.tz.name(), name);
            }
            Err(_) => prop_assert!(!valid, "refused a valid range"),
        }
    }
}

// --- the detail, people, history and library helpers ---------------------------------

/// A user list for the people order: few names so ties and case clashes
/// happen.
fn person_keys() -> impl Strategy<Value = Vec<compute::PersonKey>> {
    proptest::collection::vec(
        (
            proptest::sample::select(vec!["ann", "Ann", "bob", "Bobby", "cy", ""]),
            0..4i64,
            0..4i64,
            0..4i64,
        ),
        0..10,
    )
    .prop_map(|list| {
        list.into_iter()
            .enumerate()
            .map(|(i, (name, plays, watch, seen))| compute::PersonKey {
                id: format!("u{i}"),
                name: name.to_string(),
                plays,
                watch_ms: watch,
                last_seen_at: Timestamp(seen),
            })
            .collect()
    })
}

fn people_sort() -> impl Strategy<Value = compute::PeopleSort> {
    use compute::PeopleSort::*;
    proptest::sample::select(vec![Watch, Plays, LastSeen, Name])
}

proptest! {
    #![proptest_config(config(512))]

    /// The hour of day and the day of week counts regroup the hour-of-week grid: each adds up to the plays, and each equals a count taken straight from the play's local time.
    #[test]
    fn prop_by_hour_and_weekday_regroup_the_grid(rows in history(), filter in filter(), tz in tz()) {
        use chrono::{TimeZone as _, Timelike as _};
        let plays = compute::plays(&rows, &filter);
        let week = compute::hours(&plays, tz);
        let by_hour = compute::by_hour(&week);
        let by_weekday = compute::by_weekday(&week);
        prop_assert_eq!(by_hour.len(), 24);
        prop_assert_eq!(by_weekday.len(), 7);
        prop_assert_eq!(by_hour.iter().sum::<i64>(), plays.len() as i64);
        prop_assert_eq!(by_weekday.iter().sum::<i64>(), plays.len() as i64);
        for (h, got) in by_hour.iter().enumerate() {
            let direct = plays
                .iter()
                .filter(|p| tz.timestamp_millis_opt(p.started_at.0).unwrap().hour() as usize == h)
                .count() as i64;
            prop_assert_eq!(*got, direct);
        }
        for (d, got) in by_weekday.iter().enumerate() {
            let direct = plays
                .iter()
                .filter(|p| {
                    tz.timestamp_millis_opt(p.started_at.0).unwrap().weekday().num_days_from_monday() as usize == d
                })
                .count() as i64;
            prop_assert_eq!(*got, direct);
        }
    }

    /// First plays: one delay per added title, never negative, present exactly when a play of the title started at or after it was added (the earliest one); the five classes add up to the titles added, and a delay lands in the class its length names.
    #[test]
    fn prop_first_play_distribution(
        rows in history(),
        filter in filter(),
        added in proptest::collection::vec((0..2usize, any::<bool>(), 0..(6 * 48i64)), 0..8),
    ) {
        let plays = compute::plays(&rows, &filter);
        let added: Vec<(compute::TitleKey, Timestamp)> = added
            .into_iter()
            .map(|(owner, movie, at)| {
                let key = if movie {
                    compute::TitleKey { kind: "movie", id: format!("o{owner}") }
                } else {
                    compute::TitleKey { kind: "series", id: format!("s{owner}") }
                };
                (key, Timestamp(T0 - DAY + at * 30 * MIN))
            })
            .collect();
        let delays = compute::first_play_delays(&added, &plays);
        prop_assert_eq!(delays.len(), added.len());
        for ((key, added_at), delay) in added.iter().zip(&delays) {
            let first = plays
                .iter()
                .filter(|p| p.title().as_ref() == Some(key) && p.started_at >= *added_at)
                .map(|p| p.started_at.0 - added_at.0)
                .min();
            prop_assert_eq!(*delay, first);
            prop_assert!(delay.is_none_or(|d| d >= 0));
        }
        let split = compute::first_play_split(&delays);
        prop_assert_eq!(split.iter().sum::<i64>(), added.len() as i64);
        prop_assert_eq!(split[4], delays.iter().filter(|d| d.is_none()).count() as i64);
        let (played, _) = compute::first_plays(&added, &plays);
        prop_assert_eq!(played, added.len() as i64 - split[4]);
    }

    /// A delay is counted in the shortest class that holds it: a day, 7 days, 30 days, longer.
    #[test]
    fn prop_first_play_split_classes(delay in prop_oneof![0..40 * DAY, Just(DAY), Just(DAY + 1), Just(7 * DAY), Just(7 * DAY + 1), Just(30 * DAY), Just(30 * DAY + 1)]) {
        let split = compute::first_play_split(&[Some(delay)]);
        let class = if delay <= DAY { 0 } else if delay <= 7 * DAY { 1 } else if delay <= 30 * DAY { 2 } else { 3 };
        let mut want = [0; 5];
        want[class] = 1;
        prop_assert_eq!(split, want);
    }

    /// Decades: multiples of 10 in increasing order, each year in its own decade, and unknown years (0 or less) left out.
    #[test]
    fn prop_decades(years in proptest::collection::vec(-5..2100i64, 0..30)) {
        let got = compute::decades(years.clone());
        let known = years.iter().filter(|y| **y > 0).count() as i64;
        prop_assert_eq!(got.iter().map(|(_, n)| n).sum::<i64>(), known);
        for pair in got.windows(2) {
            prop_assert!(pair[0].0 < pair[1].0);
        }
        for (decade, count) in &got {
            prop_assert_eq!(decade % 10, 0);
            let direct = years.iter().filter(|y| **y > 0 && **y / 10 * 10 == *decade).count() as i64;
            prop_assert_eq!(*count, direct);
        }
    }

    /// The people order: a permutation of the people whose name contains `q` (ignoring case), the same whatever order they came in, and sorted by the chosen key with ties on the others.
    #[test]
    fn prop_people_order(
        people in person_keys(),
        q in proptest::sample::select(vec!["", "an", "B", "zz", "BOB"]),
        sort in people_sort(),
    ) {
        let got = compute::people_order(&people, q, sort);
        let mut reversed = people.clone();
        reversed.reverse();
        prop_assert_eq!(&got, &compute::people_order(&reversed, q, sort));
        let wanted: HashSet<&str> = people
            .iter()
            .filter(|p| p.name.to_lowercase().contains(&q.to_lowercase()))
            .map(|p| p.id.as_str())
            .collect();
        prop_assert_eq!(got.iter().map(|p| p.id.as_str()).collect::<HashSet<_>>(), wanted.clone());
        prop_assert_eq!(got.len(), wanted.len());
        for pair in got.windows(2) {
            let (a, b) = (&pair[0], &pair[1]);
            match sort {
                compute::PeopleSort::Watch => prop_assert!((a.watch_ms, a.plays) >= (b.watch_ms, b.plays)),
                compute::PeopleSort::Plays => prop_assert!((a.plays, a.watch_ms) >= (b.plays, b.watch_ms)),
                compute::PeopleSort::LastSeen => prop_assert!(a.last_seen_at >= b.last_seen_at),
                compute::PeopleSort::Name => prop_assert!(a.name.to_lowercase() <= b.name.to_lowercase()),
            }
            prop_assert!(a.id != b.id);
        }
    }

    /// A page is a run of the list: skips `offset`, holds at most `limit`, and pages of equal size cover the list once.
    #[test]
    fn prop_page_is_a_run(len in 0..30usize, offset in 0..40usize, limit in 1..12usize) {
        let items: Vec<usize> = (0..len).collect();
        let got = compute::page(items.clone(), offset, limit);
        prop_assert!(got.len() <= limit);
        prop_assert_eq!(&got[..], &items[offset.min(len)..(offset + limit).min(len)]);
        let mut all = Vec::new();
        let mut at = 0;
        loop {
            let chunk = compute::page(items.clone(), at, limit);
            if chunk.is_empty() { break; }
            at += chunk.len();
            all.extend(chunk);
        }
        prop_assert_eq!(all, items);
    }

    /// Walking the history list by cursor, and by skipping whole pages, visits each admitted session exactly once, newest first, never more than `limit` per page; `total` counts them all on each page, and `more` is true exactly when a session follows.
    #[test]
    fn prop_history_pages_cover_the_list_once(
        rows in history(),
        filter in filter(),
        client in proptest::option::of(Just("Unknown client".to_string())),
        mode in proptest::option::of(proptest::sample::select(vec![MODE_REMUX.to_string(), MODE_TRANSCODE.to_string()])),
        failed in proptest::option::of(any::<bool>()),
        limit in 1..6usize,
    ) {
        let sessions = compute::sessions(&rows, &filter);
        let hf = compute::HistoryFilter { title: None, client, mode, method: None, failed_start: failed };
        let mut expected: Vec<&Row> = sessions.iter().copied().filter(|r| hf.admits(r)).collect();
        expected.sort_by_key(|r| std::cmp::Reverse(compute::history_key(r)));
        let mut seen: Vec<&Row> = Vec::new();
        let mut after = None;
        loop {
            let compute::HistoryPage { rows: page, more, total } =
                compute::history_page(&sessions, &hf, after.as_ref(), 0, limit);
            let skipped = compute::history_page(&sessions, &hf, None, seen.len(), limit);
            prop_assert_eq!(&skipped.rows, &page);
            prop_assert_eq!((skipped.more, skipped.total), (more, total));
            prop_assert_eq!(total, expected.len());
            prop_assert!(page.len() <= limit);
            prop_assert_eq!(more, seen.len() + page.len() < expected.len());
            if let Some(last) = page.last() {
                after = Some(compute::history_key(last));
            }
            seen.extend(page);
            if !more { break; }
        }
        prop_assert_eq!(seen, expected);
    }

    /// The viewers of a title: one per user with a play, ordered by watch time then plays then id, cut at `limit`; the sums are the stats', the latest session names the last episode, and the furthest position is the largest end position among the sessions that count.
    #[test]
    fn prop_viewers(mut rows in history(), filter in filter(), limit in 1..4usize) {
        for (i, row) in rows.iter_mut().enumerate() {
            row.end_position_ms = (i as i64 * 7919) % 10_000;
            row.duration_ms = 10_000 + i as i64;
        }
        let plays = compute::plays(&rows, &filter);
        let sessions = compute::sessions(&rows, &filter);
        let Some(key) = plays.iter().find_map(Play::title) else { return Ok(()); };
        let of_title = compute::plays_of(&plays, &key);
        let of_sessions = compute::sessions_of(&sessions, &key);
        let all = compute::viewers(&of_title, &of_sessions, usize::MAX);
        let cut = compute::viewers(&of_title, &of_sessions, limit);
        prop_assert_eq!(&cut[..], &all[..limit.min(all.len())]);
        let users: HashSet<&str> = of_title.iter().map(|p| p.user_id.as_str()).collect();
        prop_assert_eq!(all.len(), users.len());
        prop_assert_eq!(all.iter().map(|v| v.plays).sum::<i64>(), of_title.len() as i64);
        prop_assert_eq!(all.iter().map(|v| v.watch_ms).sum::<i64>(), of_title.iter().map(|p| p.watch_ms).sum::<i64>());
        for pair in all.windows(2) {
            let (a, b) = (&pair[0], &pair[1]);
            prop_assert!((a.watch_ms, a.plays) > (b.watch_ms, b.plays) || ((a.watch_ms, a.plays) == (b.watch_ms, b.plays) && a.user_id < b.user_id));
        }
        for viewer in &all {
            prop_assert!(viewer.plays >= 1);
            let mine: Vec<&&Row> = of_sessions.iter().filter(|r| r.user_id == viewer.user_id).collect();
            prop_assert!(!mine.is_empty(), "a play's first session is a session of the user");
            let latest = mine
                .iter()
                .max_by_key(|r| (r.started_at, r.session_id.clone()))
                .unwrap();
            prop_assert_eq!(viewer.last_seen_at, mine.iter().map(|r| r.last_seen_at).max().unwrap());
            prop_assert_eq!(viewer.duration_ms, latest.duration_ms);
            let last_episode = (latest.owner_kind != "movie").then(|| latest.owner_id.clone());
            prop_assert_eq!(&viewer.last_episode, &last_episode);
            let furthest = mine
                .iter()
                .filter(|r| last_episode.as_ref().is_none_or(|id| *id == r.owner_id))
                .map(|r| r.end_position_ms)
                .max()
                .unwrap();
            prop_assert_eq!(viewer.furthest_position_ms, furthest);
        }
    }

    /// Plays and watch time per bucket add up to the plays of the title in the range.
    #[test]
    fn prop_plays_per_bucket_add_up(rows in history(), filter in filter(), tz in tz()) {
        let plays = compute::plays(&rows, &filter);
        let bucket = buckets::bucket_for(filter.to.0 - filter.from.0);
        let starts = buckets::starts(filter.from, filter.to, tz, bucket);
        let per = compute::plays_per_bucket(&plays, &starts, filter.from, filter.to);
        prop_assert_eq!(per.len(), starts.len());
        prop_assert_eq!(per.iter().map(|(n, _)| n).sum::<i64>(), plays.len() as i64);
        prop_assert_eq!(per.iter().map(|(_, w)| w).sum::<i64>(), plays.iter().map(|p| p.watch_ms).sum::<i64>());
    }
}
