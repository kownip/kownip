//! Login code tests, with an injectable clock.

use std::sync::{Arc, Mutex};

use super::*;
use crate::platform::db::dbtest;

const PASSWORD: &str = "correct horse battery";
const START: i64 = 1_772_600_767_000;

struct Harness {
    service: Service,
    users: Arc<users::Service>,
    db: Db,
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
        let users = Arc::new(users::Service::with_clock(
            users::Store::new(db.clone()),
            Arc::clone(&now),
        ));
        let service = Service::new(db.clone(), Arc::clone(&users), now);
        Harness {
            service,
            users,
            db,
            clock,
            _test_db: test_db,
        }
    }

    fn advance_ms(&self, ms: i64) {
        let mut clock = self.clock.lock().expect("clock");
        *clock = Timestamp(clock.0 + ms);
    }

    async fn user(&self, name: &str) -> users::User {
        self.users
            .create(name, "", PASSWORD, false)
            .await
            .expect("create user")
    }

    async fn count(&self) -> i64 {
        self.db
            .query("SELECT COUNT(*) AS n FROM login_codes")
            .fetch_one(&self.db)
            .await
            .expect("count")
            .get("n")
            .expect("n")
    }
}

const MIN_MS: i64 = 60_000;

#[tokio::test]
async fn create_then_redeem_once() {
    let h = Harness::new().await;
    let user = h.user("alice").await;
    let created = h.service.create(&user.id, "admin", None).await.unwrap();
    assert_eq!(created.code.len(), 43);
    let got = h.service.redeem(&created.code).await.expect("redeem");
    assert_eq!(got, user);
    assert!(matches!(
        h.service.redeem(&created.code).await,
        Err(Error::Invalid)
    ));
}

#[tokio::test]
async fn expires() {
    let h = Harness::new().await;
    let user = h.user("alice").await;
    let a = h.service.create(&user.id, "admin", Some(10)).await.unwrap();
    h.advance_ms(10 * MIN_MS);
    assert!(matches!(
        h.service.redeem(&a.code).await,
        Err(Error::Invalid)
    ));
    let b = h.service.create(&user.id, "admin", Some(10)).await.unwrap();
    h.advance_ms(9 * MIN_MS);
    assert_eq!(h.service.redeem(&b.code).await.unwrap(), user);
}

#[tokio::test]
async fn ttl_bounds() {
    let h = Harness::new().await;
    let user = h.user("alice").await;
    for ttl in [0, -1, 10_081] {
        assert!(matches!(
            h.service.create(&user.id, "admin", Some(ttl)).await,
            Err(Error::InvalidTtl)
        ));
    }
    let max = h
        .service
        .create(&user.id, "admin", Some(10_080))
        .await
        .unwrap();
    assert_eq!(max.expires_at, Timestamp(START + 10_080 * MIN_MS));
    let default = h.service.create(&user.id, "admin", None).await.unwrap();
    assert_eq!(default.expires_at, Timestamp(START + 60 * MIN_MS));
}

#[tokio::test]
async fn newer_code_cancels_older() {
    let h = Harness::new().await;
    let user = h.user("alice").await;
    let a = h.service.create(&user.id, "admin", None).await.unwrap();
    let b = h.service.create(&user.id, "admin", None).await.unwrap();
    assert!(matches!(
        h.service.redeem(&a.code).await,
        Err(Error::Invalid)
    ));
    assert_eq!(h.service.redeem(&b.code).await.unwrap(), user);
}

#[tokio::test]
async fn disabled_user_is_refused() {
    let h = Harness::new().await;
    let user = h.user("alice").await;
    let created = h.service.create(&user.id, "admin", None).await.unwrap();
    h.db.query("UPDATE users SET disabled = ? WHERE id = ?")
        .bind(true)
        .bind(user.id.clone())
        .execute(&h.db)
        .await
        .expect("disable");
    assert!(matches!(
        h.service.redeem(&created.code).await,
        Err(Error::Invalid)
    ));
}

#[tokio::test]
async fn unknown_user_on_create() {
    let h = Harness::new().await;
    assert!(matches!(
        h.service.create("nobody", "admin", None).await,
        Err(Error::Users(users::Error::NotFound))
    ));
}

#[tokio::test]
async fn only_the_hash_is_stored() {
    let h = Harness::new().await;
    let user = h.user("alice").await;
    let created = h.service.create(&user.id, "admin", None).await.unwrap();
    let rows =
        h.db.query("SELECT * FROM login_codes")
            .fetch_all(&h.db)
            .await
            .unwrap();
    assert_eq!(rows.len(), 1);
    let hash: String = rows[0].get("code_hash").unwrap();
    assert_eq!(hash, users::hash_token(&created.code));
    for column in ["id", "user_id", "code_hash", "created_by"] {
        let text: String = rows[0].get(column).unwrap();
        assert!(!text.contains(&created.code), "{column} holds the code");
    }
}

#[tokio::test]
async fn garbage_empty_and_long_codes() {
    let h = Harness::new().await;
    let user = h.user("alice").await;
    h.service.create(&user.id, "admin", None).await.unwrap();
    for code in ["garbage".to_string(), String::new(), "a".repeat(200)] {
        assert!(matches!(h.service.redeem(&code).await, Err(Error::Invalid)));
    }
}

#[tokio::test]
async fn housekeeping_deletes_old_rows() {
    let h = Harness::new().await;
    let user = h.user("alice").await;
    let day = 24 * 60 * MIN_MS;
    for (id, used_ago) in [("old", 8 * day), ("recent", 6 * day)] {
        h.db.query(
            "INSERT INTO login_codes (id, user_id, code_hash, created_by, created_at, expires_at, used_at) \
             VALUES (?, ?, ?, ?, ?, ?, ?)",
        )
        .bind(id.to_string())
        .bind(user.id.clone())
        .bind(format!("hash-{id}"))
        .bind("admin".to_string())
        .bind(START - 9 * day)
        .bind(START + day)
        .bind(START - used_ago)
        .execute(&h.db)
        .await
        .expect("insert");
    }
    h.service.create(&user.id, "admin", None).await.unwrap();
    let ids: Vec<String> =
        h.db.query("SELECT id FROM login_codes")
            .fetch_all(&h.db)
            .await
            .unwrap()
            .iter()
            .map(|r| r.get::<String>("id").unwrap())
            .collect();
    assert!(!ids.contains(&"old".to_string()));
    assert!(ids.contains(&"recent".to_string()));
    assert_eq!(h.count().await, 2);
}
