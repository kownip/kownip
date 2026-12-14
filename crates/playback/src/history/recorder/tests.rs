//! The recorder over a real database and registry: open, update, close,
//! reopen, forget, and the start-up close.

use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::Arc;

use super::*;
use crate::history::store::Store;
use crate::sessions::{self, Registry};
use moss_platform::db::dbtest;
use moss_platform::timestamp::Duration;

const MIN: i64 = 60_000;
const T0: i64 = 1_800_000_000_000;

struct Env {
    _db: dbtest::TestDb,
    clock: Arc<AtomicI64>,
    registry: Arc<Registry>,
    progress: Arc<progress::Store>,
    store: Store,
    recorder: Recorder,
}

impl Env {
    async fn new() -> Env {
        let db = dbtest::open_test_db().await;
        let clock = Arc::new(AtomicI64::new(T0));
        let now = {
            let clock = Arc::clone(&clock);
            Arc::new(move || Timestamp(clock.load(Ordering::SeqCst)))
                as Arc<dyn Fn() -> Timestamp + Send + Sync>
        };
        let registry = Arc::new(Registry::new(
            Duration(30 * SECOND.0),
            Duration(300 * SECOND.0),
        ));
        let progress = Arc::new(progress::Store::new(
            db.db().clone(),
            Some(Arc::clone(&now)),
        ));
        let store = Store::new(db.db().clone());
        let recorder = Recorder::new(store.clone(), Arc::clone(&registry), Arc::clone(&progress))
            .with_now(now);
        Env {
            _db: db,
            clock,
            registry,
            progress,
            store,
            recorder,
        }
    }

    fn now(&self) -> Timestamp {
        Timestamp(self.clock.load(Ordering::SeqCst))
    }

    fn at(&self, ms: i64) {
        self.clock.store(T0 + ms, Ordering::SeqCst);
    }

    async fn save_position(&self, owner: &str, position: i64, watched: bool) {
        self.progress
            .upsert(progress::Entry {
                user_id: "u1".to_string(),
                owner_kind: "movie".to_string(),
                owner_id: owner.to_string(),
                position_ms: position,
                duration_ms: 100 * MIN,
                watched,
                ..progress::Entry::default()
            })
            .await
            .expect("save position");
    }

    /// Opens a session in the registry and tells the recorder.
    async fn open(&self, owner: &str) -> String {
        let now = self.now();
        let mut session = sessions::Session::default();
        session.user.id = "u1".to_string();
        session.mode = "remux".to_string();
        session.expires_at = now.add(Duration(60 * 60 * SECOND.0));
        let id = self.registry.start(session, now);
        self.recorder
            .opened(Row {
                session_id: id.clone(),
                user_id: "u1".to_string(),
                owner_kind: "movie".to_string(),
                owner_id: owner.to_string(),
                library_id: "l1".to_string(),
                file_id: "f1".to_string(),
                mode: "remux".to_string(),
                duration_ms: 100 * MIN,
                started_at: now,
                last_seen_at: now,
                ..Row::default()
            })
            .await;
        id
    }

    /// A media request for the session now.
    fn request(&self, id: &str, bytes: u64) {
        assert!(self.registry.touch(id, self.now()));
        self.registry.add_bytes(id, bytes, self.now());
    }

    async fn stored(&self, id: &str) -> Row {
        let rows = self
            .store
            .range(Timestamp(0), Timestamp(i64::MAX), None)
            .await
            .expect("range");
        rows.into_iter()
            .find(|row| row.session_id == id)
            .unwrap_or_else(|| panic!("no row {id}"))
    }
}

#[tokio::test]
async fn open_update_close_reopen_and_forget() {
    let env = Env::new().await;
    env.save_position("m1", 10 * MIN, false).await;
    let id = env.open("m1").await;

    // The row is there at once, with the saved position as its start.
    let row = env.stored(&id).await;
    assert_eq!(row.start_position_ms, 10 * MIN);
    assert_eq!(row.ended_at, None);
    assert_eq!(row.started_at, Timestamp(T0));

    // Requests for 20 minutes: a pass stores the newest values.
    env.at(20 * MIN);
    env.request(&id, 4_000);
    env.save_position("m1", 25 * MIN, false).await;
    env.recorder.tick().await;
    let row = env.stored(&id).await;
    assert_eq!(row.last_seen_at, Timestamp(T0 + 20 * MIN));
    assert_eq!(row.bytes, 4_000);
    assert_eq!(row.ended_at, None);
    // A session still playing already counts what it watched.
    assert_eq!(row.end_position_ms, 25 * MIN);
    assert_eq!(row.watch_ms, 15 * MIN);

    // Five quiet minutes: dropped, the pass closes the row.
    env.at(26 * MIN);
    env.recorder.tick().await;
    let row = env.stored(&id).await;
    assert_eq!(row.ended_at, Some(Timestamp(T0 + 20 * MIN)));
    assert_eq!(row.end_position_ms, 25 * MIN);
    assert_eq!(row.watch_ms, 15 * MIN);
    assert!(!row.completed);

    // The player comes back: reopened.
    env.at(30 * MIN);
    env.request(&id, 1_000);
    env.recorder.tick().await;
    let row = env.stored(&id).await;
    assert_eq!(row.ended_at, None);
    assert_eq!(row.bytes, 5_000);

    // It finishes the film and goes quiet: closed again, computed again.
    env.save_position("m1", 95 * MIN, true).await;
    env.at(40 * MIN);
    env.recorder.tick().await;
    let row = env.stored(&id).await;
    assert_eq!(row.ended_at, Some(Timestamp(T0 + 30 * MIN)));
    assert_eq!(row.end_position_ms, 95 * MIN);
    // Moved 85 minutes in 30 minutes of requests.
    assert_eq!(row.watch_ms, 30 * MIN);
    assert!(row.completed);

    // The link expires: the closed row is final and no longer followed.
    assert_eq!(env.recorder.tracked(), 1);
    env.at(2 * 60 * MIN);
    env.recorder.tick().await;
    assert_eq!(env.recorder.tracked(), 0);
    assert_eq!(
        env.stored(&id).await.ended_at,
        Some(Timestamp(T0 + 30 * MIN))
    );
}

#[tokio::test]
async fn a_watched_title_starts_over_and_a_stale_row_is_not_the_sessions() {
    let env = Env::new().await;
    env.save_position("m1", 95 * MIN, true).await;
    env.at(MIN);
    let id = env.open("m1").await;
    assert_eq!(env.stored(&id).await.start_position_ms, 0);
    // No save while it was open: the old watched row does not complete it.
    env.at(10 * MIN);
    env.recorder.tick().await;
    let row = env.stored(&id).await;
    assert_eq!(row.ended_at, Some(Timestamp(T0 + MIN)));
    assert_eq!(row.watch_ms, 0);
    assert!(!row.completed);
}

#[tokio::test]
async fn a_later_session_ends_the_earlier_ones_reading() {
    let env = Env::new().await;
    let first = env.open("m1").await;
    // Ten minutes in, the player switches quality: a second session opens
    // with the position saved by the first.
    env.at(10 * MIN);
    env.request(&first, 100);
    env.save_position("m1", 10 * MIN, false).await;
    let second = env.open("m1").await;
    // The second session finishes the film.
    env.at(14 * MIN);
    env.request(&second, 100);
    env.save_position("m1", 99 * MIN, true).await;
    env.at(16 * MIN);
    env.recorder.tick().await;
    let row = env.stored(&first).await;
    assert_eq!(row.ended_at, Some(Timestamp(T0 + 10 * MIN)));
    assert_eq!(row.end_position_ms, 10 * MIN);
    assert_eq!(row.watch_ms, 10 * MIN);
    assert!(
        !row.completed,
        "the second session completed, not the first"
    );
}

#[tokio::test]
async fn rows_a_crash_left_open_close_at_start() {
    let env = Env::new().await;
    env.save_position("m1", 5 * MIN, false).await;
    let id = env.open("m1").await;
    env.at(8 * MIN);
    env.request(&id, 10);
    env.save_position("m1", 12 * MIN, false).await;
    env.recorder.tick().await;
    // The process dies here; a new one starts later.
    env.at(3 * 60 * MIN);
    let restarted = Recorder::new(
        env.store.clone(),
        Arc::new(Registry::new(
            Duration(30 * SECOND.0),
            Duration(300 * SECOND.0),
        )),
        Arc::clone(&env.progress),
    );
    assert_eq!(restarted.close_left_open().await.expect("close"), 1);
    let row = env.stored(&id).await;
    assert_eq!(row.ended_at, Some(Timestamp(T0 + 8 * MIN)));
    assert_eq!(row.watch_ms, 7 * MIN);
    assert_eq!(restarted.close_left_open().await.expect("again"), 0);
}

/// The open findings of `verify-playback-history`: each test states a promise the
/// recorder does not keep yet, and is ignored until the code keeps it.
mod findings;
