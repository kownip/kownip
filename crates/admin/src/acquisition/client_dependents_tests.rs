//! The admin download-client routes over the dependents fixture of
//! moss-acquisition: the dependents counts, the `dependents` rules of a
//! delete and a change, the redownload job they start, and stopping a
//! provider's Usenet engine when its last client goes.

use std::ops::Deref;
use std::sync::Arc;

use axum::body::Body;
use http::{Method, Request, StatusCode};
use http_body_util::BodyExt as _;
use serde_json::Value;
use tower::ServiceExt as _;

use moss_acquisition::client_redownload::Plan;
use moss_acquisition::clients::store::Store as ClientStore;
use moss_acquisition::testing::client_dependents::{self as fixture, key, settings, usenet_marker};
use moss_acquisition::usenet_health::Owner;
use moss_catalog::{history, OWNER_MOVIE};
use moss_platform::api;
use moss_platform::identity::{with_user, User};
use moss_vodengine::storage::stream;

/// The fixture with the admin download-client routes over it.
struct Env {
    env: fixture::Env,
    app: axum::Router,
}

impl Deref for Env {
    type Target = fixture::Env;

    fn deref(&self) -> &fixture::Env {
        &self.env
    }
}

async fn env() -> Env {
    let env = fixture::env().await;
    let mut mux = api::Mux::new();
    super::Handler::new(
        ClientStore::new(env.db.db().clone()),
        moss_acquisition::quality::Store::new(env.db.db().clone()),
        moss_acquisition::poll::PollWaker::default(),
    )
    .with_scheduler(Arc::clone(&env.scheduler))
    .routes(&mut mux);
    Env {
        env,
        app: mux.router(),
    }
}

impl Env {
    async fn call(&self, method: Method, uri: &str, body: Option<Value>) -> (StatusCode, Value) {
        let mut request = Request::builder()
            .method(method)
            .uri(uri)
            .header(http::header::CONTENT_TYPE, "application/json")
            .body(Body::from(body.map(|b| b.to_string()).unwrap_or_default()))
            .unwrap();
        with_user(
            request.extensions_mut(),
            User {
                id: "u1".into(),
                username: "u".into(),
                display_name: "U".into(),
                is_admin: true,
            },
        );
        let response = self.app.clone().oneshot(request).await.unwrap();
        let status = response.status();
        let bytes = response.into_body().collect().await.unwrap().to_bytes();
        let value = if bytes.is_empty() {
            Value::Null
        } else {
            serde_json::from_slice(&bytes).unwrap()
        };
        (status, value)
    }
}

// ---- the admin routes ----

#[tokio::test]
async fn redownload_removes_the_files_writes_history_and_searches() {
    let env = env().await;
    let a = settings("A", "usenet", "news.example", "u");
    env.client("a", &a).await;
    let watched = env.movie("Watched", true).await;
    let ignored = env.movie("Ignored", false).await;
    let one = env
        .file(
            OWNER_MOVIE,
            &watched.id,
            "w1",
            Some(usenet_marker(&key(&a), "1.mkv")),
        )
        .await;
    let two = env
        .file(
            OWNER_MOVIE,
            &watched.id,
            "w2",
            Some(usenet_marker(&key(&a), "2.mkv")),
        )
        .await;
    let three = env
        .file(
            OWNER_MOVIE,
            &ignored.id,
            "i1",
            Some(usenet_marker(&key(&a), "3.mkv")),
        )
        .await;

    let (status, body) = env
        .call(
            Method::DELETE,
            "/api/v1/admin/download-clients/a?dependents=redownload",
            None,
        )
        .await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    assert!(env.clients.get_client("a").await.is_err());
    // The job got the files listed before the delete.
    let plan = env.plan().await.expect("a redownload job");
    let mut want = vec![one.clone(), two.clone(), three.clone()];
    want.sort();
    assert_eq!(
        plan,
        Plan {
            client_id: "a".into(),
            files: want
        }
    );

    let report = env.redownload.run(&plan).await.unwrap();
    assert_eq!(
        (report.files, report.removed, report.failed, report.searched),
        (3, 3, 0, 1)
    );
    for id in [&one, &two, &three] {
        assert!(!env.live(id).await, "{id}");
    }
    assert!(!env
        .root
        .path()
        .join(format!("w1{}", stream::MARKER_EXTENSION))
        .exists());
    assert!(env.sources().await.is_empty());
    // One search for the monitored film; none for the other.
    assert_eq!(
        *env.searches.0.lock().unwrap(),
        vec![Owner::Movie(watched.id.clone())]
    );
    // One history event per file.
    let events = history::page(env.db.db(), "movie", &watched.id, None, None, 100)
        .await
        .unwrap();
    let removed: Vec<_> = events
        .iter()
        .filter(|r| r.event == history::event::SOURCE_REMOVED)
        .collect();
    assert_eq!(removed.len(), 2);
    assert_eq!(removed[0].data["removed"], true);
    // No blocklist: the release was fine.
    assert!(
        moss_acquisition::blocklist::Blocklist::new(env.db.db().clone())
            .list()
            .await
            .unwrap()
            .is_empty()
    );

    // A second run finds nothing live and does nothing.
    let again = env.redownload.run(&plan).await.unwrap();
    assert_eq!((again.removed, again.searched), (0, 0));
}

// ---- the engine ----
