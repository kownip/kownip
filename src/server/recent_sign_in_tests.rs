//! The admin actions that need a sign-in in the last ten minutes (M-N8):
//! creating a login code, a user, an access key or an app (and changing an
//! app or adding its secret), making a user an admin, setting a password,
//! changing or verifying an email, changing the sign-in settings, and the
//! writes of outside sign-in providers and their approvals. An old
//! session is refused with 403 `recent_sign_in_required`; a fresh one, or the
//! same one after `reauthenticate`, is allowed.

use http::Method;
use serde_json::{json, Value};

use super::app_tests::{new_env, sign_in, Env};

const PASSWORD: &str = "correct horse battery";

/// A new admin whose session's sign-in is long past.
async fn stale_admin(env: &Env, username: &str) -> String {
    let token = sign_in(env, username, true).await;
    let id = env.user_id(username).await;
    let db = &env.app.db;
    db.query("UPDATE auth_sessions SET signed_in_at = 0 WHERE user_id = ?")
        .bind(id)
        .execute(db)
        .await
        .expect("old sign-in");
    token
}

async fn reauthenticate(env: &Env, token: &str) {
    let (status, body, _) = env
        .call_with(
            Some(token),
            Method::POST,
            "/api/v1/auth/reauthenticate",
            Some(json!({"password": PASSWORD})),
        )
        .await;
    assert_eq!(status, 204, "reauthenticate: {body}");
}

fn assert_refused(status: u16, body: &Value) {
    assert_eq!(status, 403, "{body}");
    assert_eq!(body["error"]["code"], "recent_sign_in_required", "{body}");
}

/// Sends `method path body` with the old session (refused), with the
/// environment's fresh admin session (allowed), and with the old session
/// after it confirms (allowed). `body` is called once per request, so each
/// can be unique.
async fn refused_until_recent(
    env: &Env,
    stale_user: &str,
    method: Method,
    path: &str,
    body: impl Fn(u32) -> Option<Value>,
    allowed: u16,
) {
    let stale = stale_admin(env, stale_user).await;
    let (status, answer, _) = env
        .call_with(Some(&stale), method.clone(), path, body(0))
        .await;
    assert_refused(status, &answer);

    let (status, answer, _) = env.call(method.clone(), path, body(1)).await;
    assert_eq!(status, allowed, "fresh session: {answer}");

    reauthenticate(env, &stale).await;
    let (status, answer, _) = env.call_with(Some(&stale), method, path, body(2)).await;
    assert_eq!(status, allowed, "after reauthenticate: {answer}");
}

#[tokio::test]
async fn creating_a_login_code_needs_a_recent_sign_in() {
    let mut env = new_env().await;
    env.sign_in("dora", false).await;
    let dora = env.user_id("dora").await;
    let path = format!("/api/v1/admin/users/{dora}/login-codes");
    refused_until_recent(&env, "stale", Method::POST, &path, |_| None, 201).await;
}

#[tokio::test]
async fn creating_a_user_needs_a_recent_sign_in() {
    let env = new_env().await;
    refused_until_recent(
        &env,
        "stale",
        Method::POST,
        "/api/v1/admin/users",
        |n| Some(json!({"username": format!("user{n}"), "password": PASSWORD})),
        201,
    )
    .await;
    // The refused request made no account.
    assert!(env.app.users.by_username("user0").await.is_err());
}

#[tokio::test]
async fn creating_an_access_key_needs_a_recent_sign_in() {
    let env = new_env().await;
    let admin = env.user_id("admin").await;
    refused_until_recent(
        &env,
        "stale",
        Method::POST,
        "/api/v1/admin/access-keys",
        |_| Some(json!({"name": "Infuse", "user_id": admin})),
        201,
    )
    .await;
}

#[tokio::test]
async fn making_a_user_an_admin_needs_a_recent_sign_in() {
    let mut env = new_env().await;
    env.sign_in("dora", false).await;
    let dora = env.user_id("dora").await;
    let path = format!("/api/v1/admin/users/{dora}");
    let promote = Some(json!({"is_admin": true}));
    let demote = Some(json!({"is_admin": false}));

    let stale = stale_admin(&env, "stale").await;
    let (status, body, _) = env
        .call_with(Some(&stale), Method::PATCH, &path, promote.clone())
        .await;
    assert_refused(status, &body);
    assert!(!env.app.users.by_id(&dora).await.expect("dora").is_admin);

    // A fresh session promotes; demoting needs no recent sign-in.
    let (status, body, _) = env.call(Method::PATCH, &path, promote.clone()).await;
    assert_eq!(status, 200, "{body}");
    let (status, body, _) = env
        .call_with(Some(&stale), Method::PATCH, &path, demote.clone())
        .await;
    assert_eq!(status, 200, "{body}");

    reauthenticate(&env, &stale).await;
    let (status, body, _) = env
        .call_with(Some(&stale), Method::PATCH, &path, promote.clone())
        .await;
    assert_eq!(status, 200, "after reauthenticate: {body}");
}

#[tokio::test]
async fn setting_another_users_password_needs_a_recent_sign_in() {
    let mut env = new_env().await;
    env.sign_in("dora", false).await;
    let dora = env.user_id("dora").await;
    let path = format!("/api/v1/admin/users/{dora}");
    refused_until_recent(
        &env,
        "stale",
        Method::PATCH,
        &path,
        |n| Some(json!({"password": format!("a new long phrase {n}")})),
        200,
    )
    .await;
}

/// A stolen session must not set its own user's password and sign in fresh
/// with it.
#[tokio::test]
async fn setting_your_own_password_needs_a_recent_sign_in() {
    let env = new_env().await;
    let set_own = |username: &'static str, token: String| {
        let env = &env;
        async move {
            let path = format!("/api/v1/admin/users/{}", env.user_id(username).await);
            env.call_with(
                Some(&token),
                Method::PATCH,
                &path,
                Some(json!({"password": "a new long phrase"})),
            )
            .await
        }
    };

    let stale = stale_admin(&env, "stale").await;
    let (status, body, _) = set_own("stale", stale.clone()).await;
    assert_refused(status, &body);
    // The old password still works: nothing was written.
    env.app
        .users
        .verify("stale", PASSWORD)
        .await
        .expect("old password");

    reauthenticate(&env, &stale).await;
    let (status, body, _) = set_own("stale", stale).await;
    assert_eq!(status, 200, "after reauthenticate: {body}");

    let fresh = sign_in(&env, "fresh", true).await;
    let (status, body, _) = set_own("fresh", fresh).await;
    assert_eq!(status, 200, "fresh session: {body}");
}

#[tokio::test]
async fn changing_the_sign_in_settings_needs_a_recent_sign_in() {
    let env = new_env().await;
    refused_until_recent(
        &env,
        "stale",
        Method::PATCH,
        "/api/v1/admin/config",
        |n| {
            let methods = if n % 2 == 0 { "password" } else { "both" };
            Some(json!({"KOWNIP_ACCOUNTS_SIGNIN_METHODS": methods}))
        },
        200,
    )
    .await;

    let stale = stale_admin(&env, "stale2").await;
    for body in [
        json!({"KOWNIP_ACCOUNTS_SIGNIN_METHODS": null}),
        json!({"KOWNIP_ACCOUNTS_SESSION_TTL": "87600h"}),
        json!({"KOWNIP_ACCOUNTS_SESSION_MAX_AGE": "87600h"}),
        json!({"KOWNIP_SERVER_PUBLIC_URL": "https://elsewhere.example.com"}),
        // One guarded key among others refuses the whole request.
        json!({"KOWNIP_SIGNIN_ARTWORK": "posters", "KOWNIP_ACCOUNTS_SESSION_TTL": "1h"}),
    ] {
        let (status, answer, _) = env
            .call_with(
                Some(&stale),
                Method::PATCH,
                "/api/v1/admin/config",
                Some(body.clone()),
            )
            .await;
        assert_refused(status, &answer);
    }
    let (_, config, _) = env.call(Method::GET, "/api/v1/admin/config", None).await;
    assert!(
        !config.to_string().contains("elsewhere.example.com"),
        "{config}"
    );

    // Other settings need no recent sign-in.
    let (status, answer, _) = env
        .call_with(
            Some(&stale),
            Method::PATCH,
            "/api/v1/admin/config",
            Some(json!({"KOWNIP_SIGNIN_ARTWORK": "posters"})),
        )
        .await;
    assert_eq!(status, 200, "{answer}");
}

#[tokio::test]
async fn adding_or_changing_an_app_needs_a_recent_sign_in() {
    let env = new_env().await;
    let app = |n: u32| json!({"name": format!("App {n}"), "redirect_uris": ["https://app.example.com/cb"]});
    refused_until_recent(
        &env,
        "stale1",
        Method::POST,
        "/api/v1/admin/oidc/clients",
        |n| Some(app(n)),
        201,
    )
    .await;

    let (status, made, _) = env
        .call(Method::POST, "/api/v1/admin/oidc/clients", Some(app(9)))
        .await;
    assert_eq!(status, 201, "{made}");
    let id = made["client"]["id"].as_str().expect("id").to_string();
    refused_until_recent(
        &env,
        "stale2",
        Method::PUT,
        &format!("/api/v1/admin/oidc/clients/{id}"),
        |n| Some(app(n)),
        200,
    )
    .await;
    refused_until_recent(
        &env,
        "stale3",
        Method::POST,
        &format!("/api/v1/admin/oidc/clients/{id}/secrets"),
        |_| None,
        201,
    )
    .await;
}

#[tokio::test]
async fn changing_an_email_needs_a_recent_sign_in() {
    let mut env = new_env().await;
    env.sign_in("dora", false).await;
    let dora = env.user_id("dora").await;
    let path = format!("/api/v1/admin/users/{dora}");
    refused_until_recent(
        &env,
        "stale",
        Method::PATCH,
        &path,
        |n| Some(json!({"email": format!("dora{n}@example.com")})),
        200,
    )
    .await;
    let user = env.app.users.by_id(&dora).await.expect("dora");
    assert_eq!(user.email.as_deref(), Some("dora2@example.com"));

    // Clearing it is a change too; sending the same address is not.
    let stale = stale_admin(&env, "stale2").await;
    let send = |body: Value| {
        let (env, stale, path) = (&env, stale.clone(), path.clone());
        async move {
            env.call_with(Some(&stale), Method::PATCH, &path, Some(body))
                .await
        }
    };
    let (status, body, _) = send(json!({"email": null})).await;
    assert_refused(status, &body);
    let (status, body, _) = send(json!({"email": "Dora2@Example.com", "display_name": "D"})).await;
    assert_eq!(status, 200, "the same address: {body}");
}

#[tokio::test]
async fn verifying_an_email_needs_a_recent_sign_in() {
    let mut env = new_env().await;
    env.sign_in("dora", false).await;
    let dora = env.user_id("dora").await;
    let path = format!("/api/v1/admin/users/{dora}");
    let (status, body, _) = env
        .call(
            Method::PATCH,
            &path,
            Some(json!({"email": "dora@example.com"})),
        )
        .await;
    assert_eq!(status, 200, "{body}");
    let verify = Some(json!({"email_verified": true}));
    let unverify = Some(json!({"email_verified": false}));

    let stale = stale_admin(&env, "stale").await;
    let (status, body, _) = env
        .call_with(Some(&stale), Method::PATCH, &path, verify.clone())
        .await;
    assert_refused(status, &body);
    assert!(
        !env.app
            .users
            .by_id(&dora)
            .await
            .expect("dora")
            .email_verified
    );

    let (status, body, _) = env.call(Method::PATCH, &path, verify.clone()).await;
    assert_eq!(status, 200, "fresh session: {body}");
    // Already verified: sending true again, or false, needs nothing.
    let (status, body, _) = env
        .call_with(Some(&stale), Method::PATCH, &path, verify.clone())
        .await;
    assert_eq!(status, 200, "unchanged: {body}");
    let (status, body, _) = env
        .call_with(Some(&stale), Method::PATCH, &path, unverify)
        .await;
    assert_eq!(status, 200, "unverify: {body}");

    reauthenticate(&env, &stale).await;
    let (status, body, _) = env
        .call_with(Some(&stale), Method::PATCH, &path, verify)
        .await;
    assert_eq!(status, 200, "after reauthenticate: {body}");
}

/// A sign-in time after now (the clock set back) is not recent.
#[tokio::test]
async fn a_sign_in_in_the_future_is_not_recent() {
    let env = new_env().await;
    let token = sign_in(&env, "ahead", true).await;
    let id = env.user_id("ahead").await;
    let hour_ahead = moss_platform::timestamp::Timestamp::now().0 + 3_600_000;
    let db = &env.app.db;
    db.query("UPDATE auth_sessions SET signed_in_at = ? WHERE user_id = ?")
        .bind(hour_ahead)
        .bind(id)
        .execute(db)
        .await
        .expect("sign-in ahead");
    let (status, body, _) = env
        .call_with(
            Some(&token),
            Method::POST,
            "/api/v1/admin/users",
            Some(json!({"username": "erin", "password": PASSWORD})),
        )
        .await;
    assert_refused(status, &body);

    reauthenticate(&env, &token).await;
    let (status, body, _) = env
        .call_with(
            Some(&token),
            Method::POST,
            "/api/v1/admin/users",
            Some(json!({"username": "erin", "password": PASSWORD})),
        )
        .await;
    assert_eq!(status, 201, "after reauthenticate: {body}");
}

/// The value `GET /api/v1/admin/config` shows for `key`.
async fn config_value(env: &Env, key: &str) -> Value {
    let (_, body, _) = env.call(Method::GET, "/api/v1/admin/config", None).await;
    body["items"]
        .as_array()
        .and_then(|items| items.iter().find(|i| i["key"] == key))
        .map(|item| item["value"].clone())
        .unwrap_or(Value::Null)
}

/// The settings service accepts a setting's dotted name as well as its
/// environment variable, so the guard must too.
#[tokio::test]
async fn the_sign_in_settings_are_guarded_under_their_dotted_names() {
    let env = new_env().await;
    let stale = stale_admin(&env, "stale").await;
    let cases = [
        (
            "admin.settings.accounts.signin_methods",
            json!("password"),
            "KOWNIP_ACCOUNTS_SIGNIN_METHODS",
        ),
        (
            "admin.settings.accounts.session_ttl",
            json!("87600h"),
            "KOWNIP_ACCOUNTS_SESSION_TTL",
        ),
        (
            "admin.settings.accounts.session_max_age",
            json!("87600h"),
            "KOWNIP_ACCOUNTS_SESSION_MAX_AGE",
        ),
        (
            "admin.settings.server.public_url",
            json!("https://elsewhere.example.com"),
            "KOWNIP_SERVER_PUBLIC_URL",
        ),
    ];
    for (name, value, key) in cases {
        let before = config_value(&env, key).await;
        let (status, body, _) = env
            .call_with(
                Some(&stale),
                Method::PATCH,
                "/api/v1/admin/config",
                Some(json!({ name: value })),
            )
            .await;
        assert_refused(status, &body);
        assert_eq!(config_value(&env, key).await, before, "{name} changed");
    }
}

/// Passkey-only sign-in needs a passkey of the caller's own under either
/// name of the setting.
#[tokio::test]
async fn passkey_only_under_the_dotted_name_needs_a_passkey() {
    let env = new_env().await;
    let (status, body, _) = env
        .call(
            Method::PATCH,
            "/api/v1/admin/config",
            Some(json!({"admin.settings.accounts.signin_methods": "passkey"})),
        )
        .await;
    assert_eq!(status, 400, "{body}");
    assert_eq!(body["error"]["code"], "invalid_value", "{body}");
    assert_eq!(
        config_value(&env, "KOWNIP_ACCOUNTS_SIGNIN_METHODS").await,
        "both"
    );
}

/// A password sign-in sent through a proxy at 127.0.0.1 that names
/// `forwarded_for` as the client.
async fn login_through_proxy(
    env: &Env,
    username: &str,
    password: &str,
    forwarded_for: &str,
) -> u16 {
    use tower::ServiceExt as _;
    let body = json!({"username": username, "password": password}).to_string();
    let mut request = http::Request::builder()
        .method(Method::POST)
        .uri("/api/v1/auth/login")
        .header(http::header::CONTENT_TYPE, "application/json")
        .header("x-forwarded-for", forwarded_for)
        .body(axum::body::Body::from(body))
        .expect("request");
    request
        .extensions_mut()
        .insert(axum::extract::connect_info::ConnectInfo(
            "127.0.0.1:34567"
                .parse::<std::net::SocketAddr>()
                .expect("addr"),
        ));
    let response = env.router().oneshot(request).await.expect("response");
    response.status().as_u16()
}

/// Trusting every address lets a client name a new address with each guess.
/// Changing the trusted proxies needs a recent sign-in, and the per-username
/// count still locks the account.
#[tokio::test]
async fn made_up_forwarded_addresses_still_lock_the_username() {
    let mut env = new_env().await;
    env.sign_in("dora", false).await;
    let everyone = Some(json!({"KOWNIP_SERVER_TRUSTED_PROXIES": "0.0.0.0/0"}));
    let stale = stale_admin(&env, "stale").await;
    let (status, body, _) = env
        .call_with(
            Some(&stale),
            Method::PATCH,
            "/api/v1/admin/config",
            everyone.clone(),
        )
        .await;
    assert_refused(status, &body);
    let (status, body, _) = env
        .call_with(
            Some(&stale),
            Method::PATCH,
            "/api/v1/admin/config",
            Some(json!({"admin.settings.server.trusted_proxies": "0.0.0.0/0"})),
        )
        .await;
    assert_refused(status, &body);
    let (status, body, _) = env
        .call(Method::PATCH, "/api/v1/admin/config", everyone)
        .await;
    assert_eq!(status, 200, "fresh session: {body}");

    let mut refused = None;
    for n in 0..40u32 {
        let address = format!("198.51.{}.{}", n / 200, n % 200 + 1);
        let status = login_through_proxy(&env, "dora", "not the password", &address).await;
        if status == 429 {
            refused = Some(n);
            break;
        }
        assert_eq!(status, 401, "guess {n}");
    }
    assert_eq!(refused, Some(30), "the username locks after 30 failures");
    assert_eq!(
        login_through_proxy(&env, "dora", PASSWORD, "203.0.113.77").await,
        429,
        "a new address does not help"
    );
}

/// Settings that hand out access or run code are guarded too.
#[tokio::test]
async fn settings_that_hand_out_access_need_a_recent_sign_in() {
    let env = new_env().await;
    let stale = stale_admin(&env, "stale").await;
    for (name, value) in [
        (
            "KOWNIP_EXPORT_STRM_BASE_URL",
            json!("https://elsewhere.example.com"),
        ),
        ("KOWNIP_EXPORT_STRM_KEY", json!("someone-elses-key")),
        ("KOWNIP_SERVER_WEB_DIR", json!("/tmp/elsewhere")),
        (
            "admin.settings.transcode.ffmpeg_path",
            json!("/tmp/not-ffmpeg"),
        ),
        ("KOWNIP_ACCOUNTS_COOKIE_SECURE", json!("false")),
        ("KOWNIP_SERVER_TLS_REDIRECT", json!(null)),
    ] {
        let (status, body, _) = env
            .call_with(
                Some(&stale),
                Method::PATCH,
                "/api/v1/admin/config",
                Some(json!({ name: value })),
            )
            .await;
        assert_eq!(status, 403, "{name}: {body}");
        assert_eq!(body["error"]["code"], "recent_sign_in_required", "{name}");
    }
}

/// Only a change that grants power or a way in is checked: kow's edit form
/// sends `is_admin` with every save, so an unchanged flag must pass.
#[tokio::test]
async fn other_changes_pass_on_an_old_session() {
    let mut env = new_env().await;
    env.sign_in("dora", false).await;
    env.sign_in("ada", true).await;
    let dora = env.user_id("dora").await;
    let ada = env.user_id("ada").await;
    let stale = stale_admin(&env, "stale").await;
    let patch = |id: &str, body: Value| {
        let path = format!("/api/v1/admin/users/{id}");
        let stale = stale.clone();
        let env = &env;
        async move {
            env.call_with(Some(&stale), Method::PATCH, &path, Some(body))
                .await
        }
    };

    let (status, body, _) = patch(&dora, json!({"display_name": "Dora"})).await;
    assert_eq!(status, 200, "a display name alone: {body}");
    let (status, body, _) = patch(&dora, json!({"display_name": "Dora", "is_admin": false})).await;
    assert_eq!(status, 200, "{body}");
    let (status, body, _) = patch(&ada, json!({"display_name": "Ada", "is_admin": true})).await;
    assert_eq!(status, 200, "an admin stays an admin: {body}");

    // Enabling a disabled admin again gives back admin power.
    let (status, body, _) = patch(&ada, json!({"disabled": true})).await;
    assert_eq!(status, 200, "{body}");
    let (status, body, _) = patch(&ada, json!({"disabled": false})).await;
    assert_refused(status, &body);
    assert!(env.app.users.by_id(&ada).await.expect("ada").disabled);
}

/// The guard reads a mark only the session lookup sets: a credential that is
/// not a session (an access key's secret here; an OpenID Connect access
/// token alike) is not a sign-in under `/api/` at all.
#[tokio::test]
async fn a_credential_that_is_not_a_session_is_refused() {
    let env = new_env().await;
    let admin = env.user_id("admin").await;
    let (status, key, _) = env
        .call(
            Method::POST,
            "/api/v1/admin/access-keys",
            Some(json!({"name": "Infuse", "user_id": admin})),
        )
        .await;
    assert_eq!(status, 201, "{key}");
    let secret = key["secret"].as_str().expect("secret");
    let (status, body, _) = env
        .call_with(
            Some(secret),
            Method::POST,
            "/api/v1/admin/users",
            Some(json!({"username": "eve", "password": PASSWORD})),
        )
        .await;
    assert_eq!(status, 401, "{body}");
}

/// Sign-in providers and their approvals hand out access (a provider set to
/// make accounts, an approval) or take it away (a delete, a refusal, an
/// admin unlink): each needs a recent sign-in, and a refused one writes
/// nothing. The check comes first, so unknown ids are enough here.
#[tokio::test]
async fn sign_in_provider_writes_need_a_recent_sign_in() {
    let env = new_env().await;
    let stale = stale_admin(&env, "stale").await;
    let provider = json!({
        "label": "Home ID",
        "issuer": "https://id.example.com",
        "client_id": "moss",
        "client_secret": "s3cret",
        "unknown_users": "create",
        "enabled": false,
    });
    for (method, path, body) in [
        (
            Method::POST,
            "/api/v1/admin/sign-in-providers",
            Some(provider.clone()),
        ),
        (
            Method::PUT,
            "/api/v1/admin/sign-in-providers/p1",
            Some(provider.clone()),
        ),
        (
            Method::DELETE,
            "/api/v1/admin/sign-in-providers/p1?dependents=remove",
            None,
        ),
        (
            Method::POST,
            "/api/v1/admin/sign-in-approvals/u1/approve",
            None,
        ),
        (Method::DELETE, "/api/v1/admin/sign-in-approvals/u1", None),
        (
            Method::DELETE,
            "/api/v1/admin/users/u1/sign-in-links/l1",
            None,
        ),
    ] {
        let (status, answer, _) = env
            .call_with(Some(&stale), method.clone(), path, body)
            .await;
        assert_eq!(status, 403, "{method} {path}: {answer}");
        assert_eq!(
            answer["error"]["code"], "recent_sign_in_required",
            "{method} {path}"
        );
    }
    let (status, list, _) = env
        .call_with(
            Some(&stale),
            Method::GET,
            "/api/v1/admin/sign-in-providers",
            None,
        )
        .await;
    assert_eq!(status, 200, "{list}");
    assert_eq!(list["items"], json!([]), "nothing was made");

    // A fresh session passes the check (and then meets the usual answers).
    reauthenticate(&env, &stale).await;
    let (status, answer, _) = env
        .call_with(
            Some(&stale),
            Method::POST,
            "/api/v1/admin/sign-in-approvals/u1/approve",
            None,
        )
        .await;
    assert_eq!(status, 404, "{answer}");
}
