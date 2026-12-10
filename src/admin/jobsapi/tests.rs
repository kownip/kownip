//! The Go tests of `internal/admin/jobsapi`.

use std::sync::Arc;

use axum::body::Body;
use axum::extract::Request;
use http::Method;
use http_body_util::BodyExt as _;
use serde_json::{json, Value};
use tower::ServiceExt as _;

use moss_platform::api;
use moss_platform::db::dbtest;
use moss_platform::tasks::{
    self, FailSpec, Job, JobData, LogFilter, LogLine, NewJob, NewTask, Options, Priority,
    Scheduler, Store,
};
use moss_platform::timestamp::Timestamp;

use super::*;

/// A scheduler over a fresh database, its routes mounted, and the store for
/// fixtures. An admin identity is injected for every request, as the server's
/// gate would have put it there.
struct Env {
    router: axum::routing::Router,
    store: Arc<Store>,
    scheduler: Arc<Scheduler>,
    _db: dbtest::TestDb,
}

async fn env() -> Env {
    env_with(false).await
}

/// The same, with the search index's rebuild route mounted when `reindex` is
/// set.
async fn env_with(reindex: bool) -> Env {
    let db = dbtest::open_test_db().await;
    let store = Arc::new(Store::new(db.db().clone()));
    let scheduler = Arc::new(Scheduler::new(
        Arc::clone(&store),
        Options {
            procs: 4,
            ..Options::default()
        },
    ));
    let mut handler = Handler::new(Arc::clone(&scheduler)).with_stream_timings(
        std::time::Duration::from_millis(20),
        std::time::Duration::from_millis(10),
    );
    if reindex {
        let index = Arc::new(crate::search::Index::new(db.db().clone()));
        index.ensure_schema().await.expect("search schema");
        crate::search::tasks::register(&scheduler, &index).expect("register");
        handler = handler.with_reindex(Arc::new(crate::search::Starter::new(Arc::clone(
            &scheduler,
        ))));
    }
    let mut mux = api::Mux::new();
    handler.routes(&mut mux);
    let router = moss_catalog::testing::with_users(mux.router());
    Env {
        router,
        store,
        scheduler,
        _db: db,
    }
}

struct Reply {
    status: u16,
    headers: http::HeaderMap,
    body: Vec<u8>,
}

impl Reply {
    fn json(&self) -> Value {
        serde_json::from_slice(&self.body).unwrap_or(Value::Null)
    }

    fn header(&self, name: http::header::HeaderName) -> String {
        self.headers
            .get(name)
            .and_then(|value| value.to_str().ok())
            .unwrap_or_default()
            .to_string()
    }
}

impl Env {
    async fn call(&self, method: Method, target: &str, body: Option<&str>) -> Reply {
        let mut builder = Request::builder()
            .method(method)
            .uri(target)
            .header("X-User", "root")
            .header("X-Admin", "1")
            .header("X-User", "root");
        if body.is_some() {
            builder = builder.header(http::header::CONTENT_TYPE, "application/json");
        }
        let request = builder
            .body(Body::from(body.unwrap_or_default().to_string()))
            .expect("request");
        let response = self
            .router
            .clone()
            .oneshot(request)
            .await
            .expect("response");
        Reply {
            status: response.status().as_u16(),
            headers: response.headers().clone(),
            body: response
                .into_body()
                .collect()
                .await
                .expect("body")
                .to_bytes()
                .to_vec(),
        }
    }

    async fn get(&self, target: &str) -> Reply {
        self.call(Method::GET, target, None).await
    }

    async fn post(&self, target: &str, body: Option<&str>) -> Reply {
        self.call(Method::POST, target, body).await
    }

    /// A job with `seed` tasks, as a scan would create it.
    async fn job(&self, kind: &str, key: &str, priority: Priority, seed: &[NewTask]) -> Job {
        let (job, _, conflict) = self
            .store
            .insert_job(
                &NewJob {
                    kind: kind.to_string(),
                    key: key.to_string(),
                    subject: None,
                    priority,
                    created_by: "u1".to_string(),
                    params: None,
                },
                seed,
            )
            .await
            .expect("insert job");
        assert!(conflict.is_none());
        job
    }
}

fn probe(key: &str) -> NewTask {
    NewTask {
        kind: "probe".to_string(),
        key: key.to_string(),
        payload: Some(json!({"path": format!("Movies/{key}.mkv"), "file": key})),
        ..NewTask::default()
    }
}

#[tokio::test]
async fn list_jobs_returns_stored_jobs_newest_first_and_filters_by_state() {
    let env = env().await;
    let first = env.job("scan", "lib1", Priority::Normal, &[]).await;
    env.store.cancel_job(&first.id).await.expect("cancel");
    // The port stamps milliseconds where Go kept nanoseconds, so two jobs
    // created back to back can tie and fall back to the random-id tiebreak.
    // Move the clock on so newest-first is decided by `created_at`.
    let base = moss_platform::timestamp::Timestamp::now();
    env.store.set_clock(Arc::new(move || {
        moss_platform::timestamp::Timestamp(base.0 + 1_000)
    }));
    let second = env.job("scan", "lib2", Priority::Normal, &[]).await;

    let reply = env.get("/api/v1/jobs").await;
    assert_eq!(reply.status, 200);
    let body = reply.json();
    let items = body["items"].as_array().expect("items");
    assert_eq!(items.len(), 2);
    assert_eq!(items[0]["id"], second.id);
    assert_eq!(items[1]["id"], first.id);
    assert_eq!(items[0]["state"], "queued");
    assert_eq!(items[1]["state"], "canceled");
    assert_eq!(items[0]["priority"], "normal");
    assert_eq!(items[0]["created_by"], "u1");
    assert!(items[0]["tasks"].is_object());

    let reply = env.get("/api/v1/jobs?state=canceled").await;
    assert_eq!(reply.status, 200);
    let items = reply.json()["items"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    assert_eq!(items.len(), 1);
    assert_eq!(items[0]["id"], first.id);

    let reply = env.get("/api/v1/jobs?state=canceled,queued").await;
    assert_eq!(reply.json()["items"].as_array().map(Vec::len), Some(2));

    let reply = env.get("/api/v1/jobs?state=urgent").await;
    assert_eq!(reply.status, 400);
    assert_eq!(reply.json()["error"]["code"], "invalid_state");
}

#[tokio::test]
async fn get_job_shows_counters_and_failure_and_an_unknown_job_is_404() {
    let env = env().await;
    let job = env
        .job("scan", "lib1", Priority::Normal, &[probe("a"), probe("b")])
        .await;
    let a = env
        .store
        .list_pending()
        .await
        .expect("pending")
        .into_iter()
        .find(|p| p.key == "a")
        .expect("task a");
    env.store
        .claim(&a.id)
        .await
        .expect("claim")
        .expect("claimed");
    env.store
        .fail(
            &a.id,
            &FailSpec {
                error: "bad header".to_string(),
                retry_at: Timestamp::ZERO,
            },
        )
        .await
        .expect("fail");
    env.store
        .update_job(
            &job.id,
            &JobData {
                progress: Some(tasks::to_raw(&json!({"walked": 1}))),
                result: Some(tasks::to_raw(&json!({"added": 4}))),
                warnings: Some(json!(["gap"])),
            },
        )
        .await
        .expect("update");

    let reply = env.get(&format!("/api/v1/jobs/{}", job.id)).await;
    assert_eq!(reply.status, 200);
    let body = reply.json();
    assert_eq!(body["tasks"]["total"], 2);
    assert_eq!(body["tasks"]["failed"], 1);
    assert_eq!(body["tasks"]["done"], 0);
    assert_eq!(body["progress"], json!({"walked": 1}));
    assert_eq!(body["result"], json!({"added": 4}));
    assert_eq!(body["warnings"], json!(["gap"]));
    assert!(body.get("error").is_none());

    let reply = env.get("/api/v1/jobs/missing").await;
    assert_eq!(reply.status, 404);
    assert_eq!(reply.json()["error"]["code"], "not_found");
}

#[tokio::test]
async fn cancel_pause_resume_follow_the_job_state() {
    let env = env().await;
    let job = env
        .job("scan", "lib1", Priority::Normal, &[probe("a")])
        .await;

    // Pause a queued job: 202 with the state as it was when the request arrived.
    let reply = env
        .post(&format!("/api/v1/jobs/{}/pause", job.id), None)
        .await;
    assert_eq!(reply.status, 202);
    assert_eq!(reply.json()["id"], job.id);
    assert_eq!(
        env.store.get_job(&job.id).await.expect("job").state,
        tasks::JobState::Paused
    );

    // Pausing a paused job is 409 not_running, with the job in the details.
    let reply = env
        .post(&format!("/api/v1/jobs/{}/pause", job.id), None)
        .await;
    assert_eq!(reply.status, 409);
    let body = reply.json();
    assert_eq!(body["error"]["code"], "not_running");
    assert_eq!(body["error"]["message"], "job is already paused");
    assert_eq!(body["error"]["details"]["id"], job.id);

    let reply = env
        .post(&format!("/api/v1/jobs/{}/resume", job.id), None)
        .await;
    assert_eq!(reply.status, 202);
    assert_eq!(
        env.store.get_job(&job.id).await.expect("job").state,
        tasks::JobState::Queued
    );

    // Resuming an unpaused job is 409 not_paused.
    let reply = env
        .post(&format!("/api/v1/jobs/{}/resume", job.id), None)
        .await;
    assert_eq!(reply.status, 409);
    assert_eq!(reply.json()["error"]["code"], "not_paused");
    assert_eq!(
        reply.json()["error"]["message"],
        "job is queued, not paused"
    );

    let reply = env
        .post(&format!("/api/v1/jobs/{}/cancel", job.id), None)
        .await;
    assert_eq!(reply.status, 202);
    assert_eq!(
        env.store.get_job(&job.id).await.expect("job").state,
        tasks::JobState::Canceled
    );
    // Canceling a canceled job is 409 not_running.
    let reply = env
        .post(&format!("/api/v1/jobs/{}/cancel", job.id), None)
        .await;
    assert_eq!(reply.status, 409);
    assert_eq!(reply.json()["error"]["code"], "not_running");

    // An unknown job is 404 for every control.
    for action in ["cancel", "pause", "resume", "promote"] {
        let reply = env
            .post(&format!("/api/v1/jobs/missing/{action}"), None)
            .await;
        assert_eq!(reply.status, 404, "{action}");
    }
}

#[tokio::test]
async fn promote_raises_a_job_and_never_lowers_it() {
    let env = env().await;
    let job = env
        .job("scan", "lib1", Priority::Background, &[probe("a")])
        .await;

    let reply = env
        .post(&format!("/api/v1/jobs/{}/promote", job.id), None)
        .await;
    assert_eq!(reply.status, 200);
    assert_eq!(reply.json()["priority"], "requested");
    assert_eq!(
        env.store.get_job(&job.id).await.expect("job").priority,
        Priority::Requested
    );

    // A lower level is accepted and changes nothing.
    let reply = env
        .post(
            &format!("/api/v1/jobs/{}/promote", job.id),
            Some(r#"{"priority":"idle"}"#),
        )
        .await;
    assert_eq!(reply.status, 200);
    assert_eq!(reply.json()["priority"], "requested");

    let reply = env
        .post(
            &format!("/api/v1/jobs/{}/promote", job.id),
            Some(r#"{"priority":"urgent"}"#),
        )
        .await;
    assert_eq!(reply.status, 400);
    assert_eq!(reply.json()["error"]["code"], "invalid_priority");
}

#[tokio::test]
async fn job_tasks_lists_failed_tasks_with_label_and_error_and_rejects_bad_input() {
    let env = env().await;
    let job = env
        .job("scan", "lib1", Priority::Normal, &[probe("a"), probe("b")])
        .await;
    let pending = env.store.list_pending().await.expect("pending");
    let a = pending.iter().find(|p| p.key == "a").expect("a").id.clone();
    env.store.claim(&a).await.expect("claim").expect("claimed");
    env.store
        .fail(
            &a,
            &FailSpec {
                error: "bad header".to_string(),
                retry_at: Timestamp::ZERO,
            },
        )
        .await
        .expect("fail");

    let reply = env.get(&format!("/api/v1/jobs/{}/tasks", job.id)).await;
    assert_eq!(reply.status, 200);
    let items = reply.json()["items"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    assert_eq!(items.len(), 1);
    assert_eq!(items[0]["kind"], "probe");
    assert_eq!(items[0]["state"], "failed");
    assert_eq!(items[0]["label"], "Movies/a.mkv");
    assert_eq!(items[0]["last_error"], "bad header");
    assert_eq!(items[0]["max_attempts"], 3);

    // A pending task is listed by state.
    let reply = env
        .get(&format!("/api/v1/jobs/{}/tasks?state=pending", job.id))
        .await;
    assert_eq!(reply.status, 200);
    assert_eq!(reply.json()["items"].as_array().map(Vec::len), Some(1));

    let reply = env
        .get(&format!("/api/v1/jobs/{}/tasks?state=weird", job.id))
        .await;
    assert_eq!(reply.status, 400);
    assert_eq!(reply.json()["error"]["code"], "invalid_state");
    let reply = env
        .get(&format!("/api/v1/jobs/{}/tasks?limit=0", job.id))
        .await;
    assert_eq!(reply.status, 400);
    assert_eq!(reply.json()["error"]["code"], "invalid_limit");
    let reply = env.get("/api/v1/jobs/missing/tasks").await;
    assert_eq!(reply.status, 404);
}

#[tokio::test]
async fn get_task_and_retry_task() {
    let env = env().await;
    let job = env
        .job("scan", "lib1", Priority::Normal, &[probe("a")])
        .await;
    let id = env.store.list_pending().await.expect("pending")[0]
        .id
        .clone();

    let reply = env.get(&format!("/api/v1/tasks/{id}")).await;
    assert_eq!(reply.status, 200);
    assert_eq!(reply.json()["state"], "pending");
    assert_eq!(reply.json()["aged"], false);

    // A pending task cannot be retried.
    let reply = env.post(&format!("/api/v1/tasks/{id}/retry"), None).await;
    assert_eq!(reply.status, 409);
    assert_eq!(reply.json()["error"]["code"], "not_failed");

    env.store.claim(&id).await.expect("claim").expect("claimed");
    env.store
        .fail(
            &id,
            &FailSpec {
                error: "x".to_string(),
                retry_at: Timestamp::ZERO,
            },
        )
        .await
        .expect("fail");
    let reply = env.post(&format!("/api/v1/tasks/{id}/retry"), None).await;
    assert_eq!(reply.status, 202);
    assert_eq!(reply.json()["state"], "pending");
    assert_eq!(reply.json()["priority"], "requested");
    let task = env.store.get_task(&id).await.expect("task");
    assert_eq!(task.attempts, 0);
    assert_eq!(task.job_id, job.id);

    let reply = env.get("/api/v1/tasks/missing").await;
    assert_eq!(reply.status, 404);
    let reply = env.post("/api/v1/tasks/missing/retry", None).await;
    assert_eq!(reply.status, 404);
}

#[tokio::test]
async fn queue_reports_lanes_pending_and_running_tasks() {
    let env = env().await;
    let body = env.get("/api/v1/admin/queue").await;
    assert_eq!(body.status, 200);
    let json = body.json();
    let lanes = json["lanes"].as_array().cloned().unwrap_or_default();
    let names: Vec<&str> = lanes
        .iter()
        .filter_map(|lane| lane["name"].as_str())
        .collect();
    assert_eq!(
        names,
        vec![
            "cpu",
            "disk",
            "prefetch",
            "prefetch_now",
            "segments",
            "segments_now",
            "tmdb",
            "workers"
        ]
    );
    assert_eq!(json["pending"]["idle"], 0);
    assert_eq!(json["pending"]["requested"], 0);
    assert_eq!(json["running"], 0);
    assert_eq!(json["running_tasks"], json!([]));

    // With a scheduler running one blocked task, the queue sees it.
    let started = Arc::new(tokio::sync::Notify::new());
    let release = Arc::new(tokio::sync::Notify::new());
    let scheduler = Arc::clone(&env.scheduler);
    let notify = Arc::clone(&started);
    let gate = Arc::clone(&release);
    scheduler
        .register(tasks::Kind::new("probe", move |_task, _rt| {
            let notify = Arc::clone(&notify);
            let gate = Arc::clone(&gate);
            Box::pin(async move {
                notify.notify_waiters();
                gate.notified().await;
                Ok(())
            })
        }))
        .expect("register");
    let cancel = tokio_util::sync::CancellationToken::new();
    let running_scheduler = Arc::clone(&scheduler);
    let run_cancel = cancel.clone();
    let runner = tokio::spawn(async move { running_scheduler.run(run_cancel).await });
    env.job("probe", "job1", Priority::Requested, &[probe("x")])
        .await;
    scheduler.wake();
    tokio::time::timeout(std::time::Duration::from_secs(5), started.notified())
        .await
        .expect("task started");

    let body = env.get("/api/v1/admin/queue").await;
    let json = body.json();
    assert_eq!(json["running"], 1);
    let running = json["running_tasks"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    assert_eq!(running.len(), 1);
    assert_eq!(running[0]["kind"], "probe");
    assert_eq!(running[0]["key"], "x");

    release.notify_waiters();
    cancel.cancel();
    let _ = tokio::time::timeout(std::time::Duration::from_secs(5), runner).await;
}

#[tokio::test]
async fn job_logs_page_and_poll_with_after() {
    let env = env().await;
    let job = env.job("scan", "lib1", Priority::Normal, &[]).await;
    let line = |i: i64| LogLine {
        level: "info".to_string(),
        message: format!("m{i}"),
        attrs: Some(json!({"n": i})),
        ..LogLine::default()
    };
    env.store
        .append_logs(&job.id, &[line(1), line(2), line(3)], 4)
        .await
        .expect("logs");
    env.store
        .append_logs(&job.id, &[line(4), line(5)], 4)
        .await
        .expect("logs");

    let reply = env.get(&format!("/api/v1/jobs/{}/logs", job.id)).await;
    assert_eq!(reply.status, 200);
    let body = reply.json();
    let items = body["items"].as_array().cloned().unwrap_or_default();
    // Retention kept the newest four lines: 2..5.
    assert_eq!(items.len(), 4);
    assert_eq!(items[0]["seq"], 2);
    assert_eq!(items[0]["message"], "m2");
    assert_eq!(items[0]["fields"], json!({"n": 2}));
    assert!(items[0]["time"].is_string());
    assert_eq!(body["next"], 5);
    assert_eq!(body["dropped"], 1);

    let reply = env
        .get(&format!("/api/v1/jobs/{}/logs?after=3&limit=1", job.id))
        .await;
    assert_eq!(reply.status, 200);
    let body = reply.json();
    assert_eq!(body["items"].as_array().map(Vec::len), Some(1));
    assert_eq!(body["items"][0]["seq"], 4);
    assert_eq!(body["next"], 4);

    // A trim between pages is reported as dropped lines.
    env.store
        .append_logs(&job.id, &[line(6), line(7), line(8)], 4)
        .await
        .expect("logs");
    let reply = env
        .get(&format!("/api/v1/jobs/{}/logs?after=1", job.id))
        .await;
    let body = reply.json();
    // Retention kept 5..8; after=1 asks from 2, so 2, 3 and 4 were trimmed.
    assert_eq!(body["dropped"], 3);
    assert_eq!(body["items"][0]["seq"], 5);

    for target in [
        format!("/api/v1/jobs/{}/logs?after=-1", job.id),
        format!("/api/v1/jobs/{}/logs?after=x", job.id),
        format!("/api/v1/jobs/{}/logs?limit=0", job.id),
        format!("/api/v1/jobs/{}/logs?cursor=%%%", job.id),
    ] {
        let reply = env.get(&target).await;
        assert_eq!(reply.status, 400, "{target}");
    }
    let reply = env.get("/api/v1/jobs/missing/logs").await;
    assert_eq!(reply.status, 404);
}

/// Reads the first `at_least` bytes of a stream without waiting for it to end.
async fn read_some(response: axum::response::Response, at_least: usize) -> Vec<u8> {
    let mut body = response.into_body();
    let mut out = Vec::new();
    while out.len() < at_least {
        match body.frame().await {
            Some(Ok(frame)) => {
                if let Some(data) = frame.data_ref() {
                    out.extend_from_slice(data);
                }
            }
            _ => break,
        }
    }
    out
}

async fn stream_body(reply: axum::response::Response) -> Vec<u8> {
    reply
        .into_body()
        .collect()
        .await
        .expect("body")
        .to_bytes()
        .to_vec()
}

#[tokio::test]
async fn job_log_stream_sends_stored_lines_then_end_for_a_finished_job() {
    let env = env().await;
    let job = env.job("scan", "lib1", Priority::Normal, &[]).await;
    env.store
        .append_logs(
            &job.id,
            &[LogLine {
                level: "warn".to_string(),
                message: "careful".to_string(),
                attrs: Some(json!({"task": "t1"})),
                ..LogLine::default()
            }],
            0,
        )
        .await
        .expect("logs");
    env.store.cancel_job(&job.id).await.expect("cancel");

    let request = Request::builder()
        .method(Method::GET)
        .uri(format!("/api/v1/jobs/{}/logs", job.id))
        .header("X-User", "root")
        .header("X-Admin", "1")
        .header(http::header::ACCEPT, "text/event-stream")
        .body(Body::empty())
        .expect("request");
    let response = env.router.clone().oneshot(request).await.expect("response");
    assert_eq!(response.status(), 200);
    assert_eq!(
        response
            .headers()
            .get(http::header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok()),
        Some("text/event-stream")
    );
    assert_eq!(
        response
            .headers()
            .get(http::header::CACHE_CONTROL)
            .and_then(|v| v.to_str().ok()),
        Some("no-cache")
    );
    let body = tokio::time::timeout(std::time::Duration::from_secs(5), stream_body(response))
        .await
        .expect("stream ends for a finished job");
    let text = String::from_utf8(body).expect("utf8");
    assert_eq!(
        text,
        "id: 1\nevent: log\ndata: {\"seq\":1,\"time\":\"<timestamp>\",\"level\":\"warn\",\"message\":\"careful\",\"fields\":{\"task\":\"t1\"}}\n\n\
         event: end\ndata: {\"state\":\"canceled\"}\n\n"
            .replace("<timestamp>", &log_time(&env, &job.id).await)
    );
}

/// The stored line's timestamp, as the stream prints it.
async fn log_time(env: &Env, job_id: &str) -> String {
    let line = env
        .store
        .job_logs(job_id, 0, 1)
        .await
        .expect("logs")
        .into_iter()
        .next()
        .expect("a line");
    line.at.rfc3339_nano()
}

#[tokio::test]
async fn job_log_stream_announces_dropped_lines_first() {
    let env = env().await;
    let job = env.job("scan", "lib1", Priority::Normal, &[]).await;
    let line = |i: i64| LogLine {
        level: "info".to_string(),
        message: format!("m{i}"),
        ..LogLine::default()
    };
    env.store
        .append_logs(&job.id, &[line(1), line(2), line(3)], 2)
        .await
        .expect("logs");
    env.store.cancel_job(&job.id).await.expect("cancel");

    // after=0, but the retained log starts at seq 2: one line was dropped.
    let request = Request::builder()
        .method(Method::GET)
        .uri(format!("/api/v1/jobs/{}/logs", job.id))
        .header("X-User", "root")
        .header("X-Admin", "1")
        .header(http::header::ACCEPT, "text/event-stream")
        .body(Body::empty())
        .expect("request");
    let response = env.router.clone().oneshot(request).await.expect("response");
    let text = String::from_utf8(
        tokio::time::timeout(std::time::Duration::from_secs(5), stream_body(response))
            .await
            .expect("end"),
    )
    .expect("utf8");
    assert!(
        text.starts_with("event: dropped\ndata: {\"dropped\":1}\n\n"),
        "{text}"
    );

    // Last-Event-ID resumes after that sequence.
    let request = Request::builder()
        .method(Method::GET)
        .uri(format!("/api/v1/jobs/{}/logs", job.id))
        .header("X-User", "root")
        .header("X-Admin", "1")
        .header(http::header::ACCEPT, "text/event-stream")
        .header("Last-Event-ID", "2")
        .body(Body::empty())
        .expect("request");
    let response = env.router.clone().oneshot(request).await.expect("response");
    let text = String::from_utf8(
        tokio::time::timeout(std::time::Duration::from_secs(5), stream_body(response))
            .await
            .expect("end"),
    )
    .expect("utf8");
    assert!(!text.contains("event: dropped"), "{text}");
    assert!(text.contains("id: 3\n"), "{text}");

    // A bad Last-Event-ID is a 400 before any event.
    let request = Request::builder()
        .method(Method::GET)
        .uri(format!("/api/v1/jobs/{}/logs", job.id))
        .header("X-User", "root")
        .header("X-Admin", "1")
        .header(http::header::ACCEPT, "text/event-stream")
        .header("Last-Event-ID", "x")
        .body(Body::empty())
        .expect("request");
    let response = env.router.clone().oneshot(request).await.expect("response");
    assert_eq!(response.status(), 400);
    let body = stream_body(response).await;
    let json: Value = serde_json::from_slice(&body).expect("json");
    assert_eq!(json["error"]["code"], "invalid_last_event_id");
}

#[tokio::test]
async fn queue_log_stream_filters_by_level_and_rejects_a_bad_one() {
    let env = env().await;
    let reply = env.get("/api/v1/admin/queue/logs/stream?level=loud").await;
    assert_eq!(reply.status, 400);
    assert_eq!(reply.json()["error"]["code"], "invalid_level");

    // A quiet stream writes a keepalive comment first; the body is only read
    // for a moment, so the connection is dropped rather than waited on.
    let request = Request::builder()
        .method(Method::GET)
        .uri("/api/v1/admin/queue/logs/stream")
        .header("X-User", "root")
        .header("X-Admin", "1")
        .header(http::header::ACCEPT, "text/event-stream")
        .body(Body::empty())
        .expect("request");
    let response = env.router.clone().oneshot(request).await.expect("response");
    assert_eq!(response.status(), 200);
    assert_eq!(
        response
            .headers()
            .get(http::header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok()),
        Some("text/event-stream")
    );
    let body =
        tokio::time::timeout(std::time::Duration::from_millis(200), stream_body(response)).await;
    // The stream stays open when no line arrives; a timeout drops it, and a
    // completed body must end with the comment if the heartbeat fired first.
    if let Ok(bytes) = body {
        let text = String::from_utf8(bytes).expect("utf8");
        assert!(
            text.is_empty() || text.starts_with(": keepalive\n\n"),
            "{text}"
        );
    }
}

#[tokio::test]
async fn queue_log_stream_replays_and_follows_live_lines_at_every_level() {
    let env = env().await;
    // Publish through the hub the way a running task does.
    let filter = LogFilter::default();
    let _ = filter;
    env.scheduler
        .publish_for_test(
            tasks::LogEvent {
                line: LogLine {
                    seq: 0,
                    at: Timestamp(1_700_000_000_000),
                    level: "info".to_string(),
                    message: "walking".to_string(),
                    attrs: None,
                },
                job_id: "job1".to_string(),
                task_id: "task1".to_string(),
                kind: "scan.walk".to_string(),
                key: "lib1".to_string(),
            },
            false,
        )
        .await;
    let request = Request::builder()
        .method(Method::GET)
        .uri("/api/v1/admin/queue/logs/stream?level=info")
        .header("X-User", "root")
        .header("X-Admin", "1")
        .header(http::header::ACCEPT, "text/event-stream")
        .body(Body::empty())
        .expect("request");
    let response = env.router.clone().oneshot(request).await.expect("response");
    let body = read_some(response, 1).await;
    let text = String::from_utf8(body).expect("utf8");
    assert!(
        text.starts_with("event: log\ndata: {\"seq\":0,"),
        "replayed line: {text}"
    );
    assert!(text.contains("\"job_id\":\"job1\""), "{text}");
    assert!(text.contains("\"task_id\":\"task1\""), "{text}");
    assert!(text.contains("\"kind\":\"scan.walk\""), "{text}");
}

#[tokio::test]
async fn optional_routes_are_registered_only_for_their_collaborators() {
    // A handler with no collaborators serves the base routes and nothing else.
    let env = env().await;
    let body = env.get("/api/v1/jobs").await;
    assert_eq!(body.status, 200);
    let reply = env.post("/api/v1/libraries/lib1/scan", None).await;
    assert_eq!(reply.status, 404);
    let reply = env.get("/api/v1/libraries/lib1/files").await;
    assert_eq!(reply.status, 404);

    let mux = {
        let mut mux = api::Mux::new();
        Handler::new(Arc::clone(&env.scheduler)).routes(&mut mux);
        mux.routes()
    };
    let base = [
        "GET /api/v1/jobs",
        "GET /api/v1/jobs/{id}",
        "GET /api/v1/jobs/{id}/logs",
        "GET /api/v1/jobs/{id}/tasks",
        "POST /api/v1/jobs/{id}/cancel",
        "POST /api/v1/jobs/{id}/pause",
        "POST /api/v1/jobs/{id}/resume",
        "POST /api/v1/jobs/{id}/promote",
        "GET /api/v1/tasks/{id}",
        "POST /api/v1/tasks/{id}/retry",
        "GET /api/v1/admin/queue",
        "GET /api/v1/admin/queue/logs/stream",
    ];
    let mut expected: Vec<String> = base.iter().map(|r| r.to_string()).collect();
    expected.sort();
    assert_eq!(mux, expected);
}

#[tokio::test]
async fn retry_of_a_task_that_is_not_failed_is_409() {
    let env = env().await;
    env.job("scan", "lib1", Priority::Normal, &[probe("a")])
        .await;
    let id = env.store.list_pending().await.expect("pending")[0]
        .id
        .clone();
    let reply = env.post(&format!("/api/v1/tasks/{id}/retry"), None).await;
    assert_eq!(reply.status, 409);
    assert_eq!(reply.json()["error"]["code"], "not_failed");
    assert_eq!(reply.json()["error"]["message"], "task is not failed");
}

#[tokio::test]
async fn job_logs_report_trimmed_lines_as_dropped() {
    let env = env().await;
    let job = env.job("scan", "lib1", Priority::Normal, &[]).await;
    let line = |i: i64| LogLine {
        level: "info".to_string(),
        message: format!("m{i}"),
        ..LogLine::default()
    };
    // Keep two lines: seq 1 and 2 are trimmed before the page is read.
    env.store
        .append_logs(&job.id, &[line(1), line(2), line(3), line(4)], 2)
        .await
        .expect("logs");
    let reply = env
        .get(&format!("/api/v1/jobs/{}/logs?after=0", job.id))
        .await;
    assert_eq!(reply.status, 200);
    let body = reply.json();
    assert_eq!(body["dropped"], 2);
    assert_eq!(body["items"].as_array().map(Vec::len), Some(2), "{body}");
    assert_eq!(body["items"][0]["seq"], 3);
}

#[tokio::test]
async fn job_logs_reject_bad_query_and_unknown_job() {
    let env = env().await;
    let job = env.job("scan", "lib1", Priority::Normal, &[]).await;
    for (target, code) in [
        (
            format!("/api/v1/jobs/{}/logs?after=-1", job.id),
            "invalid_after",
        ),
        (
            format!("/api/v1/jobs/{}/logs?after=x", job.id),
            "invalid_after",
        ),
        (
            format!("/api/v1/jobs/{}/logs?limit=0", job.id),
            "invalid_limit",
        ),
        (
            format!("/api/v1/jobs/{}/logs?cursor=%%%", job.id),
            "invalid_query_string",
        ),
    ] {
        let reply = env.get(&target).await;
        assert_eq!(reply.status, 400, "{target}");
        assert_eq!(reply.json()["error"]["code"], code, "{target}");
    }
    let reply = env.get("/api/v1/jobs/missing/logs").await;
    assert_eq!(reply.status, 404);
    assert_eq!(reply.json()["error"]["code"], "not_found");
}

#[tokio::test]
async fn job_log_stream_resumes_after_last_event_id() {
    let env = env().await;
    let job = env.job("scan", "lib1", Priority::Normal, &[]).await;
    let line = |i: i64| LogLine {
        level: "info".to_string(),
        message: format!("m{i}"),
        ..LogLine::default()
    };
    env.store
        .append_logs(&job.id, &[line(1), line(2), line(3)], 0)
        .await
        .expect("logs");
    env.store.cancel_job(&job.id).await.expect("cancel");
    let request = Request::builder()
        .method(Method::GET)
        .uri(format!("/api/v1/jobs/{}/logs", job.id))
        .header("X-User", "root")
        .header("X-Admin", "1")
        .header(http::header::ACCEPT, "text/event-stream")
        .header("Last-Event-ID", "2")
        .body(Body::empty())
        .expect("request");
    let response = env.router.clone().oneshot(request).await.expect("response");
    let text = String::from_utf8(
        tokio::time::timeout(std::time::Duration::from_secs(5), stream_body(response))
            .await
            .expect("end"),
    )
    .expect("utf8");
    assert!(!text.contains("id: 1\n"), "{text}");
    assert!(text.contains("id: 3\n"), "{text}");
    assert!(text.contains("event: end"), "{text}");
}

#[tokio::test]
async fn job_log_stream_rejects_a_bad_last_event_id_before_any_event() {
    let env = env().await;
    let job = env.job("scan", "lib1", Priority::Normal, &[]).await;
    let request = Request::builder()
        .method(Method::GET)
        .uri(format!("/api/v1/jobs/{}/logs", job.id))
        .header("X-User", "root")
        .header("X-Admin", "1")
        .header(http::header::ACCEPT, "text/event-stream")
        .header("Last-Event-ID", "x")
        .body(Body::empty())
        .expect("request");
    let response = env.router.clone().oneshot(request).await.expect("response");
    assert_eq!(response.status(), 400);
    let body = stream_body(response).await;
    let json: Value = serde_json::from_slice(&body).expect("json");
    assert_eq!(json["error"]["code"], "invalid_last_event_id");
}

#[tokio::test]
async fn queue_log_stream_keeps_alive_when_quiet() {
    let env = env().await;
    let request = Request::builder()
        .method(Method::GET)
        .uri("/api/v1/admin/queue/logs/stream")
        .header("X-User", "root")
        .header("X-Admin", "1")
        .header(http::header::ACCEPT, "text/event-stream")
        .body(Body::empty())
        .expect("request");
    let response = env.router.clone().oneshot(request).await.expect("response");
    // The heartbeat is 20 ms in this harness. Go's ticker first fires after a
    // whole interval, so a quiet stream sends nothing before then (parity #79
    // was the immediate first tick); the first bytes are the comment line,
    // exactly Go's `": keepalive\n\n"`.
    let mut body = response.into_body();
    let early = tokio::time::timeout(std::time::Duration::from_millis(8), body.frame()).await;
    assert!(
        early.is_err(),
        "a keepalive arrived before the heartbeat interval"
    );
    let frame = tokio::time::timeout(std::time::Duration::from_secs(5), body.frame())
        .await
        .expect("the keepalive did not arrive")
        .expect("frame")
        .expect("frame");
    assert_eq!(
        frame.data_ref().map(|data| data.to_vec()),
        Some(b": keepalive\n\n".to_vec())
    );
}

// --- a stream that follows a running job -----------------------------------

/// One server-sent event, as the tests read them: the `event:` name (":" for a
/// comment) and the `data:` line.
struct SseEvent {
    name: String,
    data: String,
}

/// Reads a response body one event at a time, so a test can wait for an event
/// while the stream is still open.
struct SseReader {
    body: Body,
    buffer: Vec<u8>,
}

impl SseReader {
    fn new(body: Body) -> SseReader {
        SseReader {
            body,
            buffer: Vec::new(),
        }
    }

    /// The next event, or `None` once the body ends.
    async fn next(&mut self) -> Option<SseEvent> {
        loop {
            if let Some(index) = self.buffer.windows(2).position(|window| window == b"\n\n") {
                let block = String::from_utf8(self.buffer[..index].to_vec()).expect("utf8");
                self.buffer.drain(..index + 2);
                return Some(parse_event(&block));
            }
            let frame =
                match tokio::time::timeout(std::time::Duration::from_secs(5), self.body.frame())
                    .await
                {
                    Ok(Some(Ok(frame))) => frame,
                    Ok(Some(Err(error))) => panic!("stream body: {error}"),
                    Ok(None) => return None,
                    Err(_) => panic!("timed out waiting for an event"),
                };
            if let Ok(data) = frame.into_data() {
                self.buffer.extend_from_slice(&data);
            }
        }
    }
}

/// Parses one event block, as Go's test helper does.
fn parse_event(block: &str) -> SseEvent {
    let mut event = SseEvent {
        name: String::new(),
        data: String::new(),
    };
    for line in block.split('\n') {
        if line.starts_with(':') {
            event.name = ":".to_string();
        } else if let Some(rest) = line.strip_prefix("event: ") {
            event.name = rest.to_string();
        } else if let Some(rest) = line.strip_prefix("data: ") {
            event.data = rest.to_string();
        }
    }
    event
}

#[tokio::test]
async fn job_log_stream_stays_open_for_a_running_job_and_ends_on_cancel() {
    let db = dbtest::open_test_db().await;
    let store = Arc::new(Store::new(db.db().clone()));
    let scheduler = Arc::new(Scheduler::new(
        Arc::clone(&store),
        Options {
            procs: 4,
            ..Options::default()
        },
    ));
    // A handler that keeps its job running until the job is canceled.
    scheduler
        .register(tasks::Kind::new(
            "reindex",
            |_task, runtime: tasks::Runtime| {
                Box::pin(async move {
                    runtime.cancel_token().cancelled().await;
                    Err(tasks::TaskFailure::plain("context canceled"))
                })
            },
        ))
        .expect("register");
    let run_cancel = tokio_util::sync::CancellationToken::new();
    let runner = Arc::clone(&scheduler);
    let token = run_cancel.clone();
    let running = tokio::spawn(async move { runner.run(token).await });

    let handler = Handler::new(Arc::clone(&scheduler)).with_stream_timings(
        std::time::Duration::from_millis(20),
        std::time::Duration::from_millis(10),
    );
    let mut mux = api::Mux::new();
    handler.routes(&mut mux);
    let router = moss_catalog::testing::with_users(mux.router());

    let (job, _) = scheduler
        .start_job(
            &NewJob {
                kind: "reindex".to_string(),
                key: "open".to_string(),
                priority: Priority::Normal,
                ..NewJob::default()
            },
            vec![NewTask::new("reindex", "open")],
        )
        .await
        .expect("start job");
    // The job is running as soon as its argument is dispatched.
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    loop {
        let job_now = store.get_job(&job.id).await.expect("job");
        if job_now.state == tasks::JobState::Running {
            break;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "timed out waiting for the job to run: {:?}",
            job_now.state
        );
        tokio::time::sleep(std::time::Duration::from_millis(1)).await;
    }

    let request = Request::builder()
        .method(Method::GET)
        .uri(format!("/api/v1/jobs/{}/logs", job.id))
        .header("X-User", "root")
        .header("X-Admin", "1")
        .header(http::header::ACCEPT, "text/event-stream")
        .body(Body::empty())
        .expect("request");
    let response = router.clone().oneshot(request).await.expect("response");
    assert_eq!(response.status(), 200);
    let mut stream = SseReader::new(response.into_body());
    let first = stream
        .next()
        .await
        .expect("the stream closed while the job was running");
    assert_eq!(
        first.name, ":",
        "first event = {} {:?}, want a keepalive while the job runs",
        first.name, first.data
    );

    let request = Request::builder()
        .method(Method::POST)
        .uri(format!("/api/v1/jobs/{}/cancel", job.id))
        .header("X-User", "root")
        .header("X-Admin", "1")
        .body(Body::empty())
        .expect("request");
    let response = router.clone().oneshot(request).await.expect("response");
    assert_eq!(response.status(), 202);

    let mut last = None;
    while let Some(event) = stream.next().await {
        last = Some(event);
    }
    let last = last.expect("the stream ended without an end event");
    assert_eq!(
        (last.name.as_str(), last.data.as_str()),
        ("end", "{\"state\":\"canceled\"}"),
        "last event = {} {:?}, want end canceled",
        last.name,
        last.data
    );

    scheduler.close().await;
    run_cancel.cancel();
    let _ = running.await;
}

// --- the step 5 collaborators -------------------------------------------
//
// The routes appear only when their collaborator is set, so these tests bring
// fakes: a scan starter and a metadata starter that create real jobs in the
// task store, a library reader, a title reader and a failed-probe reader.

use std::collections::BTreeMap;
use std::sync::Mutex;

use moss_catalog::{Library, VideoFile};

struct FakeScans {
    store: Arc<Store>,
    known: Vec<String>,
}

impl ScanStarter for FakeScans {
    fn start<'a>(
        &'a self,
        library_id: &'a str,
        created_by: &'a str,
    ) -> JobFuture<'a, moss_catalog::Result<(Job, bool)>> {
        Box::pin(async move {
            if !self.known.iter().any(|id| id == library_id) {
                return Err(moss_catalog::Error::NotFound);
            }
            let (job, result, conflict) = self
                .store
                .insert_job(
                    &NewJob {
                        kind: "scan".to_string(),
                        key: library_id.to_string(),
                        subject: None,
                        priority: Priority::Requested,
                        created_by: created_by.to_string(),
                        params: None,
                    },
                    &[NewTask::new("scan.walk", library_id)],
                )
                .await
                .map_err(|e| moss_catalog::Error::Message(e.to_string()))?;
            let promoted = conflict.is_some();
            let _ = result;
            Ok((job, promoted))
        })
    }

    fn latest<'a>(
        &'a self,
        library_id: &'a str,
    ) -> JobFuture<'a, moss_catalog::Result<Option<Job>>> {
        Box::pin(async move {
            self.store
                .latest_job("scan", library_id)
                .await
                .map_err(|e| moss_catalog::Error::Message(e.to_string()))
        })
    }
}

struct FakeMetadata {
    store: Arc<Store>,
    known: Vec<String>,
    refreshed: Mutex<Vec<crate::metadata::TitleRef>>,
}

impl MetadataStarter for FakeMetadata {
    fn start_library<'a>(
        &'a self,
        library_id: &'a str,
        priority: Priority,
        created_by: &'a str,
    ) -> JobFuture<'a, moss_catalog::Result<(Job, bool)>> {
        Box::pin(async move {
            if !self.known.iter().any(|id| id == library_id) {
                return Err(moss_catalog::Error::NotFound);
            }
            let (job, _, conflict) = self
                .store
                .insert_job(
                    &NewJob {
                        kind: "metadata".to_string(),
                        key: library_id.to_string(),
                        subject: None,
                        priority,
                        created_by: created_by.to_string(),
                        params: None,
                    },
                    &[NewTask::new("metadata.movie", library_id)],
                )
                .await
                .map_err(|e| moss_catalog::Error::Message(e.to_string()))?;
            // Claim the seed task so the job reads as running, as a worker
            // would have done.
            if let Ok(pending) = self
                .store
                .job_tasks(&job.id, tasks::TaskState::Pending, 1)
                .await
            {
                if let Some(task) = pending.first() {
                    let _ = self.store.claim(&task.id).await;
                }
            }
            let job = self
                .store
                .get_job(&job.id)
                .await
                .map_err(|e| moss_catalog::Error::Message(e.to_string()))?;
            Ok((job, conflict.is_some()))
        })
    }

    fn refresh_title<'a>(
        &'a self,
        kind: &'a str,
        id: &'a str,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = moss_catalog::Result<()>> + Send + 'a>>
    {
        Box::pin(async move {
            if let Ok(mut refreshed) = self.refreshed.lock() {
                refreshed.push(crate::metadata::TitleRef {
                    kind: kind.to_string(),
                    id: id.to_string(),
                });
            }
            Ok(())
        })
    }

    fn latest_library<'a>(
        &'a self,
        library_id: &'a str,
    ) -> JobFuture<'a, moss_catalog::Result<Option<Job>>> {
        Box::pin(async move {
            self.store
                .latest_job("metadata", library_id)
                .await
                .map_err(|e| moss_catalog::Error::Message(e.to_string()))
        })
    }
}

#[derive(Default)]
struct FakeTitles {
    links: Mutex<BTreeMap<String, Vec<TitleLinkRef>>>,
    exists: Mutex<Vec<String>>,
}

impl Titles for FakeTitles {
    fn title_exists<'a>(
        &'a self,
        id: &'a str,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = moss_catalog::Result<()>> + Send + 'a>>
    {
        Box::pin(async move {
            if self
                .exists
                .lock()
                .map(|ids| ids.iter().any(|known| known == id))
                .unwrap_or(false)
            {
                Ok(())
            } else {
                Err(moss_catalog::Error::NotFound)
            }
        })
    }

    fn title_links<'a>(
        &'a self,
        id: &'a str,
    ) -> std::pin::Pin<
        Box<dyn std::future::Future<Output = moss_catalog::Result<Vec<TitleLinkRef>>> + Send + 'a>,
    > {
        Box::pin(async move {
            Ok(self
                .links
                .lock()
                .ok()
                .and_then(|links| links.get(id).cloned())
                .unwrap_or_default())
        })
    }
}

#[derive(Default)]
struct FakeLibraries {
    libraries: BTreeMap<String, Library>,
    files: Vec<VideoFile>,
    unknown_file: Option<String>,
}

impl Libraries for FakeLibraries {
    fn get_library<'a>(&'a self, id: &'a str) -> JobFuture<'a, moss_catalog::Result<Library>> {
        Box::pin(async move {
            self.libraries
                .get(id)
                .cloned()
                .ok_or(moss_catalog::Error::NotFound)
        })
    }

    fn get_video_file<'a>(&'a self, id: &'a str) -> JobFuture<'a, moss_catalog::Result<VideoFile>> {
        Box::pin(async move {
            if self.unknown_file.as_deref() == Some(id) {
                return Err(moss_catalog::Error::NotFound);
            }
            self.files
                .iter()
                .find(|file| file.id == id)
                .cloned()
                .ok_or(moss_catalog::Error::NotFound)
        })
    }

    fn unprobed_files<'a>(
        &'a self,
        library_id: &'a str,
        after: &'a str,
        limit: i64,
    ) -> JobFuture<'a, moss_catalog::Result<(Vec<VideoFile>, i64)>> {
        Box::pin(async move {
            if !self.libraries.contains_key(library_id) {
                return Err(moss_catalog::Error::NotFound);
            }
            let all: Vec<VideoFile> = self
                .files
                .iter()
                .filter(|file| file.library_id == library_id && file.rel_path.as_str() > after)
                .cloned()
                .collect();
            let total = self
                .files
                .iter()
                .filter(|file| file.library_id == library_id)
                .count() as i64;
            let page = if limit > 0 {
                all.into_iter().take(limit as usize).collect()
            } else {
                all
            };
            Ok((page, total))
        })
    }
}

struct FakeProbes {
    probes: BTreeMap<String, FailedProbe>,
}

impl Probes for FakeProbes {
    fn failed_probes<'a>(
        &'a self,
    ) -> JobFuture<'a, Result<BTreeMap<String, FailedProbe>, moss_catalog::Error>> {
        Box::pin(async move { Ok(self.probes.clone()) })
    }
}

struct CollabEnv {
    router: axum::routing::Router,
    store: Arc<Store>,
    metadata: Arc<FakeMetadata>,
    titles: Arc<FakeTitles>,
    /// Kept alive: on Postgres, dropping it drops the schema.
    _db: dbtest::TestDb,
}

async fn collab_env() -> CollabEnv {
    let db = dbtest::open_test_db().await;
    let store = Arc::new(Store::new(db.db().clone()));
    let scheduler = Arc::new(Scheduler::new(
        Arc::clone(&store),
        Options {
            procs: 2,
            ..Options::default()
        },
    ));
    let mut libraries = FakeLibraries::default();
    let lib = Library {
        id: "lib-1".to_string(),
        name: "Films".to_string(),
        kind: "movies".to_string(),
        ..Library::default()
    };
    libraries.libraries.insert(lib.id.clone(), lib);
    for (i, rel) in ["a.mkv", "b.mkv", "c.mkv"].iter().enumerate() {
        libraries.files.push(VideoFile {
            id: format!("f{i}"),
            library_id: "lib-1".to_string(),
            rel_path: rel.to_string(),
            size: 100,
            version: "v1".to_string(),
            ..VideoFile::default()
        });
    }
    // A file whose failure is for an older version: the changed file waits for
    // a new probe instead of reading as failed.
    libraries.files.push(VideoFile {
        id: "f3".to_string(),
        library_id: "lib-1".to_string(),
        rel_path: "d.mkv".to_string(),
        size: 100,
        version: "v2".to_string(),
        ..VideoFile::default()
    });
    libraries.unknown_file = Some("gone".to_string());
    let mut probes = BTreeMap::new();
    probes.insert(
        "f1".to_string(),
        FailedProbe {
            version: "v1".to_string(),
            error: "cannot read the header".to_string(),
            task_id: "t1".to_string(),
            attempts: 1,
            at: Timestamp(1_700_000_000_000),
        },
    );
    probes.insert(
        "f3".to_string(),
        FailedProbe {
            version: "v1".to_string(),
            error: "cannot read the header".to_string(),
            task_id: "t3".to_string(),
            attempts: 1,
            at: Timestamp(1_700_000_000_000),
        },
    );
    let metadata = Arc::new(FakeMetadata {
        store: Arc::clone(&store),
        known: vec!["lib-1".to_string()],
        refreshed: Mutex::new(Vec::new()),
    });
    let titles: Arc<FakeTitles> = Arc::new(FakeTitles::default());
    titles
        .exists
        .lock()
        .expect("exists")
        .push("tm1".to_string());
    titles.links.lock().expect("links").insert(
        "tm1".to_string(),
        vec![
            TitleLinkRef {
                owner_kind: moss_catalog::OWNER_MOVIE.to_string(),
                owner_id: "m1".to_string(),
            },
            TitleLinkRef {
                owner_kind: moss_catalog::OWNER_SERIES.to_string(),
                owner_id: "s1".to_string(),
            },
            TitleLinkRef {
                owner_kind: moss_catalog::OWNER_EPISODE.to_string(),
                owner_id: "e1".to_string(),
            },
        ],
    );
    let handler = Handler::new(Arc::clone(&scheduler))
        .with_scans(Arc::new(FakeScans {
            store: Arc::clone(&store),
            known: vec!["lib-1".to_string()],
        }))
        .with_metadata(metadata.clone())
        .with_titles(Arc::clone(&titles) as Arc<dyn Titles>)
        .with_libraries(Arc::new(libraries))
        .with_probes(Arc::new(FakeProbes { probes }))
        .with_results(Arc::new(collaborators::Results::new(
            scheduler.store().clone(),
        )))
        .with_stream_timings(
            std::time::Duration::from_millis(20),
            std::time::Duration::from_millis(10),
        );
    let mut mux = api::Mux::new();
    handler.routes(&mut mux);
    CollabEnv {
        router: moss_catalog::testing::with_users(mux.router()),
        store,
        metadata,
        titles,
        _db: db,
    }
}

impl CollabEnv {
    async fn call(&self, method: Method, target: &str) -> (u16, Value, http::HeaderMap) {
        let request = Request::builder()
            .method(method)
            .uri(target)
            .header("X-User", "root")
            .header("X-Admin", "1")
            .body(Body::empty())
            .expect("request");
        let response = self
            .router
            .clone()
            .oneshot(request)
            .await
            .expect("response");
        let status = response.status().as_u16();
        let headers = response.headers().clone();
        let body = response
            .into_body()
            .collect()
            .await
            .expect("body")
            .to_bytes()
            .to_vec();
        (
            status,
            serde_json::from_slice(&body).unwrap_or(Value::Null),
            headers,
        )
    }

    async fn get(&self, target: &str) -> (u16, Value) {
        let (status, body, _) = self.call(Method::GET, target).await;
        (status, body)
    }

    async fn post(&self, target: &str) -> (u16, Value) {
        let (status, body, _) = self.call(Method::POST, target).await;
        (status, body)
    }
}

#[tokio::test]
async fn start_scan_returns_202_with_job_creator_and_location() {
    let env = collab_env().await;
    let (status, body, headers) = env.call(Method::POST, "/api/v1/libraries/lib-1/scan").await;
    assert_eq!(status, 202, "{body}");
    assert_eq!(body["kind"], "scan");
    assert_eq!(body["key"], "lib-1");
    assert_eq!(body["promoted"], false);
    assert_eq!(body["priority"], "requested");
    assert_eq!(body["created_by"], "root");
    assert_eq!(
        headers
            .get(http::header::LOCATION)
            .and_then(|v| v.to_str().ok()),
        Some("/api/v1/libraries/lib-1/scan")
    );
}

#[tokio::test]
async fn starting_an_active_job_again_promotes_it_instead_of_refusing() {
    let env = collab_env().await;
    let (_, first) = env.post("/api/v1/libraries/lib-1/scan").await;
    let (status, second) = env.post("/api/v1/libraries/lib-1/scan").await;
    assert_eq!(status, 202);
    assert_eq!(second["id"], first["id"]);
    assert_eq!(second["promoted"], true);

    let (_, first) = env.post("/api/v1/libraries/lib-1/metadata/refresh").await;
    let (status, second) = env.post("/api/v1/libraries/lib-1/metadata/refresh").await;
    assert_eq!(status, 202);
    assert_eq!(first["kind"], "metadata");
    assert_eq!(second["id"], first["id"]);
    assert_eq!(second["promoted"], true);
}

#[tokio::test]
async fn start_routes_answer_404_for_an_unknown_library() {
    let env = collab_env().await;
    for path in [
        "/api/v1/libraries/nope/scan",
        "/api/v1/libraries/nope/metadata/refresh",
    ] {
        let (status, body) = env.post(path).await;
        assert_eq!(status, 404, "{path}: {body}");
        assert_eq!(body["error"]["code"], "not_found", "{path}: {body}");
    }
}

#[tokio::test]
async fn latest_scan_and_metadata_refresh_return_the_newest_job_or_404() {
    let env = collab_env().await;
    assert_eq!(env.get("/api/v1/libraries/lib-1/scan").await.0, 404);
    assert_eq!(
        env.get("/api/v1/libraries/lib-1/metadata/refresh").await.0,
        404
    );
    let (_, started) = env.post("/api/v1/libraries/lib-1/scan").await;
    let (status, got) = env.get("/api/v1/libraries/lib-1/scan").await;
    assert_eq!(status, 200);
    assert_eq!(got["id"], started["id"]);
    assert!(got.get("promoted").is_none(), "{got}");

    let (_, started) = env.post("/api/v1/libraries/lib-1/metadata/refresh").await;
    let (status, got) = env.get("/api/v1/libraries/lib-1/metadata/refresh").await;
    assert_eq!(status, 200);
    assert_eq!(got["id"], started["id"]);
    assert_eq!(got["kind"], "metadata");
    // The result of a metadata job is the counts plus the failed tasks' errors.
    let result = got["result"].as_object().expect("result");
    assert!(result.contains_key("errors"));
    assert_eq!(result["failed"], 0);
    assert_eq!(result["errors_total"], 0);
}

#[tokio::test]
async fn library_files_lists_unprobed_files_marking_failed_probes() {
    let env = collab_env().await;
    let (status, out) = env.get("/api/v1/libraries/lib-1/files").await;
    assert_eq!(status, 200, "{out}");
    let items = out["items"].as_array().expect("items");
    let paths: Vec<&str> = items.iter().filter_map(|i| i["path"].as_str()).collect();
    assert_eq!(out["total"], 4);
    assert_eq!(paths, vec!["a.mkv", "b.mkv", "c.mkv", "d.mkv"]);
    assert_eq!(items[3]["state"], "unprobed");
    assert_eq!(items[0]["state"], "unprobed");
    assert_eq!(items[0]["size_bytes"], 100);
    assert_eq!(items[0]["id"], "f0");
    let b = &items[1];
    assert_eq!(b["state"], "failed");
    assert_eq!(b["error"], "cannot read the header");
    assert!(b.get("task_id").is_some());
    assert_eq!(b["attempts"], 1);
    assert!(b.get("failed_at").is_some());
    assert!(out.get("next_after").is_none(), "{out}");
}

#[tokio::test]
async fn library_files_pages_with_next_after() {
    let env = collab_env().await;
    let (status, page) = env.get("/api/v1/libraries/lib-1/files?limit=2").await;
    assert_eq!(status, 200);
    assert_eq!(page["items"].as_array().map(|i| i.len()), Some(2));
    assert_eq!(page["next_after"], "b.mkv");
    assert_eq!(page["total"], 4);
    let (status, page) = env
        .get("/api/v1/libraries/lib-1/files?limit=2&after=b.mkv")
        .await;
    assert_eq!(status, 200);
    let items = page["items"].as_array().expect("items");
    assert_eq!(items.len(), 2);
    assert_eq!(items[0]["path"], "c.mkv");
    assert_eq!(items[1]["path"], "d.mkv");
    // The last item of the last page still names itself, so the next page is
    // known to be empty (Go's rule).
    assert_eq!(page["next_after"], "d.mkv");
}

#[tokio::test]
async fn library_files_failed_state_lists_only_failures() {
    let env = collab_env().await;
    let (status, out) = env.get("/api/v1/libraries/lib-1/files?state=failed").await;
    assert_eq!(status, 200);
    let items = out["items"].as_array().expect("items");
    assert_eq!(items.len(), 1);
    assert_eq!(items[0]["path"], "b.mkv");
    assert_eq!(out["total"], 1);
}

#[tokio::test]
async fn library_files_ignore_a_failure_of_a_changed_file() {
    let env = collab_env().await;
    let (status, out) = env.get("/api/v1/libraries/lib-1/files").await;
    assert_eq!(status, 200);
    let items = out["items"].as_array().expect("items");
    let d = items
        .iter()
        .find(|item| item["path"] == "d.mkv")
        .expect("d.mkv");
    // The failed task probed version v1; the file is now v2.
    assert_eq!(d["state"], "unprobed");
    assert!(d.get("error").is_none(), "{d}");
}

#[tokio::test]
async fn library_files_reject_bad_input_and_unknown_library() {
    let env = collab_env().await;
    for (target, code) in [
        ("/api/v1/libraries/lib-1/files?state=weird", "invalid_state"),
        ("/api/v1/libraries/lib-1/files?limit=0", "invalid_limit"),
        ("/api/v1/libraries/lib-1/files?limit=abc", "invalid_limit"),
        ("/api/v1/libraries/nope/files", "not_found"),
    ] {
        let (status, body) = env.get(target).await;
        assert_eq!(
            status,
            if code == "not_found" { 404 } else { 400 },
            "{target}"
        );
        assert_eq!(body["error"]["code"], code, "{target}: {body}");
    }
}

#[tokio::test]
async fn refresh_title_queues_one_task_per_linked_movie_and_series() {
    let env = collab_env().await;
    let (status, out) = env.post("/api/v1/metadata/tm1/refresh").await;
    assert_eq!(status, 202, "{out}");
    assert_eq!(out["queued"], 2);
    let refreshed = env.metadata.refreshed.lock().expect("refreshed").clone();
    assert_eq!(
        refreshed,
        vec![
            crate::metadata::TitleRef {
                kind: moss_catalog::OWNER_MOVIE.to_string(),
                id: "m1".to_string()
            },
            crate::metadata::TitleRef {
                kind: moss_catalog::OWNER_SERIES.to_string(),
                id: "s1".to_string()
            },
        ]
    );
}

#[tokio::test]
async fn refresh_title_unknown_is_404_and_unlinked_is_409() {
    let env = collab_env().await;
    let (status, body) = env.post("/api/v1/metadata/nope/refresh").await;
    assert_eq!(status, 404, "{body}");
    assert_eq!(body["error"]["code"], "not_found");
    // A row nothing links to has no title to refresh.
    env.titles.lock_push("empty");
    let (status, body) = env.post("/api/v1/metadata/empty/refresh").await;
    assert_eq!(status, 409, "{body}");
    assert_eq!(body["error"]["code"], "not_in_library");
}

impl FakeTitles {
    fn lock_push(&self, id: &str) {
        if let Ok(mut exists) = self.exists.lock() {
            exists.push(id.to_string());
        }
    }
}

#[tokio::test]
async fn metadata_result_lists_failed_task_errors() {
    let env = collab_env().await;
    let (job, _, conflict) = env
        .store
        .insert_job(
            &NewJob {
                kind: "metadata".to_string(),
                key: "lib".to_string(),
                subject: None,
                priority: Priority::Normal,
                created_by: String::new(),
                params: None,
            },
            &[
                NewTask::new("missing.kind.a", "t1"),
                NewTask::new("missing.kind.b", "t2"),
            ],
        )
        .await
        .expect("job");
    assert!(conflict.is_none());
    for task in env
        .store
        .job_tasks(&job.id, tasks::TaskState::Pending, 0)
        .await
        .expect("tasks")
    {
        // Fail both tasks with the same message, as Go's failing handler does.
        let claimed = env
            .store
            .claim(&task.id)
            .await
            .expect("claim")
            .expect("task");
        let _ = claimed;
        env.store
            .fail(
                &task.id,
                &FailSpec {
                    error: "boom".to_string(),
                    retry_at: Timestamp::ZERO,
                },
            )
            .await
            .expect("fail");
    }
    let _ = env.store.complete_empty(&job.id).await;
    let (status, out) = env.get(&format!("/api/v1/jobs/{}", job.id)).await;
    assert_eq!(status, 200, "{out}");
    let result = out["result"].as_object().expect("result");
    assert_eq!(result["failed"], 2);
    assert_eq!(result["errors_total"], 2);
    let errors = result["errors"].as_array().expect("errors");
    assert_eq!(errors.len(), 2);
    assert_eq!(errors[0], "boom");
}

// --- search reindex ----------------------------------------------------------

/// The search index's rebuild route answers 202 with the job's `Location`.
#[tokio::test]
async fn reindex_returns_location_of_the_job() {
    let e = env_with(true).await;
    let reply = e.post("/api/v1/admin/search/reindex", None).await;
    let out = reply.json();
    assert_eq!(reply.status, 202, "= {} {out}", reply.status);
    assert_eq!(
        reply.header(http::header::LOCATION),
        format!("/api/v1/jobs/{}", out["id"].as_str().expect("id")),
    );
}

/// Ported here rather than in `admin::dashboard` because the fixture needs the
/// job store's transitions (`claim`, `pause_job`), which this harness owns.
#[tokio::test]
async fn summary_counts_jobs_by_state_and_lists_the_newest() {
    let e = env().await;
    let handler = Handler::new(Arc::clone(&e.scheduler));

    // Every job is created on the store's injected clock, a second apart, so
    // the newest-first order does not depend on the wall clock (which can step
    // back between two reads) or on random ids breaking a same-millisecond tie.
    let mut base = Timestamp(1_700_000_000_000);
    e.store.set_clock(Arc::new(move || base));

    // A finished job that is not counted: Go's fixture is a failed one, which
    // needs a running scheduler; a canceled job exercises the same branch.
    let finished = e
        .job("reindex", "s0", Priority::Normal, &[probe("f")])
        .await;
    e.store.cancel_job(&finished.id).await.expect("cancel");

    // A running job.
    base = Timestamp(base.0 + 1_000);
    e.store.set_clock(Arc::new(move || base));
    let running = e
        .job("reindex", "s1", Priority::Normal, &[probe("r")])
        .await;
    let task = e
        .store
        .list_pending()
        .await
        .expect("pending")
        .into_iter()
        .find(|p| p.key == "r")
        .expect("task r");
    e.store
        .claim(&task.id)
        .await
        .expect("claim")
        .expect("claimed");

    // A paused job, created last so it is the newest.
    base = Timestamp(base.0 + 1_000);
    e.store.set_clock(Arc::new(move || base));
    let paused = e
        .job("reindex", "s2", Priority::Normal, &[probe("p")])
        .await;
    let task = e
        .store
        .list_pending()
        .await
        .expect("pending")
        .into_iter()
        .find(|p| p.key == "p")
        .expect("task p");
    e.store
        .claim(&task.id)
        .await
        .expect("claim")
        .expect("claimed");
    e.store.pause_job(&paused.id).await.expect("pause");

    let (running_count, paused_count, queued, items) = handler.summary(2).await.expect("summary");
    assert_eq!(
        (running_count, paused_count, queued, items.len()),
        (1, 1, 0, 2),
        "want 1 running, 1 paused, 0 queued, 2 recent"
    );
    assert_eq!(items[0].id, paused.id, "newest is not the paused job");
    assert_eq!(items[1].id, running.id);

    let (_, _, _, items) = handler.summary(0).await.expect("summary");
    assert!(items.is_empty(), "recent 0 = {} items", items.len());

    assert_eq!(
        e.store.get_job(&finished.id).await.expect("job").state,
        tasks::JobState::Canceled
    );
}
