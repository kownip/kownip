//! Flow tests, with a test database and an injectable clock.

use std::sync::{Arc, Mutex};

use super::*;
use moss_platform::db::dbtest;

const START: i64 = 1_772_600_767_000;
const CB: &str = "https://app.example.com/cb";
const CHALLENGE: &str = "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM";
const ISSUER: &str = "https://media.example.com";

struct Harness {
    flow: Flow,
    clients: Arc<Clients>,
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
        let clients = Arc::new(Clients::new(db.clone(), Arc::clone(&now)));
        let flow = Flow::new(db.clone(), Arc::clone(&clients), ISSUER.to_string(), now);
        Harness {
            flow,
            clients,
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

    fn now(&self) -> Timestamp {
        *self.clock.lock().expect("clock")
    }

    async fn client(&self, skip_consent: bool) -> Client {
        let (client, _) = self
            .clients
            .create(super::super::clients::Input {
                name: "Grafana".to_string(),
                redirect_uris: vec![CB.to_string()],
                skip_consent,
                ..Default::default()
            })
            .await
            .expect("create client");
        client
    }

    async fn user(&self, name: &str) -> users::User {
        self.users
            .create(name, "", "correct horse battery", false)
            .await
            .expect("create user")
    }

    /// A session of `user` created `age_ms` ago.
    fn session(&self, user: &users::User, age_ms: i64) -> (users::User, users::AuthSession) {
        let at = Timestamp(self.now().0 - age_ms);
        (
            user.clone(),
            users::AuthSession {
                id: "s1".to_string(),
                user_id: user.id.clone(),
                created_at: at,
                last_seen_at: at,
                expires_at: Timestamp(at.0 + 86_400_000),
                revoked_at: None,
                signed_in_at: at,
            },
        )
    }
}

fn pairs(items: &[(&str, &str)]) -> Vec<(String, String)> {
    items
        .iter()
        .map(|(k, v)| (k.to_string(), v.to_string()))
        .collect()
}

fn request() -> AuthRequest {
    AuthRequest {
        client_id: "c".to_string(),
        redirect_uri: CB.to_string(),
        response_type: Some("code".to_string()),
        scope: Some("openid profile".to_string()),
        state: Some("st".to_string()),
        ..AuthRequest::default()
    }
}

fn checked_for(client: &Client, req: &AuthRequest) -> Checked {
    Flow::check(client, req).expect("check")
}

fn error_of(client: &Client, req: &AuthRequest) -> &'static str {
    Flow::check(client, req).expect_err("must fail").error
}

fn dummy_client() -> Client {
    Client {
        id: "c".to_string(),
        name: "n".to_string(),
        redirect_uris: vec![CB.to_string()],
        post_logout_redirect_uris: vec![],
        is_public: false,
        require_pkce: false,
        skip_consent: false,
        allow_http_redirects: false,
        access_token_ttl_s: 3600,
        refresh_token_ttl_s: 3600,
        role_ids: vec![],
        created_at: Timestamp(0),
        updated_at: Timestamp(0),
    }
}

#[test]
fn parse_reads_parameters() {
    let req = parse_request(&pairs(&[
        ("client_id", "c"),
        ("redirect_uri", CB),
        ("state", "x"),
        ("nonce", ""),
    ]))
    .unwrap();
    assert_eq!(req.client_id, "c");
    assert_eq!(req.state.as_deref(), Some("x"));
    assert_eq!(req.nonce, None);
}

#[test]
fn a_refused_request_object_still_says_how_to_answer() {
    let object = |claims: &str| format!("eyJhbGciOiJub25lIn0.{}.", URL_SAFE_NO_PAD.encode(claims));
    let inner = object(r#"{"response_mode":"form_post","state":"in","scope":"openid"}"#);
    let req = parse_request(&pairs(&[
        ("client_id", "c"),
        ("redirect_uri", CB),
        ("request", &inner),
    ]))
    .unwrap();
    assert_eq!(req.error_mode(), "form_post");
    assert_eq!(req.error_state(), Some("in"));
    assert_eq!(
        req.scope, None,
        "only response_mode and state are read from the object"
    );

    // Parameters outside the object win.
    let req = parse_request(&pairs(&[
        ("client_id", "c"),
        ("redirect_uri", CB),
        ("response_mode", "query"),
        ("state", "out"),
        ("request", &inner),
    ]))
    .unwrap();
    assert_eq!(
        (req.error_mode(), req.error_state()),
        ("query", Some("out"))
    );

    // A malformed object changes nothing.
    for bad in [
        "jwt",
        "a.!!!.b",
        &object("[1]"),
        &object(r#"{"response_mode":7}"#),
    ] {
        let req = parse_request(&pairs(&[
            ("client_id", "c"),
            ("redirect_uri", CB),
            ("request", bad),
        ]))
        .unwrap();
        assert_eq!(
            (req.error_mode(), req.error_state()),
            ("query", None),
            "{bad}"
        );
    }
}

#[test]
fn check_refusals() {
    let client = dummy_client();
    let mut pkce_client = dummy_client();
    pkce_client.require_pkce = true;
    let long = "x".repeat(513);
    type Change = Box<dyn Fn(&mut AuthRequest)>;
    let cases: Vec<(Change, &str)> = vec![
        (
            Box::new(|r| r.request = Some("jwt".into())),
            "request_not_supported",
        ),
        (
            Box::new(|r| r.request_uri = Some("https://x".into())),
            "request_uri_not_supported",
        ),
        (
            Box::new(|r| r.response_type = Some("token".into())),
            "unsupported_response_type",
        ),
        (
            Box::new(|r| r.response_type = None),
            "unsupported_response_type",
        ),
        (
            Box::new(|r| r.response_mode = Some("fragment".into())),
            "invalid_request",
        ),
        (
            Box::new(|r| r.scope = Some("profile".into())),
            "invalid_scope",
        ),
        (Box::new(|r| r.scope = None), "invalid_scope"),
        (
            Box::new(|r| {
                r.code_challenge = Some(CHALLENGE.into());
                r.code_challenge_method = Some("plain".into());
            }),
            "invalid_request",
        ),
        (
            Box::new(|r| r.code_challenge = Some(CHALLENGE.into())),
            "invalid_request",
        ),
        (
            Box::new(|r| {
                r.code_challenge = Some("short".into());
                r.code_challenge_method = Some("S256".into());
            }),
            "invalid_request",
        ),
        (
            Box::new(|r| {
                r.code_challenge = Some(format!("{}!", &CHALLENGE[1..]));
                r.code_challenge_method = Some("S256".into());
            }),
            "invalid_request",
        ),
        (
            Box::new(|r| r.prompt = Some("none login".into())),
            "invalid_request",
        ),
        (
            Box::new(|r| r.prompt = Some("whatever".into())),
            "invalid_request",
        ),
        (
            Box::new(|r| r.max_age = Some("-1".into())),
            "invalid_request",
        ),
        (
            Box::new(|r| r.max_age = Some("soon".into())),
            "invalid_request",
        ),
        (
            Box::new({
                let long = long.clone();
                move |r| r.state = Some(long.clone())
            }),
            "invalid_request",
        ),
        (
            Box::new(move |r| r.nonce = Some(long.clone())),
            "invalid_request",
        ),
    ];
    for (i, (change, want)) in cases.iter().enumerate() {
        let mut req = request();
        change(&mut req);
        assert_eq!(error_of(&client, &req), *want, "case {i}");
    }
    let err = Flow::check(&pkce_client, &request()).unwrap_err();
    assert_eq!(err.error, "invalid_request");
    assert!(err.description.contains("PKCE (S256) is required"));
}

/// A checked request for `scope` and `prompt`.
fn checked(client: &Client, scope: &str, prompt: Option<&str>, max_age: Option<&str>) -> Checked {
    let mut req = request();
    req.scope = Some(scope.to_string());
    req.prompt = prompt.map(str::to_string);
    req.max_age = max_age.map(str::to_string);
    checked_for(client, &req)
}

fn invalid_grant<T: std::fmt::Debug>(result: Result<T, GrantError>) {
    assert!(
        matches!(result, Err(GrantError::InvalidGrant(_))),
        "{result:?}"
    );
}

/// A code for a new user, with the given PKCE challenge.
async fn code_for(h: &Harness, client: &Client, challenge: Option<&str>) -> (String, String) {
    let user = h.user("alice").await;
    let code = h
        .flow
        .issue_code(
            client,
            &user.id,
            CB,
            "openid profile",
            Some("nonce1"),
            challenge,
            Timestamp(START - 5000),
        )
        .await
        .expect("issue");
    (code, user.id)
}

#[tokio::test]
async fn redeem_refuses_an_expired_code() {
    let h = Harness::new().await;
    let client = h.client(true).await;
    let (code, _) = code_for(&h, &client, None).await;
    h.advance_ms(CODE_TTL_MS);
    invalid_grant(h.flow.redeem_code(&code, &client.id, Some(CB), None).await);
}

/// A session issued `created_ms` ago whose user last proved who they are
/// `signed_in_ms` ago (a re-authentication on the same session).
fn reauthenticated(
    h: &Harness,
    user: &users::User,
    created_ms: i64,
    signed_in_ms: i64,
) -> (users::User, users::AuthSession) {
    let (user, mut session) = h.session(user, created_ms);
    session.signed_in_at = Timestamp(h.now().0 - signed_in_ms);
    (user, session)
}

#[tokio::test]
async fn max_age_counts_from_the_last_sign_in() {
    let h = Harness::new().await;
    let client = h.client(true).await;
    let user = h.user("alice").await;
    let c = checked(&client, "openid", None, Some("10"));
    // Issued 20 s ago, confirmed 5 s ago: young enough.
    let out = h
        .flow
        .decide(
            &client,
            &c,
            Some(reauthenticated(&h, &user, 20_000, 5_000)),
            &[],
        )
        .await
        .unwrap();
    assert!(matches!(out, Outcome::Code(_)), "{out:?}");
    // Confirmed 11 s ago: too old.
    let out = h
        .flow
        .decide(
            &client,
            &c,
            Some(reauthenticated(&h, &user, 20_000, 11_000)),
            &[],
        )
        .await
        .unwrap();
    assert!(matches!(out, Outcome::Interaction(_)), "{out:?}");
}

/// A sign-in time after now (the clock set back) does not satisfy `max_age`.
#[tokio::test]
async fn max_age_is_not_met_by_a_sign_in_in_the_future() {
    let h = Harness::new().await;
    let client = h.client(true).await;
    let user = h.user("alice").await;
    let c = checked(&client, "openid", None, Some("600"));
    let out = h
        .flow
        .decide(
            &client,
            &c,
            Some(reauthenticated(&h, &user, 20_000, -3_600_000)),
            &[],
        )
        .await
        .unwrap();
    assert!(matches!(out, Outcome::Interaction(_)), "{out:?}");
}

#[tokio::test]
async fn a_reauthentication_satisfies_prompt_login_and_sets_auth_time() {
    let h = Harness::new().await;
    let client = h.client(false).await;
    let user = h.user("alice").await;
    let c = checked(&client, "openid profile", Some("login"), None);
    let (_, old) = h.session(&user, 5_000);
    let Outcome::Interaction(id) = h
        .flow
        .decide(&client, &c, Some((user.clone(), old.clone())), &[])
        .await
        .unwrap()
    else {
        panic!("want an interaction");
    };
    h.advance_ms(60_000);
    // The same session, confirmed again after the app asked.
    let mut confirmed = old.clone();
    confirmed.signed_in_at = h.now();
    h.flow
        .complete(&id, &user, &confirmed, &[], true)
        .await
        .unwrap();
    let row =
        h.db.query("SELECT auth_time FROM oidc_auth_codes")
            .fetch_one(&h.db)
            .await
            .unwrap();
    assert_eq!(
        row.get::<i64>("auth_time").unwrap(),
        confirmed.signed_in_at.0
    );
    assert_ne!(confirmed.signed_in_at, confirmed.created_at);
}

/// A sign-in time after now does not count as the re-authentication that
/// `prompt=login` asked for.
#[tokio::test]
async fn a_sign_in_in_the_future_does_not_satisfy_prompt_login() {
    let h = Harness::new().await;
    let client = h.client(false).await;
    let user = h.user("alice").await;
    let c = checked(&client, "openid profile", Some("login"), None);
    let (_, old) = h.session(&user, 5_000);
    let Outcome::Interaction(id) = h
        .flow
        .decide(&client, &c, Some((user.clone(), old.clone())), &[])
        .await
        .unwrap()
    else {
        panic!("want an interaction");
    };
    let mut ahead = old.clone();
    ahead.signed_in_at = Timestamp(h.now().0 + 3_600_000);
    let refused = h.flow.complete(&id, &user, &ahead, &[], true).await;
    assert!(
        matches!(refused, Err(CompleteError::ReauthenticationRequired)),
        "{refused:?}"
    );
}
