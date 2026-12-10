//! Access keys and the `/x/` per-file URLs through the whole app: admin-only
//! key routes, the secret shown once, library visibility per request, and
//! revocation; the `/dav/` share and its live on/off setting.

use axum::body::Body;
use http::{Method, Request};
use http_body_util::BodyExt as _;
use serde_json::json;
use tower::ServiceExt as _;

use moss_files::core::keys;
use moss_platform::secrets::Secret;
use moss_platform::timestamp::Timestamp;

use super::app_tests::{new_env, str_at, Env};

const KEYS: &str = "/api/v1/admin/access-keys";

/// A movie library with one file on disk; returns the library and file ids.
pub(super) async fn library_with_file(env: &Env, rel: &str, bytes: &[u8]) -> (String, String) {
    let library_id = env.create_library("Films", moss_catalog::KIND_MOVIES).await;
    let library = env
        .app
        .store
        .get_library(&library_id)
        .await
        .expect("library");
    std::fs::write(std::path::Path::new(&library.root_path).join(rel), bytes).expect("write");
    let mut movie = moss_catalog::Movie {
        library_id: library_id.clone(),
        title: "Heat".to_string(),
        sort_title: "heat".to_string(),
        ..moss_catalog::Movie::default()
    };
    env.app.store.create_movie(&mut movie).await.expect("movie");
    let mut file = moss_catalog::VideoFile {
        owner_kind: moss_catalog::OWNER_MOVIE.to_string(),
        owner_id: movie.id.clone(),
        library_id: library_id.clone(),
        rel_path: rel.to_string(),
        size: bytes.len() as i64,
        mtime: Timestamp(1_000),
        version: "v1".to_string(),
        ..moss_catalog::VideoFile::default()
    };
    env.app
        .store
        .save_video_file(&mut file, &mut [])
        .await
        .expect("file");
    (library_id, file.id)
}

/// GETs `url` with no credentials; returns the status and the body.
async fn fetch(env: &Env, url: &str) -> (u16, Vec<u8>) {
    let request = Request::builder()
        .uri(url)
        .body(Body::empty())
        .expect("request");
    let response = env.router().oneshot(request).await.expect("response");
    let status = response.status().as_u16();
    let body = response
        .into_body()
        .collect()
        .await
        .expect("body")
        .to_bytes()
        .to_vec();
    (status, body)
}

#[tokio::test]
async fn only_admins_manage_keys() {
    let mut env = new_env().await;
    let carol = env.sign_in("carol", false).await;
    let carol_id = env.user_id("carol").await;
    let body = json!({"name": "Jellyfin", "user_id": carol_id});
    for (method, path, body) in [
        (Method::GET, KEYS.to_string(), None),
        (Method::POST, KEYS.to_string(), Some(body.clone())),
        (Method::DELETE, format!("{KEYS}/some-key"), None),
    ] {
        let (status, _, _) = env
            .call_with(Some(&carol), method.clone(), &path, body.clone())
            .await;
        assert_eq!(status, 403, "{method} {path}");
        let (status, _, _) = env.call_with(None, method.clone(), &path, body).await;
        assert_eq!(status, 401, "{method} {path}");
    }
}

#[tokio::test]
async fn a_key_reads_what_its_user_may_see_until_it_is_revoked() {
    let mut env = new_env().await;
    let (library, file) = library_with_file(&env, "Heat (1995).mkv", b"the movie").await;
    env.sign_in("carol", false).await;
    let carol_id = env.user_id("carol").await;

    let (status, created, _) = env
        .call(
            Method::POST,
            KEYS,
            Some(json!({"name": "  Jellyfin  ", "user_id": carol_id})),
        )
        .await;
    assert_eq!(status, 201, "{created}");
    assert_eq!(str_at(&created, &["name"]), "Jellyfin");
    assert_eq!(str_at(&created, &["username"]), "carol");
    assert!(created["last_used_at"].is_null());
    assert!(created["revoked_at"].is_null());
    let id = str_at(&created, &["id"]).to_string();
    let secret = str_at(&created, &["secret"]).to_string();
    assert!(secret.starts_with("ksk_"), "{secret}");

    let (status, list, _) = env.call(Method::GET, KEYS, None).await;
    assert_eq!(status, 200, "{list}");
    assert_eq!(list["items"].as_array().map(Vec::len), Some(1));
    assert_eq!(list["items"][0]["id"].as_str(), Some(id.as_str()));
    assert!(list["items"][0].get("secret").is_none(), "{list}");
    assert!(!list.to_string().contains(&secret));

    let mac = keys::mac(&keys::MacKey::of(&Secret::new(secret.clone())), &file);
    let url = format!("/x/{id}/{mac}/{file}/Heat%20(1995).mkv");
    // carol may not see the library yet.
    assert_eq!(fetch(&env, &url).await.0, 404);
    let (status, _, _) = env
        .call(
            Method::PUT,
            &format!("/api/v1/admin/libraries/{library}/access"),
            Some(json!({"role_ids": [], "user_ids": [carol_id]})),
        )
        .await;
    assert_eq!(status, 200);
    assert_eq!(fetch(&env, &url).await, (200, b"the movie".to_vec()));
    let (_, list, _) = env.call(Method::GET, KEYS, None).await;
    assert!(list["items"][0]["last_used_at"].is_string(), "{list}");

    // The mac reaches no log.
    let logs = env.logs.captured();
    assert!(!logs.contains(&mac), "logged the mac:\n{logs}");
    assert!(!logs.contains(&secret), "logged the secret:\n{logs}");

    let (status, _, _) = env
        .call(Method::DELETE, &format!("{KEYS}/{id}"), None)
        .await;
    assert_eq!(status, 204);
    assert_eq!(fetch(&env, &url).await.0, 401);
    let (_, list, _) = env.call(Method::GET, KEYS, None).await;
    assert!(list["items"][0]["revoked_at"].is_string(), "kept: {list}");
    let (status, body, _) = env
        .call(Method::DELETE, &format!("{KEYS}/no-such-key"), None)
        .await;
    assert_eq!(status, 404, "{body}");
}

#[tokio::test]
async fn a_bad_key_request_is_400() {
    let mut env = new_env().await;
    env.sign_in("carol", false).await;
    let carol_id = env.user_id("carol").await;
    let long = "x".repeat(201);
    for (body, code) in [
        (json!({"name": " ", "user_id": carol_id}), "invalid_name"),
        (json!({"name": long, "user_id": carol_id}), "invalid_name"),
        (
            json!({"name": "a", "user_id": "no-such-user"}),
            "invalid_user",
        ),
        (
            json!({"name": "a", "user_id": carol_id, "extra": 1}),
            "invalid_json",
        ),
    ] {
        let (status, answer, _) = env.call(Method::POST, KEYS, Some(body.clone())).await;
        assert_eq!(status, 400, "{body} -> {answer}");
        assert_eq!(
            str_at(&answer, &["error", "code"]),
            code,
            "{body} -> {answer}"
        );
    }
}

/// Sends `method uri` with Basic auth `infuse:<secret>` and `Depth: 1`;
/// returns the status and the body.
async fn dav(env: &Env, method: &str, uri: &str, secret: &str) -> (u16, String) {
    use base64::Engine as _;
    let auth = base64::engine::general_purpose::STANDARD.encode(format!("infuse:{secret}"));
    let request = Request::builder()
        .method(Method::from_bytes(method.as_bytes()).expect("method"))
        .uri(uri)
        .header(http::header::AUTHORIZATION, format!("Basic {auth}"))
        .header("depth", "1")
        .body(Body::empty())
        .expect("request");
    let response = env.router().oneshot(request).await.expect("response");
    let status = response.status().as_u16();
    let body = response
        .into_body()
        .collect()
        .await
        .expect("body")
        .to_bytes()
        .to_vec();
    (status, String::from_utf8_lossy(&body).into_owned())
}

#[tokio::test]
async fn the_webdav_share_follows_its_setting_live() {
    let env = new_env().await;
    library_with_file(&env, "Heat (1995).mkv", b"the movie").await;
    let admin_id = env.user_id("admin").await;
    let (status, created, _) = env
        .call(
            Method::POST,
            KEYS,
            Some(json!({"name": "Infuse", "user_id": admin_id})),
        )
        .await;
    assert_eq!(status, 201, "{created}");
    let secret = str_at(&created, &["secret"]).to_string();

    // Off by default: the route does not exist, even with a good key.
    assert_eq!(dav(&env, "PROPFIND", "/dav/library/", &secret).await.0, 404);
    let (_, cfg, _) = env.call(Method::GET, "/api/v1/admin/config", None).await;
    let listed = cfg["items"].as_array().is_some_and(|items| {
        items.iter().any(|item| {
            item["name"] == json!("admin.settings.export.webdav.enabled")
                && item["value"] == json!("false")
                && item["page"] == json!("export")
        })
    });
    assert!(listed, "{cfg}");

    for (value, want) in [("true", 207), ("false", 404), ("true", 207)] {
        let (status, body, _) = env
            .call(
                Method::PATCH,
                "/api/v1/admin/config",
                Some(json!({"KOWNIP_EXPORT_WEBDAV_ENABLED": value})),
            )
            .await;
        assert_eq!(status, 200, "set {value}: {body}");
        let (status, body) = dav(&env, "PROPFIND", "/dav/library/Films/", &secret).await;
        assert_eq!(status, want, "{value}: {body}");
        if want == 207 {
            assert!(
                body.contains("<D:href>/dav/library/Films/Heat%20%281995%29.mkv</D:href>"),
                "{body}"
            );
        }
    }
    let (status, body) = dav(&env, "GET", "/dav/library/Films/Heat%20(1995).mkv", &secret).await;
    assert_eq!((status, body.as_str()), (200, "the movie"));
    assert_eq!(
        dav(&env, "PROPFIND", "/dav/library/", "ksk_wrong").await.0,
        401
    );

    let logs = env.logs.captured();
    assert!(!logs.contains(&secret), "logged the secret:\n{logs}");
}
