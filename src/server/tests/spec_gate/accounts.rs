//! Accounts: sign-in, passwords, users, library access, access keys,
//! login codes and passkeys.

use serde_json::json;
use webauthn_authenticator_rs::softpasskey::SoftPasskey;
use webauthn_authenticator_rs::WebauthnAuthenticator;
use webauthn_rs::prelude::{
    CreationChallengeResponse, PublicKeyCredential, RequestChallengeResponse, Url, Uuid,
};

use super::world::World;
use super::{delete, get, patch, post, put, Gate, Report};
use moss_accounts::passkeys::testing::{soft, ORIGIN};

const PASSWORD: &str = "correct horse battery";

pub(super) async fn sign_in() -> Report {
    let w = World::build().await;
    let g = &w.g;
    g.env
        .app
        .users
        .create("carol", "Carol", PASSWORD, false)
        .await
        .expect("user");
    let login = |password: &str| {
        post("/api/v1/auth/login")
            .anon()
            .json(json!({"username": "carol", "password": password}))
    };
    let signed = g.send(login(PASSWORD), 200).await;
    let token = signed.s("token");
    g.send(login("wrong password"), 401).await;
    g.send(
        post("/api/v1/auth/login")
            .anon()
            .json(json!({"username": "carol"})),
        400,
    )
    .await;
    g.send(get("/api/v1/auth/me").token(&token), 200).await;
    g.send(
        post("/api/v1/auth/password")
            .token(&token)
            .json(json!({"current_password": PASSWORD, "new_password": "another long phrase"})),
        204,
    )
    .await;
    g.send(
        post("/api/v1/auth/password")
            .token(&token)
            .json(json!({"current_password": "nope", "new_password": "another long phrase"})),
        401,
    )
    .await;
    g.send(
        post("/api/v1/auth/password")
            .token(&token)
            .json(json!({"current_password": "another long phrase", "new_password": ""})),
        400,
    )
    .await;
    // A user without a passkey cannot drop the password.
    g.send(delete("/api/v1/auth/password").token(&token), 409)
        .await;
    g.send(post("/api/v1/auth/logout").token(&token), 204).await;
    g.send(post("/api/v1/auth/logout").anon(), 204).await;

    // The login limit: failed attempts end in 429.
    let mut limited = 0;
    for _ in 0..40 {
        let answer = g
            .env
            .call_with(
                None,
                http::Method::POST,
                "/api/v1/auth/login",
                Some(json!({"username": "carol", "password": "bad"})),
            )
            .await;
        if answer.0 == 429 {
            limited += 1;
            break;
        }
    }
    assert_eq!(limited, 1, "the login limit never answered 429");
    g.send(login("bad"), 429).await;
    w.g.report()
}

pub(super) async fn users_and_roles() -> Report {
    let w = World::build().await;
    let g = &w.g;
    let made = g
        .send(
            post("/api/v1/admin/users").json(json!({
                "username": "dave", "password": PASSWORD, "display_name": "Dave",
                "email": "dave@example.com", "is_admin": false, "permissions": ["request_advanced"]})),
            201,
        )
        .await;
    let dave = made.s("id");
    g.send(
        post("/api/v1/admin/users").json(json!({"username": "dave", "password": PASSWORD})),
        409,
    )
    .await;
    g.send(
        post("/api/v1/admin/users").json(json!({"username": "", "password": "x"})),
        400,
    )
    .await;
    g.send(get("/api/v1/admin/users").q("limit=1"), 200).await;
    g.send(get("/api/v1/admin/users").q("limit=0"), 400).await;
    g.send(get("/api/v1/admin/users/{id}").p("id", &dave), 200)
        .await;
    let db = g.env.app.db.clone();
    moss_playback::history::Store::new(db.clone())
        .save(&moss_playback::history::Row {
            session_id: "s-dave".into(),
            user_id: dave.clone(),
            owner_kind: "movie".into(),
            mode: "remux".into(),
            client_ip: "10.0.0.5".into(),
            client_name: "TV".into(),
            ..Default::default()
        })
        .await
        .expect("history row");
    moss_accounts::preferences::Store::new(db, None)
        .put(&dave, "appearance", r#"{"version":1}"#)
        .await
        .expect("preference");
    for (tail, route) in [
        ("addresses", "/api/v1/admin/users/{id}/addresses"),
        ("preferences", "/api/v1/admin/users/{id}/preferences"),
    ] {
        let answer = g.send(get(route).p("id", &dave), 200).await;
        assert!(answer.json["items"].is_array(), "{tail}: {}", answer.json);
        g.send(get(route).p("id", &dave).viewer(), 403).await;
        g.send(get(route).p("id", "nobody"), 404).await;
        g.send(get(route).p("id", &dave).anon(), 401).await;
    }
    g.send(
        patch("/api/v1/admin/users/{id}")
            .p("id", &dave)
            .json(json!({
            "display_name": "David", "email": null, "email_verified": false, "disabled": false,
            "is_admin": false, "permissions": [], "password": "a new long phrase"})),
        200,
    )
    .await;
    g.send(
        patch("/api/v1/admin/users/{id}")
            .p("id", &dave)
            .json(json!({"permissions": ["nope"]})),
        400,
    )
    .await;

    g.send(
        patch("/api/v1/admin/users/{id}")
            .p("id", g.env.user_id("admin").await)
            .json(json!({"is_admin": false})),
        409,
    )
    .await;
    // After the last-admin check: this second admin would let it pass.
    let stale = g.stale_admin("stale").await;
    let refused = g
        .send(
            post("/api/v1/admin/users")
                .token(&stale)
                .json(json!({"username": "erin", "password": PASSWORD})),
            403,
        )
        .await;
    assert_eq!(refused.json["error"]["code"], "recent_sign_in_required");
    let refused = g
        .send(
            patch("/api/v1/admin/users/{id}")
                .p("id", &dave)
                .token(&stale)
                .json(json!({"is_admin": true})),
            403,
        )
        .await;
    assert_eq!(refused.json["error"]["code"], "recent_sign_in_required");
    let refused = g
        .send(
            patch("/api/v1/admin/users/{id}")
                .p("id", &dave)
                .token(&stale)
                .json(json!({"password": "a stolen long phrase"})),
            403,
        )
        .await;
    assert_eq!(refused.json["error"]["code"], "recent_sign_in_required");
    let refused = g
        .send(
            patch("/api/v1/admin/users/{id}")
                .p("id", &dave)
                .token(&stale)
                .json(json!({"email": "stolen@example.com", "email_verified": true})),
            403,
        )
        .await;
    assert_eq!(refused.json["error"]["code"], "recent_sign_in_required");
    let refused = g
        .send(
            post("/api/v1/admin/users/{id}/login-codes")
                .p("id", &dave)
                .token(&stale),
            403,
        )
        .await;
    assert_eq!(refused.json["error"]["code"], "recent_sign_in_required");
    g.send(
        put("/api/v1/admin/libraries/{id}/access")
            .p("id", &w.films)
            .json(json!({"user_ids": [dave]})),
        200,
    )
    .await;
    g.send(
        put("/api/v1/admin/libraries/{id}/access")
            .p("id", &w.films)
            .json(json!({"user_ids": ["ghost"]})),
        404,
    )
    .await;
    g.send(
        get("/api/v1/admin/libraries/{id}/access").p("id", &w.films),
        200,
    )
    .await;
    g.send(
        put("/api/v1/admin/users/{id}/libraries")
            .p("id", &dave)
            .json(json!({"library_ids": [&w.films]})),
        200,
    )
    .await;
    g.send(
        get("/api/v1/admin/users/{id}/libraries").p("id", &dave),
        200,
    )
    .await;
    g.send(get("/api/v1/admin/users/{id}").p("id", &dave), 200)
        .await;
    let app = json!({"name": "Grafana", "redirect_uris": ["https://app.example.com/cb"]});
    let app = g
        .send(post("/api/v1/admin/oidc/clients").json(app), 201)
        .await;
    let app = app.json["client"]["id"].as_str().expect("id").to_string();
    g.send(delete("/api/v1/admin/oidc/clients/{id}").p("id", app), 204)
        .await;
    g.send(
        put("/api/v1/admin/libraries/{id}/access")
            .p("id", &w.films)
            .json(json!({"user_ids": []})),
        200,
    )
    .await;

    g.send(
        post("/api/v1/admin/users/{id}/login-codes").p("id", &dave),
        201,
    )
    .await;
    // Cancels the first code.
    let code = g
        .send(
            post("/api/v1/admin/users/{id}/login-codes")
                .p("id", &dave)
                .json(json!({"ttl_minutes": 30})),
            201,
        )
        .await;
    g.send(
        post("/api/v1/admin/users/{id}/login-codes")
            .p("id", &dave)
            .json(json!({"ttl_minutes": 0})),
        400,
    )
    .await;
    g.send(
        post("/api/v1/auth/login-code")
            .anon()
            .json(json!({"code": code.s("code")})),
        200,
    )
    .await;
    g.send(
        post("/api/v1/auth/login-code")
            .anon()
            .json(json!({"code": "wrong-code"})),
        401,
    )
    .await;
    g.send(post("/api/v1/auth/login-code").anon().json(json!({})), 400)
        .await;

    w.g.report()
}

/// Without an https public address there are no passkeys.
pub(super) async fn passkeys_off() -> Report {
    let g = Gate::new().await;
    g.send(post("/api/v1/auth/passkey/start").anon(), 409).await;
    let signed = json!({"ceremony_id": "c", "credential": {"id": "AAAA", "rawId": "AAAA",
        "type": "public-key", "response": {"authenticatorData": "AAAA", "clientDataJSON": "AAAA",
        "signature": "AAAA"}}});
    g.send(post("/api/v1/auth/passkey/finish").anon().json(signed), 409)
        .await;
    g.send(post("/api/v1/auth/passkeys/register/start"), 409)
        .await;
    let made = json!({"ceremony_id": "c", "name": "Key", "credential": {"id": "AAAA", "rawId": "AAAA",
        "type": "public-key", "response": {"attestationObject": "AAAA", "clientDataJSON": "AAAA"}}});
    g.send(
        post("/api/v1/auth/passkeys/register/finish").json(made),
        409,
    )
    .await;
    g.send(
        post("/api/v1/auth/reauthenticate").json(signed_reauth()),
        409,
    )
    .await;
    g.report()
}

/// A passkey answer to a ceremony that does not exist.
fn signed_reauth() -> serde_json::Value {
    json!({"ceremony_id": "c", "credential": {"id": "AAAA", "rawId": "AAAA",
        "type": "public-key", "response": {"authenticatorData": "AAAA", "clientDataJSON": "AAAA",
        "signature": "AAAA"}}})
}

/// The first administrator of a server without users.
pub(super) async fn first_setup() -> Report {
    let g = Gate::new().await;
    let db = &g.env.app.db;
    db.query("DELETE FROM users")
        .execute(db)
        .await
        .expect("no users");
    g.send(get("/api/v1/auth/setup").anon(), 200).await;
    let setup = post("/api/v1/auth/setup").anon();
    g.send(
        setup
            .clone()
            .json(json!({"username": "", "display_name": "", "password": ""})),
        400,
    )
    .await;
    let admin =
        json!({"username": "first", "display_name": "First", "password": "a long enough password"});
    g.send(setup.clone().json(admin.clone()), 200).await;
    g.send(setup.json(admin), 409).await;
    g.report()
}

/// The creation options as the software authenticator can use them: it cannot
/// store a resident key, so the requirement is dropped here.
fn for_soft_passkey(options: serde_json::Value) -> CreationChallengeResponse {
    let mut options: CreationChallengeResponse = serde_json::from_value(options).expect("options");
    if let Some(selection) = options.public_key.authenticator_selection.as_mut() {
        selection.resident_key = None;
        selection.require_resident_key = false;
    }
    options
}

async fn register(g: &Gate, token: &str, auth: &mut SoftPasskey, name: &str) -> (String, String) {
    let start = g
        .send(
            post("/api/v1/auth/passkeys/register/start").token(token),
            200,
        )
        .await;
    let options = for_soft_passkey(start.json["options"].clone());
    let reg = auth
        .do_registration(Url::parse(ORIGIN).expect("origin"), options)
        .expect("authenticator");
    let credential = serde_json::to_value(&reg).expect("credential");
    let finish = g
        .send(
            post("/api/v1/auth/passkeys/register/finish")
                .token(token)
                .json(json!({
                "ceremony_id": start.json["ceremony_id"], "name": name, "credential": credential})),
            201,
        )
        .await;
    (
        finish.s("id"),
        credential["id"].as_str().expect("id").to_string(),
    )
}

pub(super) async fn passkeys() -> Report {
    let w = World::build_with(|cfg| cfg.public_url = ORIGIN.to_string()).await;
    let g = &w.g;
    let user = g
        .env
        .app
        .users
        .create("erin", "Erin", PASSWORD, false)
        .await
        .expect("user");
    let session = g
        .env
        .app
        .users
        .create_session(&user.id, moss_platform::timestamp::HOUR)
        .await
        .expect("session");
    let token = session.token;
    let mut auth = soft();
    let (id, cred_id) = register(g, &token, &mut auth, "Laptop").await;
    g.send(post("/api/v1/auth/passkeys/register/start").anon(), 401)
        .await;
    g.send(
        post("/api/v1/auth/passkeys/register/finish")
            .token(&token)
            .json(json!({"ceremony_id": "nope", "name": "x", "credential": {}})),
        400,
    )
    .await;
    let list = g.send(get("/api/v1/me/passkeys").token(&token), 200).await;
    assert_eq!(list.json["items"].as_array().map(Vec::len), Some(1));
    g.send(
        patch("/api/v1/me/passkeys/{id}")
            .token(&token)
            .p("id", &id)
            .json(json!({"name": "Desk"})),
        200,
    )
    .await;
    g.send(
        patch("/api/v1/me/passkeys/{id}")
            .token(&token)
            .p("id", &id)
            .json(json!({"name": ""})),
        400,
    )
    .await;

    // A session whose sign-in is old must confirm before it adds a passkey.
    let stale = g
        .env
        .app
        .users
        .create_session(&user.id, moss_platform::timestamp::HOUR)
        .await
        .expect("session");
    let db = &g.env.app.db;
    db.query("UPDATE auth_sessions SET signed_in_at = 0 WHERE id = ?")
        .bind(stale.session.id.clone())
        .execute(db)
        .await
        .expect("old sign-in");
    let stale = stale.token;
    g.send(
        post("/api/v1/auth/passkeys/register/start").token(&stale),
        403,
    )
    .await;
    g.send(
        post("/api/v1/auth/passkeys/register/finish")
            .token(&stale)
            .json(json!({"ceremony_id": "nope", "name": "x", "credential": {}})),
        403,
    )
    .await;
    let reauth = post("/api/v1/auth/reauthenticate").token(&stale);
    g.send(reauth.clone().json(json!({})), 400).await;
    g.send(
        reauth.clone().json(json!({"password": "not the password"})),
        401,
    )
    .await;
    g.send(reauth.clone().json(json!({"password": PASSWORD})), 204)
        .await;
    g.send(
        post("/api/v1/auth/passkeys/register/start").token(&stale),
        200,
    )
    .await;

    // Sign in with the passkey.
    let start = g.send(post("/api/v1/auth/passkey/start").anon(), 200).await;
    let mut options = start.json["options"].clone();
    options["publicKey"]["allowCredentials"] = json!([{ "type": "public-key", "id": cred_id }]);
    let request: RequestChallengeResponse = serde_json::from_value(options).expect("options");
    let mut credential: PublicKeyCredential = auth
        .do_authentication(Url::parse(ORIGIN).expect("origin"), request)
        .expect("authenticator");
    let row = g
        .env
        .app
        .db
        .query("SELECT handle FROM passkey_users WHERE user_id = ?")
        .bind(user.id.clone())
        .fetch_one(&g.env.app.db)
        .await
        .expect("handle row");
    let handle = Uuid::parse_str(&row.get::<String>("handle").expect("handle")).expect("uuid");
    credential.response.user_handle = Some(handle.as_bytes().to_vec());
    let signed = g
        .send(
            post("/api/v1/auth/passkey/finish").anon().json(json!({
                "ceremony_id": start.json["ceremony_id"],
                "credential": serde_json::to_value(&credential).expect("credential")})),
            200,
        )
        .await;
    assert!(!signed.s("token").is_empty());
    let start = g.send(post("/api/v1/auth/passkey/start").anon(), 200).await;
    g.send(
        post("/api/v1/auth/passkey/finish").anon().json(json!({
            "ceremony_id": start.json["ceremony_id"],
            "credential": {"id": "AAAA", "rawId": "AAAA", "type": "public-key"}})),
        401,
    )
    .await;

    // The administrator reads and removes the user's passkeys; the user may drop the password.
    g.send(
        get("/api/v1/admin/users/{id}/passkeys").p("id", &user.id),
        200,
    )
    .await;
    g.send(delete("/api/v1/auth/password").token(&token), 204)
        .await;
    let (second, _) = register(g, &token, &mut soft(), "Phone").await;
    g.send(
        delete("/api/v1/me/passkeys/{id}")
            .token(&token)
            .p("id", &second),
        204,
    )
    .await;
    g.send(
        delete("/api/v1/me/passkeys/{id}")
            .token(&token)
            .p("id", &id),
        409,
    )
    .await;
    // As an administrator she still cannot remove her own last way in.
    g.env
        .app
        .users
        .set_admin(&user.id, true)
        .await
        .expect("admin");
    g.send(
        delete("/api/v1/admin/users/{id}/passkeys/{passkey_id}")
            .token(&token)
            .p("id", &user.id)
            .p("passkey_id", &id),
        409,
    )
    .await;
    g.send(
        delete("/api/v1/admin/users/{id}/passkeys/{passkey_id}")
            .p("id", &user.id)
            .p("passkey_id", &id),
        204,
    )
    .await;
    let methods = moss_platform::config::SigninMethods::Passkey;
    g.env.app.signin.set_methods(methods);
    let password = json!({"username": "erin", "password": PASSWORD});
    g.send(post("/api/v1/auth/login").anon().json(password), 403)
        .await;
    g.send(
        post("/api/v1/auth/reauthenticate")
            .token(&token)
            .json(json!({"password": PASSWORD})),
        403,
    )
    .await;
    w.g.report()
}
