//! The progress store tests, ported from
//! `internal/playback/progress/store_test.go`.

use std::sync::{Arc, Mutex};

use super::super::{Entry, Error, Store, KIND_EPISODE, KIND_MOVIE};
use moss_platform::db::dbtest;
use moss_platform::timestamp::Timestamp;

/// A store over a fresh database and a clock the test moves by hand.
struct Fixture {
    store: Store,
    now: Arc<Mutex<Timestamp>>,
    _db: dbtest::TestDb,
}

impl Fixture {
    async fn new() -> Fixture {
        let database = dbtest::open_test_db().await;
        let now = Arc::new(Mutex::new(Timestamp(1000)));
        let handle = Arc::clone(&now);
        let store = Store::new(
            (*database).clone(),
            Some(Arc::new(move || *handle.lock().expect("clock"))),
        );
        Fixture {
            store,
            now,
            _db: database,
        }
    }

    fn now(&self) -> Timestamp {
        *self.now.lock().expect("clock")
    }

    fn set_now(&self, at: Timestamp) {
        *self.now.lock().expect("clock") = at;
    }

    fn advance(&self, millis: i64) {
        let at = self.now();
        self.set_now(Timestamp(at.0 + millis));
    }
}

fn entry(id: &str) -> Entry {
    Entry {
        user_id: "local".to_string(),
        owner_kind: KIND_MOVIE.to_string(),
        owner_id: id.to_string(),
        video_file_id: String::new(),
        position_ms: 1000,
        duration_ms: 10_000,
        watched: false,
        updated_at: Timestamp::ZERO,
    }
}

#[tokio::test]
async fn upsert_twice_updates() {
    let fixture = Fixture::new().await;
    let store = &fixture.store;

    let mut value = entry("m1");
    store.upsert(value.clone()).await.expect("upsert");
    fixture.set_now(Timestamp(2000));
    let got = store.get("local", KIND_MOVIE, "m1").await.expect("get");
    assert_eq!(got.position_ms, 1000);
    assert_eq!(got.updated_at, Timestamp(1000));

    value.position_ms = 5000;
    value.watched = true;
    value.video_file_id = "f1".to_string();
    store.upsert(value).await.expect("upsert");
    let got = store.get("local", KIND_MOVIE, "m1").await.expect("get");
    assert_eq!(got.position_ms, 5000);
    assert!(got.watched);
    assert_eq!(got.video_file_id, "f1");
    assert_eq!(got.updated_at, Timestamp(2000), "updated_at");
}

#[tokio::test]
async fn get_not_found() {
    let fixture = Fixture::new().await;
    let err = fixture
        .store
        .get("local", KIND_MOVIE, "nope")
        .await
        .expect_err("not found");
    assert!(matches!(err, Error::NotFound));
}

#[tokio::test]
async fn list_continue_orders_and_excludes_watched() {
    let fixture = Fixture::new().await;
    let store = &fixture.store;
    for id in ["old", "new", "watched", "zero"] {
        let mut value = entry(id);
        if id == "watched" {
            value.watched = true;
        }
        if id == "zero" {
            value.position_ms = 0;
        }
        store.upsert(value).await.expect("upsert");
        fixture.advance(1000);
    }
    // Touch "old" last so it is the newest entry.
    fixture.advance(1000);
    store.upsert(entry("old")).await.expect("upsert");

    let items = store.list_continue("local", 10).await.expect("list");
    assert_eq!(items.len(), 2, "{items:?}");
    assert_eq!(items[0].owner_id, "old");
    assert_eq!(items[1].owner_id, "new");

    let limited = store.list_continue("local", 1).await.expect("list");
    assert_eq!(limited.len(), 1);
    assert_eq!(limited[0].owner_id, "old");
}

#[tokio::test]
async fn delete_idempotent() {
    let fixture = Fixture::new().await;
    fixture.store.upsert(entry("m1")).await.expect("upsert");
    for i in 0..2 {
        fixture
            .store
            .delete("local", KIND_MOVIE, "m1")
            .await
            .unwrap_or_else(|e| panic!("delete {i}: {e}"));
    }
    let err = fixture
        .store
        .get("local", KIND_MOVIE, "m1")
        .await
        .expect_err("not found");
    assert!(matches!(err, Error::NotFound));
}

#[tokio::test]
async fn list_for_owners_returns_only_requested_progress() {
    let fixture = Fixture::new().await;
    let store = &fixture.store;
    for id in ["e1", "e3", "other"] {
        store
            .upsert(Entry {
                user_id: "u1".to_string(),
                owner_kind: KIND_EPISODE.to_string(),
                owner_id: id.to_string(),
                position_ms: 5,
                duration_ms: 10,
                ..Entry::default()
            })
            .await
            .expect("upsert");
    }
    store
        .upsert(Entry {
            user_id: "u2".to_string(),
            owner_kind: KIND_EPISODE.to_string(),
            owner_id: "e2".to_string(),
            position_ms: 5,
            duration_ms: 10,
            ..Entry::default()
        })
        .await
        .expect("upsert");

    // More ids than one batch, so the lookup must span several queries.
    let mut ids: Vec<String> = vec!["e1".to_string(), "e2".to_string(), "e3".to_string()];
    for i in 0..1200 {
        ids.push(format!("pad-{i}"));
    }
    let got = store
        .list_for_owners("u1", KIND_EPISODE, &ids)
        .await
        .expect("list");
    let found: Vec<String> = got.iter().map(|entry| entry.owner_id.clone()).collect();
    assert_eq!(got.len(), 2, "{found:?}");
    assert!(found.contains(&"e1".to_string()));
    assert!(found.contains(&"e3".to_string()));
}
