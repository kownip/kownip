//! Login code tests, with an injectable clock.

use std::sync::{Arc, Mutex};

use super::*;
use moss_platform::db::dbtest;

const PASSWORD: &str = "correct horse battery";
const START: i64 = 1_772_600_767_000;

struct Harness {
    service: Service,
    users: Arc<users::Service>,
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
            _test_db: test_db,
        }
    }

    async fn user(&self, name: &str) -> users::User {
        self.users
            .create(name, "", PASSWORD, false)
            .await
            .expect("create user")
    }
}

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
