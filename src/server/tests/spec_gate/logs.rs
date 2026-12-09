//! The stored log, the troubleshooting report, and the issues that people send.

use std::sync::Arc;

use serde_json::json;

use super::{delete, get, patch, post, Gate, Report};
use crate::app::Deps;
use crate::platform::logging::{Handle, Level};
use crate::platform::{logs, testlog};

pub(super) async fn run() -> Report {
    let dir = tempfile::tempdir().expect("temp dir");
    let built = logs::build(logs::Options {
        level: Level::Info,
        stderr: false,
        db_path: Some(dir.path().join(logs::DB_FILE)),
        log_dir: Some(dir.path().join("logs")),
        file_max_bytes: logs::FILE_MAX_BYTES,
        file_count: logs::FILE_COUNT,
        channel_rows: logs::CHANNEL_ROWS,
    });
    let writer = built.guard.expect("writer");
    let _subscriber = testlog::capture(built.subscriber);
    let deps = Deps {
        log_handle: Some(Arc::clone(&built.levels) as Arc<dyn Handle>),
        ..Deps::default()
    };
    let mut g = Gate::with(deps, |_| {}).await;
    g.env.use_tracing_request_log().await;

    // Two requests that fail: one of the user, one of the administrator.
    let library = get("/api/v1/libraries/{id}").p("id", "nope");
    let theirs = g
        .send(library.clone().viewer(), 404)
        .await
        .header("x-request-id");
    let ours = g.send(library, 404).await.header("x-request-id");
    // A job, for the report of one.
    let root = g.env.scratch_dir("films");
    let films = json!({"name": "Films", "kind": "movies", "root_path": root});
    let films = g
        .send(post("/api/v1/libraries").json(films), 201)
        .await
        .s("id");
    let job = g
        .send(post("/api/v1/libraries/{id}/scan").p("id", &films), 202)
        .await
        .s("id");
    writer.flush();

    let list = get("/api/v1/admin/logs");
    let page = g
        .send(list.clone().q("limit=1&from=2020-01-01T00:00:00Z"), 200)
        .await;
    assert!(
        page.json["items"].as_array().is_some_and(|i| i.len() == 1),
        "{}",
        page.json
    );
    g.send(
        list.clone()
            .q(&format!("limit=1&cursor={}", page.s("next_cursor"))),
        200,
    )
    .await;
    g.send(
        list.clone()
            .q(&format!("request_id={ours}&level=info&priority=normal")),
        200,
    )
    .await;
    g.send(list.q("level=loud"), 400).await;
    g.send(get("/api/v1/admin/logs/status"), 200).await;
    let files = g.send(get("/api/v1/admin/logs/files"), 200).await;
    let name = files.json["items"][0]["name"]
        .as_str()
        .expect("a log file")
        .to_string();
    let file = get("/api/v1/admin/logs/files/{name}");
    g.send(file.clone().p("name", &name), 200).await;
    g.send(file.clone().p("name", &name).q("tail=10"), 200)
        .await;
    g.send(file.clone().p("name", &name).q("tail=0"), 400).await;
    g.send(file.p("name", "nothing.log"), 404).await;

    let report = get("/api/v1/admin/diagnostics/report");
    g.send(report.clone().q(&format!("request_id={ours}")), 200)
        .await;
    g.send(report.clone().q(&format!("job={job}")), 200).await;
    g.send(report.clone().q("request_id=never-seen&download=1"), 200)
        .await;
    g.send(report.clone().q("job=unknown-job"), 404).await;
    g.send(report, 400).await;

    let send = post("/api/v1/issues").viewer();
    let body = json!({"request_id": theirs, "note": "It broke", "client":
        {"message": "Not found", "route": "/library", "build": "1", "user_agent": "Gate"}});
    let issue = g.send(send.clone().json(body.clone()), 201).await.s("id");
    g.send(send.clone().json(body), 200).await;
    g.send(send.clone().json(json!({"request_id": ours})), 404)
        .await;
    g.send(send.clone().json(json!({"note": "no id"})), 400)
        .await;
    g.send(
        post("/api/v1/issues").json(json!({"request_id": ours})),
        201,
    )
    .await;
    let page = g
        .send(get("/api/v1/admin/issues").q("limit=1&status=open"), 200)
        .await;
    g.send(
        get("/api/v1/admin/issues").q(&format!("cursor={}", page.s("next_cursor"))),
        200,
    )
    .await;
    g.send(get("/api/v1/admin/issues").q("status=odd"), 400)
        .await;
    g.send(get("/api/v1/admin/issues/summary"), 200).await;
    let one = "/api/v1/admin/issues/{id}";
    g.send(
        patch(one)
            .p("id", &issue)
            .json(json!({"status": "resolved"})),
        200,
    )
    .await;
    g.send(
        patch(one).p("id", &issue).json(json!({"status": "odd"})),
        400,
    )
    .await;
    g.send(get(one).p("id", &issue), 200).await;
    g.send(delete(one).p("id", &issue), 204).await;
    g.report()
}
