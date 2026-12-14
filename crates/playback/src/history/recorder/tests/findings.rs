//! Promises the recorder does not keep yet, replayed on the real recorder,
//! registry and database. Each is a finding of `verify-playback-history`
//! (`.agents/skills/verify-playback-history/SKILL.md`) and of its model
//! (`docs/tla/PlaybackHistoryRecorder.tla`). They are ignored so the suite
//! stays green; `check.sh` runs them with `--ignored` and expects each to fail
//! until the code is fixed.

use super::*;

/// F1. A session's last requests before its link expired are in its final
/// row. Here the registry sweeps the expired session (any `start`,
/// `snapshot` or `counts` call does) before the next pass reads it, so the
/// pass closes the row from what the pass before saw.
#[tokio::test]
#[ignore = "finding F1: the sweep takes an expired session before the pass reads its last requests"]
async fn finding_bytes_before_expiry_are_lost_when_the_sweep_comes_first() {
    let env = Env::new().await;
    let id = env.open("m1").await;
    // Playing: a pass stores 100 bytes at 50 minutes.
    env.at(50 * MIN);
    env.request(&id, 100);
    env.recorder.tick().await;
    assert_eq!(env.stored(&id).await.bytes, 100);
    // Still playing just before the link expires at 60 minutes.
    env.at(59 * MIN);
    env.request(&id, 50);
    // The link expires; the streams view lists the sessions, which sweeps.
    env.at(60 * MIN + 1_000);
    env.registry.snapshot(env.now());
    // The next passes close the row and forget it.
    env.at(60 * MIN + 20_000);
    env.recorder.tick().await;
    env.at(60 * MIN + 50_000);
    env.recorder.tick().await;
    assert_eq!(env.recorder.tracked(), 0);
    let row = env.stored(&id).await;
    assert!(row.ended_at.is_some());
    assert_eq!(
        row.bytes, 150,
        "the 50 bytes sent at 59 minutes are not in the final row"
    );
    assert_eq!(row.last_seen_at, Timestamp(T0 + 59 * MIN));
}

/// F3. A session's final row ends at the last position its player saved
/// before the link expired. Here the player plays from its buffer with no
/// media request: the row closes when the session drops, and the later saves
/// are never read, because a closed row whose session is dropped or expired
/// with no new request is kept or forgotten without a read.
#[tokio::test]
#[ignore = "finding F3: a position saved after the row closed is never stored when no media request follows"]
async fn finding_a_save_after_the_close_is_lost() {
    let env = Env::new().await;
    let id = env.open("m1").await;
    // The player fetches ahead, then plays from its buffer.
    env.at(MIN);
    env.request(&id, 100);
    env.save_position("m1", MIN, false).await;
    // Five quiet minutes: dropped, the pass closes the row at 1 minute.
    env.at(7 * MIN);
    env.recorder.tick().await;
    assert_eq!(env.stored(&id).await.end_position_ms, MIN);
    // The player keeps playing and saves; no media request comes.
    env.at(20 * MIN);
    env.save_position("m1", 20 * MIN, false).await;
    // The link expires; the closed row is forgotten.
    env.at(61 * MIN);
    env.recorder.tick().await;
    assert_eq!(env.recorder.tracked(), 0);
    let row = env.stored(&id).await;
    assert_eq!(
        row.end_position_ms,
        20 * MIN,
        "the save at 20 minutes is not in the final row"
    );
    assert_eq!(row.watch_ms, 20 * MIN);
}

/// F5. After a crash, a row left open ends where the next session of the
/// same user and title started, as a pass would end it (`later_start`).
/// `close_left_open` reads the current saved position for every row, so the
/// earlier row takes the later session's end, and its completion.
#[tokio::test]
#[ignore = "finding F5: close_left_open ends an earlier row with a later session's position"]
async fn finding_close_left_open_takes_a_later_sessions_position() {
    let env = Env::new().await;
    let first = env.open("m1").await;
    // Ten minutes in, the player switches quality: a second session opens
    // with the position saved by the first.
    env.at(10 * MIN);
    env.request(&first, 100);
    env.save_position("m1", 10 * MIN, false).await;
    let second = env.open("m1").await;
    // The second session plays to the end; the process dies before a pass
    // closed the first row.
    env.at(14 * MIN);
    env.request(&second, 100);
    env.save_position("m1", 99 * MIN, true).await;
    env.at(3 * 60 * MIN);
    let restarted = Recorder::new(
        env.store.clone(),
        Arc::new(Registry::new(
            Duration(30 * SECOND.0),
            Duration(300 * SECOND.0),
        )),
        Arc::clone(&env.progress),
    );
    assert_eq!(restarted.close_left_open().await.expect("close"), 2);
    let row = env.stored(&first).await;
    assert_eq!(
        row.end_position_ms,
        10 * MIN,
        "the first row ends where the second started"
    );
    assert!(
        !row.completed,
        "the second session completed, not the first"
    );
}
