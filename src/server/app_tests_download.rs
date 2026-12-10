//! `POST /api/v1/files/{id}/download` through the whole app: sign-in, library
//! access, and the issued link served by the `/video/` mount.

use axum::body::Body;
use http::{Method, Request};
use http_body_util::BodyExt as _;
use serde_json::json;
use tower::ServiceExt as _;

use moss_platform::timestamp::Timestamp;

use super::app_tests::{new_env, str_at, Env};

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

/// GETs `url` with no credentials and returns the status, a header and the body.
async fn fetch(env: &Env, url: &str) -> (u16, String, Vec<u8>) {
    let request = Request::builder()
        .uri(url)
        .body(Body::empty())
        .expect("request");
    let response = env.router().oneshot(request).await.expect("response");
    let status = response.status().as_u16();
    let disposition = response
        .headers()
        .get("content-disposition")
        .and_then(|v| v.to_str().ok())
        .unwrap_or_default()
        .to_string();
    let body = response
        .into_body()
        .collect()
        .await
        .expect("body")
        .to_bytes()
        .to_vec();
    (status, disposition, body)
}

#[tokio::test]
async fn a_viewer_downloads_a_file_they_can_see() {
    let mut env = new_env().await;
    let (library, file) = library_with_file(&env, "Heat (1995).mkv", b"the movie").await;
    let path = format!("/api/v1/files/{file}/download");

    let (status, body, _) = env.call(Method::POST, &path, None).await;
    assert_eq!(status, 200, "{body}");
    assert_eq!(str_at(&body, &["file_name"]), "Heat (1995).mkv");
    assert_eq!(body["size"], json!(9));
    let url = str_at(&body, &["url"]).to_string();
    assert!(
        url.starts_with("/video/") && url.contains(&format!("/download/{file}/")),
        "{url}"
    );
    let (status, disposition, bytes) = fetch(&env, &url).await;
    assert_eq!(status, 200);
    assert_eq!(bytes, b"the movie");
    assert!(disposition.starts_with("attachment;"), "{disposition}");

    // Unauthenticated.
    let (status, _, _) = env.call_with(None, Method::POST, &path, None).await;
    assert_eq!(status, 401);

    // A user without access to the library sees a 404, as for an unknown file.
    let carol = env.sign_in("carol", false).await;
    let (status, body, _) = env.call_with(Some(&carol), Method::POST, &path, None).await;
    assert_eq!(status, 404, "{body}");
    let (unknown, unknown_body, _) = env
        .call_with(
            Some(&carol),
            Method::POST,
            "/api/v1/files/ghost/download",
            None,
        )
        .await;
    assert_eq!(unknown, 404);
    assert_eq!(body["code"], unknown_body["code"]);

    // A grant makes it visible.
    let carol_id = env.user_id("carol").await;
    let (status, _, _) = env
        .call(
            Method::PUT,
            &format!("/api/v1/admin/libraries/{library}/access"),
            Some(json!({"role_ids": [], "user_ids": [carol_id]})),
        )
        .await;
    assert_eq!(status, 200);
    let (status, body, _) = env.call_with(Some(&carol), Method::POST, &path, None).await;
    assert_eq!(status, 200, "{body}");
}

#[tokio::test]
async fn a_file_missing_from_disk_is_404() {
    let env = new_env().await;
    let (library, file) = library_with_file(&env, "heat.mkv", b"x").await;
    let root = env
        .app
        .store
        .get_library(&library)
        .await
        .expect("library")
        .root_path;
    std::fs::remove_file(std::path::Path::new(&root).join("heat.mkv")).expect("remove");
    let (status, _, _) = env
        .call(
            Method::POST,
            &format!("/api/v1/files/{file}/download"),
            None,
        )
        .await;
    assert_eq!(status, 404);
}
