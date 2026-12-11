//! The token endpoint and userinfo over HTTP, plus an end-to-end run with an
//! independent OpenID Connect client library.

use std::sync::Arc;

use base64::engine::general_purpose::STANDARD;
use base64::Engine as _;
use http::{header, Method, Request};
use http_body_util::BodyExt as _;
use serde_json::Value;
use tower::ServiceExt as _;

use super::tests::{test_server_on, TestServer};
use moss_accounts::oidc::clients::{Clients, Input};
use moss_accounts::oidc::Provider;
use moss_platform::config::publicurl::PublicUrl;
use moss_platform::timestamp::Timestamp;

pub(super) const ISSUER: &str = "https://media.example.com";
pub(super) const CB: &str = "https://app.example.com/cb";

pub(super) struct Fixture {
    pub(super) server: TestServer,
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
