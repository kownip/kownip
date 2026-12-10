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

/// Hashes written by Go 1.26 with `golang.org/x/crypto/argon2`, produced by a
/// throwaway program in `/tmp` (documented in docs/rust-port-handoff.md):
/// `argon2.IDKey(password, salt, t, m, p, keyLen)` formatted as a PHC string.
const GO_HASHES: &[(&str, &str)] = &[
    (
        "correct horse battery",
        "$argon2id$v=19$m=19456,t=2,p=1$MDEyMzQ1Njc4OWFiY2RlZg$69I7qCjDTsQwhQqFvpQJiqEI0lGQvxC84fXE0Ktxca4",
    ),
    (
        "pässwörd with ünïcode",
        "$argon2id$v=19$m=19456,t=2,p=1$ZmVkY2JhOTg3NjU0MzIxMA$l7zaNQD/gkoGvpc8dwEu4Sgkl/prga9eJF8Z2mtQCi4",
    ),
    (
        "x",
        "$argon2id$v=19$m=19456,t=2,p=1$c2FsdHNhbHRzYWx0c2FsdA$/RxAlMUZF4yCBaRBBfBj10ZFhGWG4LgwW8m3hLA0fkw",
    ),
    (
        "other settings",
        "$argon2id$v=19$m=4096,t=1,p=2$MDEyMzQ1Njc4OWFiY2RlZg$Ji225qildY40onj4r13OhA",
    ),
];

#[test]
fn hashes_written_by_go_verify() {
    for (password, hash) in GO_HASHES {
        assert!(
            verify_password(hash, password),
            "{password:?} did not verify"
        );
        assert!(
            !verify_password(hash, &format!("{password}!")),
            "{password:?} verified a wrong password"
        );
    }
}

/// Compatibility data, never regenerated: real accounts can have a hash that the
/// old Go server wrote. `tests/fixtures/passwords.json` holds 29 (password, hash)
/// candidates over 10 such hashes, and 8 damaged or foreign hashes.
#[test]
fn go_password_fixtures_verify_or_are_refused() {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../tests/fixtures/passwords.json");
    let text =
        std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("read {}: {e}", path.display()));
    let doc: serde_json::Value = serde_json::from_str(&text).expect("fixture json");
    let mut checked = 0;
    let mut hashes = std::collections::BTreeSet::new();
    for group in ["vectors", "malformed"] {
        let entries = doc[group]
            .as_array()
            .unwrap_or_else(|| panic!("{group} must be an array"));
        for entry in entries {
            let password = entry["password"].as_str().expect("password");
            let hash = entry["hash"].as_str().expect("hash");
            let want = entry["verifies"].as_bool().expect("verifies");
            assert_eq!(
                verify_password(hash, password),
                want,
                "{group}: {hash} with {password:?} ({})",
                entry["why"].as_str().unwrap_or("")
            );
            hashes.insert(hash.to_string());
            checked += 1;
        }
    }
    assert_eq!(checked, 37, "every fixture entry is checked");
    assert_eq!(
        doc["vectors"].as_array().map(Vec::len),
        Some(29),
        "10 Go hashes and their right and wrong candidates"
    );
    assert_eq!(
        doc["malformed"].as_array().map(Vec::len),
        Some(8),
        "damaged and foreign hashes"
    );
    assert_eq!(hashes.len(), 18, "distinct hashes in the fixture");
}

#[test]
fn malformed_hashes_verify_nothing() {
    for hash in [
        "",
        "$argon2id$v=19$m=19456,t=2$abc$def",
        "$argon2i$v=19$m=19456,t=2,p=1$MDEyMzQ1Njc4OWFiY2RlZg$69I7qCjDTsQwhQqFvpQJiqEI0lGQvxC84fXE0Ktxca4",
        "$argon2id$v=18$m=19456,t=2,p=1$MDEyMzQ1Njc4OWFiY2RlZg$69I7qCjDTsQwhQqFvpQJiqEI0lGQvxC84fXE0Ktxca4",
        "$argon2id$v=19$m=1,t=2,p=1$MDEyMzQ1Njc4OWFiY2RlZg$69I7qCjDTsQwhQqFvpQJiqEI0lGQvxC84fXE0Ktxca4",
        "$argon2id$v=19$m=19456,t=0,p=1$MDEyMzQ1Njc4OWFiY2RlZg$69I7qCjDTsQwhQqFvpQJiqEI0lGQvxC84fXE0Ktxca4",
        "$argon2id$v=19$m=19456,t=2,p=256$MDEyMzQ1Njc4OWFiY2RlZg$69I7qCjDTsQwhQqFvpQJiqEI0lGQvxC84fXE0Ktxca4",
        "$argon2id$v=19$m=19456,t=2,p=1$!!!$69I7qCjDTsQwhQqFvpQJiqEI0lGQvxC84fXE0Ktxca4",
    ] {
        assert!(!verify_password(hash, "x"), "{hash:?}");
    }
}

#[test]
fn password_hash_format() {
    let hash = hash_password(TEST_PASSWORD).expect("hash");
    let parts: Vec<&str> = hash.split('$').collect();
    assert_eq!(parts[0], "");
    assert_eq!(parts[1], "argon2id");
    assert_eq!(parts[2], "v=19");
    assert_eq!(parts[3], "m=19456,t=2,p=1");
    // Unpadded standard base64: no '=' and no URL-safe alphabet.
    assert!(!parts[4].contains('=') && !parts[5].contains('='));
    assert!(parts[4].len() == 22, "16-byte salt is 22 base64 chars");
    assert!(parts[5].len() == 43, "32-byte key is 43 base64 chars");
    assert!(verify_password(&hash, TEST_PASSWORD));
    // Two hashes of one password differ: the salt is random.
    assert_ne!(hash, hash_password(TEST_PASSWORD).expect("hash"));
}

#[test]
fn validate_username() {
    for ok in [
        "abc",
        "alice",
        "a.b_c-d",
        "a1234567890123456789012345678901",
    ] {
        assert!(super::validate_username(ok).is_ok(), "{ok:?}");
    }
    for bad in [
        "",
        "ab",
        "Alice",
        "al ice",
        "älice",
        "a12345678901234567890123456789012",
    ] {
        assert!(
            matches!(
                super::validate_username(bad),
                Err(Error::InvalidUsername(_))
            ),
            "{bad:?}"
        );
    }
}

#[test]
fn validate_display_name() {
    assert!(super::validate_display_name("Alice").is_ok());
    assert!(matches!(
        super::validate_display_name("  "),
        Err(Error::InvalidDisplayName(_))
    ));
    assert!(matches!(
        super::validate_display_name(&"x".repeat(101)),
        Err(Error::InvalidDisplayName(_))
    ));
}

#[test]
fn validate_password() {
    assert!(super::validate_password("twelve chars").is_ok());
    assert!(matches!(
        super::validate_password("short"),
        Err(Error::InvalidPassword(_))
    ));
    assert!(matches!(
        super::validate_password(&"x".repeat(1025)),
        Err(Error::InvalidPassword(_))
    ));
}

#[tokio::test]
async fn create_and_get() {
    let (service, _db) = service().await;
    let user = service
        .create("alice", "", TEST_PASSWORD, true)
        .await
        .expect("create");
    assert_eq!(user.username, "alice");
    assert_eq!(user.display_name, "alice", "empty display name falls back");
    assert!(user.is_admin);
    assert!(!user.disabled);
    assert_eq!(user.id.len(), 32, "16 random bytes as hex");
    assert_eq!(user.created_at, user.updated_at);
    assert!(verify_password(
        &service.store().password_hash(&user.id).await.expect("hash"),
        TEST_PASSWORD
    ));
    assert_eq!(service.by_id(&user.id).await.expect("by id"), user);
    assert_eq!(
        service.by_username("alice").await.expect("by username"),
        user
    );
    assert!(matches!(
        service.by_id("missing").await,
        Err(Error::NotFound)
    ));
}

#[tokio::test]
async fn duplicate_username() {
    let (service, _db) = service().await;
    create_user(&service, "alice").await;
    // A username another row uses is refused, by the check and by the index.
    assert!(matches!(
        service.create("alice", "", TEST_PASSWORD, false).await,
        Err(Error::UsernameTaken)
    ));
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
async fn session_lifecycle() {
    let db = dbtest::open_test_db().await;
    let now = Timestamp(1_772_600_767_000); // 2026-03-04T05:06:07Z
    let current = std::sync::Arc::new(std::sync::Mutex::new(now));
    let clock_now = std::sync::Arc::clone(&current);
    let clock: Clock = std::sync::Arc::new(move || *clock_now.lock().expect("clock"));
    let service = Service::with_clock(Store::new(db.db().clone()), clock);
    let alice = create_user(&service, "alice").await;
    let ttl = HOUR;

    let live = service
        .create_session(&alice.id, ttl)
        .await
        .expect("session");
    assert_eq!(live.session.created_at, now);
    assert_eq!(live.session.last_seen_at, now);
    assert_eq!(live.session.expires_at, now.add(ttl));

    let (session, user) = service.lookup_session(&live.token).await.expect("lookup");
    assert_eq!(session.id, live.session.id);
    assert_eq!(user.id, alice.id);
    assert_eq!(session.last_seen_at, now, "lookup does not touch last seen");

    assert!(matches!(
        service.lookup_session("not-a-token").await,
        Err(Error::NotFound)
    ));

    service
        .revoke_session(&live.session.id)
        .await
        .expect("revoke");
    assert!(matches!(
        service.lookup_session(&live.token).await,
        Err(Error::NotFound)
    ));
    let stored = service
        .store()
        .session_by_token_hash(&hash_token(&live.token))
        .await
        .expect("stored session");
    assert_eq!(stored.revoked_at, Some(now));
    service
        .revoke_session(&live.session.id)
        .await
        .expect("second revoke");

    let bob = create_user(&service, "bob").await;
    let bob_session = service.create_session(&bob.id, ttl).await.expect("bob");
    service.set_disabled(&bob.id, true).await.expect("disable");
    assert!(matches!(
        service.lookup_session(&bob_session.token).await,
        Err(Error::NotFound)
    ));

    let dave = create_user(&service, "dave").await;
    let erin = create_user(&service, "erin").await;
    let first = service.create_session(&dave.id, ttl).await.expect("first");
    let second = service.create_session(&dave.id, ttl).await.expect("second");
    let other = service.create_session(&erin.id, ttl).await.expect("other");
    service
        .revoke_user_sessions(&dave.id)
        .await
        .expect("revoke all");
    for token in [&first.token, &second.token] {
        assert!(matches!(
            service.lookup_session(token).await,
            Err(Error::NotFound)
        ));
    }
    service
        .lookup_session(&other.token)
        .await
        .expect("other user");

    *current.lock().expect("clock") = now.add(ttl);
    assert!(matches!(
        service.lookup_session(&other.token).await,
        Err(Error::NotFound)
    ));
}

#[tokio::test]
async fn update_guards_the_last_admin() {
    let (service, _db) = service().await;
    let root = service
        .create("root", "", TEST_PASSWORD, true)
        .await
        .expect("root");
    for update in [
        Update {
            is_admin: Some(false),
            ..Update::default()
        },
        Update {
            disabled: Some(true),
            ..Update::default()
        },
    ] {
        assert!(matches!(
            service.update(&root.id, update).await,
            Err(Error::LastAdmin)
        ));
    }
    let second = service
        .create("second", "", TEST_PASSWORD, true)
        .await
        .expect("second");
    service
        .update(
            &root.id,
            Update {
                is_admin: Some(false),
                ..Update::default()
            },
        )
        .await
        .expect("demote with a second admin");
    assert!(matches!(
        service
            .update(
                &second.id,
                Update {
                    disabled: Some(true),
                    ..Update::default()
                }
            )
            .await,
        Err(Error::LastAdmin)
    ));
}

#[tokio::test]
async fn update_fields_and_validation() {
    let (service, _db) = service().await;
    let alice = create_user(&service, "alice").await;
    let got = service
        .update(
            &alice.id,
            Update {
                display_name: Some("Alice A".to_string()),
                ..Update::default()
            },
        )
        .await
        .expect("update");
    assert_eq!(got.display_name, "Alice A");
    assert!(!got.is_admin && !got.disabled);
    assert!(matches!(
        service
            .update(
                &alice.id,
                Update {
                    display_name: Some("  ".to_string()),
                    ..Update::default()
                }
            )
            .await,
        Err(Error::InvalidDisplayName(_))
    ));
    assert!(matches!(
        service
            .update(
                &alice.id,
                Update {
                    password: Some("short".to_string()),
                    ..Update::default()
                }
            )
            .await,
        Err(Error::InvalidPassword(_))
    ));
    assert!(matches!(
        service
            .update(
                "missing",
                Update {
                    display_name: Some("x".to_string()),
                    ..Update::default()
                }
            )
            .await,
        Err(Error::NotFound)
    ));
}

#[tokio::test]
async fn update_revokes_sessions() {
    let (svc, _db) = service().await;
    let alice = create_user(&svc, "alice").await;
    for update in [
        Update {
            disabled: Some(true),
            ..Update::default()
        },
        Update {
            password: Some("a brand new password".to_string()),
            ..Update::default()
        },
    ] {
        let session = svc.create_session(&alice.id, HOUR).await.expect("session");
        svc.update(&alice.id, update).await.expect("update");
        assert!(matches!(
            svc.lookup_session(&session.token).await,
            Err(Error::NotFound)
        ));
    }
}

#[tokio::test]
async fn demotion_ends_sessions() {
    let (svc, _db) = service().await;
    svc.create("root", "", TEST_PASSWORD, true)
        .await
        .expect("root");
    let alice = svc
        .create("alice", "", TEST_PASSWORD, true)
        .await
        .expect("alice");
    let session = svc.create_session(&alice.id, HOUR).await.expect("session");
    let (_, user) = svc.lookup_session(&session.token).await.expect("lookup");
    assert!(user.is_admin);
    // Changing something else keeps the session.
    svc.update(
        &alice.id,
        Update {
            is_admin: Some(true),
            display_name: Some("Alice".to_string()),
            ..Update::default()
        },
    )
    .await
    .expect("no-op admin update");
    svc.lookup_session(&session.token)
        .await
        .expect("session kept");
    svc.update(
        &alice.id,
        Update {
            is_admin: Some(false),
            ..Update::default()
        },
    )
    .await
    .expect("demote");
    assert!(matches!(
        svc.lookup_session(&session.token).await,
        Err(Error::NotFound)
    ));
    // Promotion does not sign anyone out.
    let second = svc.create_session(&alice.id, HOUR).await.expect("session");
    svc.update(
        &alice.id,
        Update {
            is_admin: Some(true),
            ..Update::default()
        },
    )
    .await
    .expect("promote");
    svc.lookup_session(&second.token)
        .await
        .expect("session kept");
}

#[tokio::test]
async fn change_password_keeps_only_the_current_session() {
    let (service, _db) = service().await;
    let alice = create_user(&service, "alice").await;
    let keep = service.create_session(&alice.id, HOUR).await.expect("keep");
    let drop = service.create_session(&alice.id, HOUR).await.expect("drop");
    service
        .change_password(&alice.id, "another long password", &keep.session.id)
        .await
        .expect("change");
    service.lookup_session(&keep.token).await.expect("kept");
    assert!(matches!(
        service.lookup_session(&drop.token).await,
        Err(Error::NotFound)
    ));
    service
        .verify("alice", "another long password")
        .await
        .expect("new password");
}

#[tokio::test]
async fn list_page() {
    let (service, _db) = service().await;
    for name in ["dave", "alice", "carol", "bob"] {
        create_user(&service, name).await;
    }
    let page = service.list_page("alice", 2).await.expect("page");
    assert_eq!(page.len(), 2);
    assert_eq!(page[0].username, "bob");
    assert_eq!(page[1].username, "carol");
    assert_eq!(service.count().await.expect("count"), 4);
    assert_eq!(service.list().await.expect("list").len(), 4);
}

#[tokio::test]
async fn session_token_stored_hashed() {
    let (service, _db) = service().await;
    let alice = create_user(&service, "alice").await;
    let session = service
        .create_session(&alice.id, HOUR)
        .await
        .expect("session");
    // 32 bytes, base64url, unpadded.
    assert_eq!(session.token.len(), 43);
    assert!(!session.token.contains('='));
    assert!(session
        .token
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_'));
    // Stored as hex(sha256), 64 characters.
    let stored = hash_token(&session.token);
    assert_eq!(stored.len(), 64);
    assert!(stored
        .bytes()
        .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase()));
    service
        .store()
        .session_by_token_hash(&stored)
        .await
        .expect("stored under the hash");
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
async fn list_count() {
    let (service, _db) = service().await;
    for username in ["carol", "alice", "bob"] {
        create_user(&service, username).await;
    }
    let list = service.list().await.expect("list");
    let names: Vec<&str> = list.iter().map(|user| user.username.as_str()).collect();
    assert_eq!(names, vec!["alice", "bob", "carol"]);
    assert_eq!(service.count().await.expect("count"), list.len() as i64);
}

#[tokio::test]
async fn update_session() {
    let (service, _db) = service().await;
    let user = create_user(&service, "alice").await;
    let issued = service
        .create_session(&user.id, HOUR)
        .await
        .expect("session");
    let last_seen = issued
        .session
        .created_at
        .add(moss_platform::timestamp::MINUTE * 5);
    let expires = issued.session.created_at.add(HOUR * 2);
    service
        .update_session(&issued.session.id, last_seen, expires)
        .await
        .expect("update session");

    let (session, _) = service.lookup_session(&issued.token).await.expect("lookup");
    assert_eq!(session.last_seen_at, last_seen);
    assert_eq!(session.expires_at, expires);

    service
        .revoke_session(&issued.session.id)
        .await
        .expect("revoke");
    // A revoked session's update changes nothing and is not an error.
    service
        .update_session(
            &issued.session.id,
            last_seen.add(moss_platform::timestamp::MINUTE),
            expires.add(moss_platform::timestamp::MINUTE),
        )
        .await
        .expect("update of a revoked session");
    assert!(matches!(
        service.lookup_session(&issued.token).await,
        Err(Error::NotFound)
    ));
}

#[test]
fn normalize_email_folds_trims_and_checks_shape() {
    assert_eq!(
        normalize_email("  Alice@Example.COM ").unwrap(),
        "alice@example.com"
    );
    assert_eq!(normalize_email("a@b.c").unwrap(), "a@b.c");
    let long = format!("{}@example.com", "a".repeat(243));
    assert_eq!(long.len(), 255);
    for bad in [
        "",
        "plain",
        "a@@b.com",
        "a@b@c.com",
        "@example.com",
        "a@example",
        "a@.example.com",
        "a@example.com.",
        "a b@example.com",
        "a@exa\tmple.com",
        "a@exa\u{7}mple.com",
        long.as_str(),
    ] {
        assert!(
            matches!(normalize_email(bad), Err(Error::InvalidEmail(_))),
            "{bad:?}"
        );
    }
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

#[tokio::test]
async fn verifying_without_an_email_is_refused() {
    let (service, _db) = service().await;
    let alice = create_user(&service, "alice").await;
    let verify = Update {
        email_verified: Some(true),
        ..Update::default()
    };
    assert!(matches!(
        service.update(&alice.id, verify.clone()).await,
        Err(Error::InvalidEmail(_))
    ));
    let clear_and_verify = Update {
        email: Some(None),
        email_verified: Some(true),
        ..Update::default()
    };
    assert!(matches!(
        service.update(&alice.id, clear_and_verify).await,
        Err(Error::InvalidEmail(_))
    ));
}

#[tokio::test]
async fn create_with_email_normalises_and_refuses_duplicates() {
    let (service, _db) = service().await;
    let u = service
        .create_with_email("alice", "", TEST_PASSWORD, false, Some("A@Example.com"))
        .await
        .unwrap();
    assert_eq!(u.email.as_deref(), Some("a@example.com"));
    assert_eq!(service.by_username("alice").await.unwrap().email, u.email);
    assert!(matches!(
        service
            .create_with_email("bobby", "", TEST_PASSWORD, false, Some("a@example.com"))
            .await,
        Err(Error::EmailTaken)
    ));
    assert!(matches!(
        service.by_username("bobby").await,
        Err(Error::NotFound)
    ));
    assert!(matches!(
        service
            .create_with_email("carol", "", TEST_PASSWORD, false, Some("bad"))
            .await,
        Err(Error::InvalidEmail(_))
    ));
}
