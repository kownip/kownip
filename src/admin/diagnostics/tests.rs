//! Diagnostics tests: the report built from a real log pipeline, the filters
//! and the size limit.

use std::path::Path;
use std::sync::Arc;

use tracing::Instrument as _;

use super::http::parse_filter;
use super::report::{self, Report, Section};
use super::*;
use crate::platform::api::requestid::{self, RequestId};
use crate::platform::api::Query;
use crate::platform::db::dbtest;
use crate::platform::logging::{Handle, Level};
use crate::platform::logs::{
    build, Options, CHANNEL_ROWS, DB_FILE, FILE_COUNT, FILE_MAX_BYTES, REQUEST_TARGET,
};

const SECRET: &str = "s3cr3tVALUE42";

fn options(dir: &Path) -> Options {
    Options {
        level: Level::Info,
        stderr: false,
        db_path: Some(dir.join(DB_FILE)),
        log_dir: Some(dir.join("logs")),
        file_max_bytes: FILE_MAX_BYTES,
        file_count: FILE_COUNT,
        channel_rows: CHANNEL_ROWS,
    }
}

fn runtime() -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("runtime")
}

/// Logs one failed request `req-1` by `user-7`, with a secret in the error,
/// and one row of another request.
fn log_requests(dir: &Path) -> Arc<dyn Handle> {
    let built = build(options(dir));
    let guard = built.guard.expect("writer");
    crate::platform::testlog::with(built.subscriber, || {
        runtime().block_on(async {
            let ids = RequestId {
                id: "req-1".to_string(),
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
                    tracing::Span::current().record("user_id", "user-7");
                    tracing::error!(
                        target: "moss::server",
                        error = %format!("tmdb: GET /3/movie?api_key={SECRET} failed in /home/tester/media"),
                        "api: internal error"
                    );
                    tracing::warn!(
                        target: "moss::server",
                        method = "GET",
                        path = "/api/v1/items/42",
                        status = 500u64,
                        duration_ms = 12u64,
                        "api request"
                    );
                }
                .instrument(span)
                .await;
            })
            .await;
            requestid::scope(
                RequestId {
                    id: "req-2".to_string(),
                    client: None,
                    addr: None,
                },
                async { tracing::warn!(target: "moss::server", "other request") },
            )
            .await;
        });
    });
    guard.flush();
    // Keep the writer's files; the guard stops the thread.
    guard.shutdown();
    built.levels
}

async fn service(dir: &Path, handle: Arc<dyn Handle>) -> (Diagnostics, dbtest::TestDb) {
    let _ = dir;
    let db = dbtest::open_test_db().await;
    let svc = Diagnostics::new(
        handle,
        db.db().clone(),
        "test".to_string(),
        Timestamp::now(),
    )
    .with_home(Some("/home/tester".to_string()));
    (svc, db)
}

#[test]
fn report_holds_the_request_rows_scrubbed_and_the_file_tail() {
    let dir = tempfile::tempdir().expect("temp dir");
    let handle = log_requests(dir.path());
    runtime().block_on(async {
        let (svc, _db) = service(dir.path(), handle).await;
        let report = svc
            .report(&Target {
                request_id: Some("req-1".to_string()),
                job_id: None,
            })
            .await
            .expect("report");
        let ids: Vec<&str> = report.sections.iter().map(|s| s.id).collect();
        assert_eq!(ids, ["summary", "request_log", "file_tail", "system"]);
        let text = report.text();
        assert!(!text.contains(SECRET), "{text}");
        assert!(!text.contains("/home/tester"), "home is shortened: {text}");
        assert!(text.contains("~/media"), "{text}");
        let request_log = &report.sections[1].body;
        assert!(request_log.contains("api: internal error"), "{request_log}");
        assert!(!request_log.contains("other request"), "{request_log}");
        let summary = &report.sections[0].body;
        assert!(
            summary.contains("request: GET /api/v1/items/42 -> 500 in 12 ms (user user-7)"),
            "{summary}"
        );
        assert!(
            summary.contains("first error: api: internal error"),
            "{summary}"
        );
        assert!(report.sections[2].body.contains("other request"));
        assert!(report.sections[3].body.contains("moss: test"));
    });
}

#[test]
fn report_for_an_unknown_request_says_nothing_is_stored() {
    let dir = tempfile::tempdir().expect("temp dir");
    let handle = log_requests(dir.path());
    runtime().block_on(async {
        let (svc, _db) = service(dir.path(), handle).await;
        let report = svc
            .report(&Target {
                request_id: Some("missing".to_string()),
                job_id: None,
            })
            .await
            .expect("report");
        let request_log = &report.sections[1];
        assert!(request_log.body.is_empty());
        assert!(request_log
            .note
            .as_deref()
            .unwrap_or("")
            .contains("No rows"));
    });
}

#[test]
fn report_for_an_unknown_job_is_not_found() {
    let dir = tempfile::tempdir().expect("temp dir");
    let handle = log_requests(dir.path());
    runtime().block_on(async {
        let (svc, db) = service(dir.path(), handle).await;
        let store = Arc::new(crate::platform::tasks::Store::new(db.db().clone()));
        let scheduler = crate::platform::tasks::Scheduler::new(
            store,
            crate::platform::tasks::Options::default(),
        );
        let svc = svc.with_tasks(Arc::new(scheduler));
        let failure = svc
            .report(&Target {
                request_id: None,
                job_id: Some("nope".to_string()),
            })
            .await
            .expect_err("not found");
        let response = crate::platform::api::write_error(failure);
        assert_eq!(response.status(), ::http::StatusCode::NOT_FOUND);
    });
}

#[test]
fn request_user_and_filters_read_the_stored_rows() {
    let dir = tempfile::tempdir().expect("temp dir");
    let handle = log_requests(dir.path());
    runtime().block_on(async {
        let (svc, _db) = service(dir.path(), handle).await;
        assert_eq!(
            svc.request_user("req-1").await.expect("user"),
            Some(Some("user-7".to_string()))
        );
        assert_eq!(svc.request_user("req-2").await.expect("user"), Some(None));
        assert_eq!(svc.request_user("missing").await.expect("user"), None);

        let errors = svc
            .query(read::Filter {
                min_level: Some(4),
                limit: 10,
                ..read::Filter::default()
            })
            .await
            .expect("query");
        assert_eq!(errors.len(), 1);
        let page = svc
            .query(read::Filter {
                limit: 1,
                ..read::Filter::default()
            })
            .await
            .expect("query");
        let next = svc
            .query(read::Filter {
                limit: 10,
                before_id: Some(page[0].id),
                ..read::Filter::default()
            })
            .await
            .expect("query");
        assert!(next.iter().all(|r| r.id < page[0].id));
        let found = svc
            .query(read::Filter {
                text: Some("other_req%".to_string()),
                from_ms: Some(0),
                limit: 10,
                ..read::Filter::default()
            })
            .await
            .expect("query");
        assert!(found.is_empty(), "% and _ are literal in a text search");
    });
}

fn filter_error(query: &str) -> (String, serde_json::Value) {
    let failure = parse_filter(&Query::parse(query).expect("query")).expect_err("error");
    let crate::platform::api::Failure::Api(error) = failure else {
        panic!("not an api error");
    };
    let details = error
        .details
        .as_ref()
        .map(|raw| serde_json::from_str(raw.get()).expect("details"))
        .unwrap_or_default();
    (error.code.as_str().to_string(), details)
}

#[test]
fn filters_reject_bad_values_with_details() {
    let (code, details) = filter_error("q=boom");
    assert_eq!(code, "invalid_time");
    assert_eq!(details["field"], "from");
    assert_eq!(filter_error("level=loud").0, "invalid_level");
    assert_eq!(filter_error("priority=urgent").0, "invalid_priority");
    assert_eq!(filter_error("cursor=abc").0, "invalid_cursor");
    assert_eq!(filter_error("limit=501").0, "invalid_limit");
    assert_eq!(filter_error("from=yesterday").0, "invalid_time");
    assert_eq!(filter_error("request_id=a%20b").0, "invalid_id");
    let ok = parse_filter(
        &Query::parse("level=warn&priority=high&from=2026-01-01T00:00:00Z&q=x&cursor=9&limit=5")
            .expect("query"),
    )
    .expect("filter");
    assert_eq!(ok.min_level, Some(3));
    assert_eq!(ok.priority, Some(2));
    assert_eq!(ok.before_id, Some(9));
    assert_eq!(ok.limit, 5);
}

fn sample(body: &str) -> Report {
    Report {
        request_id: Some("req-1".to_string()),
        job_id: None,
        generated_at: Timestamp(0),
        sections: vec![
            Section {
                id: "summary",
                title: "Summary",
                body: "request: GET /x\n".to_string(),
                note: None,
            },
            Section {
                id: "file_tail",
                title: "End of moss.log",
                body: body.to_string(),
                note: None,
            },
        ],
    }
}

#[test]
fn text_fences_cannot_be_closed_by_the_body() {
    let text = sample("a ``` b\n").text();
    assert!(text.contains("````text\na ``` b\n````"), "{text}");
}

#[test]
fn text_within_cuts_the_oldest_log_lines_and_says_so() {
    let body: String = (0..1000).map(|n| format!("line {n}\n")).collect();
    let report = sample(&body);
    let full = report.text();
    let text = report.text_within(2000);
    assert!(full.len() > 2000);
    assert!(text.len() <= 2000, "{}", text.len());
    assert!(text.contains("line 999"), "the newest lines stay");
    assert!(!text.contains("line 0\n"));
    assert!(text.contains("earlier lines were cut to fit the size limit"));
    assert!(text.contains("request: GET /x"), "the summary stays");
}

#[test]
fn file_name_keeps_only_plain_characters() {
    let mut report = sample("");
    report.request_id = Some("abc/../\"x".to_string());
    assert_eq!(
        super::http::report_file_name(&report),
        "moss-report-abcx.txt"
    );
}

#[test]
fn clean_scrubs_and_shortens_home() {
    let text = report::clean(
        &format!("Authorization: Bearer {SECRET}\nfile /home/me/x"),
        Some("/home/me"),
    );
    assert!(!text.contains(SECRET), "{text}");
    assert!(text.contains("~/x"), "{text}");
}

struct Reply {
    status: ::http::StatusCode,
    headers: ::http::HeaderMap,
    raw: String,
    body: serde_json::Value,
}

async fn call(router: &axum::Router, target: &str) -> Reply {
    use http_body_util::BodyExt as _;
    use tower::ServiceExt as _;
    let request = ::http::Request::builder()
        .uri(target)
        .header("X-User", "root")
        .header("X-Admin", "1")
        .body(axum::body::Body::empty())
        .expect("request");
    let response = router.clone().oneshot(request).await.expect("response");
    let status = response.status();
    let headers = response.headers().clone();
    let bytes = response
        .into_body()
        .collect()
        .await
        .expect("body")
        .to_bytes();
    Reply {
        status,
        headers,
        raw: String::from_utf8_lossy(&bytes).into_owned(),
        body: serde_json::from_slice(&bytes).unwrap_or_default(),
    }
}

#[test]
fn routes_serve_logs_files_and_reports() {
    let dir = tempfile::tempdir().expect("temp dir");
    let handle = log_requests(dir.path());
    runtime().block_on(async {
        let (svc, _db) = service(dir.path(), handle).await;
        let mut mux = crate::platform::api::Mux::new();
        super::http::Handler::new(Arc::new(svc)).routes(&mut mux);
        let router = crate::catalog::tests::with_users(mux.router());

        let page = call(&router, "/api/v1/admin/logs?limit=1").await;
        assert_eq!(page.status, ::http::StatusCode::OK, "{}", page.raw);
        assert_eq!(page.body["items"].as_array().map(Vec::len), Some(1));
        let cursor = page.body["next_cursor"]
            .as_str()
            .expect("cursor")
            .to_string();
        let next = call(
            &router,
            &format!("/api/v1/admin/logs?limit=500&cursor={cursor}"),
        )
        .await;
        assert!(!next.body["items"].as_array().expect("items").is_empty());
        assert!(next.body["next_cursor"].is_null());

        let by_request = call(&router, "/api/v1/admin/logs?request_id=req-1&level=error").await;
        let items = by_request.body["items"].as_array().expect("items");
        assert_eq!(items.len(), 1, "{}", by_request.raw);
        assert_eq!(items[0]["user_id"], "user-7");
        assert_eq!(items[0]["priority"], "high");

        let status = call(&router, "/api/v1/admin/logs/status").await;
        assert_eq!(status.body["stored"], true, "{}", status.raw);
        assert!(status.body["used_bytes"].as_u64().unwrap_or(0) > 0);

        let files = call(&router, "/api/v1/admin/logs/files").await;
        assert_eq!(files.body["items"][0]["name"], "moss.log", "{}", files.raw);
        let file = call(
            &router,
            "/api/v1/admin/logs/files/moss.log?tail=1&download=1",
        )
        .await;
        assert_eq!(file.status, ::http::StatusCode::OK);
        assert_eq!(file.raw.lines().count(), 1, "{}", file.raw);
        assert!(file.headers[::http::header::CONTENT_DISPOSITION]
            .to_str()
            .unwrap_or("")
            .contains("moss.log"));
        let missing = call(&router, "/api/v1/admin/logs/files/logs.db").await;
        assert_eq!(missing.status, ::http::StatusCode::NOT_FOUND);
        assert_eq!(missing.body["error"]["details"]["resource"], "log_file");

        let report = call(&router, "/api/v1/admin/diagnostics/report?request_id=req-1").await;
        assert_eq!(report.status, ::http::StatusCode::OK, "{}", report.raw);
        assert_eq!(report.body["sections"][0]["id"], "summary");
        assert!(!report.raw.contains(SECRET));
        assert!(report.body["text"]
            .as_str()
            .unwrap_or("")
            .starts_with("# moss troubleshooting report"));
        let download = call(
            &router,
            "/api/v1/admin/diagnostics/report?request_id=req-1&download=1",
        )
        .await;
        assert!(download.headers[::http::header::CONTENT_TYPE]
            .to_str()
            .unwrap_or("")
            .starts_with("text/plain"));
        assert!(download.raw.contains("## Summary"));
        let none = call(&router, "/api/v1/admin/diagnostics/report").await;
        assert_eq!(none.status, ::http::StatusCode::BAD_REQUEST);
        assert_eq!(none.body["error"]["code"], "invalid_report");
    });
}
