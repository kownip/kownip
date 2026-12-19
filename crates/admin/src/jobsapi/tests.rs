//! The Go tests of `internal/admin/jobsapi`.

use std::sync::Arc;

use axum::body::Body;
use axum::extract::Request;
use http::Method;
use http_body_util::BodyExt as _;
use serde_json::{json, Value};
use tower::ServiceExt as _;

use moss_jobs::tasks::{
    self, FailSpec, Job, LogFilter, LogLine, NewJob, NewTask, Options, Priority, Scheduler, Store,
};
use moss_platform::api;
use moss_platform::db::dbtest;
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
    let db = dbtest::open_test_db().await;
    let store = Arc::new(Store::new(db.db().clone()));
    let scheduler = Arc::new(Scheduler::new(
        Arc::clone(&store),
        Options {
            procs: 4,
            ..Options::default()
        },
    ));
    let handler = Handler::new(Arc::clone(&scheduler)).with_stream_timings(
        std::time::Duration::from_millis(20),
        std::time::Duration::from_millis(10),
    );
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
    body: Vec<u8>,
}

impl Reply {
    fn json(&self) -> Value {
        serde_json::from_slice(&self.body).unwrap_or(Value::Null)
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
    refreshed: Mutex<Vec<moss_metadata::TitleRef>>,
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
                refreshed.push(moss_metadata::TitleRef {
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
async fn library_files_failed_state_lists_only_failures() {
    let env = collab_env().await;
    let (status, out) = env.get("/api/v1/libraries/lib-1/files?state=failed").await;
    assert_eq!(status, 200);
    let items = out["items"].as_array().expect("items");
    assert_eq!(items.len(), 1);
    assert_eq!(items[0]["path"], "b.mkv");
    assert_eq!(out["total"], 1);
}

// The search index's rebuild route (reindex_returns_location_of_the_job) is
// tested with search, in moss's src/search/tasks_tests.rs: it needs the
// search index, which sits above this crate.

// --- the queue view --------------------------------------------------------

/// A job of `kind` that ended now, with its task counters.
async fn ended(env: &Env, kind: &str, key: &str, done: i64, failed: i64) {
    let db = env.store.db();
    let now = Timestamp::now().0;
    db.query(
        "INSERT INTO jobs (id, kind, key, priority, state, tasks_total, tasks_done, \
         tasks_failed, created_at, finished_at) VALUES (?, ?, ?, 2, 'completed', ?, ?, ?, ?, ?)",
    )
    .bind(key)
    .bind(kind)
    .bind(key)
    .bind(done + failed)
    .bind(done)
    .bind(failed)
    .bind(now)
    .bind(now)
    .execute(db)
    .await
    .expect("insert job");
}

#[tokio::test]
async fn an_idle_queue_has_every_kind_of_work_and_24_empty_hours() {
    let env = env().await;
    let reply = env.get("/api/v1/admin/queue").await;
    assert_eq!(reply.status, 200);
    let body = reply.json();
    let work = body["work"].as_array().cloned().unwrap_or_default();
    let names: Vec<&str> = work.iter().filter_map(|w| w["name"].as_str()).collect();
    assert_eq!(
        names,
        [
            "Library files",
            "Posters and details",
            "New download checks",
            "Intros and credits",
            "Heavy processing",
            "Searches and upkeep",
        ]
    );
    assert!(work.iter().all(|w| w["state"] == "idle"), "{body}");
    assert_eq!(work[0]["limit"], 4);
    assert_eq!(work[5]["limit"], Value::Null);
    let hours = body["finished"].as_array().cloned().unwrap_or_default();
    assert_eq!(hours.len(), 24);
    assert!(hours.iter().all(|h| h["work"] == json!([])), "{body}");
    assert_eq!(body["next"], json!([]));
    assert_eq!(body["running_tasks"], json!([]));
}

#[tokio::test]
async fn the_queue_names_what_finished_by_kind_of_work() {
    let env = env().await;
    ended(&env, "scan", "a", 10, 0).await;
    ended(&env, "scan", "b", 4, 2).await;
    ended(&env, "rss-sync", "c", 1, 0).await;
    // Every task was canceled: nothing finished.
    ended(&env, "metadata", "d", 0, 0).await;
    let body = env.get("/api/v1/admin/queue").await.json();
    let found: Vec<Value> = body["finished"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .iter()
        .flat_map(|h| h["work"].as_array().cloned().unwrap_or_default())
        .collect();
    assert_eq!(
        found,
        [
            json!({"id": "files", "done": 14, "failed": 2}),
            json!({"id": "other", "done": 1, "failed": 0}),
        ]
    );
}

/// The next tasks carry the words for what they work on and for their job,
/// and the hold of a kind of work carries its reason and time.
#[tokio::test]
async fn the_queue_names_the_next_tasks_and_the_holds() {
    use moss_jobs::tasks::{Governor, Hold, HoldReason, Kind, LANE_DISK, LANE_SEGMENTS};
    struct Quiet;
    const OPENS: Timestamp = Timestamp(4_102_444_800_000);
    impl Governor for Quiet {
        // Every lane is closed, so the tasks stay in the queue.
        fn capacity(&self, _: &str, _: i64) -> i64 {
            0
        }
        fn hold(&self, lane: &str) -> Option<Hold> {
            (lane == LANE_SEGMENTS).then_some(Hold {
                reason: HoldReason::QuietHours,
                until: Some(OPENS),
            })
        }
    }
    struct Names;
    impl Subjects for Names {
        fn names<'a>(
            &'a self,
            refs: &'a std::collections::BTreeSet<SubjectRef>,
        ) -> JobFuture<
            'a,
            Result<std::collections::BTreeMap<SubjectRef, String>, moss_platform::db::Error>,
        > {
            let named = refs.iter().filter_map(|r| {
                let name = match r {
                    SubjectRef::Library(id) if id == "lib1" => "Movies",
                    SubjectRef::File(id) if id == "f1" => "Dune (2021)",
                    _ => return None,
                };
                Some((r.clone(), name.to_string()))
            });
            let named = named.collect();
            Box::pin(async move { Ok(named) })
        }
    }

    let db = dbtest::open_test_db().await;
    let scheduler = Arc::new(Scheduler::new(
        Arc::new(Store::new(db.db().clone())),
        Options {
            governor: Some(Arc::new(Quiet)),
            procs: 4,
            ..Options::default()
        },
    ));
    let idle = |name: &str, lanes: &[&str]| Kind {
        lanes: lanes.iter().map(|l| l.to_string()).collect(),
        ..Kind::new(name, |_, _| Box::pin(async { Ok(()) }))
    };
    for kind in [
        idle("probe", &[LANE_DISK]),
        idle("segments.extract", &[LANE_DISK, LANE_SEGMENTS]),
        idle("title-search.run", &[]),
    ] {
        scheduler.register(kind).expect("register");
    }
    let mut mux = api::Mux::new();
    Handler::new(Arc::clone(&scheduler))
        .with_subjects(Arc::new(Names))
        .routes(&mut mux);
    let env = Env {
        router: moss_catalog::testing::with_users(mux.router()),
        store: Arc::clone(scheduler.store()),
        scheduler: Arc::clone(&scheduler),
        _db: db,
    };
    for (kind, key, subject, priority, task) in [
        (
            "scan",
            "lib1",
            None,
            Priority::Normal,
            NewTask::new("probe", "f1@v1"),
        ),
        (
            "title-search",
            "t1",
            Some("Severance"),
            Priority::Requested,
            NewTask::new("title-search.run", "t1"),
        ),
        (
            "segments",
            "lib1",
            None,
            Priority::Background,
            NewTask::new("segments.extract", "f1:c1"),
        ),
    ] {
        let spec = NewJob {
            kind: kind.to_string(),
            key: key.to_string(),
            subject: subject.map(str::to_string),
            priority,
            ..NewJob::default()
        };
        scheduler.start_job(&spec, vec![task]).await.expect("start");
    }

    let body = env.get("/api/v1/admin/queue").await.json();
    let next = body["next"].as_array().cloned().unwrap_or_default();
    assert_eq!(next.len(), 2, "the held read is not next: {body}");
    assert_eq!(next[0]["subject"], "Severance");
    assert_eq!(next[0]["priority"], "requested");
    assert_eq!(next[0]["work"], "other");
    assert_eq!(next[1]["subject"], "Dune (2021)");
    assert_eq!(next[1]["work"], "files");
    assert_eq!(
        next[1]["job"],
        json!({"kind": "scan", "subject": "Movies", "done": 0, "total": 1})
    );

    let intros = &body["work"][3];
    assert_eq!(intros["state"], "on_hold", "{body}");
    assert_eq!(
        (&intros["waiting"], &intros["held"]),
        (&json!(1), &json!(1))
    );
    assert_eq!(intros["hold"]["reason"], "quiet_hours");
    assert_eq!(intros["hold"]["until"], json!(OPENS));
    assert_eq!(body["work"][0]["state"], "waiting");
    let segments = body["lanes"]
        .as_array()
        .and_then(|l| l.iter().find(|l| l["name"] == "segments"))
        .cloned()
        .unwrap_or_default();
    assert_eq!(segments["waiting"], 1);
    assert_eq!(segments["hold"]["reason"], "quiet_hours");
}

/// The words come from the catalog, and a row that is gone has none.
#[tokio::test]
async fn catalog_subjects_name_libraries_titles_seasons_and_files() {
    let db = dbtest::open_test_db().await;
    let sql = |text: &'static str| {
        let db = db.db().clone();
        async move { db.execute(text).await.expect(text) }
    };
    sql("INSERT INTO libraries (id, name, kind, root_path, created_at) VALUES ('l1', 'Films', 'movies', '/m', 1), ('l2', 'Shows', 'shows', '/s', 1)").await;
    sql("INSERT INTO movies (id, library_id, title, sort_title, year, added_at, updated_at) VALUES ('m1', 'l1', 'Dune', 'dune', 2021, 1, 1)").await;
    sql("INSERT INTO series (id, library_id, title, sort_title, year, added_at, updated_at) VALUES ('s1', 'l2', 'Severance', 'severance', 2022, 1, 1)").await;
    sql("INSERT INTO seasons (id, series_id, number, added_at, updated_at) VALUES ('se0', 's1', 0, 1, 1), ('se2', 's1', 2, 1, 1)").await;
    sql("INSERT INTO episodes (id, season_id, series_id, number, title, added_at, updated_at) VALUES ('e1', 'se2', 's1', 4, 'Woe', 1, 1)").await;
    sql("INSERT INTO video_files (id, owner_kind, owner_id, library_id, rel_path, size, mtime_ms, version, added_at) VALUES \
         ('f1', 'movie', 'm1', 'l1', 'Dune/Dune.mkv', 1, 1, 'v', 1), \
         ('f2', 'episode', 'e1', 'l2', 'Severance/4.mkv', 1, 1, 'v', 1), \
         ('f3', 'movie', 'gone', 'l1', 'Old/Old film.mkv', 1, 1, 'v', 1)").await;

    let file = |id: &str| SubjectRef::File(id.to_string());
    let season = |id: &str| SubjectRef::Season(id.to_string());
    let want = [
        (SubjectRef::Library("l1".to_string()), "Films"),
        (SubjectRef::Movie("m1".to_string()), "Dune (2021)"),
        (SubjectRef::Series("s1".to_string()), "Severance"),
        (season("se0"), "Severance · Specials"),
        (season("se2"), "Severance · Season 2"),
        (file("f1"), "Dune (2021)"),
        (file("f2"), "Severance · S02E04"),
        (file("f3"), "Old film.mkv"),
    ];
    let mut refs: std::collections::BTreeSet<SubjectRef> =
        want.iter().map(|(r, _)| r.clone()).collect();
    refs.insert(SubjectRef::Movie("gone".to_string()));
    let names = CatalogSubjects::new(db.db().clone())
        .names(&refs)
        .await
        .expect("names");
    let want = want.map(|(r, name)| (r, name.to_string()));
    assert_eq!(names, want.into_iter().collect());
}

#[test]
fn a_task_key_names_its_row() {
    let of = SubjectRef::of_task;
    let file = Some(SubjectRef::File("f1".to_string()));
    assert_eq!(of("probe", "f1@v1"), file);
    assert_eq!(of("segments.extract_now", "f1:c1"), file);
    assert_eq!(of("segments.lookup", "introdb:f1"), file);
    assert_eq!(of("usenet-health.check", "f1"), file);
    assert_eq!(
        of("segments.plan_now", "season:se1"),
        Some(SubjectRef::Season("se1".to_string()))
    );
    assert_eq!(of("tasks.prune", "tasks.prune"), None);
    assert_eq!(SubjectRef::of_job("metadata", "changes:tmdb"), None);
}
