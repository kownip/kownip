//! The OIDC client administration routes, over the whole app.

use http::Method;
use serde_json::{json, Value};

use super::app_tests::{new_env, Env};

const BASE: &str = "/api/v1/admin/oidc/clients";

fn body(name: &str) -> Value {
    json!({
        "name": name,
        "redirect_uris": ["https://app.example.com/cb"],
    })
}

async fn create(env: &Env, input: Value) -> Value {
    let (status, out, _) = env.call(Method::POST, BASE, Some(input)).await;
    assert_eq!(status, 201, "create: {out}");
    out
}

#[tokio::test]
async fn client_round_trip() {
    let env = new_env().await;
    let created = create(&env, body("Grafana")).await;
    let secret = created["secret"].as_str().expect("secret");
    assert_eq!(secret.len(), 43);
    let id = created["client"]["id"].as_str().expect("id").to_string();
    assert_eq!(created["client"]["name"], "Grafana");
    assert_eq!(created["client"]["is_public"], false);
    assert_eq!(created["client"]["access_token_ttl_s"], 3600);
    assert_eq!(created["client"]["role_ids"], json!([]));
    assert!(created["client"]["created_at"].is_string());

    let (status, got, _) = env.call(Method::GET, &format!("{BASE}/{id}"), None).await;
    assert_eq!(status, 200);
    assert_eq!(got, created["client"]);

    let (_, listed, _) = env.call(Method::GET, BASE, None).await;
    assert_eq!(listed["items"].as_array().map(Vec::len), Some(1));

    let (status, put, _) = env
        .call(
            Method::PUT,
            &format!("{BASE}/{id}"),
            Some(json!({
                "name": "Grafana 2",
                "redirect_uris": ["http://localhost:3000/cb"],
                "skip_consent": true,
                "access_token_ttl_s": 600
            })),
        )
        .await;
    assert_eq!(status, 200, "put: {put}");
    assert_eq!(put["name"], "Grafana 2");
    assert_eq!(put["skip_consent"], true);
    assert_eq!(put["access_token_ttl_s"], 600);

    let (status, _, _) = env
        .call(Method::DELETE, &format!("{BASE}/{id}"), None)
        .await;
    assert_eq!(status, 204);
    let (status, missing, _) = env.call(Method::GET, &format!("{BASE}/{id}"), None).await;
    assert_eq!(status, 404);
    assert_eq!(missing["error"]["details"]["resource"], "oidc_client");
    let (status, _, _) = env
        .call(Method::DELETE, &format!("{BASE}/{id}"), None)
        .await;
    assert_eq!(status, 404);
}

#[tokio::test]
async fn public_client_has_no_secret() {
    let env = new_env().await;
    let created = create(
        &env,
        json!({"name": "Phone", "is_public": true, "redirect_uris": ["com.example.app:/cb"]}),
    )
    .await;
    assert!(created["secret"].is_null());
    assert_eq!(created["client"]["require_pkce"], true);
}

#[tokio::test]
async fn admin_only_and_signed_in() {
    let mut env = new_env().await;
    let user = env.sign_in("alice", false).await;
    let (status, _, _) = env.call_with(Some(&user), Method::GET, BASE, None).await;
    assert_eq!(status, 403);
    let (status, _, _) = env
        .call_with(Some(&user), Method::POST, BASE, Some(body("x")))
        .await;
    assert_eq!(status, 403);
    let (status, _, _) = env.call_with(None, Method::GET, BASE, None).await;
    assert_eq!(status, 401);
}

#[tokio::test]
async fn invalid_input_names_the_field() {
    let env = new_env().await;
    let cases = [
        (
            json!({"name": "", "redirect_uris": ["https://a.example.com/"]}),
            "name",
        ),
        (json!({"name": "x", "redirect_uris": []}), "redirect_uris"),
        (
            json!({"name": "x", "redirect_uris": ["http://grafana.lan/cb"]}),
            "redirect_uris",
        ),
        (
            json!({"name": "x", "redirect_uris": ["https://a.example.com/"], "access_token_ttl_s": 1}),
            "access_token_ttl_s",
        ),
        (
            json!({"name": "x", "redirect_uris": ["https://a.example.com/"], "role_ids": ["ghost"]}),
            "role_ids",
        ),
    ];
    for (input, field) in cases {
        let (status, out, _) = env.call(Method::POST, BASE, Some(input)).await;
        assert_eq!(status, 400, "{field}: {out}");
        assert_eq!(out["error"]["code"], "invalid_client_field");
        assert_eq!(out["error"]["details"]["field"], field);
        assert!(out["error"]["message"].as_str().unwrap().len() > 3);
    }
    let (status, out, _) = env
        .call(
            Method::POST,
            BASE,
            Some(json!({"name": "x", "redirect_uris": ["https://a.example.com/"], "typo": 1})),
        )
        .await;
    assert_eq!(status, 400, "{out}");
    let (status, _, _) = env
        .call(Method::PUT, &format!("{BASE}/ghost"), Some(body("x")))
        .await;
    assert_eq!(status, 404);
}

#[tokio::test]
async fn secret_routes() {
    let env = new_env().await;
    let created = create(&env, body("app")).await;
    let id = created["client"]["id"].as_str().unwrap().to_string();
    let url = format!("{BASE}/{id}/secrets");

    let (status, added, _) = env.call(Method::POST, &url, None).await;
    assert_eq!(status, 201, "{added}");
    assert_eq!(added["secret"].as_str().map(str::len), Some(43));
    assert_eq!(added["prefix"].as_str().map(str::len), Some(4));
    assert!(added["last_used_at"].is_null());
    let secret_id = added["id"].as_str().unwrap().to_string();

    let (_, listed, _) = env.call(Method::GET, &url, None).await;
    let items = listed["items"].as_array().unwrap();
    assert_eq!(items.len(), 2);
    assert!(items.iter().all(|i| i.get("secret").is_none()));

    let (status, _, _) = env
        .call(Method::DELETE, &format!("{url}/{secret_id}"), None)
        .await;
    assert_eq!(status, 204);
    let (status, gone, _) = env
        .call(Method::DELETE, &format!("{url}/{secret_id}"), None)
        .await;
    assert_eq!(status, 404);
    assert_eq!(gone["error"]["details"]["resource"], "oidc_client_secret");

    for _ in 0..19 {
        let (status, _, _) = env.call(Method::POST, &url, None).await;
        assert_eq!(status, 201);
    }
    let (status, full, _) = env.call(Method::POST, &url, None).await;
    assert_eq!(status, 409);
    assert_eq!(full["error"]["code"], "too_many_secrets");

    let public = create(
        &env,
        json!({"name": "p", "is_public": true, "redirect_uris": ["https://a.example.com/"]}),
    )
    .await;
    let pid = public["client"]["id"].as_str().unwrap();
    let (status, out, _) = env
        .call(Method::POST, &format!("{BASE}/{pid}/secrets"), None)
        .await;
    assert_eq!(status, 409);
    assert_eq!(out["error"]["code"], "client_is_public");

    let (status, _, _) = env
        .call(Method::GET, &format!("{BASE}/ghost/secrets"), None)
        .await;
    assert_eq!(status, 404);
}

#[tokio::test]
async fn preview_shows_the_claims() {
    let mut env = new_env().await;
    env.sign_in("carol", false).await;
    let carol = env.user_id("carol").await;
    let role = env.new_role("family").await;
    let (status, _, _) = env
        .call(
            Method::PATCH,
            &format!("/api/v1/admin/users/{carol}"),
            Some(json!({"email": "Carol@Example.com", "email_verified": true})),
        )
        .await;
    assert_eq!(status, 200);
    let (status, _, _) = env
        .call(
            Method::PUT,
            &format!("/api/v1/admin/users/{carol}/roles"),
            Some(json!({"role_ids": [role]})),
        )
        .await;
    assert_eq!(status, 200);

    let open = create(&env, body("open")).await;
    let open_id = open["client"]["id"].as_str().unwrap();
    let (status, out, _) = env
        .call(
            Method::GET,
            &format!("{BASE}/{open_id}/preview/{carol}"),
            None,
        )
        .await;
    assert_eq!(status, 200, "{out}");
    assert_eq!(out["allowed"], true);
    assert_eq!(out["userinfo"]["sub"], carol);
    assert_eq!(out["userinfo"]["email"], "carol@example.com");
    assert_eq!(out["userinfo"]["email_verified"], true);
    assert_eq!(out["userinfo"]["groups"], json!(["family"]));
    assert_eq!(out["userinfo"]["preferred_username"], "carol");
    assert_eq!(out["id_token"]["aud"], open_id);
    assert!(out["id_token"]["iss"].is_null(), "no provider in this app");
    assert_eq!(out["id_token"]["email"], "carol@example.com");
    assert_eq!(out["access_token"]["client_id"], open_id);
    assert_eq!(out["access_token"]["sub"], carol);
    assert_eq!(out["access_token"]["scope"], "openid profile email groups");
    assert!(out["id_token"].get("exp").is_none());

    let mut restricted = body("restricted");
    restricted["role_ids"] = json!([role]);
    let restricted = create(&env, restricted).await;
    let rid = restricted["client"]["id"].as_str().unwrap();
    let (_, out, _) = env
        .call(Method::GET, &format!("{BASE}/{rid}/preview/{carol}"), None)
        .await;
    assert_eq!(out["allowed"], true);
    let admin = env.user_id("admin").await;
    let (_, out, _) = env
        .call(Method::GET, &format!("{BASE}/{rid}/preview/{admin}"), None)
        .await;
    assert_eq!(out["allowed"], false);
    assert!(out["userinfo"].get("email").is_none());

    let (status, out, _) = env
        .call(Method::GET, &format!("{BASE}/{rid}/preview/ghost"), None)
        .await;
    assert_eq!(status, 404);
    assert_eq!(out["error"]["details"]["resource"], "user");
    let (status, out, _) = env
        .call(Method::GET, &format!("{BASE}/ghost/preview/{carol}"), None)
        .await;
    assert_eq!(status, 404);
    assert_eq!(out["error"]["details"]["resource"], "oidc_client");
}
