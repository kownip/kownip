//! The history rules, one at a time.

use super::*;

const MIN: i64 = 60_000;
const HOUR: i64 = 60 * MIN;

fn t(ms: i64) -> Timestamp {
    Timestamp(1_800_000_000_000 + ms)
}

fn row(id: &str, user: &str, owner: &str, started: i64, last_seen: i64) -> Row {
    Row {
        session_id: id.to_string(),
        user_id: user.to_string(),
        owner_kind: "movie".to_string(),
        owner_id: owner.to_string(),
        mode: MODE_REMUX.to_string(),
        started_at: t(started),
        last_seen_at: t(last_seen),
        duration_ms: 100 * MIN,
        ..Row::default()
    }
}

fn reading(position: i64, watched: bool, updated: i64) -> Reading {
    Reading {
        position_ms: position,
        duration_ms: 100 * MIN,
        watched,
        updated_at: t(updated),
    }
}

fn seen(last_seen: i64, bytes: i64, liveness: Liveness) -> Seen {
    Seen {
        last_seen_at: t(last_seen),
        bytes,
        liveness,
        stopped: false,
    }
}

#[test]
fn start_position_is_zero_without_a_row_or_for_a_watched_title() {
    assert_eq!(start_position(None), 0);
    assert_eq!(start_position(Some(&reading(5 * MIN, false, 0))), 5 * MIN);
    assert_eq!(start_position(Some(&reading(95 * MIN, true, 0))), 0);
    assert_eq!(start_position(Some(&reading(-4, false, 0))), 0);
}

#[test]
fn watch_time_is_forward_movement_capped_at_wall_time() {
    // Moved 10 minutes in 20 minutes of requests.
    assert_eq!(watch_ms(0, 10 * MIN, t(0), t(20 * MIN)), 10 * MIN);
    // Moved 50 minutes (a seek forward) in 20 minutes: capped.
    assert_eq!(watch_ms(0, 50 * MIN, t(0), t(20 * MIN)), 20 * MIN);
    // Moved back: nothing.
    assert_eq!(watch_ms(30 * MIN, 10 * MIN, t(0), t(20 * MIN)), 0);
    // A clock that went back gives no wall time.
    assert_eq!(watch_ms(0, 10 * MIN, t(5), t(0)), 0);
    // Every pair keeps 0 ≤ watch ≤ wall and watch ≤ moved.
    for (start, end, wall) in [(0, 0, 0), (5, 3, 100), (0, i64::MAX, 7), (i64::MIN, 0, 9)] {
        let w = watch_ms(start, end, t(0), t(wall));
        assert!((0..=wall).contains(&w), "{start} {end} {wall}: {w}");
        assert!(w <= end.saturating_sub(start).max(0));
    }
}

#[test]
fn completion_is_watched_while_open_or_ninety_percent() {
    assert!(!completed(100 * MIN, None));
    assert!(completed(100 * MIN, Some(&reading(10 * MIN, true, 0))));
    assert!(completed(100 * MIN, Some(&reading(90 * MIN, false, 0))));
    assert!(!completed(
        100 * MIN,
        Some(&reading(90 * MIN - 1, false, 0))
    ));
    // The session's duration is unknown: the saved one counts.
    assert!(completed(0, Some(&reading(95 * MIN, false, 0))));
    // Neither knows the duration.
    let no_duration = Reading {
        duration_ms: 0,
        ..reading(95 * MIN, false, 0)
    };
    assert!(!completed(0, Some(&no_duration)));
}

#[test]
fn end_reading_is_the_sessions_own() {
    let start = t(10 * MIN);
    // A row written before the session opened is not its.
    assert_eq!(
        end_reading(start, None, Some(reading(50 * MIN, true, 0))),
        None
    );
    let fresh = reading(40 * MIN, false, 20 * MIN);
    assert_eq!(end_reading(start, None, Some(fresh)), Some(fresh));
    // A later session's start reading wins over the row now.
    let at_switch = reading(30 * MIN, false, 15 * MIN);
    assert_eq!(
        end_reading(start, Some(Some(at_switch)), Some(fresh)),
        Some(at_switch)
    );
    // A later session found no row: this one saved nothing.
    assert_eq!(end_reading(start, Some(None), Some(fresh)), None);
}

#[test]
fn close_sets_the_end_values() {
    let mut open = row("s", "u", "m", 0, 30 * MIN);
    open.start_position_ms = 10 * MIN;
    open.bytes = 5;
    let closed = close(
        &open,
        Some(&reading(35 * MIN, false, 30 * MIN)),
        REASON_IDLE,
    );
    assert_eq!(closed.ended_at, Some(open.last_seen_at));
    assert_eq!(closed.end_position_ms, 35 * MIN);
    assert_eq!(closed.watch_ms, 25 * MIN);
    assert!(!closed.completed);
    assert_eq!(closed.bytes, 5);
    assert_eq!(closed.end_reason, REASON_IDLE);
    // No reading: the end is the start, nothing watched.
    let bare = close(&open, None, REASON_EXPIRED);
    assert_eq!(bare.end_position_ms, 10 * MIN);
    assert_eq!(bare.watch_ms, 0);
    assert!(bare.ended_at.unwrap() >= bare.started_at);
}

#[test]
fn a_progress_save_after_the_last_request_is_activity() {
    // A 20 s film read whole in its first 100 ms, then played to the end:
    // the last progress save, not the last request, ends the session.
    let mut open = row("s", "u", "m", 0, 100);
    open.duration_ms = 20_000;
    let measured = measure(&open, Some(&reading(20_000, true, 21_000)));
    assert_eq!(measured.last_seen_at, t(21_000));
    assert_eq!(measured.ended_at, None);
    assert_eq!(measured.watch_ms, 20_000);
    assert!(measured.completed);
    let closed = close(&open, Some(&reading(20_000, true, 21_000)), REASON_IDLE);
    assert_eq!(closed.ended_at, Some(t(21_000)));
    // An older save never moves the last request back.
    assert_eq!(
        measure(&open, Some(&reading(0, false, 50))).last_seen_at,
        t(100)
    );
}

#[test]
fn step_follows_the_table() {
    let open = row("s", "u", "m", 0, MIN);
    let mut closed = open.clone();
    closed.ended_at = Some(closed.last_seen_at);
    use Liveness::*;
    let same = |l| seen(MIN, 0, l);
    let newer = |l| seen(2 * MIN, 10, l);
    assert_eq!(step(&open, Some(&newer(Live))), Step::Update);
    assert_eq!(step(&open, Some(&same(Live))), Step::Keep);
    assert_eq!(step(&open, Some(&same(Dropped))), Step::Close);
    assert_eq!(step(&open, Some(&same(Expired))), Step::Close);
    assert_eq!(step(&open, Some(&same(Over))), Step::Close);
    assert_eq!(step(&open, None), Step::Close);
    assert_eq!(step(&closed, Some(&newer(Live))), Step::Reopen);
    assert_eq!(step(&closed, Some(&newer(Dropped))), Step::Close);
    assert_eq!(step(&closed, Some(&newer(Expired))), Step::Close);
    assert_eq!(step(&closed, Some(&newer(Over))), Step::Close);
    // A closed row still reads progress until the registry lets go of it.
    assert_eq!(step(&closed, Some(&same(Dropped))), Step::Refresh);
    assert_eq!(step(&closed, Some(&same(Expired))), Step::Refresh);
    assert_eq!(step(&closed, Some(&same(Over))), Step::Refresh);
    assert_eq!(step(&closed, None), Step::Forget);
}

#[test]
fn open_close_reopen_close() {
    // Open at 0, requests until 20 min, then quiet: the pass closes it.
    let mut r = row("s", "u", "m", 0, 0);
    let s = seen(20 * MIN, 100, Liveness::Live);
    assert_eq!(step(&r, Some(&s)), Step::Update);
    r = advance(&r, Some(&s), Step::Update);
    assert_eq!((r.last_seen_at, r.bytes), (t(20 * MIN), 100));
    let quiet = seen(20 * MIN, 100, Liveness::Dropped);
    assert_eq!(step(&r, Some(&quiet)), Step::Close);
    r = close(
        &advance(&r, Some(&quiet), Step::Close),
        Some(&reading(15 * MIN, false, 20 * MIN)),
        REASON_IDLE,
    );
    assert_eq!(r.ended_at, Some(t(20 * MIN)));
    assert_eq!(r.watch_ms, 15 * MIN);

    // The player comes back: the row reopens with the newer values.
    let back = seen(40 * MIN, 300, Liveness::Live);
    assert_eq!(step(&r, Some(&back)), Step::Reopen);
    r = advance(&r, Some(&back), Step::Reopen);
    assert_eq!(r.ended_at, None);
    assert_eq!((r.last_seen_at, r.bytes), (t(40 * MIN), 300));

    // Quiet again: the close computes everything again from the start.
    let gone = seen(40 * MIN, 300, Liveness::Expired);
    assert_eq!(step(&r, Some(&gone)), Step::Close);
    r = close(
        &advance(&r, Some(&gone), Step::Close),
        Some(&reading(92 * MIN, false, 40 * MIN)),
        REASON_EXPIRED,
    );
    assert_eq!(r.ended_at, Some(t(40 * MIN)));
    // Moved 92 minutes in 40 minutes of requests: capped.
    assert_eq!(r.watch_ms, 40 * MIN);
    assert!(r.completed);
    // Closed and let go by the registry: final.
    assert_eq!(step(&r, None), Step::Forget);
}

#[test]
fn a_reopened_row_has_no_reason_and_a_close_sets_one() {
    let mut r = row("s", "u", "m", 0, MIN);
    r = close(&r, None, REASON_IDLE);
    assert_eq!(r.end_reason, REASON_IDLE);
    let back = seen(5 * MIN, 1, Liveness::Live);
    r = advance(&r, Some(&back), Step::Reopen);
    assert_eq!((r.ended_at, r.end_reason.as_str()), (None, ""));
}

#[test]
fn the_end_reason_follows_its_priority() {
    let mut s = seen(MIN, 0, Liveness::Dropped);
    assert_eq!(end_reason(Some(&s), false, false), REASON_IDLE);
    s.liveness = Liveness::Expired;
    assert_eq!(end_reason(Some(&s), false, false), REASON_EXPIRED);
    s.liveness = Liveness::Over;
    assert_eq!(end_reason(Some(&s), false, false), REASON_EXPIRED);
    assert_eq!(end_reason(None, false, false), REASON_EXPIRED);
    // A later session replaces an idle one.
    s.liveness = Liveness::Dropped;
    assert_eq!(end_reason(Some(&s), false, true), REASON_REPLACED);
    // A crash outranks it, and a stop outranks everything.
    assert_eq!(end_reason(None, true, true), REASON_CRASHED);
    s.stopped = true;
    assert_eq!(end_reason(Some(&s), true, true), REASON_STOPPED);
}

#[test]
fn refresh_takes_only_a_save_not_older_than_the_row() {
    let mut r = row("s", "u", "m", 0, 10 * MIN);
    r.start_position_ms = 0;
    let r = close(&r, Some(&reading(10 * MIN, false, 10 * MIN)), REASON_IDLE);
    // No news: unchanged, and a reading that is gone changes nothing.
    assert_eq!(refresh(&r, Some(&reading(10 * MIN, false, 10 * MIN))), r);
    assert_eq!(refresh(&r, Some(&reading(3 * MIN, false, 9 * MIN))), r);
    assert_eq!(refresh(&r, None), r);
    // A save of the same millisecond with a later position counts.
    let same = refresh(&r, Some(&reading(12 * MIN, false, 10 * MIN)));
    assert_eq!(same.end_position_ms, 12 * MIN);
    // The player saved 20:00 at 20 min with no media request.
    let later = refresh(&r, Some(&reading(20 * MIN, false, 20 * MIN)));
    assert_eq!(later.end_position_ms, 20 * MIN);
    assert_eq!(later.ended_at, Some(t(20 * MIN)));
    assert_eq!(later.watch_ms, 20 * MIN);
    assert_eq!(later.end_reason, REASON_IDLE);
    // An open row is not refreshed.
    let open = row("o", "u", "m", 0, MIN);
    assert_eq!(
        refresh(&open, Some(&reading(5 * MIN, false, 5 * MIN))),
        open
    );
}

#[test]
fn advance_never_moves_back() {
    let mut r = row("s", "u", "m", 0, 10 * MIN);
    r.bytes = 50;
    let stale = seen(5 * MIN, 10, Liveness::Live);
    let next = advance(&r, Some(&stale), Step::Update);
    assert_eq!((next.last_seen_at, next.bytes), (t(10 * MIN), 50));
    assert_eq!(next.started_at, r.started_at);
}

fn watched(mut r: Row, watch: i64, done: bool) -> Row {
    r.watch_ms = watch;
    r.completed = done;
    r
}

#[test]
fn sessions_group_into_viewings() {
    let rows = vec![
        // u1 on m1: two sessions an hour apart, then one two days later.
        watched(row("a", "u1", "m1", 0, 10 * MIN), 10 * MIN, false),
        watched(row("b", "u1", "m1", HOUR, HOUR + 30 * MIN), 25 * MIN, false),
        watched(row("c", "u1", "m1", 50 * HOUR, 51 * HOUR), 20 * MIN, false),
        // u2 on m1 at the same time as u1: a viewing of its own.
        watched(row("d", "u2", "m1", 0, MIN), 20_000, false),
        // u1 on m2: completed, then started again right away.
        watched(row("e", "u1", "m2", 0, 90 * MIN), 90 * MIN, true),
        watched(row("f", "u1", "m2", 91 * MIN, 92 * MIN), 10_000, false),
    ];
    let views = viewings(&rows);
    let groups: Vec<Vec<&str>> = views
        .iter()
        .map(|v| {
            v.sessions
                .iter()
                .map(|i| rows[*i].session_id.as_str())
                .collect()
        })
        .collect();
    assert_eq!(
        groups,
        vec![vec!["a", "b"], vec!["d"], vec!["e"], vec!["f"], vec!["c"]]
    );
    // a+b: 35 minutes, a play; the method is b's (most watch time).
    assert_eq!(views[0].watch_ms, 35 * MIN);
    assert!(views[0].play);
    assert_eq!(rows[views[0].method].session_id, "b");
    // d: 20 s, not a play.
    assert!(!views[1].play);
    // e completed: a play; f is 10 s, not one.
    assert!(views[2].play && views[2].completed);
    assert!(!views[3].play);
    // Every row is in exactly one viewing.
    let mut all: Vec<usize> = views.iter().flat_map(|v| v.sessions.clone()).collect();
    all.sort();
    assert_eq!(all, (0..rows.len()).collect::<Vec<_>>());
}

#[test]
fn the_gap_is_measured_from_the_previous_last_request() {
    let base = row("a", "u", "m", 0, 2 * HOUR);
    // Exactly 24 hours after the last request: the same viewing.
    let same = row("b", "u", "m", 26 * HOUR, 27 * HOUR);
    assert!(!starts_new_viewing(&base, &same));
    let later = row("c", "u", "m", 26 * HOUR + 1, 27 * HOUR);
    assert!(starts_new_viewing(&base, &later));
}

#[test]
fn a_play_is_thirty_seconds_or_a_completion() {
    assert!(!is_play(29_999, false));
    assert!(is_play(30_000, false));
    assert!(is_play(0, true));
}

#[test]
fn the_method_tie_goes_to_the_first_session() {
    let mut a = watched(row("a", "u", "m", 0, MIN), MIN, false);
    a.mode = MODE_TRANSCODE.to_string();
    let b = watched(row("b", "u", "m", 2 * MIN, 3 * MIN), MIN, false);
    let rows = vec![b, a];
    let views = viewings(&rows);
    assert_eq!(views.len(), 1);
    assert_eq!(rows[views[0].method].mode, MODE_TRANSCODE);
}

/// The same rules on generated inputs.
mod props;
