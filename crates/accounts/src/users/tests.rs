//! The Go tests of `internal/accounts/users`, ported.

use super::*;
use moss_platform::db::dbtest;
use moss_platform::timestamp::HOUR;

const TEST_PASSWORD: &str = "correct horse battery";

async fn service() -> (Service, dbtest::TestDb) {
    let db = dbtest::open_test_db().await;
    let service = Service::new(Store::new(db.db().clone()));
    (service, db)
}

async fn create_user(service: &Service, name: &str) -> User {
    service
        .create(name, "", TEST_PASSWORD, false)
        .await
        .expect("create user")
}

#[tokio::test]
async fn verify() {
    let (service, _db) = service().await;
    let alice = create_user(&service, "alice").await;

    let got = service
        .verify("alice", TEST_PASSWORD)
        .await
        .expect("verify");
    assert_eq!(got.id, alice.id);

    assert!(matches!(
        service.verify("alice", "wrong horse battery").await,
        Err(Error::InvalidCredentials)
    ));
    assert!(matches!(
        service.verify("nobody", TEST_PASSWORD).await,
        Err(Error::InvalidCredentials)
    ));

    let bob = create_user(&service, "bob").await;
    service.set_disabled(&bob.id, true).await.expect("disable");
    assert!(matches!(
        service.verify("bob", TEST_PASSWORD).await,
        Err(Error::InvalidCredentials)
    ));

    let new_password = "a completely different one";
    service
        .set_password(&alice.id, new_password)
        .await
        .expect("set password");
    assert!(matches!(
        service.verify("alice", TEST_PASSWORD).await,
        Err(Error::InvalidCredentials)
    ));
    service
        .verify("alice", new_password)
        .await
        .expect("new password");
}

#[derive(Default)]
struct Revoked {
    users: std::sync::Mutex<Vec<String>>,
    fail: bool,
}

#[async_trait::async_trait]
impl SessionsRevoked for Revoked {
    async fn sessions_revoked(&self, user_id: &str) -> Result<()> {
        self.users.lock().unwrap().push(user_id.to_string());
        if self.fail {
            return Err(Error::Message("revoke app tokens".to_string()));
        }
        Ok(())
    }
}

#[tokio::test]
async fn revoking_every_session_runs_the_revoked_hooks() {
    let db = dbtest::open_test_db().await;
    let service = Service::new(Store::new(db.db().clone()));
    let hook = std::sync::Arc::new(Revoked::default());
    service.on_sessions_revoked(hook.clone());
    let alice = create_user(&service, "alice").await;
    let kept = service
        .create_session(&alice.id, HOUR)
        .await
        .expect("session");

    service
        .change_password(&alice.id, "another long password", &kept.session.id)
        .await
        .expect("change");
    service
        .revoke_user_sessions(&alice.id)
        .await
        .expect("revoke");
    let reset = Update {
        password: Some("a third long password".to_string()),
        ..Update::default()
    };
    service.update(&alice.id, reset).await.expect("reset");
    let renamed = Update {
        display_name: Some("Alice".to_string()),
        ..Update::default()
    };
    service.update(&alice.id, renamed).await.expect("rename");
    assert_eq!(*hook.users.lock().unwrap(), vec![alice.id.clone(); 3]);

    let failing = std::sync::Arc::new(Revoked {
        fail: true,
        ..Revoked::default()
    });
    service.on_sessions_revoked(failing);
    assert!(service.revoke_user_sessions(&alice.id).await.is_err());
}

#[tokio::test]
async fn the_session_cache_drops_stale_entries() {
    let db = dbtest::open_test_db().await;
    let current = std::sync::Arc::new(std::sync::Mutex::new(Timestamp(1_772_600_767_000)));
    let clock_now = std::sync::Arc::clone(&current);
    let clock: Clock = std::sync::Arc::new(move || *clock_now.lock().expect("clock"));
    let service = Service::with_clock(Store::new(db.db().clone()), clock);
    let alice = create_user(&service, "alice").await;
    let mut tokens = Vec::with_capacity(1_101);
    for _ in 0..1_101 {
        let issued = service
            .create_session(&alice.id, HOUR)
            .await
            .expect("session");
        tokens.push(issued.token);
    }
    for (n, token) in tokens.iter().enumerate() {
        if n == 1_000 {
            let mut now = current.lock().expect("clock");
            *now = Timestamp(now.0 + 31_000);
        }
        service.lookup_session(token).await.expect("lookup");
    }
    assert!(
        service.cached_sessions() < 200,
        "{} sessions cached",
        service.cached_sessions()
    );
}

#[tokio::test]
async fn counts_and_helpers() {
    let db = dbtest::open_test_db().await;
    let store = Store::new(db.db().clone());
    let mut user = User {
        id: moss_platform::random::hex(USER_ID_BYTES),
        username: "carol".to_string(),
        display_name: "Carol".to_string(),
        is_admin: true,
        ..User::default()
    };
    user.created_at = Timestamp::now();
    user.updated_at = user.created_at;
    let hash = hash_password(TEST_PASSWORD).expect("hash");
    store.create_user(&user, &hash).await.expect("create");
    assert_eq!(store.count_users().await.expect("count"), 1);
    assert_eq!(store.count_enabled_admins().await.expect("admins"), 1);
    assert_eq!(store.user_by_id(&user.id).await.expect("by id"), user);
    assert!(matches!(
        store.user_by_id("missing").await,
        Err(Error::NotFound)
    ));
    // A session's last_seen is reported per user.
    let session = AuthSession {
        id: moss_platform::random::hex(16),
        user_id: user.id.clone(),
        created_at: Timestamp(1_000),
        last_seen_at: Timestamp(2_000),
        expires_at: Timestamp(3_000),
        revoked_at: None,
        signed_in_at: Timestamp(1_000),
        device_id: None,
    };
    store
        .create_session(&session, &hash_token("token"), None)
        .await
        .expect("create session");
    let last_seen = store.last_seen_by_user().await.expect("last seen");
    assert_eq!(last_seen.get(&user.id), Some(&Timestamp(2_000)));
    assert!(matches!(
        store.revoke_session("nope", Timestamp(5_000)).await,
        Err(Error::NotFound)
    ));
    store
        .revoke_session(&session.id, Timestamp(5_000))
        .await
        .expect("revoke");
    store
        .revoke_session(&session.id, Timestamp(6_000))
        .await
        .expect("revoke again");
    let stored = store
        .session_by_token_hash(&hash_token("token"))
        .await
        .expect("session");
    assert_eq!(stored.revoked_at, Some(Timestamp(5_000)));
}

#[tokio::test]
async fn set_admin_disabled() {
    let (service, _db) = service().await;
    // Another administrator, so alice is never the last one.
    let other = create_user(&service, "root").await;
    service.set_admin(&other.id, true).await.expect("set admin");
    let user = create_user(&service, "alice").await;

    service.set_admin(&user.id, true).await.expect("set admin");
    service
        .set_disabled(&user.id, true)
        .await
        .expect("set disabled");
    let got = service.by_id(&user.id).await.expect("by id");
    assert_eq!((got.is_admin, got.disabled), (true, true), "want both true");

    service
        .set_admin(&user.id, false)
        .await
        .expect("clear admin");
    service
        .set_disabled(&user.id, false)
        .await
        .expect("clear disabled");
    let got = service.by_id(&user.id).await.expect("by id");
    assert_eq!(
        (got.is_admin, got.disabled),
        (false, false),
        "want both false"
    );

    for error in [
        service.set_admin("missing", true).await,
        service.set_disabled("missing", true).await,
    ] {
        assert!(matches!(error, Err(Error::NotFound)), "{error:?}");
    }
}

#[tokio::test]
async fn set_admin_and_set_disabled_keep_the_last_admin() {
    let (service, _db) = service().await;
    let user = create_user(&service, "alice").await;
    service.set_admin(&user.id, true).await.expect("set admin");
    assert!(matches!(
        service.set_disabled(&user.id, true).await,
        Err(Error::LastAdmin)
    ));
    assert!(matches!(
        service.set_admin(&user.id, false).await,
        Err(Error::LastAdmin)
    ));
}

#[tokio::test]
async fn set_disabled_ends_the_users_sessions_and_runs_the_hooks() {
    let (service, _db) = service().await;
    let user = create_user(&service, "alice").await;
    let hook = std::sync::Arc::new(Revoked::default());
    service.on_sessions_revoked(hook.clone());
    let session = service
        .create_session(&user.id, HOUR)
        .await
        .expect("session");
    service.set_disabled(&user.id, true).await.expect("disable");
    assert!(service.lookup_session(&session.token).await.is_err());
    assert_eq!(*hook.users.lock().unwrap(), vec![user.id.clone()]);
}

#[tokio::test]
async fn email_set_clear_taken_and_verified() {
    let (service, _db) = service().await;
    let alice = create_user(&service, "alice").await;
    let bob = create_user(&service, "bobby").await;
    assert_eq!(alice.email, None);
    assert!(!alice.email_verified);

    let set = |email: Option<&str>| Update {
        email: Some(email.map(str::to_string)),
        ..Update::default()
    };
    let u = service
        .update(&alice.id, set(Some(" Alice@Example.com ")))
        .await
        .unwrap();
    assert_eq!(u.email.as_deref(), Some("alice@example.com"));
    assert!(!u.email_verified);

    // Verify, then confirm that the same email keeps it and a new one resets it.
    let u = service
        .update(
            &alice.id,
            Update {
                email_verified: Some(true),
                ..Update::default()
            },
        )
        .await
        .unwrap();
    assert!(u.email_verified);
    let u = service
        .update(&alice.id, set(Some("ALICE@example.com")))
        .await
        .unwrap();
    assert!(u.email_verified, "unchanged email stays verified");
    let u = service
        .update(&alice.id, set(Some("alice@example.org")))
        .await
        .unwrap();
    assert!(!u.email_verified, "a changed email is unverified");
    let u = service
        .update(
            &alice.id,
            Update {
                email: Some(Some("new@example.org".into())),
                email_verified: Some(true),
                ..Update::default()
            },
        )
        .await
        .unwrap();
    assert!(u.email_verified, "explicit verify wins");

    // Another user cannot take it.
    assert!(matches!(
        service.update(&bob.id, set(Some("New@example.org"))).await,
        Err(Error::EmailTaken)
    ));
    assert_eq!(service.by_id(&bob.id).await.unwrap().email, None);

    // Clearing.
    let u = service.update(&alice.id, set(None)).await.unwrap();
    assert_eq!(u.email, None);
    assert!(!u.email_verified);
    service
        .update(&bob.id, set(Some("new@example.org")))
        .await
        .unwrap();

    // Invalid.
    assert!(matches!(
        service.update(&bob.id, set(Some("nope"))).await,
        Err(Error::InvalidEmail(_))
    ));
}
