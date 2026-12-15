//! The session registry tests, ported from
//! `internal/playback/sessions/sessions_test.go`.

use super::*;

const TEST_IDLE: i64 = 30;
const TEST_DROP: i64 = 300;

fn t0() -> Timestamp {
    // 2026-10-29T12:00:00Z
    Timestamp(1_793_275_200_000)
}

fn new_registry() -> Registry {
    Registry::new(secs(TEST_IDLE), secs(TEST_DROP))
}

fn secs(n: i64) -> Duration {
    Duration(n * 1_000_000_000)
}

fn start_at(registry: &Registry, now: Timestamp, mode: &str) -> String {
    registry.start(
        Session {
            user: User {
                id: "local".to_string(),
                name: "local".to_string(),
            },
            item: Item {
                id: "movie-1".to_string(),
                kind: "movie".to_string(),
                title: "Alien".to_string(),
                year: 1979,
                ..Item::default()
            },
            file_id: "file-1".to_string(),
            mode: mode.to_string(),
            expires_at: now.add(secs(3600)),
            ..Session::default()
        },
        now,
    )
}

#[test]
fn readers_hide_expired_sessions_without_a_sweep() {
    // Profile P5: the sweep runs at most once a second, so every reader must
    // treat an expired session as absent itself. Here the expired session is
    // still in the map when the readers are asked.
    let registry = new_registry();
    let id = start_at(&registry, t0(), "transcode");
    let expiry = t0().add(secs(3600));
    assert!(registry.touch(&id, expiry.sub(secs(1))));
    // A start one second before the check sets the sweep clock, so the pass is
    // not due yet.
    let live = start_at(&registry, expiry.sub(secs(1)), "remux");
    let now = expiry.add(Duration(500 * 1_000_000));

    assert_eq!(
        registry
            .inner
            .lock()
            .expect("sessions: lock")
            .sessions
            .len(),
        2,
        "the expired session is still held: the sweep is rate-limited"
    );
    let views = registry.snapshot(now);
    assert_eq!(views.len(), 1, "an expired session is not listed");
    assert_eq!(views[0].session.id, live, "the listed copy carries its id");
    assert_eq!(registry.counts(now), (1, 0), "counts skip the expired one");
    assert!(!registry.touch(&id, now), "touch after link expiry");
    // Bytes for an expired session are ignored the way they are for an
    // unknown one: nothing observes them.
    registry.add_bytes(&id, 10, now);
    assert_eq!(registry.snapshot(now).len(), 1);
    // Once the pass is due it drops the entry, and no answer changes.
    let later = now.add(secs(1));
    assert_eq!(registry.snapshot(later).len(), 1);
    assert_eq!(
        registry
            .inner
            .lock()
            .expect("sessions: lock")
            .sessions
            .len(),
        1,
        "the sweep dropped the expired session"
    );
}

#[test]
fn stop_ends_the_callers_session_and_says_whether_the_file_plays_on() {
    let registry = new_registry();
    let first = start_at(&registry, t0(), "transcode");
    let second = start_at(&registry, t0(), "transcode");

    assert!(
        registry.stop(&first, "someone-else", t0()).is_none(),
        "another user's"
    );
    assert!(registry.stop("unknown", "local", t0()).is_none());

    let stopped = registry.stop(&first, "local", t0()).expect("stopped");
    assert_eq!(stopped.session.file_id, "file-1");
    assert!(
        stopped.file_still_played,
        "the second session plays the file"
    );
    assert_eq!(registry.snapshot(t0()).len(), 1);
    assert!(registry.stop(&first, "local", t0()).is_none(), "only once");

    // A session that went quiet past the drop gap is not a viewer any more.
    let later = t0().add(secs(TEST_DROP + 1));
    assert!(registry.touch(&second, later.sub(secs(TEST_DROP + 1))));
    let third = start_at(&registry, later, "transcode");
    let stopped = registry.stop(&third, "local", later).expect("stopped");
    assert!(
        !stopped.file_still_played,
        "the quiet session does not count"
    );
    assert!(registry.stop(&second, "local", later).is_none(), "dropped");
}
