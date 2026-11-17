//! Search against an index Go built.
//!
//! `parity/fixtures/sqlite/moss.db` was created by Go moss and
//! `parity/fixtures/sqlite/browse-search.json` holds Go's own answers on it
//! (recorded by the parity harness at step 0). This test copies the database
//! (the fixture is read-only), opens it with the Rust code — which must accept
//! the existing index without rebuilding it — and checks that every search
//! answer is byte for byte Go's.

use std::sync::Arc;

use axum::body::Body;
use axum::extract::Request;
use axum::middleware::Next;
use axum::response::Response;
use http::Method;
use http_body_util::BodyExt as _;
use tower::ServiceExt as _;

use super::{Handler, Index};
use crate::platform::api;
use crate::platform::db;

const FIXTURE_DB: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../parity/fixtures/sqlite/moss.db"
);
const FIXTURE_ANSWERS: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../parity/fixtures/sqlite/browse-search.json"
);

/// One recorded answer: the path, the status and the body Go wrote.
struct Answer {
    path: String,
    status: u16,
    body: String,
}

fn answers() -> Vec<Answer> {
    let raw = std::fs::read_to_string(FIXTURE_ANSWERS).expect("read browse-search.json");
    let doc: serde_json::Value = serde_json::from_str(&raw).expect("parse browse-search.json");
    let mut out = Vec::new();
    for query in doc["queries"].as_array().expect("queries") {
        out.push(Answer {
            path: query["path"].as_str().expect("path").to_string(),
            status: query["status"].as_u64().expect("status") as u16,
            body: query["body"].as_str().unwrap_or_default().to_string(),
        });
    }
    out
}

/// Puts an administrator into every request, as the Go server's session did
/// (the recording was made signed in as one).
async fn as_admin(mut request: Request, next: Next) -> Response {
    crate::platform::identity::with_user(
        request.extensions_mut(),
        crate::platform::identity::User {
            id: "admin".to_string(),
            username: "admin".to_string(),
            display_name: "admin".to_string(),
            is_admin: true,
        },
    );
    next.run(request).await
}

async fn get(router: axum::routing::Router, path: &str) -> (u16, Vec<u8>) {
    let request = Request::builder()
        .method(Method::GET)
        .uri(path)
        .body(Body::empty())
        .expect("request");
    let response = router.oneshot(request).await.expect("response");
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

/// The search routes over the Go-built index.
fn router(db: &db::Db) -> axum::routing::Router {
    let index = Arc::new(Index::new(db.clone()));
    let store = Arc::new(crate::catalog::Store::new(db.clone()));
    let settings: Vec<crate::platform::registry::Entry> = crate::accounts::preferences::REGISTRY
        .iter()
        .map(|s| crate::platform::registry::Entry {
            kind: "setting".to_string(),
            name: s.name.to_string(),
            label: s.label.to_string(),
            description: s.description.to_string(),
            page: s.page.to_string(),
        })
        .collect();
    let titles = Arc::clone(&store) as Arc<dyn crate::catalog::search::Titles>;
    let handler = Arc::new(
        Handler::new(Arc::clone(&index))
            .with_titles(titles)
            .with_settings(settings),
    );
    let mut mux = api::Mux::new();
    handler.routes(&mut mux);
    // The admin site's search box, over the same store's files, as
    // `internal/server` wires it (Go does not wire a jobs source).
    let admin = Arc::new(crate::admin::adminsearch::Handler::new(
        crate::admin::adminsearch::Sources {
            settings: Vec::new(),
            pages: crate::admin::adminsearch::pages(),
            files: Some(Arc::new({
                let store = Arc::clone(&store);
                move |query: &str, limit: i64| {
                    let store = Arc::clone(&store);
                    let query = query.to_string();
                    Box::pin(async move {
                        let matches = store
                            .search_files(&query, limit)
                            .await
                            .map_err(|e| e.to_string())?;
                        Ok(matches
                            .into_iter()
                            .map(|m| crate::admin::adminsearch::File {
                                id: m.id,
                                library_id: m.library_id,
                                library_name: m.library_name,
                                path: m.rel_path,
                                owner_kind: m.owner_kind,
                                owner_id: m.owner_id,
                                removed: m.removed,
                            })
                            .collect())
                    })
                        as crate::admin::adminsearch::BoxFuture<
                            '_,
                            Result<Vec<crate::admin::adminsearch::File>, String>,
                        >
                }
            })),
            ..crate::admin::adminsearch::Sources::default()
        },
    ));
    admin.routes(&mut mux);
    mux.router().layer(axum::middleware::from_fn(as_admin))
}

/// The Rust port reads the index Go wrote, without rebuilding it, and answers
/// every recorded search request byte for byte.
#[tokio::test]
async fn search_answers_match_go_on_a_go_built_index() {
    let dir = tempfile::tempdir().expect("tempdir");
    let copy = dir.path().join("moss.db");
    std::fs::copy(FIXTURE_DB, &copy).expect("copy fixture");
    let db = db::open_sqlite(&copy.to_string_lossy())
        .await
        .expect("open");

    let index = Index::new(db.clone());
    let rebuilt = index.ensure_schema().await.expect("ensure schema");
    assert!(!rebuilt, "the Go-built index must be accepted as it is");

    let router = router(&db);
    let mut checked = 0;
    for answer in answers() {
        if !answer.path.starts_with("/api/v1/search")
            && !answer.path.starts_with("/api/v1/admin/search")
        {
            continue;
        }
        let (status, body) = get(router.clone(), &answer.path).await;
        assert_eq!(
            status,
            answer.status,
            "GET {}: status (body {})",
            answer.path,
            String::from_utf8_lossy(&body)
        );
        assert_eq!(
            String::from_utf8_lossy(&body),
            answer.body,
            "GET {}: body",
            answer.path
        );
        checked += 1;
    }
    assert!(checked >= 8, "checked {checked} search answers");
    db.close().await;
}
