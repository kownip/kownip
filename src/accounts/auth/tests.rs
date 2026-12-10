//! The Go tests of `internal/accounts/auth`, ported at the service level; the
//! HTTP half runs in `server::tests`.

use std::sync::{Arc, Mutex};

use super::*;
use crate::accounts::users;
use moss_platform::db::dbtest;
use moss_platform::timestamp::{HOUR, MINUTE, SECOND};

const TEST_PASSWORD: &str = "correct horse battery";

struct Harness {
    users: Arc<users::Service>,
    service: Service,
    clock: Arc<Mutex<Timestamp>>,
    _db: dbtest::TestDb,
}

impl Harness {
    async fn new(ttl: Duration, max_age: Duration) -> Harness {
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
            now: Arc::clone(&self.service.cfg.now),
        }
    }
}

const PLAIN: SessionCookie = SessionCookie {
    name: COOKIE_NAME,
    secure: false,
};
const SECURE: SessionCookie = SessionCookie {
    name: COOKIE_NAME,
    secure: true,
};

fn ten_hours() -> Duration {
    10 * HOUR
}

fn thirty_hours() -> Duration {
    30 * HOUR
}

#[tokio::test]
async fn login_ok() {
    let h = Harness::new(ten_hours(), thirty_hours()).await;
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
    let cookie = PLAIN.set(&result.token, result.expires_at);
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
    let h = Harness::new(ten_hours(), thirty_hours()).await;
    h.create_user("alice", false).await;
    let result = h
        .service
        .login("alice", TEST_PASSWORD)
        .await
        .expect("login");
    let cookie = SECURE.set(&result.token, result.expires_at);
    assert!(cookie.contains("; Secure"));
    let cleared = SECURE.clear();
    assert_eq!(
        cleared,
        "moss_session=; Path=/; Max-Age=0; HttpOnly; Secure; SameSite=Lax"
    );
}

#[tokio::test]
async fn login_failures_are_identical() {
    let h = Harness::new(ten_hours(), thirty_hours()).await;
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
    let h = Harness::new(ten_hours(), thirty_hours()).await;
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
    let h = Harness::new(ten_hours(), thirty_hours()).await;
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
    let h = Harness::new(ten_hours(), thirty_hours()).await;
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
    let capped = Harness::new(ten_hours(), 12 * HOUR).await;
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
    let h = Harness::new(ten_hours(), thirty_hours()).await;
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
    let h = Harness::new(ten_hours(), thirty_hours()).await;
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
    let h = Harness::new(ten_hours(), thirty_hours()).await;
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
    let h = Harness::new(ten_hours(), thirty_hours()).await;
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
    let h = Harness::new(ten_hours(), thirty_hours()).await;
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
    let h = Harness::new(ten_hours(), thirty_hours()).await;
    assert!(h.service.needs_setup().await.expect("state"));
    let result = h
        .service
        .setup("admin", "Admin", TEST_PASSWORD)
        .await
        .expect("setup");
    assert!(result.user.is_admin);
    assert!(!result.token.is_empty());
    let auth = h.service.authenticate(&result.token).await.expect("me");
    assert_eq!(auth.user.username, "admin");
    assert!(!h.service.needs_setup().await.expect("state"));
    assert!(matches!(
        h.service.setup("second", "", TEST_PASSWORD).await,
        Err(Error::AlreadySetUp)
    ));
    assert_eq!(h.users.count().await.expect("count"), 1);
}

#[tokio::test]
async fn setup_invalid_username_and_password() {
    let h = Harness::new(ten_hours(), thirty_hours()).await;
    assert!(matches!(
        h.service.setup("ADMIN", "", TEST_PASSWORD).await,
        Err(Error::Users(users::Error::InvalidUsername(_)))
    ));
    assert!(matches!(
        h.service.setup("admin", "", "short").await,
        Err(Error::Users(users::Error::InvalidPassword(_)))
    ));
    assert_eq!(h.users.count().await.expect("count"), 0);
}

#[tokio::test]
async fn setup_concurrent_creates_one_admin() {
    let h = Harness::new(ten_hours(), thirty_hours()).await;
    let shared = Arc::new(Service::new(Arc::clone(&h.users), h.cfg()));
    let mut tasks = Vec::new();
    for _ in 0..8 {
        let service = Arc::clone(&shared);
        tasks.push(tokio::spawn(async move {
            service.setup("admin", "", TEST_PASSWORD).await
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
        PLAIN.set("tok", expires),
        "moss_session=tok; Path=/; Expires=Wed, 04 Mar 2026 05:06:07 GMT; \
         Max-Age=1; HttpOnly; SameSite=Lax"
    );
    assert_eq!(
        SECURE.set("tok", expires),
        "moss_session=tok; Path=/; Expires=Wed, 04 Mar 2026 05:06:07 GMT; \
         Max-Age=1; HttpOnly; Secure; SameSite=Lax"
    );
    // A live session. `set` reads the clock once, so the TTL is the
    // whole seconds left, and the read can cross a millisecond boundary after
    // the test's own read of the clock: 3599 or 3600 for an hour, as Go's
    // `time.Until(expiresAt).Seconds()` truncates the same way. Every other
    // byte is exact.
    let future = Timestamp::now().add(HOUR);
    let cookie = PLAIN.set("tok", future);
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
        PLAIN.clear(),
        "moss_session=; Path=/; Max-Age=0; HttpOnly; SameSite=Lax"
    );
    assert_eq!(
        SECURE.clear(),
        "moss_session=; Path=/; Max-Age=0; HttpOnly; Secure; SameSite=Lax"
    );
}

fn ip(text: &str) -> Option<std::net::IpAddr> {
    Some(text.parse().expect("ip"))
}

#[tokio::test]
async fn login_lock_on_one_address_leaves_others_open() {
    let h = Harness::new(ten_hours(), thirty_hours()).await;
    h.create_user("alice", false).await;
    for _ in 0..10 {
        let _ = h
            .service
            .login_from("alice", "wrong password", ip("203.0.113.9"))
            .await;
    }
    assert!(matches!(
        h.service
            .login_from("alice", TEST_PASSWORD, ip("203.0.113.9"))
            .await,
        Err(Error::TooManyAttempts(_))
    ));
    // The account is not locked for anyone else.
    h.service
        .login_from("alice", TEST_PASSWORD, ip("198.51.100.4"))
        .await
        .expect("another address");
    h.service
        .login("alice", TEST_PASSWORD)
        .await
        .expect("no address");
}

#[tokio::test]
async fn login_address_cap_spans_usernames() {
    let h = Harness::new(ten_hours(), thirty_hours()).await;
    h.create_user("alice", false).await;
    // 29 earlier failures from this address, each on another username.
    for _ in 1..ADDRESS_FREE_FAILURES {
        h.service.addresses.fail("203.0.113.9");
    }
    let _ = h
        .service
        .login_from("bob", "wrong password", ip("203.0.113.9"))
        .await;
    // A username this address never tried is refused, even with the right
    // password.
    assert!(matches!(
        h.service
            .login_from("alice", TEST_PASSWORD, ip("203.0.113.9"))
            .await,
        Err(Error::TooManyAttempts(_))
    ));
    h.service
        .login_from("alice", TEST_PASSWORD, ip("198.51.100.4"))
        .await
        .expect("another address");
}

/// A client that makes up a new address for every guess still runs into the
/// count per username.
#[tokio::test]
async fn made_up_addresses_do_not_reset_the_username_count() {
    let h = Harness::new(ten_hours(), thirty_hours()).await;
    h.create_user("alice", false).await;
    for n in 0..USERNAME_FREE_FAILURES {
        let address = format!("203.0.113.{}", n + 1);
        let refused = h
            .service
            .login_from("alice", "wrong password", ip(&address))
            .await;
        assert!(
            matches!(refused, Err(Error::Users(users::Error::InvalidCredentials))),
            "guess {n}: {refused:?}"
        );
    }
    assert!(matches!(
        h.service
            .login_from("alice", TEST_PASSWORD, ip("198.51.100.4"))
            .await,
        Err(Error::TooManyAttempts(_))
    ));
    // Another username is not touched.
    h.create_user("bob", false).await;
    h.service
        .login_from("bob", TEST_PASSWORD, ip("198.51.100.4"))
        .await
        .expect("bob");
}

/// Past the free failures from all addresses, a username gets one guess per
/// 30 s, however many addresses try and however long it goes on; the owner
/// waits at most that long.
#[tokio::test]
async fn the_username_count_throttles_and_never_locks() {
    let h = Harness::new(ten_hours(), thirty_hours()).await;
    h.create_user("alice", false).await;
    let mut address = 0u32;
    let mut guess = |password: &'static str| {
        address += 1;
        let peer = ip(&format!("198.51.{}.{}", address / 250, address % 250 + 1));
        let service = &h.service;
        async move { service.login_from("alice", password, peer).await }
    };
    let wrong =
        |r: &Result<LoginResult>| matches!(r, Err(Error::Users(users::Error::InvalidCredentials)));
    let throttled = |r: &Result<LoginResult>| matches!(r, Err(Error::TooManyAttempts(_)));
    for _ in 0..USERNAME_FREE_FAILURES {
        assert!(wrong(&guess("wrong password").await));
    }
    for round in 0..10 {
        assert!(
            throttled(&guess("wrong password").await),
            "round {round}: at once"
        );
        h.advance(Duration((USERNAME_THROTTLE_MS - 1) * 1_000_000));
        assert!(
            throttled(&guess("wrong password").await),
            "round {round}: 1 ms early"
        );
        h.advance(Duration(1_000_000));
        assert!(
            wrong(&guess("wrong password").await),
            "round {round}: on time"
        );
    }
    // The wait never grew past 30 s, and the owner gets in after it.
    h.advance(Duration(USERNAME_THROTTLE_MS * 1_000_000));
    guess(TEST_PASSWORD)
        .await
        .expect("the owner after the wait");
}

/// Strangers failing to sign in as alice from many addresses cannot block
/// what only alice's own session can do.
#[tokio::test]
async fn session_checks_are_not_blocked_by_strangers() {
    let h = Harness::new(ten_hours(), thirty_hours()).await;
    let alice = h.create_user("alice", false).await;
    let login = h
        .service
        .login("alice", TEST_PASSWORD)
        .await
        .expect("login");
    for n in 0..USERNAME_FREE_FAILURES + 5 {
        let address = format!("203.0.113.{}", n + 1);
        let _ = h
            .service
            .login_from("alice", "wrong password", ip(&address))
            .await;
    }
    assert!(h.service.usernames.blocked("alice").is_some(), "throttled");
    let (session, _) = h.users.lookup_session(&login.token).await.unwrap();
    h.service
        .confirm_password(&session.id, &alice.id, "alice", TEST_PASSWORD)
        .await
        .expect("re-authentication");
    h.service
        .change_password(&login.token, TEST_PASSWORD, "a new long password")
        .await
        .expect("password change");
    assert_eq!(failures(&h.service.limiter, &reauth_key(&alice.id)), 0);
}

/// Failed sign-ins with no known client address use their own key, so they
/// cannot block re-authentication or a password change, and a username
/// shaped like the session key does not reach it either.
#[tokio::test]
async fn address_less_sign_ins_do_not_share_the_session_key() {
    let h = Harness::new(ten_hours(), thirty_hours()).await;
    let alice = h.create_user("alice", false).await;
    let login = h
        .service
        .login("alice", TEST_PASSWORD)
        .await
        .expect("login");
    let session_key = reauth_key(&alice.id);
    for _ in 0..FREE_FAILURES {
        let _ = h.service.login("alice", "wrong password").await;
        let _ = h.service.login(&session_key, "wrong password").await;
    }
    assert!(matches!(
        h.service.login("alice", TEST_PASSWORD).await,
        Err(Error::TooManyAttempts(_))
    ));
    assert_eq!(failures(&h.service.limiter, &session_key), 0);
    let (session, _) = h.users.lookup_session(&login.token).await.unwrap();
    h.service
        .confirm_password(&session.id, &alice.id, "alice", TEST_PASSWORD)
        .await
        .expect("re-authentication");
    h.service
        .change_password(&login.token, TEST_PASSWORD, "a new long password")
        .await
        .expect("password change");
}

#[tokio::test]
async fn login_from_loopback_is_limited_like_any_address() {
    let h = Harness::new(ten_hours(), thirty_hours()).await;
    h.create_user("alice", false).await;
    for _ in 0..10 {
        let _ = h
            .service
            .login_from("alice", "wrong", ip("127.0.0.1"))
            .await;
    }
    assert!(matches!(
        h.service
            .login_from("alice", TEST_PASSWORD, ip("127.0.0.1"))
            .await,
        Err(Error::TooManyAttempts(_))
    ));
    h.service
        .login_from("alice", TEST_PASSWORD, ip("198.51.100.4"))
        .await
        .expect("another address");
}

#[test]
fn address_key_groups_ipv6_by_64() {
    let key = |text: &str| address_key(text.parse().expect("ip"));
    assert_eq!(key("203.0.113.9"), "203.0.113.9");
    assert_eq!(key("::ffff:203.0.113.9"), "203.0.113.9");
    assert_eq!(key("2001:db8:1:2:aaaa::1"), "2001:db8:1:2::/64");
    assert_eq!(key("2001:db8:1:2:bbbb::9"), key("2001:db8:1:2:aaaa::1"));
    assert_ne!(key("2001:db8:1:3::1"), key("2001:db8:1:2::1"));
}

#[test]
fn old_failures_are_forgotten() {
    let at = Arc::new(Mutex::new(Timestamp(1_000_000_000)));
    let read = Arc::clone(&at);
    let limiter = Limiter::new(Arc::new(move || *read.lock().expect("clock")));
    for _ in 0..9 {
        limiter.fail("alice");
    }
    {
        let mut clock = at.lock().expect("clock");
        *clock = clock.add(61 * MINUTE);
    }
    limiter.fail("alice");
    assert!(
        limiter.blocked("alice").is_none(),
        "a failure an hour after the last starts a new count"
    );
}

#[test]
fn a_full_limiter_prunes_without_deadlock() {
    let now = Timestamp(1_000_000_000);
    let limiter = Arc::new(Limiter::new(Arc::new(move || now)));
    let (done, finished) = std::sync::mpsc::channel();
    let worker = Arc::clone(&limiter);
    std::thread::spawn(move || {
        for n in 0..MAX_ENTRIES + 5 {
            worker.fail(&format!("user{n}@203.0.113.9"));
        }
        let _ = done.send(());
    });
    finished
        .recv_timeout(std::time::Duration::from_secs(5))
        .expect("fail returned");
    assert!(limiter.entries().len() <= MAX_ENTRIES);
}

/// Made-up usernames that are all throttled at once still cannot grow the
/// map past its cap, and the blocks that end soonest are the ones dropped.
#[test]
fn a_full_limiter_stays_bounded_when_every_entry_is_blocked() {
    let at = Arc::new(Mutex::new(Timestamp(1_000_000_000)));
    let read = Arc::clone(&at);
    let limiter = Limiter::throttle(
        Arc::new(move || *read.lock().expect("clock")),
        1,
        USERNAME_THROTTLE_MS,
    );
    for n in 0..MAX_ENTRIES + 50 {
        {
            let mut clock = at.lock().expect("clock");
            *clock = clock.add(Duration(1_000_000));
        }
        limiter.fail(&format!("made-up-{n}"));
    }
    let entries = limiter.entries();
    assert!(entries.len() <= MAX_ENTRIES, "{}", entries.len());
    assert!(
        !entries.contains_key("made-up-0"),
        "the soonest-ending block goes"
    );
    assert!(entries.contains_key(&format!("made-up-{}", MAX_ENTRIES + 49)));
}

/// A username past its free failures, between throttle slots, is not
/// pushed out of a full map by junk keys with one failure each, so its
/// count is not reset.
#[test]
fn a_full_limiter_keeps_a_throttled_username_between_slots() {
    let at = Arc::new(Mutex::new(Timestamp(1_000_000_000)));
    let read = Arc::clone(&at);
    let limiter = Limiter::throttle(
        Arc::new(move || *read.lock().expect("clock")),
        USERNAME_FREE_FAILURES,
        USERNAME_THROTTLE_MS,
    );
    for _ in 0..USERNAME_FREE_FAILURES + 1 {
        limiter.fail("alice");
    }
    {
        let mut clock = at.lock().expect("clock");
        *clock = clock.add(Duration(USERNAME_THROTTLE_MS * 1_000_000));
    }
    assert!(limiter.blocked("alice").is_none(), "between slots");
    for n in 0..MAX_ENTRIES {
        limiter.fail(&format!("junk-{n}"));
    }
    assert!(limiter.entries().len() <= MAX_ENTRIES);
    assert_eq!(failures(&limiter, "alice"), USERNAME_FREE_FAILURES + 1);
    limiter.fail("alice");
    assert!(limiter.blocked("alice").is_some(), "still throttled");
}

#[test]
fn a_full_limiter_keeps_locked_entries() {
    let at = Arc::new(Mutex::new(Timestamp(1_000_000_000)));
    let read = Arc::clone(&at);
    let limiter = Limiter::new(Arc::new(move || *read.lock().expect("clock")));
    for _ in 0..FREE_FAILURES {
        limiter.fail("victim@203.0.113.9");
    }
    assert!(limiter.blocked("victim@203.0.113.9").is_some());
    for n in 0..MAX_ENTRIES + 5 {
        {
            let mut clock = at.lock().expect("clock");
            *clock = clock.add(Duration(1_000_000));
        }
        limiter.fail(&format!("user{n}@198.51.100.4"));
    }
    assert!(limiter.entries().len() <= MAX_ENTRIES);
    assert!(
        limiter.blocked("victim@203.0.113.9").is_some(),
        "a locked entry is not dropped to make room"
    );
}

/// How many failures the limiter holds for `key`.
fn failures(limiter: &Limiter, key: &str) -> i64 {
    limiter.entries().get(key).map_or(0, |e| e.failures)
}

/// Twice the free failures, sent at once: each guess takes its failure slot
/// before any password is checked, so exactly the free ones are checked and
/// the rest are refused, and the right password is refused after them.
#[tokio::test]
async fn parallel_wrong_guesses_are_each_counted_before_the_check() {
    let h = Harness::new(ten_hours(), thirty_hours()).await;
    h.create_user("alice", false).await;
    let n = 2 * FREE_FAILURES as usize;
    let peer = ip("203.0.113.9");
    let guesses = (0..n).map(|_| h.service.login_from("alice", "wrong password", peer));
    let results = futures_util::future::join_all(guesses).await;
    let wrong = results
        .iter()
        .filter(|r| matches!(r, Err(Error::Users(users::Error::InvalidCredentials))))
        .count();
    let blocked = results
        .iter()
        .filter(|r| matches!(r, Err(Error::TooManyAttempts(_))))
        .count();
    assert_eq!(
        (wrong, blocked),
        (FREE_FAILURES as usize, FREE_FAILURES as usize)
    );
    assert_eq!(
        failures(&h.service.limiter, "alice@203.0.113.9"),
        FREE_FAILURES
    );
    assert_eq!(failures(&h.service.addresses, "203.0.113.9"), FREE_FAILURES);
    assert!(matches!(
        h.service.login_from("alice", TEST_PASSWORD, peer).await,
        Err(Error::TooManyAttempts(_))
    ));
}

/// The password change and the re-authentication share the same counting.
#[tokio::test]
async fn parallel_guesses_at_the_current_password_are_counted() {
    let h = Harness::new(ten_hours(), thirty_hours()).await;
    let alice = h.create_user("alice", false).await;
    let login = h
        .service
        .login("alice", TEST_PASSWORD)
        .await
        .expect("login");
    let n = FREE_FAILURES as usize;
    let changes = (0..n).map(|_| {
        h.service
            .change_password(&login.token, "wrong password", "a new long password")
    });
    let results = futures_util::future::join_all(changes).await;
    assert!(results
        .iter()
        .all(|r| matches!(r, Err(Error::Users(users::Error::InvalidCredentials)))));
    assert_eq!(
        failures(&h.service.limiter, &reauth_key(&alice.id)),
        FREE_FAILURES
    );
    let (session, _) = h.users.lookup_session(&login.token).await.unwrap();
    assert!(matches!(
        h.service
            .confirm_password(&session.id, &alice.id, "alice", TEST_PASSWORD)
            .await,
        Err(Error::TooManyAttempts(_))
    ));
}

#[test]
fn a_slot_given_back_is_not_a_failure() {
    let limiter = Limiter::new(Arc::new(|| Timestamp(1_000_000)));
    let kept = limiter.reserve("alice").expect("open");
    kept.keep();
    let given_back = limiter.reserve("alice").expect("open");
    assert_eq!(failures(&limiter, "alice"), 2);
    drop(given_back);
    assert_eq!(failures(&limiter, "alice"), 1);
    for _ in 1..FREE_FAILURES {
        limiter.reserve("alice").expect("open").keep();
    }
    assert!(
        limiter.reserve("alice").is_err(),
        "locked after the free ones"
    );
}
