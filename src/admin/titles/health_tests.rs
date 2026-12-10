//! The admin health-check route and the health in the files listing, over
//! the Usenet health fixture of moss-acquisition.

use std::sync::Arc;

use axum::body::Body;
use http::{Method, Request, StatusCode};
use http_body_util::BodyExt as _;
use serde_json::Value;
use tower::ServiceExt as _;

use moss_acquisition::testing::usenet_health::{env, now, Env, Setup};
use moss_catalog::{VideoFile, OWNER_MOVIE};
use moss_platform::api;
use moss_platform::identity::{with_user, User};
use moss_platform::timestamp::Timestamp;

async fn call(app: &axum::Router, method: Method, uri: &str, admin: bool) -> (StatusCode, Value) {
    let mut request = Request::builder()
        .method(method)
        .uri(uri)
        .body(Body::empty())
        .unwrap();
    with_user(
        request.extensions_mut(),
        User {
            id: "u1".into(),
            username: "u".into(),
            display_name: "U".into(),
            is_admin: admin,
        },
    );
    let response = app.clone().oneshot(request).await.unwrap();
    let status = response.status();
    let bytes = response.into_body().collect().await.unwrap().to_bytes();
    let value = if bytes.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&bytes).unwrap()
    };
    (status, value)
}

fn router(e: &Env) -> axum::Router {
    let mut mux = api::Mux::new();
    super::Handler::new(super::store::Store::new(e.db.db().clone()))
        .with_catalog(Arc::clone(&e.catalog))
        .with_health(Arc::clone(&e.health))
        .routes(&mut mux);
    mux.router()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_health_check_route_checks_now_and_obeys_the_two_miss_rule() {
    let e = env(Setup {
        missing: &[5],
        ..Setup::new("ra")
    })
    .await;
    let app = router(&e);
    let uri = format!("/api/v1/admin/files/{}/health-check", e.file_id);

    let (status, _) = call(&app, Method::POST, &uri, false).await;
    assert_eq!(status, StatusCode::FORBIDDEN);

    // No row yet: the route seeds, then checks. One miss: suspect only.
    let (status, body) = call(&app, Method::POST, &uri, true).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["file_id"], e.file_id.as_str());
    assert_eq!(body["health"]["state"], "suspect");
    assert_eq!(body["health"]["missing_count"], 1);
    assert!(body["health"]["last_check_at"].is_string(), "{body}");
    assert!(!e.removed().await);
    assert!(e.blocked().await.is_empty());

    // The second miss acts: the file is gone, health null.
    let (status, body) = call(&app, Method::POST, &uri, true).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["health"], Value::Null);
    assert!(e.removed().await);

    let (status, body) = call(
        &app,
        Method::POST,
        "/api/v1/admin/files/nope/health-check",
        true,
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_files_listing_shows_health_and_null_for_other_files() {
    let e = env(Setup {
        verify: Some("full"),
        ..Setup::new("rf")
    })
    .await;
    std::fs::write(e.root.path().join("plain.mkv"), b"x").unwrap();
    let mut plain = VideoFile {
        owner_kind: OWNER_MOVIE.into(),
        owner_id: e.movie.id.clone(),
        library_id: e.library.id.clone(),
        rel_path: "plain.mkv".into(),
        size: 1,
        mtime: Timestamp(1_000),
        version: "v1".into(),
        ..VideoFile::default()
    };
    e.catalog
        .save_video_file(&mut plain, &mut [])
        .await
        .unwrap();
    e.health.seed(now()).await.unwrap();

    let app = router(&e);
    let (status, body) = call(
        &app,
        Method::GET,
        &format!("/api/v1/admin/movies/{}/files", e.movie.id),
        true,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let items = body["items"].as_array().unwrap();
    let by_id = |id: &str| items.iter().find(|f| f["id"] == id).unwrap().clone();
    let stream_file = by_id(&e.file_id);
    assert_eq!(stream_file["health"]["state"], "healthy");
    assert_eq!(stream_file["health"]["missing_count"], 0);
    assert!(stream_file["health"]["next_check_at"].is_string());
    assert!(stream_file["health"]["last_check_at"].is_string());
    assert_eq!(by_id(&plain.id)["health"], Value::Null);
}
