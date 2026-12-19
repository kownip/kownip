use super::*;

use axum::body::Body;
use axum::extract::Request;
use http_body_util::BodyExt as _;
use moss_jobs::services::{ListenerStatus, MountState, MountStatus};
use moss_platform::timestamp::Timestamp;
use serde_json::{json, Value};
use tower::ServiceExt as _;

fn router(services: Arc<Services>) -> axum::routing::Router {
    let mut mux = api::Mux::new();
    Handler::new(services).routes(&mut mux);
    moss_catalog::testing::with_users(mux.router())
}

/// The status and body of `GET /api/v1/admin/services`; `user` is the
/// signed-in user, `None` for nobody, and `admin` whether they are one.
async fn get(router: &axum::routing::Router, user: Option<(&str, bool)>) -> (StatusCode, Value) {
    let mut builder = Request::builder().uri("/api/v1/admin/services");
    if let Some((name, admin)) = user {
        builder = builder.header("X-User", name);
        if admin {
            builder = builder.header("X-Admin", "1");
        }
    }
    let response = router
        .clone()
        .oneshot(builder.body(Body::empty()).expect("request"))
        .await
        .expect("response");
    let status = response.status();
    let bytes = response
        .into_body()
        .collect()
        .await
        .expect("body")
        .to_bytes();
    (
        status,
        serde_json::from_slice(&bytes).unwrap_or(Value::Null),
    )
}

fn mount() -> MountStatus {
    MountStatus {
        state: MountState::Mounted,
        path: Some("/mnt/kownip".to_string()),
        since: Timestamp(1_000),
        error: None,
        note: None,
        last_error: None,
        last_error_at: None,
    }
}

#[tokio::test]
async fn an_admin_reads_the_state_of_each_service() {
    let services = Arc::new(Services::new());
    services.set_nfs(ListenerStatus {
        listening: true,
        port: 11111,
        error: None,
    });
    services.set_mount(mount());
    services.set_jellyfin(ListenerStatus {
        listening: false,
        port: 8096,
        error: Some("cannot listen on 127.0.0.1:8096".to_string()),
    });
    let (status, body) = get(&router(services), Some(("root", true))).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        body["nfs"],
        json!({"listening": true, "port": 11111, "error": null})
    );
    assert_eq!(body["mount"]["state"], json!("mounted"));
    assert_eq!(body["mount"]["path"], json!("/mnt/kownip"));
    assert_eq!(body["jellyfin"]["port"], json!(8096));
    assert_eq!(
        body["jellyfin"]["error"],
        json!("cannot listen on 127.0.0.1:8096")
    );
}

#[tokio::test]
async fn a_service_that_has_not_reported_is_left_out() {
    let (status, body) = get(&router(Arc::new(Services::new())), Some(("root", true))).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body, json!({}));
}

/// Exactly who may read the schedules may read the services: admins.
#[tokio::test]
async fn only_an_admin_may_read_it() {
    let router = router(Arc::new(Services::new()));
    let (status, _) = get(&router, Some(("someone", false))).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let (status, _) = get(&router, None).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
}
