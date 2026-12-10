//! Tests of the jobs API starters over the feature crates' starters.

use std::sync::Arc;

use moss_platform::db::dbtest;
use moss_platform::tasks::{self, Scheduler};

use super::Reindex;

/// The search index's rebuild route (admin's jobs API, with search's starter
/// through [`Reindex`]) answers 202 with the job's `Location`.
#[tokio::test]
async fn reindex_returns_location_of_the_job() {
    use http_body_util::BodyExt as _;
    use tower::ServiceExt as _;

    let db = dbtest::open_test_db().await;
    let index = Arc::new(moss_search::Index::new(db.db().clone()));
    index.ensure_schema().await.expect("search schema");
    let scheduler = Arc::new(Scheduler::new(
        Arc::new(tasks::Store::new(db.db().clone())),
        tasks::Options {
            procs: 4,
            ..tasks::Options::default()
        },
    ));
    moss_search::tasks::register(&scheduler, &index).expect("register");
    let mut mux = moss_platform::api::Mux::new();
    moss_admin::jobsapi::Handler::new(Arc::clone(&scheduler))
        .with_reindex(Arc::new(Reindex(Arc::new(
            moss_search::tasks::Starter::new(Arc::clone(&scheduler)),
        ))))
        .routes(&mut mux);
    let router = moss_catalog::testing::with_users(mux.router());

    let request = axum::extract::Request::builder()
        .method(::http::Method::POST)
        .uri("/api/v1/admin/search/reindex")
        .header("X-User", "root")
        .header("X-Admin", "1")
        .body(axum::body::Body::empty())
        .expect("request");
    let response = router.oneshot(request).await.expect("response");
    let status = response.status().as_u16();
    let location = response
        .headers()
        .get(::http::header::LOCATION)
        .and_then(|value| value.to_str().ok())
        .unwrap_or_default()
        .to_string();
    let body = response
        .into_body()
        .collect()
        .await
        .expect("body")
        .to_bytes();
    let out: serde_json::Value = serde_json::from_slice(&body).unwrap_or_default();
    assert_eq!(status, 202, "= {status} {out}");
    assert_eq!(
        location,
        format!("/api/v1/jobs/{}", out["id"].as_str().expect("id")),
    );
}
