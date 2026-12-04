//! Refresh token store tests, and the hooks that revoke tokens when a user or
//! a role changes. They use a test database and an injectable clock.

use std::sync::{Arc, Mutex};

use super::*;
use crate::accounts::access;
use crate::accounts::oidc::clients::{Clients, Input};
use crate::platform::db::dbtest;
use crate::timestamp::Timestamp;

const START: i64 = 1_772_600_767_000;
const CB: &str = "https://app.example.com/cb";
const TTL_S: i64 = 3600;

struct Harness {
    refresh: Refresh,
    clients: Clients,
    users: Arc<users::Service>,
    access: access::Store,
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
        Harness {
            refresh: Refresh::new(db.clone(), Arc::clone(&now)),
            clients: Clients::new(db.clone(), Arc::clone(&now)),
            users: Arc::new(users::Service::with_clock(
                users::Store::new(db.clone()),
                now,
            )),
            access: access::Store::new(db.clone()),
            db,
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

    async fn revoked(&self, token: &str) -> bool {
        self.refresh
            .find(token)
            .await
            .expect("find")
            .expect("token")
            .revoked_at
            .is_some()
    }

    async fn client(&self, name: &str, role_ids: Vec<String>) -> String {
        let (client, _) = self
            .clients
            .create(Input {
                name: name.to_string(),
                redirect_uris: vec![CB.to_string()],
                role_ids,
                ..Default::default()
            })
            .await
            .expect("client");
        client.id
    }

    async fn user(&self, name: &str) -> String {
        self.users
            .create(name, "", "correct horse battery", false)
            .await
            .expect("user")
            .id
    }

    async fn role(&self, name: &str) -> String {
        let id = crate::platform::random::hex(8);
        self.access
            .create_role(&access::Role {
                id: id.clone(),
                name: name.to_string(),
                created_at: Timestamp(START),
            })
            .await
            .expect("role");
        id
    }
}

fn is_invalid<T: std::fmt::Debug>(result: Result<T, RefreshError>) {
    assert!(
        matches!(result, Err(RefreshError::Invalid(_))),
        "{result:?}"
    );
}

#[tokio::test]
async fn rotate_returns_a_new_token_of_the_same_family() {
    let h = Harness::new().await;
    let first = h.issue("f1", "c1", "u1").await;
    let rotated = h.rotate(&first, "c1").await.expect("rotate");
    assert_ne!(rotated.token, first);
    assert_eq!(rotated.family_id, "f1");
    assert_eq!(rotated.user_id, "u1");
    assert_eq!(rotated.scope, "openid");
    assert_eq!(rotated.auth_time, START - 1000);
    // The new token rotates on in turn.
    h.rotate(&rotated.token, "c1").await.expect("rotate again");
}

#[tokio::test]
async fn the_old_token_works_again_within_the_grace_window() {
    let h = Harness::new().await;
    let first = h.issue("f1", "c1", "u1").await;
    h.rotate(&first, "c1").await.expect("rotate");
    h.advance_ms(GRACE_MS - 1000);
    let again = h.rotate(&first, "c1").await.expect("retry in grace");
    // The token from the retry works.
    h.rotate(&again.token, "c1").await.expect("rotate retry");
    assert!(!h.refresh.family_revoked("f1").await.expect("revoked"));
}

#[tokio::test]
async fn reuse_after_the_grace_window_revokes_the_family() {
    let h = Harness::new().await;
    let first = h.issue("f1", "c1", "u1").await;
    let second = h.rotate(&first, "c1").await.expect("rotate").token;
    h.advance_ms(GRACE_MS + 1);
    is_invalid(h.rotate(&first, "c1").await);
    assert!(h.refresh.family_revoked("f1").await.expect("revoked"));
    is_invalid(h.rotate(&second, "c1").await);
}

#[tokio::test]
async fn the_grace_window_is_not_extended() {
    let h = Harness::new().await;
    let first = h.issue("f1", "c1", "u1").await;
    h.rotate(&first, "c1").await.expect("rotate at t");
    h.advance_ms(20_000);
    h.rotate(&first, "c1").await.expect("reuse at t+20s");
    h.advance_ms(15_000);
    is_invalid(h.rotate(&first, "c1").await);
    assert!(h.refresh.family_revoked("f1").await.expect("revoked"));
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
async fn expired_wrong_client_and_revoked_tokens_are_invalid() {
    let h = Harness::new().await;
    let token = h.issue("f1", "c1", "u1").await;
    // Another client's attempt fails without revoking anything.
    is_invalid(h.rotate(&token, "c2").await);
    assert!(!h.refresh.family_revoked("f1").await.expect("revoked"));
    is_invalid(h.rotate("", "c1").await);
    is_invalid(h.rotate(&"a".repeat(129), "c1").await);
    is_invalid(h.rotate("unknown", "c1").await);

    h.refresh.revoke_family("f1").await.expect("revoke");
    is_invalid(h.rotate(&token, "c1").await);

    let short = h
        .refresh
        .issue("f2", "c1", "u1", "openid", 0, 10)
        .await
        .expect("issue")
        .expect("family not revoked");
    h.advance_ms(10_000);
    is_invalid(h.rotate(&short, "c1").await);
}

#[tokio::test]
async fn rotation_slides_the_expiry() {
    let h = Harness::new().await;
    let first = h.issue("f1", "c1", "u1").await;
    h.advance_ms(1_800_000);
    let rotated = h.rotate(&first, "c1").await.expect("rotate");
    let info = h.refresh.find(&rotated.token).await.expect("find").unwrap();
    assert_eq!(info.expires_at, h.now() + TTL_S * 1000);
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

#[tokio::test]
async fn revoke_user_and_user_client() {
    let h = Harness::new().await;
    let a = h.issue("f1", "c1", "u1").await;
    let b = h.issue("f2", "c2", "u1").await;
    let c = h.issue("f3", "c1", "u2").await;
    h.refresh
        .revoke_user_client("u1", "c1")
        .await
        .expect("revoke");
    assert!(h.revoked(&a).await && !h.revoked(&b).await && !h.revoked(&c).await);
    h.refresh.revoke_user("u1").await.expect("revoke");
    assert!(h.revoked(&b).await && !h.revoked(&c).await);
}

#[tokio::test]
async fn set_user_roles_revokes_only_the_affected_pairs() {
    let h = Harness::new().await;
    let (r1, r2) = (h.role("one").await, h.role("two").await);
    let restricted = h.client("Restricted", vec![r1.clone()]).await;
    let open = h.client("Open", vec![]).await;
    let (u1, u2) = (h.user("alice").await, h.user("bob").await);
    h.access
        .set_user_roles(&u1, std::slice::from_ref(&r1))
        .await
        .expect("roles");
    h.access
        .set_user_roles(&u2, std::slice::from_ref(&r1))
        .await
        .expect("roles");
    let u1_restricted = h.issue("f1", &restricted, &u1).await;
    let u1_open = h.issue("f2", &open, &u1).await;
    let u2_restricted = h.issue("f3", &restricted, &u2).await;

    h.access
        .set_user_roles(&u1, std::slice::from_ref(&r2))
        .await
        .expect("roles");
    assert!(h.revoked(&u1_restricted).await);
    assert!(!h.revoked(&u1_open).await);
    assert!(!h.revoked(&u2_restricted).await);
}

#[tokio::test]
async fn a_user_who_still_qualifies_through_another_role_keeps_tokens() {
    let h = Harness::new().await;
    let (r1, r2) = (h.role("one").await, h.role("two").await);
    let client = h.client("App", vec![r1.clone(), r2.clone()]).await;
    let u1 = h.user("alice").await;
    h.access
        .set_user_roles(&u1, &[r1.clone(), r2.clone()])
        .await
        .expect("roles");
    let token = h.issue("f1", &client, &u1).await;
    h.access
        .set_user_roles(&u1, std::slice::from_ref(&r2))
        .await
        .expect("roles");
    assert!(!h.revoked(&token).await);
}

#[tokio::test]
async fn deleting_one_of_several_roles_revokes_those_it_alone_qualified() {
    let h = Harness::new().await;
    let (r1, r2) = (h.role("one").await, h.role("two").await);
    let client = h.client("App", vec![r1.clone(), r2.clone()]).await;
    let (u1, u2) = (h.user("alice").await, h.user("bob").await);
    h.access
        .set_user_roles(&u1, std::slice::from_ref(&r1))
        .await
        .expect("roles");
    h.access
        .set_user_roles(&u2, &[r1.clone(), r2.clone()])
        .await
        .expect("roles");
    let t1 = h.issue("f1", &client, &u1).await;
    let t2 = h.issue("f2", &client, &u2).await;
    h.access.delete_role(&r1).await.expect("delete role");
    assert!(h.revoked(&t1).await);
    assert!(!h.revoked(&t2).await);
}

#[tokio::test]
async fn the_last_role_of_an_app_cannot_be_deleted() {
    let h = Harness::new().await;
    let (r1, r2) = (h.role("one").await, h.role("two").await);
    h.client("App", vec![r1.clone()]).await;
    assert!(matches!(
        h.access.delete_role(&r1).await,
        Err(access::Error::RoleRestrictsClient)
    ));
    let names: Vec<String> = h
        .access
        .list_roles()
        .await
        .expect("roles")
        .into_iter()
        .map(|r| r.name)
        .collect();
    assert_eq!(names, ["one", "two"]);
    // A role no app depends on goes.
    h.access.delete_role(&r2).await.expect("delete");
}

#[tokio::test]
async fn changing_a_client_role_list_revokes_users_who_lose_access() {
    let h = Harness::new().await;
    let r1 = h.role("one").await;
    let client = h.client("App", vec![]).await;
    let (u1, u2) = (h.user("alice").await, h.user("bob").await);
    h.access
        .set_user_roles(&u1, std::slice::from_ref(&r1))
        .await
        .expect("roles");
    let t1 = h.issue("f1", &client, &u1).await;
    let t2 = h.issue("f2", &client, &u2).await;
    h.clients
        .update(
            &client,
            Input {
                name: "App".to_string(),
                redirect_uris: vec![CB.to_string()],
                role_ids: vec![r1],
                ..Default::default()
            },
        )
        .await
        .expect("update");
    assert!(!h.revoked(&t1).await);
    assert!(h.revoked(&t2).await);
}

#[tokio::test]
async fn disabling_a_user_revokes_their_tokens() {
    let h = Harness::new().await;
    let (u1, u2) = (h.user("alice").await, h.user("bob").await);
    let t1 = h.issue("f1", "c1", &u1).await;
    let t2 = h.issue("f2", "c1", &u2).await;
    h.users
        .update(
            &u1,
            users::Update {
                disabled: Some(true),
                ..Default::default()
            },
        )
        .await
        .expect("disable");
    assert!(h.revoked(&t1).await);
    assert!(!h.revoked(&t2).await);
}

#[tokio::test]
async fn deleting_a_client_deletes_its_tokens() {
    let h = Harness::new().await;
    let client = h.client("App", vec![]).await;
    let other = h.client("Other", vec![]).await;
    let t1 = h.issue("f1", &client, "u1").await;
    let t2 = h.issue("f2", &other, "u1").await;
    h.clients.delete(&client).await.expect("delete");
    assert!(h.refresh.find(&t1).await.expect("find").is_none());
    assert!(h.refresh.find(&t2).await.expect("find").is_some());
    let _ = &h.db;
}

#[tokio::test]
async fn no_token_is_issued_into_a_revoked_family() {
    let h = Harness::new().await;
    let first = h.issue("f1", "c1", "u1").await;
    h.refresh.revoke_family("f1").await.unwrap();
    let late = h
        .refresh
        .issue("f1", "c1", "u1", "openid", START - 1000, TTL_S)
        .await
        .unwrap();
    assert!(late.is_none());
    is_invalid(h.rotate(&first, "c1").await);
}

#[tokio::test]
async fn a_grace_refresh_after_revocation_mints_nothing() {
    let h = Harness::new().await;
    let first = h.issue("f1", "c1", "u1").await;
    h.rotate(&first, "c1").await.expect("first rotation");
    // Revoke only the newest row, the way a racing revocation that ran
    // before the rotated row was marked would leave the family.
    h.db.query("UPDATE oidc_refresh_tokens SET revoked_at = ? WHERE rotated_at IS NULL")
        .bind(START)
        .execute(&h.db)
        .await
        .unwrap();
    is_invalid(h.rotate(&first, "c1").await);
}
