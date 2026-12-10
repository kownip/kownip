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
    db: dbtest::TestDb,
    alice: User,
    bob: User,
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
        db,
        alice,
        bob,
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

fn api_error(failure: Failure) -> api::Error {
    match failure {
        Failure::Api(error) => error,
        Failure::Internal(e) => panic!("internal: {e}"),
    }
}

fn details(error: &api::Error) -> serde_json::Value {
    error
        .details
        .as_ref()
        .map(|raw| serde_json::from_str(raw.get()).expect("details"))
        .unwrap_or_default()
}

#[tokio::test]
async fn a_user_sends_an_issue_for_their_own_request() {
    let env = env().await;
    let sent = env
        .svc
        .send(&env.alice, body("req-a", "It broke"))
        .await
        .expect("send");
    assert!(!sent.updated);
    let issue = env
        .svc
        .store()
        .get(&sent.id)
        .await
        .expect("get")
        .expect("issue");
    assert_eq!(issue.status, Status::Open);
    assert_eq!(issue.code, "internal");
    assert_eq!(issue.title, "internal on GET /api/v1/items/42");
    assert_eq!(issue.reporter_name, "Alice");
    assert_eq!(issue.reporter_id.as_deref(), Some(env.alice.id.as_str()));
    assert_eq!(issue.note, "It broke");
    assert!(issue.report.contains("## Sent by"), "{}", issue.report);
    assert!(issue.report.contains("TestBrowser/1"));
    assert!(issue.report.contains("api: internal error"));
    assert!(!issue.report.contains(SECRET), "{}", issue.report);
}

#[tokio::test]
async fn a_repeat_send_updates_the_open_issue() {
    let env = env().await;
    let first = env
        .svc
        .send(&env.alice, body("req-a", "first"))
        .await
        .expect("send");
    let second = env
        .svc
        .send(&env.alice, body("req-a", "second"))
        .await
        .expect("send");
    assert_eq!(first.id, second.id);
    assert!(second.updated);
    let issue = env
        .svc
        .store()
        .get(&first.id)
        .await
        .expect("get")
        .expect("issue");
    assert_eq!(issue.note, "first\n\nsecond");
    assert_eq!(env.svc.store().count(None).await.expect("count"), 1);
    // Once resolved, a new send opens a new issue.
    env.svc
        .store()
        .set_status(&first.id, Status::Resolved, &env.admin.id, Timestamp::now())
        .await
        .expect("resolve");
    let third = env
        .svc
        .send(&env.alice, body("req-a", "again"))
        .await
        .expect("send");
    assert_ne!(third.id, first.id);
}

#[tokio::test]
async fn a_user_cannot_send_for_someone_elses_request_but_an_admin_can() {
    let env = env().await;
    let error = api_error(
        env.svc
            .send(&env.alice, body("req-b", ""))
            .await
            .expect_err("not hers"),
    );
    assert_eq!(error.code, api::codes::NOT_FOUND);
    assert_eq!(details(&error)["resource"], "request");
    let error = api_error(
        env.svc
            .send(&env.bob, body("unknown", ""))
            .await
            .expect_err("unknown"),
    );
    assert_eq!(error.code, api::codes::NOT_FOUND);
    let sent = env
        .svc
        .send(&env.admin, body("req-b", ""))
        .await
        .expect("admin");
    let issue = env
        .svc
        .store()
        .get(&sent.id)
        .await
        .expect("get")
        .expect("issue");
    assert!(issue.report.contains(", admin"));
}

#[tokio::test]
async fn bad_input_is_refused_with_details() {
    let env = env().await;
    let long = "x".repeat(MAX_NOTE_CHARS + 1);
    let error = api_error(
        env.svc
            .send(&env.alice, body("req-a", &long))
            .await
            .expect_err("long"),
    );
    assert_eq!(error.code, crate::codes::INVALID_NOTE);
    assert_eq!(details(&error)["max"], MAX_NOTE_CHARS);
    let error = api_error(
        env.svc
            .send(&env.alice, body("a b", ""))
            .await
            .expect_err("id"),
    );
    assert_eq!(error.code, moss_catalog::codes::INVALID_ID);
    let mut bad = body("req-a", "");
    bad.client.as_mut().expect("client").user_agent = Some("x".repeat(400));
    let error = api_error(env.svc.send(&env.alice, bad).await.expect_err("client"));
    assert_eq!(error.code, crate::codes::INVALID_CLIENT);
    assert_eq!(details(&error)["field"], "client.user_agent");
}

#[tokio::test]
async fn sends_are_rate_limited_per_user() {
    let env = env().await;
    for _ in 0..RATE_LIMIT {
        env.svc
            .send(&env.alice, body("req-a", ""))
            .await
            .expect("send");
    }
    let error = api_error(
        env.svc
            .send(&env.alice, body("req-a", ""))
            .await
            .expect_err("limited"),
    );
    assert_eq!(error.code, api::codes::RATE_LIMITED);
    let wait = error.retry_after.expect("retry after");
    assert!(wait > 0 && wait <= RATE_WINDOW_MS / 1000, "{wait}");
    // Another user has their own budget.
    env.svc
        .send(&env.bob, body("req-b", ""))
        .await
        .expect("bob");
}

#[tokio::test]
async fn the_snapshot_outlives_the_log_and_the_user() {
    let env = env().await;
    let sent = env
        .svc
        .send(&env.alice, body("req-a2", ""))
        .await
        .expect("send");
    std::fs::remove_file(env._dir.path().join(DB_FILE)).expect("remove logs.db");
    env.db
        .db()
        .query("DELETE FROM users WHERE id = ?")
        .bind(env.alice.id.as_str())
        .execute(env.db.db())
        .await
        .expect("delete user");
    let issue = env
        .svc
        .store()
        .get(&sent.id)
        .await
        .expect("get")
        .expect("issue");
    assert_eq!(issue.reporter_id, None);
    assert_eq!(issue.reporter_name, "Alice");
    assert!(issue.report.contains("api: internal error"));
}

#[tokio::test]
async fn the_list_is_capped_and_resolved_issues_make_room() {
    let env = env().await;
    let store = env.svc.store();
    let now = Timestamp::now();
    for n in 0..MAX_ISSUES {
        let mut issue = Issue {
            id: format!("{n:032x}"),
            created_at: now,
            updated_at: now,
            reporter_id: None,
            reporter_name: "seed".to_string(),
            request_id: Some(format!("seed-{n}")),
            job_id: None,
            code: "internal".to_string(),
            status: Status::Open,
            title: "seed".to_string(),
            note: String::new(),
            report: String::new(),
            resolved_at: None,
            resolved_by: None,
        };
        if n < 2 {
            issue.status = Status::Resolved;
            issue.resolved_at = Some(now);
        }
        store.insert(&issue).await.expect("insert");
    }
    env.svc
        .send(&env.alice, body("req-a", ""))
        .await
        .expect("room made");
    assert_eq!(store.count(None).await.expect("count"), MAX_ISSUES);
    assert_eq!(store.count(Some(Status::Resolved)).await.expect("count"), 1);
    env.svc
        .send(&env.bob, body("req-b", ""))
        .await
        .expect("room made");
    let error = api_error(
        env.svc
            .send(&env.admin, body("req-a2", ""))
            .await
            .expect_err("full"),
    );
    assert_eq!(error.code, crate::codes::ISSUES_FULL);
}

#[tokio::test]
async fn resolved_issues_are_purged_after_their_age() {
    let env = env().await;
    let store = env.svc.store();
    let sent = env
        .svc
        .send(&env.alice, body("req-a", ""))
        .await
        .expect("send");
    let open = env
        .svc
        .send(&env.bob, body("req-b", ""))
        .await
        .expect("send");
    let then = Timestamp(Timestamp::now().0 - RESOLVED_MAX_AGE_MS - 1000);
    store
        .set_status(&sent.id, Status::Resolved, &env.admin.id, then)
        .await
        .expect("resolve");
    let before = Timestamp(Timestamp::now().0 - RESOLVED_MAX_AGE_MS);
    assert_eq!(store.purge_resolved(before).await.expect("purge"), 1);
    assert!(store.get(&sent.id).await.expect("get").is_none());
    assert!(store.get(&open.id).await.expect("get").is_some());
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

#[tokio::test]
async fn the_send_route_answers_created_then_ok() {
    let env = env().await;
    let alice = env.alice.clone();
    let mut mux = api::Mux::new();
    super::http::Handler::new(Arc::new(env.svc)).routes(&mut mux);
    let router = moss_catalog::testing::with_users(mux.router());
    let first = call(
        &router,
        "POST",
        "/api/v1/issues",
        &alice,
        Some(serde_json::json!({"request_id": "req-a", "note": "hi", "client": {"build": "x"}})),
    )
    .await;
    assert_eq!(first.status, ::http::StatusCode::CREATED, "{}", first.body);
    assert_eq!(first.body["updated"], false);
    let again = call(
        &router,
        "POST",
        "/api/v1/issues",
        &alice,
        Some(serde_json::json!({"request_id": "req-a"})),
    )
    .await;
    assert_eq!(again.status, ::http::StatusCode::OK);
    assert_eq!(again.body["updated"], true);
    let unknown = call(
        &router,
        "POST",
        "/api/v1/issues",
        &alice,
        Some(serde_json::json!({"request_id": "req-a", "extra": 1})),
    )
    .await;
    assert_eq!(unknown.body["error"]["code"], "invalid_json");
}
