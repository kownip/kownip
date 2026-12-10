//! The token endpoint and userinfo over HTTP, plus an end-to-end run with an
//! independent OpenID Connect client library.

use std::sync::Arc;

use base64::engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD};
use base64::Engine as _;
use http::{header, Method, Request};
use http_body_util::BodyExt as _;
use serde_json::Value;
use tower::ServiceExt as _;

use super::tests::{test_server_on, TestServer};
use crate::accounts::oidc::clients::{Clients, Input};
use crate::accounts::oidc::Provider;
use moss_platform::config::publicurl::PublicUrl;
use moss_platform::timestamp::Timestamp;

pub(super) const ISSUER: &str = "https://media.example.com";
pub(super) const CB: &str = "https://app.example.com/cb";
const VERIFIER: &str = "dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk";
const CHALLENGE: &str = "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM";

pub(super) struct Fixture {
    pub(super) server: TestServer,
    pub(super) provider: Arc<Provider>,
    pub(super) clients: Clients,
    pub(super) confidential: String,
    pub(super) secret: String,
    pub(super) public: String,
    pub(super) user_id: String,
    pub(super) bearer: String,
    pub(super) _dir: tempfile::TempDir,
}

pub(super) struct Resp {
    pub(super) status: u16,
    pub(super) headers: http::HeaderMap,
    pub(super) body: Vec<u8>,
}

impl Resp {
    pub(super) fn json(&self) -> Value {
        serde_json::from_slice(&self.body).unwrap_or(Value::Null)
    }

    pub(super) fn header(&self, name: header::HeaderName) -> String {
        self.headers
            .get(name)
            .and_then(|v| v.to_str().ok())
            .unwrap_or("")
            .to_string()
    }
}

pub(super) async fn fixture() -> Fixture {
    let dir = tempfile::tempdir().expect("tempdir");
    let url = PublicUrl::parse(ISSUER).unwrap();
    let db = moss_platform::db::dbtest::open_test_db().await;
    let provider = Provider::open(db.db().clone(), dir.path(), &url, Arc::new(Timestamp::now))
        .await
        .expect("provider");
    let provider = Arc::new(provider);
    let server = test_server_on(db, false, Some(url), Some(Arc::clone(&provider))).await;
    // As `App::open` wires it: ending every session of a user ends every
    // app's refresh token too.
    server
        .users
        .on_sessions_revoked(Arc::new(provider.refresh().clone()));
    let clients = Clients::new(server._db.db().clone(), Arc::new(Timestamp::now));
    let (confidential, secret) = clients
        .create(Input {
            name: "Grafana".to_string(),
            redirect_uris: vec![CB.to_string()],
            ..Input::default()
        })
        .await
        .expect("client");
    let (public, _) = clients
        .create(Input {
            name: "Phone".to_string(),
            redirect_uris: vec![CB.to_string()],
            is_public: true,
            require_pkce: true,
            ..Input::default()
        })
        .await
        .expect("public client");
    let user = server.create_user("alice", false).await;
    let bearer = server.token("alice").await;
    Fixture {
        server,
        provider,
        clients,
        confidential: confidential.id,
        secret: secret.expect("secret").secret,
        public: public.id,
        user_id: user.id,
        bearer,
        _dir: dir,
    }
}

pub(super) async fn send_on(
    router: &axum::routing::Router,
    method: Method,
    path: &str,
    headers: &[(&str, String)],
    body: &str,
) -> Resp {
    let mut builder = Request::builder().method(method).uri(path);
    for (name, value) in headers {
        builder = builder.header(*name, value);
    }
    let request = builder
        .body(axum::body::Body::from(body.to_string()))
        .unwrap();
    let response = router.clone().oneshot(request).await.unwrap();
    let status = response.status().as_u16();
    let headers = response.headers().clone();
    let body = response
        .into_body()
        .collect()
        .await
        .unwrap()
        .to_bytes()
        .to_vec();
    Resp {
        status,
        headers,
        body,
    }
}

pub(super) fn basic(id: &str, secret: &str) -> (&'static str, String) {
    (
        "authorization",
        format!("Basic {}", STANDARD.encode(format!("{id}:{secret}"))),
    )
}

pub(super) fn form() -> (&'static str, String) {
    (
        "content-type",
        "application/x-www-form-urlencoded".to_string(),
    )
}

pub(super) fn query_of(url: &str) -> std::collections::HashMap<String, String> {
    url::Url::parse(url)
        .unwrap()
        .query_pairs()
        .into_owned()
        .collect()
}

pub(super) fn payload(jwt: &str) -> Value {
    serde_json::from_slice(
        &URL_SAFE_NO_PAD
            .decode(jwt.split('.').nth(1).unwrap())
            .unwrap(),
    )
    .unwrap()
}

impl Fixture {
    pub(super) async fn token_post(&self, headers: &[(&str, String)], body: &str) -> Resp {
        send_on(
            &self.server.router,
            Method::POST,
            "/oidc/token",
            headers,
            body,
        )
        .await
    }

    pub(super) async fn userinfo(&self, token: Option<&str>) -> Resp {
        let headers: Vec<(&str, String)> = token
            .map(|t| ("authorization", format!("Bearer {t}")))
            .into_iter()
            .collect();
        send_on(
            &self.server.router,
            Method::GET,
            "/oidc/userinfo",
            &headers,
            "",
        )
        .await
    }

    /// Runs `/oidc/authorize` as the signed-in user, giving consent through
    /// the interaction when asked for, and returns the code.
    pub(super) async fn code(&self, client_id: &str, scope: &str, extra: &str) -> String {
        let path = format!(
            "/oidc/authorize?client_id={client_id}&redirect_uri=https%3A%2F%2Fapp.example.com%2Fcb\
             &response_type=code&scope={}&state=s1{extra}",
            scope.replace(' ', "%20")
        );
        let auth = ("authorization", format!("Bearer {}", self.bearer));
        let first = send_on(
            &self.server.router,
            Method::GET,
            &path,
            std::slice::from_ref(&auth),
            "",
        )
        .await;
        assert_eq!(first.status, 302);
        let mut to = first.header(header::LOCATION);
        if let Some(id) = to.split("/app/#/authorize/").nth(1) {
            let done = send_on(
                &self.server.router,
                Method::POST,
                &format!("/api/v1/oidc/interactions/{id}/complete"),
                &[auth, ("content-type", "application/json".to_string())],
                r#"{"approve":true}"#,
            )
            .await;
            assert_eq!(done.status, 200);
            to = done.json()["redirect_to"].as_str().unwrap().to_string();
        }
        let params = query_of(&to);
        assert_eq!(params["state"], "s1", "{to}");
        params["code"].clone()
    }

    pub(super) fn code_body(&self, code: &str, extra: &str) -> String {
        format!(
            "grant_type=authorization_code&code={code}&redirect_uri=https%3A%2F%2Fapp.example.com%2Fcb{extra}"
        )
    }

    pub(super) async fn confidential_tokens(&self, scope: &str) -> Value {
        let code = self.code(&self.confidential, scope, "&nonce=n1").await;
        let response = self
            .token_post(
                &[form(), basic(&self.confidential, &self.secret)],
                &self.code_body(&code, ""),
            )
            .await;
        assert_eq!(
            response.status,
            200,
            "{}",
            String::from_utf8_lossy(&response.body)
        );
        response.json()
    }
}

fn assert_no_store(r: &Resp) {
    assert_eq!(r.header(header::CACHE_CONTROL), "no-store");
    assert_eq!(r.header(header::PRAGMA), "no-cache");
}

#[tokio::test]
async fn basic_auth_flow_and_userinfo() {
    let f = fixture().await;
    let code = f
        .code(&f.confidential, "openid profile email groups", "&nonce=n1")
        .await;
    let response = f
        .token_post(
            &[form(), basic(&f.confidential, &f.secret)],
            &f.code_body(&code, ""),
        )
        .await;
    assert_eq!(response.status, 200);
    assert_no_store(&response);
    let body = response.json();
    assert_eq!(body["token_type"], "Bearer");
    assert_eq!(body["expires_in"], 3600);
    assert_eq!(body["scope"], "openid profile email groups");
    assert!(body["refresh_token"].is_string());
    let id = payload(body["id_token"].as_str().unwrap());
    assert_eq!(id["sub"], f.user_id);
    assert_eq!(id["aud"], f.confidential);
    assert_eq!(id["iss"], ISSUER);
    assert_eq!(id["nonce"], "n1");
    assert_eq!(id["preferred_username"], "alice");
    assert!(id["at_hash"].is_string());

    let info = f.userinfo(body["access_token"].as_str()).await;
    assert_eq!(info.status, 200);
    assert_eq!(info.header(header::CACHE_CONTROL), "no-store");
    let info = info.json();
    assert_eq!(info["sub"], f.user_id);
    assert_eq!(info["preferred_username"], "alice");
    assert!(info["groups"].is_array());

    // POST with a form body token works too; both at once is refused.
    let token = body["access_token"].as_str().unwrap();
    let post = send_on(
        &f.server.router,
        Method::POST,
        "/oidc/userinfo",
        &[form()],
        &format!("access_token={token}"),
    )
    .await;
    assert_eq!(post.status, 200);
    let both = send_on(
        &f.server.router,
        Method::POST,
        "/oidc/userinfo",
        &[form(), ("authorization", format!("Bearer {token}"))],
        &format!("access_token={token}"),
    )
    .await;
    assert_eq!(both.status, 400);
}

#[tokio::test]
async fn scope_limits_userinfo() {
    let f = fixture().await;
    let body = f.confidential_tokens("openid").await;
    let info = f.userinfo(body["access_token"].as_str()).await.json();
    assert_eq!(info["sub"], f.user_id);
    assert!(info.get("groups").is_none() && info.get("name").is_none());
}

#[tokio::test]
async fn client_secret_post_flow() {
    let f = fixture().await;
    let code = f.code(&f.confidential, "openid", "").await;
    let extra = format!("&client_id={}&client_secret={}", f.confidential, f.secret);
    let response = f.token_post(&[form()], &f.code_body(&code, &extra)).await;
    assert_eq!(
        response.status,
        200,
        "{}",
        String::from_utf8_lossy(&response.body)
    );
    assert_no_store(&response);
    assert!(response.json()["id_token"].is_string());
}

#[tokio::test]
async fn public_client_with_pkce() {
    let f = fixture().await;
    let code = f
        .code(
            &f.public,
            "openid",
            &format!("&code_challenge={CHALLENGE}&code_challenge_method=S256"),
        )
        .await;
    let extra = format!("&client_id={}&code_verifier={VERIFIER}", f.public);
    let response = f.token_post(&[form()], &f.code_body(&code, &extra)).await;
    assert_eq!(
        response.status,
        200,
        "{}",
        String::from_utf8_lossy(&response.body)
    );
    let body = response.json();
    assert_eq!(f.userinfo(body["access_token"].as_str()).await.status, 200);
}

#[tokio::test]
async fn token_refusals() {
    let f = fixture().await;
    let code = f.code(&f.confidential, "openid", "").await;
    let good = basic(&f.confidential, &f.secret);

    // Wrong secret: 401, and Basic asks for Basic.
    let wrong = f
        .token_post(
            &[form(), basic(&f.confidential, "nope")],
            &f.code_body(&code, ""),
        )
        .await;
    assert_eq!(wrong.status, 401);
    assert_eq!(wrong.json()["error"], "invalid_client");
    assert_eq!(
        wrong.header(header::WWW_AUTHENTICATE),
        "Basic realm=\"kownip\""
    );
    assert_no_store(&wrong);
    // The same in the body has no challenge.
    let extra = format!("&client_id={}&client_secret=nope", f.confidential);
    let wrong = f.token_post(&[form()], &f.code_body(&code, &extra)).await;
    assert_eq!(wrong.status, 401);
    assert_eq!(wrong.header(header::WWW_AUTHENTICATE), "");
    // Unknown client.
    let unknown = f
        .token_post(&[form(), basic("nobody", "x")], &f.code_body(&code, ""))
        .await;
    assert_eq!(unknown.status, 401);
    // Basic and a body secret together.
    let extra = format!("&client_secret={}", f.secret);
    let both = f
        .token_post(&[form(), good.clone()], &f.code_body(&code, &extra))
        .await;
    assert_eq!(both.status, 400);
    assert_eq!(both.json()["error"], "invalid_request");
    // Basic id differing from the body id.
    let extra = format!("&client_id={}", f.public);
    let differ = f
        .token_post(&[form(), good.clone()], &f.code_body(&code, &extra))
        .await;
    assert_eq!(differ.status, 400);
    // Public client sending a secret.
    let extra = format!("&client_id={}&client_secret=x", f.public);
    let public = f.token_post(&[form()], &f.code_body(&code, &extra)).await;
    assert_eq!(public.status, 401);
    // Confidential client without a secret.
    let extra = format!("&client_id={}", f.confidential);
    let none = f.token_post(&[form()], &f.code_body(&code, &extra)).await;
    assert_eq!(none.status, 401);
    // Wrong content type.
    let json = f
        .token_post(
            &[
                ("content-type", "application/json".to_string()),
                good.clone(),
            ],
            "{}",
        )
        .await;
    assert_eq!(json.status, 400);
    assert_eq!(json.json()["error"], "invalid_request");
    // A duplicated parameter.
    let dup = f
        .token_post(
            &[form(), good.clone()],
            &format!("{}&code=other", f.code_body(&code, "")),
        )
        .await;
    assert_eq!(dup.status, 400);
    assert_eq!(dup.json()["error"], "invalid_request");
    // Grant types.
    for grant in ["password", "client_credentials"] {
        let response = f
            .token_post(
                &[form(), good.clone()],
                &format!("grant_type={grant}&refresh_token=x"),
            )
            .await;
        assert_eq!(response.status, 400);
        assert_eq!(response.json()["error"], "unsupported_grant_type");
        assert_no_store(&response);
    }
    let missing = f.token_post(&[form(), good.clone()], "code=x").await;
    assert_eq!(missing.json()["error"], "invalid_request");

    // None of the refusals above used the code; reuse is refused.
    let first = f
        .token_post(&[form(), good.clone()], &f.code_body(&code, ""))
        .await;
    assert_eq!(first.status, 200);
    let again = f.token_post(&[form(), good], &f.code_body(&code, "")).await;
    assert_eq!(again.status, 400);
    assert_eq!(again.json()["error"], "invalid_grant");
    assert_no_store(&again);
}

#[tokio::test]
async fn userinfo_refusals() {
    let mut f = fixture().await;
    let none = f.userinfo(None).await;
    assert_eq!(none.status, 401);
    assert_eq!(none.header(header::WWW_AUTHENTICATE), "Bearer");
    assert_eq!(none.json()["error"], "invalid_token");
    let bad = f.userinfo(Some("garbage")).await;
    assert_eq!(bad.status, 401);
    assert_eq!(
        bad.header(header::WWW_AUTHENTICATE),
        "Bearer error=\"invalid_token\""
    );

    let tokens = f.confidential_tokens("openid").await;
    let id_token = tokens["id_token"].as_str().unwrap();
    assert_eq!(f.userinfo(Some(id_token)).await.status, 401);

    let access = tokens["access_token"].as_str().unwrap();
    assert_eq!(f.userinfo(Some(access)).await.status, 200);
    f.server.users.set_disabled(&f.user_id, true).await.unwrap();
    assert_eq!(f.userinfo(Some(access)).await.status, 401);
    // Disabling revoked the family: enabling the user again does not revive it.
    f.server
        .users
        .set_disabled(&f.user_id, false)
        .await
        .unwrap();
    assert_eq!(f.userinfo(Some(access)).await.status, 401);
    // Disabling also ended the moss session: sign in again.
    f.bearer = f.server.token("alice").await;
    let fresh = f.confidential_tokens("openid").await;
    let fresh = fresh["access_token"].as_str().unwrap();
    assert_eq!(f.userinfo(Some(fresh)).await.status, 200);
    f.clients.delete(&f.confidential).await.unwrap();
    assert_eq!(f.userinfo(Some(fresh)).await.status, 401);
}

#[tokio::test]
async fn provider_off_answers_404() {
    let server = super::tests::test_server_with(false, None).await;
    for (method, path) in [
        (Method::POST, "/oidc/token"),
        (Method::POST, "/oidc/revoke"),
        (Method::POST, "/oidc/introspect"),
        (Method::GET, "/oidc/userinfo"),
        (Method::POST, "/oidc/userinfo"),
    ] {
        let response = send_on(&server.router, method, path, &[form()], "").await;
        assert_eq!(response.status, 404, "{path}");
        assert_eq!(response.json()["error"]["details"]["resource"], "oidc");
        assert_no_store(&response);
    }
}

impl Fixture {
    fn auth(&self) -> (&'static str, String) {
        basic(&self.confidential, &self.secret)
    }

    pub(super) async fn refresh_grant(&self, token: &str, extra: &str) -> Resp {
        self.token_post(
            &[form(), self.auth()],
            &format!("grant_type=refresh_token&refresh_token={token}{extra}"),
        )
        .await
    }

    /// Signs the public client in with PKCE and returns the token response.
    async fn public_tokens(&self) -> Value {
        let code = self
            .code(
                &self.public,
                "openid",
                &format!("&code_challenge={CHALLENGE}&code_challenge_method=S256"),
            )
            .await;
        let response = self
            .token_post(
                &[form()],
                &self.code_body(
                    &code,
                    &format!("&client_id={}&code_verifier={VERIFIER}", self.public),
                ),
            )
            .await;
        assert_eq!(
            response.status,
            200,
            "{}",
            String::from_utf8_lossy(&response.body)
        );
        response.json()
    }

    async fn post_as_confidential(&self, path: &str, body: &str) -> Resp {
        send_on(
            &self.server.router,
            Method::POST,
            path,
            &[form(), self.auth()],
            body,
        )
        .await
    }
}

#[tokio::test]
async fn the_refresh_grant_issues_new_tokens() {
    let f = fixture().await;
    let first = f.confidential_tokens("openid profile").await;
    let refresh = first["refresh_token"].as_str().unwrap();
    let response = f.refresh_grant(refresh, "").await;
    assert_eq!(
        response.status,
        200,
        "{}",
        String::from_utf8_lossy(&response.body)
    );
    assert_no_store(&response);
    let second = response.json();
    assert_eq!(second["scope"], "openid profile");
    assert_eq!(second["token_type"], "Bearer");
    assert_ne!(second["refresh_token"], first["refresh_token"]);
    assert_ne!(second["access_token"], first["access_token"]);
    let before = payload(first["id_token"].as_str().unwrap());
    let after = payload(second["id_token"].as_str().unwrap());
    assert!(before.get("nonce").is_some());
    assert!(after.get("nonce").is_none());
    assert_eq!(after["auth_time"], before["auth_time"]);
    assert_eq!(after["sub"], f.user_id);
    assert_eq!(
        f.userinfo(second["access_token"].as_str()).await.status,
        200
    );
    // The new refresh token rotates on.
    let third = f
        .refresh_grant(second["refresh_token"].as_str().unwrap(), "")
        .await;
    assert_eq!(third.status, 200);
}

#[tokio::test]
async fn the_refresh_grant_narrows_but_never_widens_the_scope() {
    let f = fixture().await;
    let first = f.confidential_tokens("openid profile email").await;
    let refresh = first["refresh_token"].as_str().unwrap();
    let widened = f.refresh_grant(refresh, "&scope=openid%20groups").await;
    assert_eq!(widened.status, 400);
    assert_eq!(widened.json()["error"], "invalid_scope");
    let narrowed = f.refresh_grant(refresh, "&scope=openid").await;
    assert_eq!(narrowed.status, 200);
    let body = narrowed.json();
    assert_eq!(body["scope"], "openid");
    assert!(body["id_token"].is_string());
    let info = f.userinfo(body["access_token"].as_str()).await.json();
    assert!(info.get("email").is_none());
    // The family keeps its original scope.
    let again = f
        .refresh_grant(body["refresh_token"].as_str().unwrap(), "")
        .await
        .json();
    assert_eq!(again["scope"], "openid profile email");
    // Without openid there is no ID token.
    let plain = f
        .refresh_grant(again["refresh_token"].as_str().unwrap(), "&scope=profile")
        .await
        .json();
    assert!(plain.get("id_token").is_none());
}

#[tokio::test]
async fn the_refresh_grant_refusals() {
    let f = fixture().await;
    let missing = f
        .token_post(&[form(), f.auth()], "grant_type=refresh_token")
        .await;
    assert_eq!(missing.status, 400);
    assert_eq!(missing.json()["error"], "invalid_request");
    let unknown = f.refresh_grant("nope", "").await;
    assert_eq!(unknown.status, 400);
    assert_eq!(unknown.json()["error"], "invalid_grant");

    // A refresh token of another client is refused, and stays usable.
    let public = f.public_tokens().await;
    let theirs = public["refresh_token"].as_str().unwrap();
    assert_eq!(
        f.refresh_grant(theirs, "").await.json()["error"],
        "invalid_grant"
    );
    let own = f
        .token_post(
            &[form()],
            &format!(
                "grant_type=refresh_token&refresh_token={theirs}&client_id={}",
                f.public
            ),
        )
        .await;
    assert_eq!(own.status, 200);
}

#[tokio::test]
async fn refreshing_for_an_unavailable_user_revokes_the_family() {
    let f = fixture().await;
    let first = f.confidential_tokens("openid").await;
    let refresh = first["refresh_token"].as_str().unwrap();
    // Disable behind the service's back, so only the token endpoint notices.
    f.server
        ._db
        .db()
        .query("UPDATE users SET disabled = ? WHERE id = ?")
        .bind(true)
        .bind(f.user_id.clone())
        .execute(f.server._db.db())
        .await
        .unwrap();
    let response = f.refresh_grant(refresh, "").await;
    assert_eq!(response.status, 400);
    assert_eq!(response.json()["error"], "invalid_grant");
    f.server
        ._db
        .db()
        .query("UPDATE users SET disabled = ? WHERE id = ?")
        .bind(false)
        .bind(f.user_id.clone())
        .execute(f.server._db.db())
        .await
        .unwrap();
    // The family stays revoked: the user's return does not revive it.
    assert_eq!(f.refresh_grant(refresh, "").await.status, 400);
    assert_eq!(f.userinfo(first["access_token"].as_str()).await.status, 401);
}

#[tokio::test]
async fn changing_the_password_ends_every_apps_refresh_token() {
    let f = fixture().await;
    let first = f.confidential_tokens("openid").await;
    let refresh = first["refresh_token"].as_str().unwrap();
    let changed = f
        .server
        .call(
            Method::POST,
            "/api/v1/auth/password",
            Some(r#"{"current_password":"correct horse battery","new_password":"a brand new horse staple"}"#),
            Some(&f.bearer),
            None,
        )
        .await;
    assert_eq!(changed.status, 204);
    let response = f.refresh_grant(refresh, "").await;
    assert_eq!(response.status, 400);
    assert_eq!(response.json()["error"], "invalid_grant");
}

#[tokio::test]
async fn disabling_a_user_ends_every_apps_refresh_token() {
    let f = fixture().await;
    let first = f.confidential_tokens("openid").await;
    let refresh = first["refresh_token"].as_str().unwrap();
    f.server.users.set_disabled(&f.user_id, true).await.unwrap();
    // Enable again before the grant, so the token endpoint's own check of a
    // disabled user cannot be what refuses it: disabling revoked the family.
    f.server
        .users
        .set_disabled(&f.user_id, false)
        .await
        .unwrap();
    let response = f.refresh_grant(refresh, "").await;
    assert_eq!(response.status, 400);
    assert_eq!(response.json()["error"], "invalid_grant");
}

#[tokio::test]
async fn revoking_the_refresh_token_ends_the_family() {
    let f = fixture().await;
    let tokens = f.confidential_tokens("openid").await;
    let refresh = tokens["refresh_token"].as_str().unwrap();
    let access = tokens["access_token"].as_str().unwrap();
    assert_eq!(f.userinfo(Some(access)).await.status, 200);
    let response = f
        .post_as_confidential(
            "/oidc/revoke",
            &format!("token={refresh}&token_type_hint=refresh_token"),
        )
        .await;
    assert_eq!(response.status, 200);
    assert!(response.body.is_empty());
    assert_no_store(&response);
    assert_eq!(f.userinfo(Some(access)).await.status, 401);
    assert_eq!(f.refresh_grant(refresh, "").await.status, 400);
}

#[tokio::test]
async fn revoking_an_access_token_ends_the_family() {
    let f = fixture().await;
    let tokens = f.confidential_tokens("openid").await;
    let refresh = tokens["refresh_token"].as_str().unwrap();
    let access = tokens["access_token"].as_str().unwrap();
    // A wrong hint only changes the order.
    let response = f
        .post_as_confidential(
            "/oidc/revoke",
            &format!("token={access}&token_type_hint=refresh_token"),
        )
        .await;
    assert_eq!(response.status, 200);
    assert_eq!(f.userinfo(Some(access)).await.status, 401);
    assert_eq!(f.refresh_grant(refresh, "").await.status, 400);
}

#[tokio::test]
async fn revoke_ignores_unknown_and_foreign_tokens_and_checks_the_client() {
    let f = fixture().await;
    let unknown = f
        .post_as_confidential("/oidc/revoke", "token=garbage")
        .await;
    assert_eq!(unknown.status, 200);
    assert_no_store(&unknown);

    // The confidential client cannot revoke the public client's tokens.
    let public = f.public_tokens().await;
    let theirs = public["refresh_token"].as_str().unwrap();
    let foreign = f
        .post_as_confidential("/oidc/revoke", &format!("token={theirs}"))
        .await;
    assert_eq!(foreign.status, 200);
    let still = f
        .token_post(
            &[form()],
            &format!(
                "grant_type=refresh_token&refresh_token={theirs}&client_id={}",
                f.public
            ),
        )
        .await;
    assert_eq!(still.status, 200);
    // ...and the public client revokes its own with client_id alone.
    let newest = still.json()["refresh_token"].as_str().unwrap().to_string();
    let own = send_on(
        &f.server.router,
        Method::POST,
        "/oidc/revoke",
        &[form()],
        &format!("token={newest}&client_id={}", f.public),
    )
    .await;
    assert_eq!(own.status, 200);
    let gone = f
        .token_post(
            &[form()],
            &format!(
                "grant_type=refresh_token&refresh_token={newest}&client_id={}",
                f.public
            ),
        )
        .await;
    assert_eq!(gone.status, 400);

    let missing = f
        .post_as_confidential("/oidc/revoke", "token_type_hint=x")
        .await;
    assert_eq!(missing.status, 400);
    assert_eq!(missing.json()["error"], "invalid_request");
    let bad = send_on(
        &f.server.router,
        Method::POST,
        "/oidc/revoke",
        &[form(), basic(&f.confidential, "wrong")],
        "token=x",
    )
    .await;
    assert_eq!(bad.status, 401);
    assert_eq!(bad.json()["error"], "invalid_client");
}

#[tokio::test]
async fn introspection_reports_live_tokens_of_the_calling_client() {
    let f = fixture().await;
    let tokens = f.confidential_tokens("openid profile").await;
    let refresh = tokens["refresh_token"].as_str().unwrap();
    let access = tokens["access_token"].as_str().unwrap();

    let active = f
        .post_as_confidential("/oidc/introspect", &format!("token={refresh}"))
        .await;
    assert_eq!(active.status, 200);
    assert_no_store(&active);
    let body = active.json();
    assert_eq!(body["active"], true);
    assert_eq!(body["token_type"], "refresh_token");
    assert_eq!(body["client_id"], f.confidential);
    assert_eq!(body["sub"], f.user_id);
    assert_eq!(body["scope"], "openid profile");
    assert_eq!(body["iss"], ISSUER);
    assert!(body["exp"].as_i64().unwrap() > body["iat"].as_i64().unwrap());

    let at = f
        .post_as_confidential(
            "/oidc/introspect",
            &format!("token={access}&token_type_hint=access_token"),
        )
        .await
        .json();
    assert_eq!(at["active"], true);
    assert_eq!(at["token_type"], "Bearer");
    assert_eq!(at["aud"], f.confidential);
    assert_eq!(at["sub"], f.user_id);
    assert_eq!(at["scope"], "openid profile");

    // Another client's token is inactive.
    let public = f.public_tokens().await;
    for token in [
        public["refresh_token"].as_str().unwrap(),
        public["access_token"].as_str().unwrap(),
    ] {
        let other = f
            .post_as_confidential("/oidc/introspect", &format!("token={token}"))
            .await;
        assert_eq!(other.json(), serde_json::json!({"active": false}));
    }
    let garbage = f
        .post_as_confidential("/oidc/introspect", "token=garbage")
        .await;
    assert_eq!(garbage.json(), serde_json::json!({"active": false}));

    // A public client may not introspect.
    let denied = send_on(
        &f.server.router,
        Method::POST,
        "/oidc/introspect",
        &[form()],
        &format!("token={refresh}&client_id={}", f.public),
    )
    .await;
    assert_eq!(denied.status, 401);
    assert_eq!(denied.json()["error"], "invalid_client");

    // Revoked tokens are inactive.
    f.post_as_confidential("/oidc/revoke", &format!("token={refresh}"))
        .await;
    for token in [refresh, access] {
        let gone = f
            .post_as_confidential("/oidc/introspect", &format!("token={token}"))
            .await;
        assert_eq!(gone.json(), serde_json::json!({"active": false}), "{token}");
    }
}

/// A relying party built on the `openidconnect` crate talks to the in-process
/// server: discovery, authorization code with PKCE, token exchange, ID token
/// and `at_hash` verification.
#[tokio::test]
async fn an_independent_client_library_signs_in() {
    use openidconnect::core::{
        CoreAuthenticationFlow, CoreClient, CoreIdTokenClaims, CoreProviderMetadata,
    };
    use openidconnect::{
        AccessTokenHash, AuthorizationCode, ClientId, ClientSecret, CsrfToken, IssuerUrl, Nonce,
        OAuth2TokenResponse, PkceCodeChallenge, RedirectUrl, Scope, TokenResponse,
    };

    let f = fixture().await;
    let router = f.server.router.clone();
    let http_client = move |req: openidconnect::HttpRequest| {
        let router = router.clone();
        async move {
            let (parts, body) = req.into_parts();
            let path = parts
                .uri
                .path_and_query()
                .map(|p| p.as_str().to_string())
                .unwrap_or_default();
            let mut builder = Request::builder().method(parts.method).uri(path);
            for (name, value) in &parts.headers {
                builder = builder.header(name, value);
            }
            let request = builder
                .body(axum::body::Body::from(body))
                .map_err(std::io::Error::other)?;
            let response = router
                .oneshot(request)
                .await
                .map_err(std::io::Error::other)?;
            let (parts, body) = response.into_parts();
            let bytes = body
                .collect()
                .await
                .map_err(std::io::Error::other)?
                .to_bytes()
                .to_vec();
            Ok::<_, std::io::Error>(http::Response::from_parts(parts, bytes))
        }
    };

    let metadata = CoreProviderMetadata::discover_async(
        IssuerUrl::new(ISSUER.to_string()).unwrap(),
        &http_client,
    )
    .await
    .expect("discovery");
    let client = CoreClient::from_provider_metadata(
        metadata,
        ClientId::new(f.confidential.clone()),
        Some(ClientSecret::new(f.secret.clone())),
    )
    .set_redirect_uri(RedirectUrl::new(CB.to_string()).unwrap());

    let (challenge, verifier) = PkceCodeChallenge::new_random_sha256();
    let (url, csrf, nonce) = client
        .authorize_url(
            CoreAuthenticationFlow::AuthorizationCode,
            CsrfToken::new_random,
            Nonce::new_random,
        )
        .add_scope(Scope::new("profile".to_string()))
        .add_scope(Scope::new("email".to_string()))
        .add_scope(Scope::new("groups".to_string()))
        .set_pkce_challenge(challenge)
        .url();

    // The user's browser: signed in, and the first sign-in asks for consent.
    let target = format!("{}?{}", url.path(), url.query().unwrap());
    let auth = ("authorization", format!("Bearer {}", f.bearer));
    let first = send_on(
        &f.server.router,
        Method::GET,
        &target,
        std::slice::from_ref(&auth),
        "",
    )
    .await;
    let mut location = first.header(header::LOCATION);
    if let Some(id) = location.split("/app/#/authorize/").nth(1) {
        let done = send_on(
            &f.server.router,
            Method::POST,
            &format!("/api/v1/oidc/interactions/{id}/complete"),
            &[auth, ("content-type", "application/json".to_string())],
            r#"{"approve":true}"#,
        )
        .await;
        location = done.json()["redirect_to"].as_str().unwrap().to_string();
    }
    let params = query_of(&location);
    assert_eq!(&params["state"], csrf.secret());
    assert_eq!(params["iss"], ISSUER);

    let token_response = client
        .exchange_code(AuthorizationCode::new(params["code"].clone()))
        .expect("token endpoint")
        .set_pkce_verifier(verifier)
        .request_async(&http_client)
        .await
        .expect("token exchange");

    let id_token = token_response.id_token().expect("id token");
    let verifier = client.id_token_verifier();
    let claims: &CoreIdTokenClaims = id_token.claims(&verifier, &nonce).expect("id token claims");
    assert_eq!(claims.subject().as_str(), f.user_id);
    let expected = claims.access_token_hash().expect("at_hash");
    let actual = AccessTokenHash::from_token(
        token_response.access_token(),
        id_token.signing_alg().expect("alg"),
        id_token.signing_key(&verifier).expect("key"),
    )
    .expect("hash");
    assert_eq!(&actual, expected);

    let info = f
        .userinfo(Some(token_response.access_token().secret()))
        .await
        .json();
    assert_eq!(info["sub"], f.user_id);

    // The refresh token works through the library, and the new ID token
    // verifies. (The library's revocation needs a revocation URL it reads
    // from discovery's extra metadata, which is not simple to wire up here;
    // revocation is covered by the tests above.)
    let refreshed = client
        .exchange_refresh_token(token_response.refresh_token().expect("refresh token"))
        .expect("token endpoint")
        .request_async(&http_client)
        .await
        .expect("refresh exchange");
    let new_id = refreshed.id_token().expect("new id token");
    let new_claims = new_id
        .claims(&verifier, |_: Option<&Nonce>| Ok(()))
        .expect("new id token claims");
    assert_eq!(new_claims.subject().as_str(), f.user_id);
    assert_ne!(
        refreshed.access_token().secret(),
        token_response.access_token().secret()
    );
}
