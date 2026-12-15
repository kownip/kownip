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

// --- docs/tla/SignInSessions.tla ---------------------------------------
//
// The tests below hold the code to the two properties of that model. The
// skill `.agents/skills/verify-sign-in` runs them with the model.

/// How an operation of the model ends the sessions of `user`.
async fn end_sessions(service: &Service, kind: &str, user: &User, session_id: &str) {
    match kind {
        "revoke" => service.revoke_session(session_id).await.expect("revoke"),
        "disable" => service.set_disabled(&user.id, true).await.expect("disable"),
        "password" => service
            .change_password(&user.id, "another horse battery", "no-such-session")
            .await
            .expect("change password"),
        "reset" => {
            let update = Update {
                password: Some("another horse battery".to_string()),
                ..Update::default()
            };
            service
                .update(&user.id, update)
                .await
                .map(drop)
                .expect("reset");
        }
        other => panic!("unknown kind {other}"),
    }
}

/// `NoAuthAfterEnd`, the trace of `SignInSessionsOldCache.cfg` step by step:
/// a lookup misses the cache and reads the open session, the session is
/// ended and evicted, and only then the lookup stores what it read. The next
/// request must not find the ended session in the cache.
#[tokio::test]
async fn a_lookup_that_read_before_the_end_does_not_cache_the_ended_session() {
    for kind in ["revoke", "disable", "password", "reset"] {
        let (service, _db) = service().await;
        let alice = create_user(&service, "alice").await;
        let issued = service
            .create_session(&alice.id, HOUR)
            .await
            .expect("session");
        let hash = hash_token(&issued.token);
        let now = (service.now)();

        // Start, ReadSession, ReadUser.
        let Err(miss) = service.cache.get(&hash, now) else {
            panic!("{kind}: a new session is not cached");
        };
        let session = service
            .store
            .session_by_token_hash(&hash)
            .await
            .expect("session row");
        let user = service.store.user_by_id(&alice.id).await.expect("user");
        // EndWrite, EndRevoke, EndEvict.
        end_sessions(&service, kind, &alice, &session.id).await;
        // Insert.
        service.cache.insert(miss, hash, session, user, now);

        assert!(
            matches!(
                service.lookup_session(&issued.token).await,
                Err(Error::NotFound)
            ),
            "{kind}: the ended session was let in from the cache"
        );
        assert_eq!(service.cached_sessions(), 0, "{kind}");
    }
}

/// `NoAuthAfterEnd` on the real `lookup_session`, with real threads: lookups
/// race each ending operation, and once it has returned no lookup gets in.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn no_lookup_gets_in_after_the_end_returned_under_load() {
    let (service, _db) = service().await;
    let service = std::sync::Arc::new(service);
    for round in 0..150 {
        let kind = ["revoke", "disable", "password"][round % 3];
        let name = format!("user{round}");
        let user = create_user_fast(&service, &name).await;
        let issued = service
            .create_session(&user.id, HOUR)
            .await
            .expect("session");
        let lookups: Vec<_> = (0..3)
            .map(|_| {
                let service = std::sync::Arc::clone(&service);
                let token = issued.token.clone();
                tokio::spawn(async move {
                    let _ = service.lookup_session(&token).await;
                })
            })
            .collect();
        end_sessions(&service, kind, &user, &issued.session.id).await;
        for lookup in lookups {
            lookup.await.expect("lookup task");
        }
        assert!(
            service.lookup_session(&issued.token).await.is_err(),
            "{kind}, round {round}: a lookup got in after the end returned"
        );
    }
}

/// A user without the cost of a password hash: the row and a stored hash
/// that no password matches.
async fn create_user_fast(service: &Service, name: &str) -> User {
    let now = (service.now)();
    let user = User {
        id: random::hex(USER_ID_BYTES),
        username: name.to_string(),
        display_name: name.to_string(),
        created_at: now,
        updated_at: now,
        ..User::default()
    };
    service
        .store
        .create_user(&user, "$argon2id$unusable")
        .await
        .expect("create user");
    user
}

/// `NoSessionFromOldProof`, the trace of `SignInSessionsOldIssue.cfg`: a
/// sign-in checks the password, the password is changed (or the user
/// disabled) and the sessions revoked, and only then the sign-in asks for
/// its session. It gets none.
#[tokio::test]
async fn a_sign_in_checked_before_the_end_gets_no_session() {
    for kind in ["disable", "password", "reset"] {
        let (service, _db) = service().await;
        let alice = create_user(&service, "alice").await;
        // Verify.
        let verified = service
            .verify_password("alice", TEST_PASSWORD)
            .await
            .expect("verify");
        // EndWrite, EndRevoke, EndEvict.
        end_sessions(&service, kind, &alice, "").await;
        // Issue.
        let issued = service
            .create_session_for(&alice.id, HOUR, None, Some(&verified))
            .await;
        assert!(
            matches!(issued, Err(Error::InvalidCredentials)),
            "{kind}: a session was opened with the password as it was: {issued:?}"
        );
    }
}

/// The same for a sign-in that proved something other than a password (a
/// passkey, a login code, an outside account): a user disabled or removed
/// since gets no session.
#[tokio::test]
async fn a_disabled_or_missing_user_gets_no_session() {
    let (service, _db) = service().await;
    let alice = create_user(&service, "alice").await;
    service
        .set_disabled(&alice.id, true)
        .await
        .expect("disable");
    assert!(matches!(
        service.create_session(&alice.id, HOUR).await,
        Err(Error::InvalidCredentials)
    ));
    assert!(matches!(
        service.create_session("no-such-user", HOUR).await,
        Err(Error::InvalidCredentials)
    ));
}

/// The check refuses nothing it should not: an unchanged password and an
/// enabled user get their session, and a removed password refuses.
#[tokio::test]
async fn a_sign_in_with_the_current_password_gets_its_session() {
    let (service, db) = service().await;
    let alice = create_user(&service, "alice").await;
    let verified = service
        .verify_password("alice", TEST_PASSWORD)
        .await
        .expect("verify");
    let issued = service
        .create_session_for(&alice.id, HOUR, None, Some(&verified))
        .await
        .expect("session");
    service
        .lookup_session(&issued.token)
        .await
        .expect("the session works");

    let db = db.db();
    db.query("DELETE FROM credentials WHERE user_id = ?")
        .bind(alice.id.clone())
        .execute(db)
        .await
        .expect("remove the password");
    assert!(matches!(
        service
            .create_session_for(&alice.id, HOUR, None, Some(&verified))
            .await,
        Err(Error::InvalidCredentials)
    ));
}
