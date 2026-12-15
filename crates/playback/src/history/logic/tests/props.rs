//! The history rules on generated inputs (verify-playback-history): each
//! invariant in `logic.rs`'s doc comments, checked on the real functions.

use proptest::prelude::*;

use super::super::*;

/// A fixed epoch, so the times stay realistic.
const T0: i64 = 1_800_000_000_000;
const MIN: i64 = 60_000;
const HOUR: i64 = 60 * MIN;
const DAY: i64 = 24 * HOUR;

fn config(cases: u32) -> ProptestConfig {
    ProptestConfig {
        cases,
        // Findings are kept as tests in the source, not in files beside it.
        failure_persistence: None,
        ..ProptestConfig::default()
    }
}

fn time() -> impl Strategy<Value = Timestamp> {
    (-3 * DAY..3 * DAY).prop_map(|ms| Timestamp(T0 + ms))
}

/// A duration; often 0 (unknown).
fn duration() -> impl Strategy<Value = i64> {
    prop_oneof![Just(0), -MIN..200 * MIN]
}

fn reading() -> impl Strategy<Value = Reading> {
    (-MIN..200 * MIN, duration(), any::<bool>(), time()).prop_map(
        |(position_ms, duration_ms, watched, updated_at)| Reading {
            position_ms,
            duration_ms,
            watched,
            updated_at,
        },
    )
}

fn liveness() -> impl Strategy<Value = Liveness> {
    prop_oneof![
        Just(Liveness::Live),
        Just(Liveness::Dropped),
        Just(Liveness::Expired),
        Just(Liveness::Over)
    ]
}

fn seen() -> impl Strategy<Value = Seen> {
    (time(), 0..10_000i64, liveness(), any::<bool>()).prop_map(
        |(last_seen_at, bytes, liveness, stopped)| Seen {
            last_seen_at,
            bytes,
            liveness,
            stopped,
        },
    )
}

/// A row as the recorder holds it: `last_seen_at ≥ started_at`, open or
/// closed at its last request.
fn tracked_row() -> impl Strategy<Value = Row> {
    (
        time(),
        0..DAY,
        0..200 * MIN,
        -MIN..200 * MIN,
        0..10_000i64,
        0..200 * MIN,
        any::<bool>(),
    )
        .prop_map(
            |(
                started_at,
                length,
                start_position_ms,
                end_position_ms,
                bytes,
                duration_ms,
                closed,
            )| {
                let last_seen_at = Timestamp(started_at.0 + length);
                Row {
                    session_id: "s".to_string(),
                    user_id: "u".to_string(),
                    owner_kind: "movie".to_string(),
                    owner_id: "m".to_string(),
                    mode: MODE_REMUX.to_string(),
                    duration_ms,
                    started_at,
                    last_seen_at,
                    ended_at: closed.then_some(last_seen_at),
                    start_position_ms,
                    end_position_ms,
                    bytes,
                    ..Row::default()
                }
            },
        )
}

/// The row with the fields `measure` may change put back, so the rest can
/// be compared.
fn fixed_fields(row: &Row) -> Row {
    Row {
        last_seen_at: Timestamp(0),
        ended_at: None,
        end_position_ms: 0,
        watch_ms: 0,
        completed: false,
        end_reason: String::new(),
        ..row.clone()
    }
}

fn newer(row: &Row, seen: Option<&Seen>) -> bool {
    seen.is_some_and(|s| s.last_seen_at > row.last_seen_at || s.bytes > row.bytes)
}

proptest! {
    #![proptest_config(config(512))]

    /// The start position of a session is never negative.
    #[test]
    fn prop_start_position_is_never_negative(reading in proptest::option::of(reading())) {
        prop_assert!(start_position(reading.as_ref()) >= 0);
    }

    /// Watch time is between 0 and both the wall-clock time and the forward move.
    #[test]
    fn prop_watch_ms_within_bounds(
        start in any::<i64>(),
        end in any::<i64>(),
        started in any::<i64>(),
        last in any::<i64>(),
    ) {
        let w = watch_ms(start, end, Timestamp(started), Timestamp(last));
        prop_assert!(w >= 0);
        prop_assert!(w <= last.saturating_sub(started).max(0));
        prop_assert!(w <= end.saturating_sub(start).max(0));
    }

    /// No end reading never completes; no duration on both sides never completes by position.
    #[test]
    fn prop_completed_needs_a_reading_and_a_duration(
        duration in duration(),
        end in reading(),
    ) {
        prop_assert!(!completed(duration, None));
        if duration <= 0 && end.duration_ms <= 0 && !end.watched {
            prop_assert!(!completed(duration, Some(&end)));
        }
        if end.watched {
            prop_assert!(completed(duration, Some(&end)));
        }
    }

    /// An end reading is never older than the session; a later session's start reading wins over the current one.
    #[test]
    fn prop_end_reading_is_the_sessions(
        started in time(),
        later in proptest::option::of(proptest::option::of(reading())),
        current in proptest::option::of(reading()),
    ) {
        let end = end_reading(started, later, current);
        if let Some(end) = end {
            prop_assert!(end.updated_at >= started);
        }
        if let Some(later) = later {
            prop_assert_eq!(end, later.filter(|r| r.updated_at >= started));
        } else {
            prop_assert_eq!(end, current.filter(|r| r.updated_at >= started));
        }
    }

    /// `measure` and `close` never lower `last_seen_at`, keep watch time within the wall time, and change only the end values.
    #[test]
    fn prop_measure_and_close_keep_their_invariants(
        row in tracked_row(),
        end in proptest::option::of(reading()),
    ) {
        // The reading as `end_reading` lets it through.
        let end = end.filter(|r| r.updated_at >= row.started_at);
        for (closing, next) in [
            (false, measure(&row, end.as_ref())),
            (true, close(&row, end.as_ref(), REASON_IDLE)),
        ] {
            prop_assert!(next.last_seen_at >= row.last_seen_at);
            prop_assert!(next.watch_ms >= 0);
            prop_assert!(next.watch_ms <= next.last_seen_at.0 - next.started_at.0);
            prop_assert_eq!(fixed_fields(&next), fixed_fields(&row));
            if closing {
                prop_assert_eq!(next.end_reason.as_str(), REASON_IDLE);
                prop_assert_eq!(next.ended_at, Some(next.last_seen_at));
                prop_assert!(next.started_at <= next.ended_at.unwrap());
            } else {
                prop_assert_eq!(next.ended_at, row.ended_at);
            }
        }
    }

    /// An open row is never forgotten; a closed one only when the registry let go of it and nothing is newer; `advance` never lowers a value.
    #[test]
    fn prop_step_and_advance_follow_the_table(
        row in tracked_row(),
        seen in proptest::option::of(seen()),
    ) {
        let step = step(&row, seen.as_ref());
        let open = row.ended_at.is_none();
        let liveness = seen.as_ref().map_or(Liveness::Over, |s| s.liveness);
        if step == Step::Forget {
            prop_assert!(!open);
            prop_assert!(seen.is_none());
            prop_assert!(!newer(&row, seen.as_ref()));
        }
        if !open && seen.is_none() {
            prop_assert_eq!(step, Step::Forget);
        }
        if open && liveness != Liveness::Live {
            prop_assert_eq!(step, Step::Close);
        }
        if !open && liveness == Liveness::Live {
            prop_assert_eq!(step, Step::Reopen);
        }
        if !open && liveness != Liveness::Live && seen.is_some() {
            let want = if newer(&row, seen.as_ref()) { Step::Close } else { Step::Refresh };
            prop_assert_eq!(step, want);
        }
        let next = advance(&row, seen.as_ref(), step);
        prop_assert!(next.last_seen_at >= row.last_seen_at);
        prop_assert!(next.bytes >= row.bytes);
        prop_assert_eq!(next.started_at, row.started_at);
        if step == Step::Reopen {
            prop_assert_eq!(next.ended_at, None);
            prop_assert_eq!(next.end_reason.as_str(), "");
        } else {
            prop_assert_eq!(next.ended_at, row.ended_at);
        }
    }

    /// A reason is always one of the five, and follows its priority: stopped, crashed, replaced, idle, expired.
    #[test]
    fn prop_end_reason_follows_its_priority(
        seen in proptest::option::of(seen()),
        left_open in any::<bool>(),
        replaced in any::<bool>(),
    ) {
        let reason = end_reason(seen.as_ref(), left_open, replaced);
        prop_assert!([REASON_STOPPED, REASON_IDLE, REASON_EXPIRED, REASON_REPLACED, REASON_CRASHED]
            .contains(&reason));
        let stopped = seen.as_ref().is_some_and(|s| s.stopped);
        let dropped = seen.as_ref().is_some_and(|s| s.liveness == Liveness::Dropped);
        let want = if stopped {
            REASON_STOPPED
        } else if left_open {
            REASON_CRASHED
        } else if replaced {
            REASON_REPLACED
        } else if dropped {
            REASON_IDLE
        } else {
            REASON_EXPIRED
        };
        prop_assert_eq!(reason, want);
    }

    /// `refresh` leaves an open row alone, never moves a closed row back, keeps its reason, and changes it only for a save not older than the row.
    #[test]
    fn prop_refresh_only_moves_a_closed_row_forward(
        row in tracked_row(),
        end in proptest::option::of(reading()),
    ) {
        let row = Row { end_reason: REASON_IDLE.to_string(), ..row };
        let end = end.filter(|r| r.updated_at >= row.started_at);
        let next = refresh(&row, end.as_ref());
        if row.ended_at.is_none() {
            prop_assert_eq!(&next, &row);
        } else {
            prop_assert!(next.last_seen_at >= row.last_seen_at);
            prop_assert!(next.ended_at >= row.ended_at);
            prop_assert_eq!(next.ended_at, Some(next.last_seen_at));
            prop_assert!(next.watch_ms <= next.last_seen_at.0 - next.started_at.0);
            prop_assert_eq!(next.end_reason.as_str(), REASON_IDLE);
            if end.is_none_or(|r| r.updated_at < row.last_seen_at) {
                prop_assert_eq!(&next, &row);
            }
        }
    }

    /// One row through many passes, as `Recorder::tick` applies them: values never go back, closed rows keep their bounds, and a forgotten row is closed and final.
    #[test]
    fn prop_a_row_through_many_passes(
        row in tracked_row(),
        passes in proptest::collection::vec(
            (proptest::option::of(seen()), proptest::option::of(reading())),
            1..24,
        ),
    ) {
        let mut row = Row { ended_at: None, ..row };
        for (seen, current) in passes {
            let before = row.clone();
            let step = step(&row, seen.as_ref());
            match step {
                Step::Keep => {}
                Step::Refresh => {
                    let end = end_reading(row.started_at, None, current);
                    row = refresh(&row, end.as_ref());
                }
                Step::Forget => {
                    prop_assert!(row.ended_at.is_some());
                    prop_assert!(!newer(&row, seen.as_ref()));
                    break;
                }
                Step::Reopen => row = advance(&row, seen.as_ref(), step),
                Step::Update | Step::Close => {
                    row = advance(&row, seen.as_ref(), step);
                    let end = end_reading(row.started_at, None, current);
                    row = if step == Step::Close {
                        close(&row, end.as_ref(), end_reason(seen.as_ref(), false, false))
                    } else {
                        measure(&row, end.as_ref())
                    };
                }
            }
            prop_assert!(row.last_seen_at >= before.last_seen_at);
            prop_assert!(row.bytes >= before.bytes);
            // The reason is set exactly while the row is closed.
            prop_assert_eq!(row.ended_at.is_some(), !row.end_reason.is_empty());
            if let Some(ended) = row.ended_at {
                prop_assert_eq!(ended, row.last_seen_at);
                prop_assert!(row.started_at <= ended);
                prop_assert!(row.watch_ms >= 0);
                prop_assert!(row.watch_ms <= ended.0 - row.started_at.0);
            }
        }
    }
}

// --- viewings ------------------------------------------------------------------

/// A history row. Times sit on a half-hour grid over four days and watch
/// times on a 15-second grid, so exact 24-hour gaps, the 30-second play
/// threshold and watch-time ties all happen.
fn history_row() -> impl Strategy<Value = Row> {
    (
        0..3usize,
        0..2usize,
        0..3usize,
        0..4 * 48i64,
        0..60i64,
        0..8i64,
        any::<bool>(),
        any::<bool>(),
    )
        .prop_map(
            |(user, kind, owner, start, length, watch, completed, remux)| {
                let started_at = Timestamp(T0 + start * 30 * MIN);
                let length = length * 30 * MIN;
                let watch_ms = watch * 15_000;
                Row {
                    user_id: format!("u{user}"),
                    owner_kind: ["movie", "episode"][kind].to_string(),
                    owner_id: format!("o{owner}"),
                    mode: if remux { MODE_REMUX } else { MODE_TRANSCODE }.to_string(),
                    started_at,
                    last_seen_at: Timestamp(started_at.0 + length),
                    ended_at: Some(Timestamp(started_at.0 + length)),
                    watch_ms,
                    completed,
                    ..Row::default()
                }
            },
        )
}

/// Rows with unique session ids.
fn history() -> impl Strategy<Value = Vec<Row>> {
    proptest::collection::vec(history_row(), 0..24).prop_map(|mut rows| {
        for (i, row) in rows.iter_mut().enumerate() {
            row.session_id = format!("s{i:02}");
        }
        rows
    })
}

fn title(row: &Row) -> (&str, &str, &str) {
    (&row.user_id, &row.owner_kind, &row.owner_id)
}

fn order(row: &Row) -> (Timestamp, &str) {
    (row.started_at, &row.session_id)
}

proptest! {
    #![proptest_config(config(512))]

    /// A session starts a new viewing exactly as `InsightsRange` defines it: more than 24 h after the previous one was last seen, or after one that completed; a play has 30 s of watch time or completed.
    #[test]
    fn prop_new_viewing_and_play_follow_the_definition(
        previous in history_row(),
        next in history_row(),
        gap in prop_oneof![Just(DAY), Just(DAY + 1), Just(DAY - 1), -DAY..3 * DAY],
        watch in prop_oneof![Just(30_000), Just(29_999), 0..120_000i64],
        done in any::<bool>(),
    ) {
        // The gap near and at the 24-hour boundary.
        let next = Row { started_at: Timestamp(previous.last_seen_at.0 + gap), ..next };
        let gap = next.started_at.0 - previous.last_seen_at.0;
        prop_assert_eq!(
            starts_new_viewing(&previous, &next),
            previous.completed || gap > 24 * HOUR
        );
        prop_assert_eq!(is_play(watch, done), done || watch >= 30_000);
    }

    /// Every session is in exactly one viewing, and each viewing follows the rules of `InsightsRange`.
    #[test]
    fn prop_viewings_partition_the_sessions(rows in history()) {
        let out = viewings(&rows);
        let mut seen = vec![0usize; rows.len()];
        for viewing in &out {
            prop_assert!(!viewing.sessions.is_empty());
            for i in &viewing.sessions {
                seen[*i] += 1;
            }
            let first = &rows[viewing.first()];
            for pair in viewing.sessions.windows(2) {
                let (a, b) = (&rows[pair[0]], &rows[pair[1]]);
                prop_assert_eq!(title(a), title(first));
                prop_assert_eq!(title(b), title(first));
                prop_assert!(order(a) < order(b));
            }
            let watch: i64 = viewing.sessions.iter().map(|i| rows[*i].watch_ms).sum();
            prop_assert_eq!(viewing.watch_ms, watch);
            prop_assert_eq!(
                viewing.completed,
                viewing.sessions.iter().any(|i| rows[*i].completed)
            );
            prop_assert_eq!(viewing.play, is_play(viewing.watch_ms, viewing.completed));
            prop_assert!(viewing.sessions.contains(&viewing.method));
            let best = viewing.sessions.iter().map(|i| rows[*i].watch_ms).max().unwrap();
            prop_assert_eq!(rows[viewing.method].watch_ms, best);
            let earliest = viewing
                .sessions
                .iter()
                .find(|i| rows[**i].watch_ms == best)
                .unwrap();
            prop_assert_eq!(viewing.method, *earliest);
        }
        prop_assert!(seen.iter().all(|n| *n == 1), "each session in exactly one viewing");
        for pair in out.windows(2) {
            prop_assert!(order(&rows[pair[0].first()]) <= order(&rows[pair[1].first()]));
        }
        // A session is first exactly when nothing of its user and title
        // started before it, or it starts a new viewing after the one just
        // before it.
        let firsts: Vec<usize> = out.iter().map(Viewing::first).collect();
        for (i, row) in rows.iter().enumerate() {
            let previous = rows
                .iter()
                .filter(|p| title(p) == title(row) && order(p) < order(row))
                .max_by(|a, b| order(a).cmp(&order(b)));
            let expect_first = previous.is_none_or(|p| starts_new_viewing(p, row));
            prop_assert_eq!(firsts.contains(&i), expect_first, "session {}", i);
        }
    }
}
