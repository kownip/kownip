//! Refresh token store tests, and the hooks that revoke tokens when a user or
//! a role changes. They use a test database and an injectable clock.

use std::sync::{Arc, Mutex};

use super::*;
use moss_platform::db::dbtest;
use moss_platform::timestamp::Timestamp;

const START: i64 = 1_772_600_767_000;
const TTL_S: i64 = 3600;

struct Harness {
    refresh: Refresh,
    clock: Arc<Mutex<Timestamp>>,
    _test_db: dbtest::TestDb,
}

impl Harness {
    async fn new() -> Harness {
        let test_db = dbtest::open_test_db().await;
        let db = test_db.db().clone();
        let clock = Arc::new(Mutex::new(Timestamp(START)));
        let read = Arc::clone(&clock);
        let now: users::Clock = Arc::new(move || *read.lock().expect("clock"));
        let refresh = Refresh::new(db.clone(), Arc::clone(&now));
        let users = Arc::new(users::Service::with_clock(
            users::Store::new(db.clone()),
            Arc::clone(&now),
        ));
        // As `App::open` wires it.
        users.on_sessions_revoked(Arc::new(refresh.clone()));
        Harness {
            refresh,

            clock,
            _test_db: test_db,
        }
    }

    fn advance_ms(&self, ms: i64) {
        let mut clock = self.clock.lock().expect("clock");
        *clock = Timestamp(clock.0 + ms);
    }

    fn now(&self) -> i64 {
        self.clock.lock().expect("clock").0
    }

    async fn issue(&self, family: &str, client: &str, user: &str) -> String {
        self.refresh
            .issue(family, client, user, "openid", START - 1000, TTL_S)
            .await
            .expect("issue")
            .expect("family not revoked")
    }

    async fn rotate(&self, token: &str, client: &str) -> Result<Rotated, RefreshError> {
        self.refresh.rotate(token, client, TTL_S).await
    }
}

#[tokio::test]
async fn concurrent_rotation_never_revokes_the_family() {
    let h = Arc::new(Harness::new().await);
    let first = h.issue("f1", "c1", "u1").await;
    let mut tasks = Vec::new();
    for _ in 0..8 {
        let h = Arc::clone(&h);
        let first = first.clone();
        tasks.push(tokio::spawn(async move { h.rotate(&first, "c1").await }));
    }
    for task in tasks {
        match task.await.expect("join") {
            Ok(rotated) => {
                h.rotate(&rotated.token, "c1").await.expect("usable");
            }
            Err(RefreshError::Invalid(_)) => {}
            Err(e) => panic!("{e:?}"),
        }
    }
    assert!(!h.refresh.family_revoked("f1").await.expect("revoked"));
}

#[tokio::test]
async fn cleanup_keeps_recent_revoked_rows() {
    let h = Harness::new().await;
    let expired = h
        .refresh
        .issue("f1", "c1", "u1", "openid", 0, 10)
        .await
        .expect("issue")
        .expect("family not revoked");
    let revoked = h.issue("f2", "c1", "u1").await;
    let live = h.issue("f3", "c1", "u1").await;
    h.refresh.revoke_family("f2").await.expect("revoke");

    // Just after expiry and revocation: nothing goes.
    h.advance_ms(60_000);
    assert_eq!(h.refresh.cleanup(h.now()).await.expect("cleanup"), 0);

    // A day later the expired and the revoked rows go, the live one stays.
    h.advance_ms(MAX_ACCESS_TTL_S * 1000);
    assert_eq!(h.refresh.cleanup(h.now()).await.expect("cleanup"), 2);
    assert!(h.refresh.find(&expired).await.expect("find").is_none());
    assert!(h.refresh.find(&revoked).await.expect("find").is_none());
    assert!(h.refresh.find(&live).await.expect("find").is_some());
}
