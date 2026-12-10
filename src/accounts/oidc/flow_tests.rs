//! Flow tests, with a test database and an injectable clock.

use std::sync::{Arc, Mutex};

use super::*;
use crate::platform::db::dbtest;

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

    async fn count(&self, table: &str) -> i64 {
        self.db
            .query(&format!("SELECT COUNT(*) AS n FROM {table}"))
            .fetch_one(&self.db)
            .await
            .expect("count")
            .get("n")
            .expect("n")
    }

    async fn grant(&self, user: &users::User, client: &Client, scope: &str) {
        self.db
            .query(
                "INSERT INTO oidc_consents (user_id, client_id, scope, granted_at, last_used_at) \
                 VALUES (?, ?, ?, ?, ?)",
            )
            .bind(user.id.clone())
            .bind(client.id.clone())
            .bind(scope.to_string())
            .bind(1_i64)
            .bind(1_i64)
            .execute(&self.db)
            .await
            .expect("grant");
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
fn parse_refuses_duplicates_and_missing() {
    assert_eq!(
        parse_request(&pairs(&[
            ("client_id", "c"),
            ("redirect_uri", CB),
            ("scope", "openid"),
            ("scope", "profile"),
        ])),
        Err(ParseError::Duplicate("scope".to_string()))
    );
    assert_eq!(
        parse_request(&pairs(&[("redirect_uri", CB)])),
        Err(ParseError::MissingClientOrRedirect)
    );
    assert_eq!(
        parse_request(&pairs(&[("client_id", "c"), ("redirect_uri", "")])),
        Err(ParseError::MissingClientOrRedirect)
    );
}

#[tokio::test]
async fn trust_needs_an_exact_redirect_uri() {
    let h = Harness::new().await;
    let client = h.client(false).await;
    let mut req = request();
    req.client_id = client.id.clone();
    assert_eq!(h.flow.trust(&req).await.unwrap().id, client.id);

    req.client_id = "nope".to_string();
    assert!(matches!(
        h.flow.trust(&req).await,
        Err(Untrusted::UnknownClient)
    ));
    req.client_id = client.id.clone();
    for uri in [
        "https://app.example.com/cb/",
        "https://app.example.com/CB",
        "https://app.example.com/cb?x=1",
    ] {
        req.redirect_uri = uri.to_string();
        assert!(
            matches!(
                h.flow.trust(&req).await,
                Err(Untrusted::RedirectNotRegistered)
            ),
            "{uri}"
        );
    }
}

#[test]
fn check_accepts_a_good_request() {
    let mut req = request();
    req.scope = Some("openid bogus email profile openid".to_string());
    req.code_challenge = Some(CHALLENGE.to_string());
    req.code_challenge_method = Some("S256".to_string());
    req.max_age = Some("60".to_string());
    req.prompt = Some("login consent".to_string());
    let checked = checked_for(&dummy_client(), &req);
    assert_eq!(checked.scope, "openid email profile");
    assert_eq!(checked.response_mode, "query");
    assert!(checked.force_login && checked.force_consent && !checked.prompt_none);
    assert_eq!(checked.max_age_s, Some(60));
    assert_eq!(checked.state.as_deref(), Some("st"));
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

#[test]
fn check_prompt_variants() {
    let client = dummy_client();
    let mut req = request();
    req.prompt = Some("none".into());
    assert!(checked_for(&client, &req).prompt_none);
    req.prompt = Some("select_account".into());
    let c = checked_for(&client, &req);
    assert!(c.force_login && !c.force_consent);
    req.response_mode = Some("form_post".into());
    assert_eq!(checked_for(&client, &req).response_mode, "form_post");
}

/// A checked request for `scope` and `prompt`.
fn checked(client: &Client, scope: &str, prompt: Option<&str>, max_age: Option<&str>) -> Checked {
    let mut req = request();
    req.scope = Some(scope.to_string());
    req.prompt = prompt.map(str::to_string);
    req.max_age = max_age.map(str::to_string);
    checked_for(client, &req)
}

#[tokio::test]
async fn decide_signed_out_makes_an_interaction() {
    let h = Harness::new().await;
    let client = h.client(false).await;
    let c = checked(&client, "openid", None, None);
    let Outcome::Interaction(id) = h.flow.decide(&client, &c, None, &[]).await.unwrap() else {
        panic!("want an interaction");
    };
    let view = h.flow.get_interaction(&id, None).await.unwrap().unwrap();
    assert!(!view.force_login);
    assert!(view.consent_required);
    assert_eq!(view.client_name, "Grafana");
    assert_eq!(view.scopes, vec!["openid"]);
}

#[tokio::test]
async fn decide_with_consent_issues_a_code() {
    let h = Harness::new().await;
    let client = h.client(false).await;
    let user = h.user("alice").await;
    h.grant(&user, &client, "openid profile email").await;
    let c = checked(&client, "openid profile", None, None);
    let session = h.session(&user, 1000);
    h.advance_ms(5000);
    let out = h
        .flow
        .decide(&client, &c, Some(session), &[])
        .await
        .unwrap();
    assert!(matches!(out, Outcome::Code(_)), "{out:?}");
    let last: i64 =
        h.db.query("SELECT last_used_at AS n FROM oidc_consents")
            .fetch_one(&h.db)
            .await
            .unwrap()
            .get("n")
            .unwrap();
    assert_eq!(last, h.now().0);
}

#[tokio::test]
async fn decide_narrow_consent_asks_again() {
    let h = Harness::new().await;
    let client = h.client(false).await;
    let user = h.user("alice").await;
    h.grant(&user, &client, "openid").await;
    let c = checked(&client, "openid profile", None, None);
    let out = h
        .flow
        .decide(&client, &c, Some(h.session(&user, 0)), &[])
        .await
        .unwrap();
    assert!(matches!(out, Outcome::Interaction(_)), "{out:?}");
}

#[tokio::test]
async fn decide_skip_consent_issues_a_code() {
    let h = Harness::new().await;
    let client = h.client(true).await;
    let user = h.user("alice").await;
    let c = checked(&client, "openid profile", None, None);
    let out = h
        .flow
        .decide(&client, &c, Some(h.session(&user, 0)), &[])
        .await
        .unwrap();
    assert!(matches!(out, Outcome::Code(_)), "{out:?}");
    assert_eq!(h.count("oidc_consents").await, 0);
}

#[tokio::test]
async fn decide_prompt_none() {
    let h = Harness::new().await;
    let client = h.client(false).await;
    let user = h.user("alice").await;
    let c = checked(&client, "openid", Some("none"), None);
    let out = h.flow.decide(&client, &c, None, &[]).await.unwrap();
    assert_eq!(
        out,
        Outcome::Error(auth_error("login_required", "the user is not signed in"))
    );
    let Outcome::Error(e) = h
        .flow
        .decide(&client, &c, Some(h.session(&user, 0)), &[])
        .await
        .unwrap()
    else {
        panic!("want an error");
    };
    assert_eq!(e.error, "consent_required");
    h.grant(&user, &client, "openid").await;
    let out = h
        .flow
        .decide(&client, &c, Some(h.session(&user, 0)), &[])
        .await
        .unwrap();
    assert!(matches!(out, Outcome::Code(_)));
}

#[tokio::test]
async fn decide_fresh_login_is_forced() {
    let h = Harness::new().await;
    let client = h.client(true).await;
    let user = h.user("alice").await;
    for (prompt, max_age, age_ms) in [
        (Some("login"), None, 0),
        (Some("select_account"), None, 0),
        (None, Some("10"), 11_000),
    ] {
        let c = checked(&client, "openid", prompt, max_age);
        let Outcome::Interaction(id) = h
            .flow
            .decide(&client, &c, Some(h.session(&user, age_ms)), &[])
            .await
            .unwrap()
        else {
            panic!("want an interaction for {prompt:?} {max_age:?}");
        };
        assert!(
            h.flow
                .get_interaction(&id, None)
                .await
                .unwrap()
                .unwrap()
                .force_login
        );
    }
    let c = checked(&client, "openid", None, Some("10"));
    let out = h
        .flow
        .decide(&client, &c, Some(h.session(&user, 9_000)), &[])
        .await
        .unwrap();
    assert!(matches!(out, Outcome::Code(_)));
}

#[tokio::test]
async fn decide_checks_roles_and_disabled() {
    let h = Harness::new().await;
    h.db.query("INSERT INTO roles (id, name, created_at) VALUES ('r1', 'Staff', 1)")
        .execute(&h.db)
        .await
        .unwrap();
    let (mut client, _) = (h.client(true).await, ());
    client = h
        .clients
        .update(
            &client.id,
            super::super::clients::Input {
                name: "Grafana".into(),
                redirect_uris: vec![CB.into()],
                skip_consent: true,
                role_ids: vec!["r1".into()],
                ..Default::default()
            },
        )
        .await
        .unwrap();
    let user = h.user("alice").await;
    let c = checked(&client, "openid", None, None);
    let Outcome::Error(e) = h
        .flow
        .decide(&client, &c, Some(h.session(&user, 0)), &[])
        .await
        .unwrap()
    else {
        panic!("want an error");
    };
    assert_eq!(e.error, "access_denied");
    let out = h
        .flow
        .decide(&client, &c, Some(h.session(&user, 0)), &["r1".to_string()])
        .await
        .unwrap();
    assert!(matches!(out, Outcome::Code(_)));

    let mut disabled = user.clone();
    disabled.disabled = true;
    let out = h
        .flow
        .decide(
            &client,
            &c,
            Some(h.session(&disabled, 0)),
            &["r1".to_string()],
        )
        .await
        .unwrap();
    assert!(matches!(out, Outcome::Interaction(_)), "{out:?}");
}

#[tokio::test]
async fn codes_are_stored_hashed_and_expire_in_five_minutes() {
    let h = Harness::new().await;
    let client = h.client(false).await;
    let code = h
        .flow
        .issue_code(
            &client,
            "u1",
            CB,
            "openid",
            Some("n"),
            Some(CHALLENGE),
            Timestamp(7),
        )
        .await
        .unwrap();
    assert_eq!(code.len(), 43);
    let row =
        h.db.query("SELECT code_hash, expires_at, auth_time, nonce FROM oidc_auth_codes")
            .fetch_one(&h.db)
            .await
            .unwrap();
    let hash: String = row.get("code_hash").unwrap();
    assert_eq!(hash, users::hash_token(&code));
    assert_ne!(hash, code);
    assert_eq!(row.get::<i64>("expires_at").unwrap(), START + 5 * 60 * 1000);
    assert_eq!(row.get::<i64>("auth_time").unwrap(), 7);
    assert_eq!(
        row.get::<Option<String>>("nonce").unwrap().as_deref(),
        Some("n")
    );
}

#[tokio::test]
async fn cleanup_deletes_old_interactions() {
    let h = Harness::new().await;
    let client = h.client(false).await;
    h.flow
        .issue_code(&client, "u1", CB, "openid", None, None, Timestamp(0))
        .await
        .unwrap();
    let c = checked(&client, "openid", None, None);
    h.flow.decide(&client, &c, None, &[]).await.unwrap();
    assert_eq!(h.count("oidc_auth_codes").await, 1);
    assert_eq!(h.count("oidc_interactions").await, 1);
    h.advance_ms(71 * 60 * 1000);
    h.flow.cleanup().await.unwrap();
    // The code is kept a day, for reuse detection.
    assert_eq!(h.count("oidc_auth_codes").await, 1);
    assert_eq!(h.count("oidc_interactions").await, 0);
}

async fn interaction(h: &Harness, client: &Client, prompt: Option<&str>) -> String {
    let c = checked(client, "openid profile", prompt, None);
    match h.flow.decide(client, &c, None, &[]).await.unwrap() {
        Outcome::Interaction(id) => id,
        other => panic!("want an interaction: {other:?}"),
    }
}

fn param<'a>(done: &'a Completed, name: &str) -> Option<&'a str> {
    done.params
        .iter()
        .find(|(k, _)| k == name)
        .map(|(_, v)| v.as_str())
}

#[tokio::test]
async fn complete_approve_stores_consent_and_a_code() {
    let h = Harness::new().await;
    let client = h.client(false).await;
    let user = h.user("alice").await;
    let id = interaction(&h, &client, None).await;
    h.advance_ms(1000);
    let (_, session) = h.session(&user, 0);
    let done = h
        .flow
        .complete(&id, &user, &session, &[], true)
        .await
        .unwrap();
    assert!(done
        .redirect_to
        .starts_with("https://app.example.com/cb?code="));
    let code = param(&done, "code").unwrap();
    assert_eq!(param(&done, "state"), Some("st"));
    assert_eq!(param(&done, "iss"), Some(ISSUER));
    let stored: String =
        h.db.query("SELECT scope AS s FROM oidc_consents")
            .fetch_one(&h.db)
            .await
            .unwrap()
            .get("s")
            .unwrap();
    assert_eq!(stored, "openid profile");
    let row =
        h.db.query("SELECT code_hash FROM oidc_auth_codes")
            .fetch_one(&h.db)
            .await
            .unwrap();
    assert_eq!(
        row.get::<String>("code_hash").unwrap(),
        users::hash_token(code)
    );
    // A second complete finds nothing.
    assert!(matches!(
        h.flow.complete(&id, &user, &session, &[], true).await,
        Err(CompleteError::NotFound)
    ));
}

#[tokio::test]
async fn complete_merges_consent_scopes() {
    let h = Harness::new().await;
    let client = h.client(false).await;
    let user = h.user("alice").await;
    h.grant(&user, &client, "openid email").await;
    let id = interaction(&h, &client, Some("consent")).await;
    let (_, session) = h.session(&user, 0);
    h.flow
        .complete(&id, &user, &session, &[], true)
        .await
        .unwrap();
    let stored: String =
        h.db.query("SELECT scope AS s FROM oidc_consents")
            .fetch_one(&h.db)
            .await
            .unwrap()
            .get("s")
            .unwrap();
    assert_eq!(stored, "openid email profile");
}

#[tokio::test]
async fn complete_deny() {
    let h = Harness::new().await;
    let client = h.client(false).await;
    let user = h.user("alice").await;
    let id = interaction(&h, &client, None).await;
    let (_, session) = h.session(&user, 0);
    let done = h
        .flow
        .complete(&id, &user, &session, &[], false)
        .await
        .unwrap();
    assert_eq!(param(&done, "error"), Some("access_denied"));
    assert_eq!(param(&done, "error_description"), Some("the user declined"));
    assert_eq!(param(&done, "code"), None);
    assert_eq!(h.count("oidc_consents").await, 0);
    assert_eq!(h.count("oidc_auth_codes").await, 0);
    assert_eq!(h.count("oidc_interactions").await, 0);
}

#[tokio::test]
async fn complete_expired() {
    let h = Harness::new().await;
    let client = h.client(false).await;
    let user = h.user("alice").await;
    let id = interaction(&h, &client, None).await;
    h.advance_ms(INTERACTION_TTL_MS + 1);
    let (_, session) = h.session(&user, 0);
    assert!(h.flow.get_interaction(&id, None).await.unwrap().is_none());
    assert!(matches!(
        h.flow.complete(&id, &user, &session, &[], true).await,
        Err(CompleteError::NotFound)
    ));
}

#[tokio::test]
async fn complete_force_login_needs_a_newer_session() {
    let h = Harness::new().await;
    let client = h.client(false).await;
    let user = h.user("alice").await;
    // The user is signed in and the app asks for a fresh sign-in.
    let c = checked(&client, "openid profile", Some("login"), None);
    let old = h.session(&user, 5_000);
    let Outcome::Interaction(id) = h
        .flow
        .decide(&client, &c, Some(old.clone()), &[])
        .await
        .unwrap()
    else {
        panic!("want an interaction");
    };
    h.advance_ms(60_000);
    let old = old.1;
    assert!(matches!(
        h.flow.complete(&id, &user, &old, &[], true).await,
        Err(CompleteError::ReauthenticationRequired)
    ));
    assert_eq!(h.count("oidc_interactions").await, 1);
    let fresh = h.session(&user, 0).1;
    h.flow
        .complete(&id, &user, &fresh, &[], true)
        .await
        .unwrap();
    assert_eq!(h.count("oidc_interactions").await, 0);
}

#[tokio::test]
async fn complete_refuses_a_user_without_access() {
    let h = Harness::new().await;
    let client = h.client(false).await;
    let user = h.user("alice").await;
    let id = interaction(&h, &client, None).await;
    let mut disabled = user.clone();
    disabled.disabled = true;
    let (_, session) = h.session(&user, 0);
    let done = h
        .flow
        .complete(&id, &disabled, &session, &[], true)
        .await
        .unwrap();
    assert_eq!(param(&done, "error"), Some("access_denied"));
}

#[tokio::test]
async fn interaction_consent_depends_on_the_user() {
    let h = Harness::new().await;
    let client = h.client(false).await;
    let user = h.user("alice").await;
    let id = interaction(&h, &client, None).await;
    let view = h
        .flow
        .get_interaction(&id, Some(&user))
        .await
        .unwrap()
        .unwrap();
    assert!(view.consent_required);
    h.grant(&user, &client, "openid profile").await;
    let view = h
        .flow
        .get_interaction(&id, Some(&user))
        .await
        .unwrap()
        .unwrap();
    assert!(!view.consent_required);
    assert!(h
        .flow
        .get_interaction("nope", None)
        .await
        .unwrap()
        .is_none());
}

#[tokio::test]
async fn deleting_a_client_deletes_its_flow_rows() {
    let h = Harness::new().await;
    let client = h.client(false).await;
    let user = h.user("alice").await;
    h.grant(&user, &client, "openid").await;
    interaction(&h, &client, None).await;
    h.flow
        .issue_code(&client, &user.id, CB, "openid", None, None, Timestamp(0))
        .await
        .unwrap();
    h.clients.delete(&client.id).await.unwrap();
    for table in ["oidc_interactions", "oidc_consents", "oidc_auth_codes"] {
        assert_eq!(h.count(table).await, 0, "{table}");
    }
}

#[test]
fn redirect_appends_to_an_existing_query() {
    let params = vec![
        ("code".to_string(), "c d".to_string()),
        ("iss".to_string(), ISSUER.to_string()),
    ];
    let done = redirect("https://app.example.com/cb?a=1", "query", params.clone());
    assert_eq!(
        done.redirect_to,
        "https://app.example.com/cb?a=1&code=c+d&iss=https%3A%2F%2Fmedia.example.com"
    );
    assert_eq!(done.params, params);
    let done = redirect("com.example.app:/cb", "query", params.clone());
    assert!(done.redirect_to.starts_with("com.example.app:/cb?code="));
    let done = redirect("https://app.example.com/cb?a=1", "form_post", params);
    assert_eq!(done.redirect_to, "https://app.example.com/cb?a=1");
    assert_eq!(done.response_mode, "form_post");
}

#[tokio::test]
async fn redirects_carry_state_and_issuer() {
    let h = Harness::new().await;
    let ok = h.flow.code_redirect(CB, "query", "abc", Some("st"));
    assert_eq!(
        ok.params,
        vec![
            ("code".to_string(), "abc".to_string()),
            ("state".to_string(), "st".to_string()),
            ("iss".to_string(), ISSUER.to_string()),
        ]
    );
    let err = h
        .flow
        .error_redirect(CB, "query", &auth_error("login_required", "x"), None);
    let names: Vec<&str> = err.params.iter().map(|(k, _)| k.as_str()).collect();
    assert_eq!(names, ["error", "error_description", "iss"]);
}

const VERIFIER: &str = "dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk";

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
async fn redeem_returns_the_grant_once() {
    let h = Harness::new().await;
    let client = h.client(true).await;
    let (code, user_id) = code_for(&h, &client, None).await;
    let redeemed = h
        .flow
        .redeem_code(&code, &client.id, Some(CB), None)
        .await
        .expect("redeem");
    assert!(!redeemed.family_id.is_empty());
    assert_eq!(
        redeemed,
        Redeemed {
            user_id,
            scope: "openid profile".to_string(),
            nonce: Some("nonce1".to_string()),
            auth_time: Timestamp(START - 5000),
            family_id: redeemed.family_id.clone(),
        }
    );
    invalid_grant(h.flow.redeem_code(&code, &client.id, Some(CB), None).await);
}

#[tokio::test]
async fn reusing_a_code_revokes_the_family_it_issued() {
    let h = Harness::new().await;
    let client = h.client(true).await;
    let (code, user_id) = code_for(&h, &client, None).await;
    let redeemed = h
        .flow
        .redeem_code(&code, &client.id, Some(CB), None)
        .await
        .expect("redeem");
    let refresh = h
        .flow
        .refresh
        .issue(&redeemed.family_id, &client.id, &user_id, "openid", 0, 3600)
        .await
        .expect("issue")
        .expect("family not revoked");
    invalid_grant(h.flow.redeem_code(&code, &client.id, Some(CB), None).await);
    let info = h.flow.refresh.find(&refresh).await.expect("find").unwrap();
    assert!(info.revoked_at.is_some());
}

#[tokio::test]
async fn cleanup_keeps_expired_codes_for_a_day() {
    let h = Harness::new().await;
    let client = h.client(true).await;
    code_for(&h, &client, None).await;
    h.advance_ms(CODE_TTL_MS + 2 * 60 * 60 * 1000);
    assert_eq!(h.flow.cleanup().await.expect("cleanup"), 0);
    h.advance_ms(KEEP_CODES_MS);
    assert_eq!(h.flow.cleanup().await.expect("cleanup"), 1);
}

#[tokio::test]
async fn redeem_refuses_bad_codes() {
    let h = Harness::new().await;
    let client = h.client(true).await;
    invalid_grant(h.flow.redeem_code("", &client.id, Some(CB), None).await);
    invalid_grant(
        h.flow
            .redeem_code(&"a".repeat(129), &client.id, Some(CB), None)
            .await,
    );
    invalid_grant(h.flow.redeem_code("nope", &client.id, Some(CB), None).await);
}

#[tokio::test]
async fn redeem_refuses_another_client() {
    let h = Harness::new().await;
    let client = h.client(true).await;
    let (code, _) = code_for(&h, &client, None).await;
    invalid_grant(h.flow.redeem_code(&code, "other", Some(CB), None).await);
    // The failed attempt used the code up.
    invalid_grant(h.flow.redeem_code(&code, &client.id, Some(CB), None).await);
}

#[tokio::test]
async fn redeem_needs_the_same_redirect_uri() {
    let h = Harness::new().await;
    let client = h.client(true).await;
    let (missing, _) = code_for(&h, &client, None).await;
    invalid_grant(h.flow.redeem_code(&missing, &client.id, None, None).await);
    let user = h.user("bob").await;
    let other = h
        .flow
        .issue_code(&client, &user.id, CB, "openid", None, None, h.now())
        .await
        .unwrap();
    invalid_grant(
        h.flow
            .redeem_code(
                &other,
                &client.id,
                Some("https://app.example.com/cb/"),
                None,
            )
            .await,
    );
}

#[tokio::test]
async fn redeem_checks_pkce() {
    let h = Harness::new().await;
    let client = h.client(true).await;
    let user = h.user("alice").await;
    let issue = |challenge: Option<&'static str>| {
        h.flow
            .issue_code(&client, &user.id, CB, "openid", None, challenge, h.now())
    };
    let ok = issue(Some(CHALLENGE)).await.unwrap();
    h.flow
        .redeem_code(&ok, &client.id, Some(CB), Some(VERIFIER))
        .await
        .expect("right verifier");
    let wrong = issue(Some(CHALLENGE)).await.unwrap();
    invalid_grant(
        h.flow
            .redeem_code(&wrong, &client.id, Some(CB), Some(&"a".repeat(43)))
            .await,
    );
    let missing = issue(Some(CHALLENGE)).await.unwrap();
    invalid_grant(
        h.flow
            .redeem_code(&missing, &client.id, Some(CB), None)
            .await,
    );
    let short = issue(Some(CHALLENGE)).await.unwrap();
    invalid_grant(
        h.flow
            .redeem_code(&short, &client.id, Some(CB), Some("short"))
            .await,
    );
    let none_stored = issue(None).await.unwrap();
    invalid_grant(
        h.flow
            .redeem_code(&none_stored, &client.id, Some(CB), Some(VERIFIER))
            .await,
    );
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
