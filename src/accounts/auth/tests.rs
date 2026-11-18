//! The Go tests of `internal/accounts/auth`, ported at the service level; the
//! HTTP half runs in `server::tests`.

use std::sync::{Arc, Mutex};

use super::*;
use crate::accounts::users;
use crate::platform::db::dbtest;
use crate::timestamp::{HOUR, MINUTE, SECOND};

const TEST_PASSWORD: &str = "correct horse battery";
const TEST_SETUP_CODE: &str = "preset-setup-code";

struct Harness {
    users: Arc<users::Service>,
    service: Service,
    clock: Arc<Mutex<Timestamp>>,
    _db: dbtest::TestDb,
}

impl Harness {
    async fn new(ttl: Duration, max_age: Duration, setup_code: &str) -> Harness {
        let db = dbtest::open_test_db().await;
        let start = Timestamp(1_772_600_767_000);
        let clock = Arc::new(Mutex::new(start));
        let read = Arc::clone(&clock);
        let users_clock: users::Clock = Arc::new(move || *read.lock().expect("clock"));
        let users = Arc::new(users::Service::with_clock(
            users::Store::new(db.db().clone()),
            Arc::clone(&users_clock),
        ));
        let cfg = Config {
            ttl,
            max_age,
            cookie_secure: false,
            setup_code: setup_code.to_string(),
            now: users_clock,
        };
        let service = Service::new(Arc::clone(&users), cfg);
        Harness {
            users,
            service,
            clock,
            _db: db,
        }
    }

    fn now(&self) -> Timestamp {
        *self.clock.lock().expect("clock")
    }

    fn advance(&self, d: Duration) {
        let mut clock = self.clock.lock().expect("clock");
        *clock = clock.add(d);
    }

    async fn create_user(&self, name: &str, admin: bool) -> users::User {
        self.users
            .create(name, "", TEST_PASSWORD, admin)
            .await
            .expect("create user")
    }

    fn cfg(&self) -> Config {
        Config {
            ttl: 10 * HOUR,
            max_age: 30 * HOUR,
            cookie_secure: false,
            setup_code: TEST_SETUP_CODE.to_string(),
            now: Arc::clone(&self.service.cfg.now),
        }
    }
}

fn ten_hours() -> Duration {
    10 * HOUR
}

fn thirty_hours() -> Duration {
    30 * HOUR
}

#[tokio::test]
async fn login_ok() {
    let h = Harness::new(ten_hours(), thirty_hours(), "").await;
    let alice = h.create_user("alice", true).await;
    let t0 = h.now();
    let result = h
        .service
        .login("alice", TEST_PASSWORD)
        .await
        .expect("login");
    assert!(!result.token.is_empty());
    assert_eq!(result.expires_at, t0.add(ten_hours()));
    assert_eq!(result.user.id, alice.id);
    assert_eq!(result.user.username, "alice");
    assert!(result.user.is_admin);
    // The session cookie carries Go's attributes.
    let cookie = session_cookie(false, &result.token, result.expires_at);
    assert!(cookie.starts_with(&format!("{COOKIE_NAME}={}", result.token)));
    assert!(cookie.contains("; Path=/"));
    assert!(cookie.contains("; Expires="));
    assert!(cookie.contains(" GMT"));
    assert!(cookie.contains("; Max-Age="));
    assert!(cookie.contains("; HttpOnly"));
    assert!(cookie.contains("; SameSite=Lax"));
    assert!(!cookie.contains("; Secure"));
    assert!(!cookie.contains("moss_session=;"));
}

#[tokio::test]
async fn login_cookie_secure() {
    let h = Harness::new(ten_hours(), thirty_hours(), "").await;
    h.create_user("alice", false).await;
    let result = h
        .service
        .login("alice", TEST_PASSWORD)
        .await
        .expect("login");
    let cookie = session_cookie(true, &result.token, result.expires_at);
    assert!(cookie.contains("; Secure"));
    let cleared = clear_session_cookie(true);
    assert_eq!(
        cleared,
        "moss_session=; Path=/; Max-Age=0; HttpOnly; Secure; SameSite=Lax"
    );
}

#[tokio::test]
async fn login_failures_are_identical() {
    let h = Harness::new(ten_hours(), thirty_hours(), "").await;
    h.create_user("alice", false).await;
    let bob = h.create_user("bob", false).await;
    h.users.set_disabled(&bob.id, true).await.expect("disable");
    for (username, password) in [
        ("alice", "wrong password"),
        ("ghost", TEST_PASSWORD),
        ("bob", TEST_PASSWORD),
    ] {
        let err = h
            .service
            .login(username, password)
            .await
            .expect_err("fails");
        assert!(
            matches!(err, Error::Users(users::Error::InvalidCredentials)),
            "{username}: {err}"
        );
    }
}

#[tokio::test]
async fn logout_revokes() {
    let h = Harness::new(ten_hours(), thirty_hours(), "").await;
    h.create_user("alice", false).await;
    let token = h
        .service
        .login("alice", TEST_PASSWORD)
        .await
        .expect("login")
        .token;
    h.service.logout(&token).await.expect("logout");
    assert!(matches!(
        h.service.authenticate(&token).await,
        Err(Error::Users(users::Error::NotFound))
    ));
    h.service.logout(&token).await.expect("logout again");
    h.service
        .logout("not-a-token")
        .await
        .expect("unknown token");
}

#[tokio::test]
async fn expired_and_revoked_rejected() {
    let h = Harness::new(ten_hours(), thirty_hours(), "").await;
    h.create_user("alice", false).await;
    let token = h
        .service
        .login("alice", TEST_PASSWORD)
        .await
        .expect("login")
        .token;
    h.advance(ten_hours());
    assert!(matches!(
        h.service.authenticate(&token).await,
        Err(Error::Users(users::Error::NotFound))
    ));
    // A revoked session is rejected at once.
    let second = h
        .service
        .login("alice", TEST_PASSWORD)
        .await
        .expect("login")
        .token;
    h.service.logout(&second).await.expect("logout");
    assert!(matches!(
        h.service.authenticate(&second).await,
        Err(Error::Users(users::Error::NotFound))
    ));
}

#[tokio::test]
async fn session_renewal() {
    let h = Harness::new(ten_hours(), thirty_hours(), "").await;
    h.create_user("alice", false).await;
    let token = h
        .service
        .login("alice", TEST_PASSWORD)
        .await
        .expect("login")
        .token;
    // Halfway through the TTL the session is renewed to now + TTL.
    h.advance(6 * HOUR);
    let at = h.now();
    let auth = h.service.authenticate(&token).await.expect("authenticate");
    assert!(auth.renewed);
    assert_eq!(auth.session.expires_at, at.add(ten_hours()));
    // The hard cap holds: no renewal can pass created_at + MaxAge.
    let capped = Harness::new(ten_hours(), 12 * HOUR, "").await;
    capped.create_user("alice", false).await;
    let token = capped
        .service
        .login("alice", TEST_PASSWORD)
        .await
        .expect("login")
        .token;
    capped.advance(6 * HOUR);
    let auth = capped
        .service
        .authenticate(&token)
        .await
        .expect("authenticate");
    assert!(auth.renewed);
    assert_eq!(
        auth.session.expires_at,
        auth.session.created_at.add(12 * HOUR)
    );
}

#[tokio::test]
async fn last_seen_at_throttled() {
    let h = Harness::new(ten_hours(), thirty_hours(), "").await;
    h.create_user("alice", false).await;
    let result = h
        .service
        .login("alice", TEST_PASSWORD)
        .await
        .expect("login");
    let token = result.token;
    let issued = result.expires_at.sub(ten_hours());
    // Within a minute, last_seen_at does not move.
    h.advance(30 * SECOND);
    let auth = h.service.authenticate(&token).await.expect("authenticate");
    assert_eq!(auth.session.last_seen_at, issued);
    // After a minute it does.
    h.advance(31 * SECOND);
    let auth = h.service.authenticate(&token).await.expect("authenticate");
    assert_eq!(auth.session.last_seen_at, h.now());
}

#[tokio::test]
async fn token_never_stored() {
    let h = Harness::new(ten_hours(), thirty_hours(), "").await;
    h.create_user("alice", false).await;
    let token = h
        .service
        .login("alice", TEST_PASSWORD)
        .await
        .expect("login")
        .token;
    let rows = h
        ._db
        .query("SELECT token_hash FROM auth_sessions")
        .fetch_all(&h._db)
        .await
        .expect("token hashes");
    assert_eq!(rows.len(), 1);
    let stored: String = rows[0].get("token_hash").expect("token hash");
    assert_ne!(stored, token);
    assert_eq!(stored, users::hash_token(&token));
    assert_eq!(stored.len(), 64);
}

#[tokio::test]
async fn disabled_user_session_rejected() {
    let h = Harness::new(ten_hours(), thirty_hours(), "").await;
    let alice = h.create_user("alice", false).await;
    let token = h
        .service
        .login("alice", TEST_PASSWORD)
        .await
        .expect("login")
        .token;
    h.users
        .set_disabled(&alice.id, true)
        .await
        .expect("disable");
    assert!(matches!(
        h.service.authenticate(&token).await,
        Err(Error::Users(users::Error::NotFound))
    ));
}

#[tokio::test]
async fn login_rate_limit() {
    let h = Harness::new(ten_hours(), thirty_hours(), "").await;
    h.create_user("alice", false).await;
    for _ in 0..10 {
        let _ = h.service.login("alice", "wrong password").await;
    }
    // The right password is refused while the lock holds.
    let err = h
        .service
        .login("alice", TEST_PASSWORD)
        .await
        .expect_err("blocked");
    match err {
        Error::TooManyAttempts(wait) => assert_eq!(wait, MINUTE),
        other => panic!("got {other}"),
    }
    h.advance(MINUTE);
    h.service
        .login("alice", TEST_PASSWORD)
        .await
        .expect("after the wait");
}

#[tokio::test]
async fn login_rate_limit_unknown_user() {
    let h = Harness::new(ten_hours(), thirty_hours(), "").await;
    for _ in 0..10 {
        let _ = h.service.login("ghost", TEST_PASSWORD).await;
    }
    assert!(matches!(
        h.service.login("ghost", TEST_PASSWORD).await,
        Err(Error::TooManyAttempts(_))
    ));
}

#[test]
fn retry_after_caps() {
    let at = Arc::new(Mutex::new(Timestamp(1_000_000_000)));
    let read = Arc::clone(&at);
    let limiter = Limiter::new(Arc::new(move || *read.lock().expect("clock")));
    for _ in 0..9 {
        limiter.fail("alice");
    }
    assert!(
        limiter.blocked("alice").is_none(),
        "blocked before the tenth"
    );
    let want = [1, 2, 4, 8, 15, 15, 15];
    for (i, minutes) in want.iter().enumerate() {
        limiter.fail("alice");
        let wait = limiter.blocked("alice").expect("blocked");
        assert_eq!(wait, *minutes * MINUTE, "failure {}", i + 10);
        let mut clock = at.lock().expect("clock");
        *clock = clock.add(wait);
    }
    limiter.reset("alice");
    assert!(limiter.blocked("alice").is_none());
}

#[tokio::test]
async fn setup_creates_first_admin() {
    let h = Harness::new(ten_hours(), thirty_hours(), TEST_SETUP_CODE).await;
    assert!(h.service.needs_setup().await.expect("state"));
    let result = h
        .service
        .setup(TEST_SETUP_CODE, "admin", "Admin", TEST_PASSWORD)
        .await
        .expect("setup");
    assert!(result.user.is_admin);
    assert!(!result.token.is_empty());
    let auth = h.service.authenticate(&result.token).await.expect("me");
    assert_eq!(auth.user.username, "admin");
    assert!(!h.service.needs_setup().await.expect("state"));
    assert!(matches!(
        h.service
            .setup(TEST_SETUP_CODE, "second", "", TEST_PASSWORD)
            .await,
        Err(Error::AlreadySetUp)
    ));
    assert_eq!(h.users.count().await.expect("count"), 1);
}

#[tokio::test]
async fn setup_wrong_code() {
    let h = Harness::new(ten_hours(), thirty_hours(), TEST_SETUP_CODE).await;
    assert!(matches!(
        h.service.setup("nope", "admin", "", TEST_PASSWORD).await,
        Err(Error::InvalidSetupCode)
    ));
    assert_eq!(h.users.count().await.expect("count"), 0);
}

#[tokio::test]
async fn setup_invalid_username_and_password() {
    let h = Harness::new(ten_hours(), thirty_hours(), TEST_SETUP_CODE).await;
    assert!(matches!(
        h.service
            .setup(TEST_SETUP_CODE, "ADMIN", "", TEST_PASSWORD)
            .await,
        Err(Error::Users(users::Error::InvalidUsername(_)))
    ));
    assert!(matches!(
        h.service.setup(TEST_SETUP_CODE, "admin", "", "short").await,
        Err(Error::Users(users::Error::InvalidPassword(_)))
    ));
    assert_eq!(h.users.count().await.expect("count"), 0);
}

#[tokio::test]
async fn setup_concurrent_creates_one_admin() {
    let h = Harness::new(ten_hours(), thirty_hours(), TEST_SETUP_CODE).await;
    let shared = Arc::new(Service::new(Arc::clone(&h.users), h.cfg()));
    let mut tasks = Vec::new();
    for _ in 0..8 {
        let service = Arc::clone(&shared);
        tasks.push(tokio::spawn(async move {
            service
                .setup(TEST_SETUP_CODE, "admin", "", TEST_PASSWORD)
                .await
        }));
    }
    let mut ok = 0;
    for task in tasks {
        match task.await.expect("join") {
            Ok(_) => ok += 1,
            Err(Error::AlreadySetUp) | Err(Error::Users(users::Error::UsernameTaken)) => {}
            Err(other) => panic!("unexpected {other}"),
        }
    }
    assert_eq!(ok, 1);
    assert_eq!(h.users.count().await.expect("count"), 1);
}

#[tokio::test]
async fn setup_code_logging() {
    let h = Harness::new(ten_hours(), thirty_hours(), "").await;
    let code = h
        .service
        .setup_code()
        .await
        .expect("code")
        .expect("generated");
    // 20 random bytes as base32 without padding: 32 characters.
    assert_eq!(code.len(), 32);
    assert!(code
        .bytes()
        .all(|b| b.is_ascii_uppercase() || (b'2'..=b'7').contains(&b)));
    // A second call returns the same code until a user exists.
    assert_eq!(
        h.service.setup_code().await.expect("code"),
        Some(code.clone())
    );
    h.service
        .setup(&code, "admin", "", TEST_PASSWORD)
        .await
        .expect("setup");
    assert_eq!(h.service.setup_code().await.expect("code"), None);
}

#[tokio::test]
async fn a_preset_code_is_used_verbatim() {
    let h = Harness::new(ten_hours(), thirty_hours(), TEST_SETUP_CODE).await;
    assert_eq!(
        h.service.setup_code().await.expect("code"),
        Some(TEST_SETUP_CODE.to_string())
    );
}

#[test]
fn max_age_truncates_like_go() {
    // Go: int(time.Until(expiresAt).Seconds()) on a nanosecond clock. A 720 h
    // session whose cookie is written one nanosecond later reads 2591999, and
    // only a write at the very instant the expiry was set reads 2592000.
    let now = 1_772_600_767_000_000_000_i128;
    let expires = Timestamp(i64::try_from(now / 1_000_000).expect("ms") + 2_592_000_000);
    assert_eq!(super::max_age_at(expires, now), 2_592_000);
    assert_eq!(super::max_age_at(expires, now + 1), 2_591_999);
    assert_eq!(
        super::max_age_at(Timestamp(0), now + 1),
        1,
        "an expired session floors at one"
    );
}

/// The cookie's fixed text, captured from Go.
#[test]
fn cookie_text_matches_go() {
    // Captured from Go: http.SetCookie with Name moss_session, Path "/",
    // HttpOnly, SameSite=Lax, an Expires in http.TimeFormat and MaxAge in whole
    // seconds, never below one.
    let expires = Timestamp(1_772_600_767_000); // 2026-03-04T05:06:07Z
    assert_eq!(http_time(expires), "Wed, 04 Mar 2026 05:06:07 GMT");
    // A session that has already expired: the whole text is fixed, because
    // Max-Age floors at one whatever the clock says.
    assert_eq!(
        session_cookie(false, "tok", expires),
        "moss_session=tok; Path=/; Expires=Wed, 04 Mar 2026 05:06:07 GMT; \
         Max-Age=1; HttpOnly; SameSite=Lax"
    );
    assert_eq!(
        session_cookie(true, "tok", expires),
        "moss_session=tok; Path=/; Expires=Wed, 04 Mar 2026 05:06:07 GMT; \
         Max-Age=1; HttpOnly; Secure; SameSite=Lax"
    );
    // A live session. `session_cookie` reads the clock once, so the TTL is the
    // whole seconds left, and the read can cross a millisecond boundary after
    // the test's own read of the clock: 3599 or 3600 for an hour, as Go's
    // `time.Until(expiresAt).Seconds()` truncates the same way. Every other
    // byte is exact.
    let future = Timestamp::now().add(HOUR);
    let cookie = session_cookie(false, "tok", future);
    let head = format!(
        "moss_session=tok; Path=/; Expires={}; Max-Age=",
        http_time(future)
    );
    let tail = "; HttpOnly; SameSite=Lax";
    let ttl = cookie
        .strip_prefix(&head)
        .and_then(|rest| rest.strip_suffix(tail))
        .unwrap_or("not the cookie's shape");
    let seconds: i64 = ttl.parse().unwrap_or(-1);
    assert!(
        seconds == 3600 || seconds == 3599,
        "Max-Age = {ttl:?} for a one-hour session: {cookie}"
    );
    assert_eq!(
        clear_session_cookie(false),
        "moss_session=; Path=/; Max-Age=0; HttpOnly; SameSite=Lax"
    );
    assert_eq!(
        clear_session_cookie(true),
        "moss_session=; Path=/; Max-Age=0; HttpOnly; Secure; SameSite=Lax"
    );
}
