//! Passkey tests. A software authenticator plays the browser: it answers the
//! registration and sign-in options the service hands out.

use std::sync::{Arc, Mutex};

use webauthn_authenticator_rs::softpasskey::SoftPasskey;
use webauthn_authenticator_rs::WebauthnAuthenticator;
use webauthn_rs::prelude::{CreationChallengeResponse, Url};

use super::testing::{soft, ORIGIN};
use super::*;
use moss_platform::db::dbtest;

const PASSWORD: &str = "correct horse battery";

struct Harness {
    service: Service,
    users: Arc<users::Service>,
    db: Db,
    clock: Arc<Mutex<Timestamp>>,
    _test_db: dbtest::TestDb,
}

impl Harness {
    async fn new() -> Harness {
        Harness::with_url(Some(ORIGIN)).await
    }

    async fn with_url(url: Option<&str>) -> Harness {
        let test_db = dbtest::open_test_db().await;
        let db = test_db.db().clone();
        let clock = Arc::new(Mutex::new(Timestamp(1_772_600_767_000)));
        let read = Arc::clone(&clock);
        let now: users::Clock = Arc::new(move || *read.lock().expect("clock"));
        let users = Arc::new(users::Service::with_clock(
            users::Store::new(db.clone()),
            Arc::clone(&now),
        ));
        let url = url.map(|u| PublicUrl::parse(u).expect("public url"));
        let signin = Arc::new(crate::signin::SignIn::fixed(&users, url, None));
        let service = Service::new(db.clone(), Arc::clone(&users), signin, now);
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

    /// Registers a passkey for `user` with `auth` and returns its info.
    async fn register(&self, user: &users::User, auth: &mut SoftPasskey, name: &str) -> Info {
        let (ceremony, options) = self.service.start_registration(user).await.expect("start");
        let options = for_soft_passkey(options);
        let reg = auth
            .do_registration(Url::parse(ORIGIN).unwrap(), options)
            .expect("authenticator");
        self.service
            .finish_registration(user, &ceremony, name, serde_json::to_value(&reg).unwrap())
            .await
            .expect("finish registration")
    }
}

/// The creation options as the test authenticator can use them. `SoftPasskey`
/// cannot store a resident key, so the test drops that one requirement; the
/// real requirement is checked in `registration_asks_for_a_discoverable_passkey`.
fn for_soft_passkey(options: serde_json::Value) -> CreationChallengeResponse {
    let mut options: CreationChallengeResponse = serde_json::from_value(options).expect("options");
    if let Some(selection) = options.public_key.authenticator_selection.as_mut() {
        selection.resident_key = None;
        selection.require_resident_key = false;
    }
    options
}

#[tokio::test]
async fn unavailable_without_a_usable_public_url() {
    for url in [None, Some("http://192.168.1.10")] {
        let h = Harness::with_url(url).await;
        let user = h.user("alice").await;
        assert!(!h.service.available());
        assert!(matches!(
            h.service.start_registration(&user).await,
            Err(Error::Unavailable)
        ));
        assert!(matches!(
            h.service.start_login(None).await,
            Err(Error::Unavailable)
        ));
    }
    assert!(Harness::new().await.service.available());
}

#[tokio::test]
async fn wrong_origin_is_rejected() {
    let h = Harness::new().await;
    let user = h.user("alice").await;
    let (ceremony, options) = h.service.start_registration(&user).await.unwrap();
    let options = for_soft_passkey(options);
    // A sub-domain passes the authenticator's own relying party check but is
    // not the configured origin.
    let reg = soft()
        .do_registration(
            Url::parse("https://evil.media.example.com").unwrap(),
            options,
        )
        .expect("authenticator");
    let err = h
        .service
        .finish_registration(&user, &ceremony, "x", serde_json::to_value(&reg).unwrap())
        .await
        .unwrap_err();
    assert!(matches!(err, Error::Rejected(_)), "{err:?}");
}

#[tokio::test]
async fn registration_is_bound_to_its_user() {
    let h = Harness::new().await;
    let a = h.user("alice").await;
    let b = h.user("bobby").await;
    let (ceremony, options) = h.service.start_registration(&a).await.unwrap();
    let options = for_soft_passkey(options);
    let reg = soft()
        .do_registration(Url::parse(ORIGIN).unwrap(), options)
        .unwrap();
    let err = h
        .service
        .finish_registration(&b, &ceremony, "x", serde_json::to_value(&reg).unwrap())
        .await
        .unwrap_err();
    assert!(matches!(err, Error::UnknownCeremony), "{err:?}");
}

#[tokio::test]
async fn registering_a_known_credential_is_refused() {
    let h = Harness::new().await;
    let user = h.user("alice").await;
    let first = h.register(&user, &mut soft(), "Laptop").await;
    // The software authenticator ignores the exclude list, so the service must
    // refuse a credential id it already stores. Make the next credential
    // collide by giving the first row its id.
    let (ceremony, options) = h.service.start_registration(&user).await.unwrap();
    assert_eq!(
        options["publicKey"]["excludeCredentials"]
            .as_array()
            .map(Vec::len),
        Some(1)
    );
    let options = for_soft_passkey(options);
    let reg = soft()
        .do_registration(Url::parse(ORIGIN).unwrap(), options)
        .unwrap();
    let reg = serde_json::to_value(&reg).unwrap();
    h.db.query("UPDATE passkeys SET credential_id = ? WHERE id = ?")
        .bind(reg["id"].as_str().unwrap().to_string())
        .bind(first.id.clone())
        .execute(&h.db)
        .await
        .unwrap();
    let err = h
        .service
        .finish_registration(&user, &ceremony, "Again", reg)
        .await
        .unwrap_err();
    assert!(matches!(err, Error::Exists), "{err:?}");
}

async fn drop_password(h: &Harness, user_id: &str) {
    h.db.query("DELETE FROM credentials WHERE user_id = ?")
        .bind(user_id.to_string())
        .execute(&h.db)
        .await
        .unwrap();
}

#[tokio::test]
async fn remove_password_needs_a_passkey() {
    let h = Harness::new().await;
    let user = h.user("alice").await;
    let err = h.service.remove_password(&user.id).await.unwrap_err();
    assert!(matches!(err, Error::LastSignInMethod), "{err:?}");
    h.register(&user, &mut soft(), "Laptop").await;
    h.service.remove_password(&user.id).await.unwrap();
    let err = h.users.verify("alice", PASSWORD).await.unwrap_err();
    assert!(matches!(err, users::Error::InvalidCredentials), "{err:?}");
}

/// The last passkey and the password removed at the same moment: one
/// removal wins and the other is refused, so the account keeps a way in.
/// It races on Postgres (`KOWNIP_TEST_POSTGRES_DSN`), where only the row
/// lock keeps both from passing the check; SQLite runs them in turn.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn removing_both_ways_in_at_once_keeps_one() {
    let h = Harness::new().await;
    for round in 0..40 {
        let user = h.user(&format!("racer{round}")).await;
        let info = h.register(&user, &mut soft(), "Laptop").await;
        let (passkey, password) = tokio::join!(
            h.service.delete(&user.id, &info.id, Remover::Owner),
            h.service.remove_password(&user.id),
        );
        let refused = |r: &Result<()>| matches!(r, Err(Error::LastSignInMethod));
        assert!(
            (passkey.is_ok() && refused(&password)) || (refused(&passkey) && password.is_ok()),
            "round {round}: passkey {passkey:?}, password {password:?}"
        );
        let has_password = h.service.has_password(&user.id).await.unwrap();
        let passkeys = h.service.list(&user.id).await.unwrap().len();
        assert_eq!(
            usize::from(has_password) + passkeys,
            1,
            "round {round}: exactly one way in is left"
        );
    }
}

/// The row lock of a removal does not hold up writes that only reference
/// the user. A row with a foreign key to `users` (here a shortcut) takes a
/// key-share lock on the user, which `FOR UPDATE` would block and `FOR NO
/// KEY UPDATE` does not. Postgres only: SQLite's `BEGIN IMMEDIATE` holds
/// every writer, and no row lock is taken there.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_row_lock_lets_rows_that_reference_the_user_in() {
    let h = Harness::new().await;
    if !h.db.is_postgres() {
        return;
    }
    let user = h.user("alice").await;
    let mut tx = h.db.begin().await.unwrap();
    lock_user(&mut tx, &user.id).await.unwrap();
    let insert =
        h.db.query(
            "INSERT INTO shortcuts (id, user_id, name, filter, created_at, updated_at) \
             VALUES ('s1', ?, 'Films', '{}', 1, 1)",
        )
        .bind(user.id.clone())
        .execute(&h.db);
    let inserted = tokio::time::timeout(std::time::Duration::from_secs(5), insert).await;
    tx.commit().await.unwrap();
    inserted
        .expect("the insert waits for the row lock")
        .unwrap();
}

#[tokio::test]
async fn too_many_ceremonies_are_busy() {
    let h = Harness::new().await;
    for _ in 0..MAX_CEREMONIES {
        h.service.start_login(None).await.expect("start");
    }
    let err = h.service.start_login(None).await.unwrap_err();
    assert!(matches!(err, Error::Busy), "{err:?}");
    // Expired ceremonies make room again.
    h.advance_ms(CEREMONY_TTL_MS + 1);
    h.service.start_login(None).await.expect("room again");
}

#[tokio::test]
async fn a_full_sign_in_store_does_not_block_registration() {
    let h = Harness::new().await;
    let user = h.user("alice").await;
    for _ in 0..MAX_CEREMONIES {
        h.service.start_login(None).await.expect("start");
    }
    assert!(matches!(
        h.service.start_login(None).await,
        Err(Error::Busy)
    ));
    let info = h.register(&user, &mut soft(), "Laptop").await;
    assert_eq!(info.name, "Laptop");
}

#[tokio::test]
async fn sign_in_starts_are_limited_per_address() {
    let h = Harness::new().await;
    let ip = |text: &str| Some(text.parse::<IpAddr>().unwrap());
    for _ in 0..LOGIN_STARTS_PER_WINDOW {
        h.service
            .start_login(ip("203.0.113.9"))
            .await
            .expect("start");
        h.advance_ms(1_000);
    }
    let err = h.service.start_login(ip("203.0.113.9")).await.unwrap_err();
    assert!(
        matches!(err, Error::RateLimited(wait) if wait == Duration::from_secs(40)),
        "{err:?}"
    );
    h.service
        .start_login(ip("198.51.100.4"))
        .await
        .expect("another address has its own budget");
    for _ in 0..LOGIN_STARTS_PER_WINDOW {
        h.service
            .start_login(ip("2001:db8:1:2::1"))
            .await
            .expect("start");
    }
    let err = h
        .service
        .start_login(ip("2001:db8:1:2::ffff"))
        .await
        .unwrap_err();
    assert!(
        matches!(err, Error::RateLimited(_)),
        "one /64 shares a budget"
    );
    h.advance_ms(40_000);
    h.service
        .start_login(ip("203.0.113.9"))
        .await
        .expect("the oldest start left the window");
}

#[tokio::test]
async fn registration_asks_for_a_discoverable_passkey() {
    // Sign-in sends no credential list, so a passkey the authenticator does not
    // store (a non-resident key) could never sign in.
    let h = Harness::new().await;
    let user = h.user("alice").await;
    let (_, options) = h.service.start_registration(&user).await.unwrap();
    let selection = &options["publicKey"]["authenticatorSelection"];
    assert_eq!(selection["residentKey"], "required");
    assert_eq!(selection["requireResidentKey"], true);
}

/// Links a made-up outside account to `user_id` through a provider of its
/// own, which is on when `enabled`.
async fn link_outside_account(h: &Harness, user_id: &str, enabled: bool) {
    let provider = format!("p-{user_id}");
    h.db.query(
        "INSERT INTO signin_providers (id, label, label_key, enabled, issuer, client_id, secret, \
         scopes, unknown_users, allow_http, position, created_at, updated_at) \
         VALUES (?, ?, ?, ?, ?, 'moss', '', 'openid', 'refuse', ?, 1, 1, 1)",
    )
    .bind(provider.clone())
    .bind(provider.clone())
    .bind(provider.clone())
    .bind(enabled)
    .bind(format!("https://{provider}.example.com"))
    .bind(false)
    .execute(&h.db)
    .await
    .unwrap();
    h.db.query(
        "INSERT INTO signin_links (id, user_id, provider_id, issuer, subject, created_at) \
         VALUES (?, ?, ?, ?, 'sub', 1)",
    )
    .bind(format!("link-{user_id}"))
    .bind(user_id.to_string())
    .bind(provider.clone())
    .bind(format!("https://{provider}.example.com"))
    .execute(&h.db)
    .await
    .unwrap();
}

#[tokio::test]
async fn passkey_delete_counts_links() {
    let h = Harness::new().await;
    let user = h.user("alice").await;
    let info = h.register(&user, &mut soft(), "Laptop").await;
    drop_password(&h, &user.id).await;
    link_outside_account(&h, &user.id, true).await;
    h.service
        .delete(&user.id, &info.id, Remover::Owner)
        .await
        .unwrap();
}

#[tokio::test]
async fn password_removal_counts_links() {
    let h = Harness::new().await;
    let user = h.user("alice").await;
    link_outside_account(&h, &user.id, true).await;
    h.service.remove_password(&user.id).await.unwrap();
    assert!(!h.service.has_password(&user.id).await.unwrap());
}

/// A link to a turned-off provider signs no one in, so it is no way in.
#[tokio::test]
async fn links_of_off_providers_do_not_count() {
    let h = Harness::new().await;
    let user = h.user("alice").await;
    link_outside_account(&h, &user.id, false).await;
    let err = h.service.remove_password(&user.id).await.unwrap_err();
    assert!(matches!(err, Error::LastSignInMethod), "{err:?}");
    let info = h.register(&user, &mut soft(), "Laptop").await;
    drop_password(&h, &user.id).await;
    let err = h
        .service
        .delete(&user.id, &info.id, Remover::Owner)
        .await
        .unwrap_err();
    assert!(matches!(err, Error::LastSignInMethod), "{err:?}");
}

/// Signs in with `auth`, which holds the credential of passkey `id`. The test
/// authenticator stores no resident key, so the test names the credential and
/// adds the user handle, as a browser's passkey would.
async fn sign_in_with(h: &Harness, auth: &mut SoftPasskey, id: &str) -> Result<users::User> {
    let row =
        h.db.query(
            "SELECT k.credential_id, u.handle FROM passkeys k \
             JOIN passkey_users u ON u.user_id = k.user_id WHERE k.id = ?",
        )
        .bind(id.to_string())
        .fetch_one(&h.db)
        .await
        .unwrap();
    let credential_id: String = row.get("credential_id").unwrap();
    let handle = Uuid::parse_str(&row.get::<String>("handle").unwrap()).unwrap();
    let (ceremony, mut options) = h.service.start_login(None).await.expect("start");
    options["publicKey"]["allowCredentials"] =
        serde_json::json!([{ "type": "public-key", "id": credential_id }]);
    let answer = auth
        .do_authentication(
            Url::parse(ORIGIN).unwrap(),
            serde_json::from_value(options).expect("options"),
        )
        .expect("authenticator");
    let mut answer = serde_json::to_value(&answer).unwrap();
    answer["response"]["userHandle"] = URL_SAFE_NO_PAD.encode(handle.as_bytes()).into();
    h.service.finish_login(&ceremony, answer).await
}

async fn host_of(h: &Harness, id: &str) -> Option<String> {
    h.db.query("SELECT rp_id FROM passkeys WHERE id = ?")
        .bind(id.to_string())
        .fetch_one(&h.db)
        .await
        .unwrap()
        .get("rp_id")
        .unwrap()
}

/// A passkey from before migration 0015 has no host name. It is no way in
/// until it signs in, which stores the host.
#[tokio::test]
async fn a_passkey_with_no_host_counts_again_after_a_sign_in_with_it() {
    let h = Harness::new().await;
    let user = h.user("alice").await;
    let mut auth = soft();
    let info = h.register(&user, &mut auth, "Laptop").await;
    assert_eq!(
        host_of(&h, &info.id).await.as_deref(),
        Some("media.example.com")
    );
    h.db.query("UPDATE passkeys SET rp_id = NULL")
        .execute(&h.db)
        .await
        .unwrap();
    let err = h.service.remove_password(&user.id).await.unwrap_err();
    assert!(matches!(err, Error::LastSignInMethod), "{err:?}");

    let signed_in = sign_in_with(&h, &mut auth, &info.id).await.unwrap();
    assert_eq!(signed_in.id, user.id);
    assert_eq!(
        host_of(&h, &info.id).await.as_deref(),
        Some("media.example.com")
    );
    h.service.remove_password(&user.id).await.unwrap();
}
