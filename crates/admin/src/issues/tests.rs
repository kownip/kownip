//! Issue tests: ownership, repeat sends, limits, the admin routes, and the
//! snapshot outliving the stored log and the user.

use std::path::Path;
use std::sync::Arc;

use tracing::Instrument as _;

use super::*;
use crate::diagnostics::Diagnostics;
use moss_accounts::users;
use moss_platform::api::requestid::{self, RequestId};
use moss_platform::db::dbtest;
use moss_platform::logging::{Handle, Level};
use moss_platform::logs::{
    build, Options, CHANNEL_ROWS, DB_FILE, FILE_COUNT, FILE_MAX_BYTES, REQUEST_TARGET,
};

const SECRET: &str = "s3cr3tVALUE42";

fn options(dir: &Path) -> Options {
    Options {
        level: Level::Info,
        stderr: false,
        db_path: Some(dir.join(DB_FILE)),
        log_dir: None,
        file_max_bytes: FILE_MAX_BYTES,
        file_count: FILE_COUNT,
        channel_rows: CHANNEL_ROWS,
    }
}

/// Logs one failed request per `(request id, user id)`, with a secret in its
/// error line.
fn log_requests(dir: &Path, requests: &[(&str, &str)]) -> Arc<dyn Handle> {
    let built = build(options(dir));
    let guard = built.guard.expect("writer");
    moss_platform::testlog::with(built.subscriber, || {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("runtime");
        runtime.block_on(async {
            for (request, user) in requests {
                let ids = RequestId {
                    id: (*request).to_string(),
                    client: None,
                    addr: None,
                };
                requestid::scope(ids.clone(), async {
                    let span = tracing::info_span!(
                        target: REQUEST_TARGET,
                        "request",
                        request_id = %ids.id,
                        client_request_id = tracing::field::Empty,
                        user_id = tracing::field::Empty,
                    );
                    async {
                        tracing::Span::current().record("user_id", *user);
                        tracing::error!(
                            target: "moss::server",
                            error = %format!("GET /3/movie?api_key={SECRET}"),
                            "api: internal error"
                        );
                        tracing::warn!(
                            target: "moss::server",
                            method = "GET",
                            path = "/api/v1/items/42",
                            status = 500u64,
                            code = "internal",
                            duration_ms = 3u64,
                            "api request"
                        );
                    }
                    .instrument(span)
                    .await;
                })
                .await;
            }
        });
    });
    guard.shutdown();
    built.levels
}

struct Env {
    svc: Service,
    _db: dbtest::TestDb,
    alice: User,
    admin: User,
    _dir: tempfile::TempDir,
}

fn identity_of(user: &users::User) -> User {
    User {
        id: user.id.clone(),
        username: user.username.clone(),
        display_name: user.display_name.clone(),
        is_admin: user.is_admin,
    }
}

async fn env() -> Env {
    let db = dbtest::open_test_db().await;
    let accounts = users::Service::new(users::Store::new(db.db().clone()));
    let password = "correct horse battery";
    let alice = identity_of(
        &accounts
            .create("alice", "Alice", password, false)
            .await
            .expect("alice"),
    );
    let bob = identity_of(
        &accounts
            .create("bob", "Bob", password, false)
            .await
            .expect("bob"),
    );
    let admin = identity_of(
        &accounts
            .create("root", "Root", password, true)
            .await
            .expect("admin"),
    );
    let dir = tempfile::tempdir().expect("temp dir");
    let (path, a, b) = (dir.path().to_path_buf(), alice.id.clone(), bob.id.clone());
    let handle = tokio::task::spawn_blocking(move || {
        log_requests(&path, &[("req-a", &a), ("req-b", &b), ("req-a2", &a)])
    })
    .await
    .expect("log");
    let diagnostics = Arc::new(Diagnostics::new(
        handle,
        db.db().clone(),
        "test".to_string(),
        Timestamp::now(),
    ));
    let svc = Service::new(Store::new(db.db().clone()), diagnostics);
    Env {
        svc,
        _db: db,
        alice,

        admin,
        _dir: dir,
    }
}

fn body(request_id: &str, note: &str) -> SendBody {
    SendBody {
        request_id: request_id.to_string(),
        note: Some(note.to_string()),
        client: Some(Client {
            build: Some("kow-test".to_string()),
            route: Some("#/movies/42".to_string()),
            user_agent: Some("TestBrowser/1".to_string()),
            message: Some("Couldn't load the movie.".to_string()),
        }),
    }
}

// --- the routes ---------------------------------------------------------

struct Reply {
    status: ::http::StatusCode,
    body: serde_json::Value,
}

async fn call(
    router: &axum::Router,
    method: &str,
    target: &str,
    user: &User,
    body: Option<serde_json::Value>,
) -> Reply {
    use http_body_util::BodyExt as _;
    use tower::ServiceExt as _;
    let mut builder = ::http::Request::builder()
        .method(method)
        .uri(target)
        .header("X-User", user.id.as_str());
    if user.is_admin {
        builder = builder.header("X-Admin", "1");
    }
    if body.is_some() {
        builder = builder.header(::http::header::CONTENT_TYPE, "application/json");
    }
    let request = builder
        .body(axum::body::Body::from(
            body.map(|b| b.to_string()).unwrap_or_default(),
        ))
        .expect("request");
    let response = router.clone().oneshot(request).await.expect("response");
    let status = response.status();
    let bytes = response
        .into_body()
        .collect()
        .await
        .expect("body")
        .to_bytes();
    Reply {
        status,
        body: serde_json::from_slice(&bytes).unwrap_or_default(),
    }
}

#[tokio::test]
async fn admin_routes_list_resolve_and_delete() {
    let env = env().await;
    let sent = env
        .svc
        .send(&env.alice, body("req-a", "note"))
        .await
        .expect("send");
    let mut mux = api::Mux::new();
    super::http::Handler::new(Arc::new(env.svc)).routes(&mut mux);
    let router = moss_catalog::testing::with_users(mux.router());
    let admin = &env.admin;

    let summary = call(&router, "GET", "/api/v1/admin/issues/summary", admin, None).await;
    assert_eq!(summary.body["open"], 1, "{}", summary.body);

    let list = call(&router, "GET", "/api/v1/admin/issues", admin, None).await;
    assert_eq!(list.status, ::http::StatusCode::OK, "{}", list.body);
    let item = &list.body["items"][0];
    assert_eq!(item["id"], sent.id.as_str());
    assert!(
        item.get("report").is_none(),
        "the list leaves the report out"
    );
    assert!(list.body["next_cursor"].is_null());

    let one = call(
        &router,
        "GET",
        &format!("/api/v1/admin/issues/{}", sent.id),
        admin,
        None,
    )
    .await;
    assert!(one.body["report"]
        .as_str()
        .unwrap_or("")
        .contains("## Sent by"));

    let patched = call(
        &router,
        "PATCH",
        &format!("/api/v1/admin/issues/{}", sent.id),
        admin,
        Some(serde_json::json!({"status": "resolved"})),
    )
    .await;
    assert_eq!(patched.status, ::http::StatusCode::OK, "{}", patched.body);
    assert_eq!(patched.body["status"], "resolved");
    assert!(patched.body["resolved_at"].is_string());

    let open = call(
        &router,
        "GET",
        "/api/v1/admin/issues?status=open",
        admin,
        None,
    )
    .await;
    assert_eq!(open.body["items"].as_array().map(Vec::len), Some(0));
    let resolved = call(
        &router,
        "GET",
        "/api/v1/admin/issues?status=resolved",
        admin,
        None,
    )
    .await;
    assert_eq!(resolved.body["items"].as_array().map(Vec::len), Some(1));
    let bad = call(
        &router,
        "GET",
        "/api/v1/admin/issues?status=lost",
        admin,
        None,
    )
    .await;
    assert_eq!(bad.body["error"]["code"], "invalid_state");

    let deleted = call(
        &router,
        "DELETE",
        &format!("/api/v1/admin/issues/{}", sent.id),
        admin,
        None,
    )
    .await;
    assert_eq!(deleted.status, ::http::StatusCode::NO_CONTENT);
    let gone = call(
        &router,
        "GET",
        &format!("/api/v1/admin/issues/{}", sent.id),
        admin,
        None,
    )
    .await;
    assert_eq!(gone.status, ::http::StatusCode::NOT_FOUND);
    assert_eq!(gone.body["error"]["details"]["resource"], "issue");
}
