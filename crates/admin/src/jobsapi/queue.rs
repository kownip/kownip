//! Task detail and retry, the job's task list, and the admin queue view with
//! its live log stream. Port of `internal/admin/jobsapi/queue.go`.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use axum::extract::{Path, Request, State};
use axum::response::Response;
use http::StatusCode;
use serde::Serialize;

fn is_zero(value: &Timestamp) -> bool {
    value.is_zero()
}

use moss_jobs::tasks::{self, Hold, Priority, TaskState, Work};
use moss_platform::api::{self, Failure};
use moss_platform::timestamp::Timestamp;

use super::{internal, query_of, Handler, SubjectRef};
use moss_platform::api::query::query_param;

/// The wire shape of a stored task. The payload is not exposed; `label` is the
/// path it names, when it names one.
#[derive(Debug, Clone, Default, Serialize)]
pub struct TaskJson {
    /// The task id.
    pub id: String,
    /// Its job; omitted for a standalone task.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub job_id: String,
    /// Its kind.
    pub kind: String,
    /// Its dedup key.
    pub key: String,
    /// The path it names; omitted when it names none.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub label: String,
    /// Its state.
    pub state: String,
    /// Its priority.
    pub priority: String,
    /// Whether aging raised it.
    pub aged: bool,
    /// Failed attempts so far.
    pub attempts: i64,
    /// The kind's attempt budget.
    pub max_attempts: i64,
    /// Not before this instant.
    pub run_after: Timestamp,
    /// When the idle retry is due; omitted when none.
    #[serde(skip_serializing_if = "is_zero")]
    pub retry_at: Timestamp,
    /// The last failure's message; omitted when none.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub last_error: String,
    /// When it was enqueued.
    pub created_at: Timestamp,
    /// When it was claimed; omitted when never.
    #[serde(skip_serializing_if = "is_zero")]
    pub started_at: Timestamp,
    /// When it failed or was canceled; omitted while live.
    #[serde(skip_serializing_if = "is_zero")]
    pub finished_at: Timestamp,
}

/// Renders a stored task with the scheduler's additions.
pub fn task_json(info: &tasks::TaskInfo) -> TaskJson {
    let task = &info.task;
    let mut out = TaskJson {
        id: task.id.clone(),
        job_id: task.job_id.clone(),
        kind: task.kind.clone(),
        key: task.key.clone(),
        label: String::new(),
        state: task.state.as_str().to_string(),
        priority: task.priority.as_str().to_string(),
        aged: info.aged,
        attempts: task.attempts,
        max_attempts: info.max_attempts,
        run_after: task.run_after,
        retry_at: task.retry_at,
        last_error: task.last_error.clone(),
        created_at: task.created_at,
        started_at: task.started_at,
        finished_at: task.finished_at,
    };
    if let Some(payload) = &task.payload {
        if let Some(path) = payload.get("path").and_then(|p| p.as_str()) {
            out.label = path.to_string();
        }
    }
    out
}

impl Handler {
    fn queue_filter(&self, request: &Request) -> Result<tasks::LogFilter, Failure> {
        let filter = tasks::LogFilter {
            job_id: query_param(request, "job")?.unwrap_or_default(),
            task_id: query_param(request, "task")?.unwrap_or_default(),
            kind: query_param(request, "kind")?.unwrap_or_default(),
            min_level: query_param(request, "level")?.unwrap_or_default(),
        };
        match filter.min_level.as_str() {
            "" | "debug" | "info" | "warn" | "error" => Ok(filter),
            _ => Err(
                api::Invalid::new("level", api::Expected::OneOf, api::Got::Unknown)
                    .allowed(["debug", "info", "warn", "error"])
                    .error(
                        crate::codes::INVALID_LEVEL,
                        "level must be debug, info, warn or error",
                    )
                    .into(),
            ),
        }
    }
}

pub(super) async fn job_tasks(
    State(h): State<Arc<Handler>>,
    Path(job_id): Path<String>,
    request: Request,
) -> Result<Response, Failure> {
    let query = query_of(&request)?;
    let mut state = TaskState::Failed;
    if let Some(raw) = query.get("state") {
        if !raw.is_empty() {
            state = super::task_state(raw)?;
        }
    }
    let limit = super::parse_limit(&query, 100, 500)?;
    let job = h.load_job_by_id(&job_id).await?;
    let list = h
        .scheduler()
        .store()
        .job_tasks(&job.id, state, limit)
        .await
        .map_err(internal)?;
    let mut items = Vec::with_capacity(list.len());
    for task in &list {
        match h.scheduler().describe(&task.id).await {
            Ok(info) => items.push(task_json(&info)),
            Err(tasks::Error::NotFound) => continue,
            Err(e) => return Err(internal(e)),
        }
    }
    #[derive(Serialize)]
    struct Body {
        items: Vec<TaskJson>,
    }
    Ok(api::write_json(StatusCode::OK, &Body { items }))
}

pub(super) async fn get_task(
    State(h): State<Arc<Handler>>,
    Path(id): Path<String>,
) -> Result<Response, Failure> {
    match h.scheduler().describe(&id).await {
        Ok(info) => Ok(api::write_json(StatusCode::OK, &task_json(&info))),
        Err(tasks::Error::NotFound) => Err(api::not_found("task", &id, "task not found").into()),
        Err(e) => Err(internal(e)),
    }
}

pub(super) async fn retry_task(
    State(h): State<Arc<Handler>>,
    Path(id): Path<String>,
) -> Result<Response, Failure> {
    match h.scheduler().retry_task(&id).await {
        Err(tasks::Error::NotFound) => {
            return Err(api::not_found("task", &id, "task not found").into())
        }
        Err(tasks::Error::NotFailed) => {
            return Err(api::conflict(crate::codes::NOT_FAILED, "task is not failed").into())
        }
        Err(tasks::Error::JobInactive) => {
            return Err(api::conflict(
                crate::codes::JOB_INACTIVE,
                "the task's job was canceled or failed",
            )
            .into())
        }
        Err(e) => return Err(internal(e)),
        Ok(()) => {}
    }
    let info = h.scheduler().describe(&id).await.map_err(internal)?;
    Ok(api::write_json(StatusCode::ACCEPTED, &task_json(&info)))
}

pub(super) async fn queue(State(h): State<Arc<Handler>>) -> Result<Response, Failure> {
    let q = h.scheduler().queue();
    let running = h.scheduler().running_tasks();
    let finished = h
        .scheduler()
        .store()
        .finished_tasks(tasks::FINISHED_HOURS)
        .await
        .map_err(internal)?;

    let mut shown: Vec<QueueTaskJson> = running
        .iter()
        .map(|task| QueueTaskJson {
            started_at: task.started_at,
            ..QueueTaskJson::new(
                &task.id,
                &task.job_id,
                &task.kind,
                &task.key,
                task.priority,
                &task.lanes,
            )
        })
        .chain(q.next.iter().map(|task| {
            QueueTaskJson::new(
                &task.id,
                &task.job_id,
                &task.kind,
                &task.key,
                task.priority,
                &task.lanes,
            )
        }))
        .collect();
    h.describe_tasks(&mut shown).await?;
    let next = shown.split_off(running.len());

    let pending = [
        Priority::Idle,
        Priority::Background,
        Priority::Normal,
        Priority::Requested,
    ]
    .into_iter()
    .map(|p| (p.as_str(), q.pending.get(&p).copied().unwrap_or(0)))
    .collect();
    Ok(api::write_json(
        StatusCode::OK,
        &QueueJson {
            work: q.work.iter().map(WorkJson::from).collect(),
            lanes: q.lanes.into_iter().map(LaneJson::from).collect(),
            pending,
            running: q.running,
            running_tasks: shown,
            next,
            finished: finished_hours(
                tasks::observe::first_hour(h.scheduler().clock().now(), tasks::FINISHED_HOURS),
                finished
                    .iter()
                    .filter(|f| !h.hidden_kinds.contains(&f.job_kind.as_str())),
            ),
        },
    ))
}

impl Handler {
    /// Adds each task's job and what it works on, in words.
    async fn describe_tasks(&self, list: &mut [QueueTaskJson]) -> Result<(), Failure> {
        let ids: BTreeSet<String> = list
            .iter()
            .map(|task| task.job_id.clone())
            .filter(|id| !id.is_empty())
            .collect();
        let jobs = self
            .scheduler()
            .store()
            .jobs_by_id(&ids)
            .await
            .map_err(internal)?;
        let mut refs: BTreeSet<SubjectRef> = list
            .iter()
            .filter_map(|task| SubjectRef::of_task(&task.kind, &task.key))
            .collect();
        refs.extend(
            jobs.values()
                .filter_map(|job| SubjectRef::of_job(&job.kind, &job.key)),
        );
        let names = match &self.subjects {
            Some(subjects) => subjects.names(&refs).await.map_err(internal)?,
            None => Default::default(),
        };
        for task in list {
            let job = jobs.get(&task.job_id);
            let job_subject = job.and_then(|job| {
                // The removed client of a redownload is named by its id.
                let stored = job
                    .subject
                    .clone()
                    .filter(|_| job.kind != moss_acquisition::client_redownload::JOB);
                stored.or_else(|| {
                    names
                        .get(&SubjectRef::of_job(&job.kind, &job.key)?)
                        .cloned()
                })
            });
            task.subject = match SubjectRef::of_task(&task.kind, &task.key) {
                Some(subject) => names.get(&subject).cloned(),
                None => job_subject.clone(),
            };
            task.job = job.map(|job| QueueJobJson {
                kind: job.kind.clone(),
                subject: job_subject,
                done: job.tasks_done + job.tasks_failed,
                total: job.tasks_total,
            });
        }
        Ok(())
    }
}

/// The hours from `first`, each with the kinds of work that finished tasks in
/// it.
fn finished_hours<'a>(
    first: Timestamp,
    finished: impl Iterator<Item = &'a tasks::FinishedTasks>,
) -> Vec<FinishedHourJson> {
    let mut hours: BTreeMap<i64, BTreeMap<Work, FinishedJson>> = BTreeMap::new();
    for f in finished.filter(|f| f.done + f.failed > 0) {
        let work = Work::of_job(&f.job_kind);
        let sum = hours
            .entry(f.hour.0)
            .or_default()
            .entry(work)
            .or_insert(FinishedJson {
                id: work.as_str(),
                done: 0,
                failed: 0,
            });
        sum.done += f.done;
        sum.failed += f.failed;
    }
    (0..tasks::FINISHED_HOURS as i64)
        .map(|n| {
            let start = first.0 + n * 3_600_000;
            FinishedHourJson {
                start: Timestamp(start),
                work: hours
                    .remove(&start)
                    .map(|work| work.into_values().collect())
                    .unwrap_or_default(),
            }
        })
        .collect()
}

/// Streams every task's live log lines (all levels, stored or not),
/// filtered by job, task, kind and minimum level. It replays the lines the
/// running tasks remember, then follows.
pub(super) async fn queue_logs(
    State(h): State<Arc<Handler>>,
    request: Request,
) -> Result<Response, Failure> {
    let filter = h.queue_filter(&request)?;
    let recent = h.scheduler().recent(&filter);
    let (mut subscription, cancel) = h.scheduler().subscribe_cancellable(filter);
    let heartbeat = h.heartbeat;
    let stream = async move {
        let (tx, rx) = tokio::sync::mpsc::channel::<Result<Vec<u8>, std::io::Error>>(16);
        tokio::spawn(async move {
            async {
            for event in recent {
                let mut bytes = Vec::new();
                super::logs::write_event(
                    &mut bytes,
                    "",
                    "log",
                    &super::logs::live_json(&event),
                );
                if tx.send(Ok(bytes)).await.is_err() {
                    return;
                }
            }
            // Go's `time.NewTicker` first fires after one whole interval;
            // `tokio::time::interval` would fire immediately.
            let mut beat =
                tokio::time::interval_at(tokio::time::Instant::now() + heartbeat, heartbeat);
            beat.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
            loop {
                tokio::select! {
                    event = subscription.recv() => {
                        let Some(event) = event else { return };
                        let mut bytes = Vec::new();
                        super::logs::write_event(&mut bytes, "", "log", &super::logs::live_json(&event));
                        if tx.send(Ok(bytes)).await.is_err() {
                            return;
                        }
                    }
                    _ = beat.tick() => {
                        let mut bytes = Vec::new();
                        super::logs::write_comment(&mut bytes, "keepalive");
                        if tx.send(Ok(bytes)).await.is_err() {
                            return;
                        }
                    }
                }
            }
            }
            .await;
            cancel();
        });
        let mut rx = rx;
        let stream = futures_util::stream::poll_fn(move |cx| {
            rx.poll_recv(cx)
                .map(|item| item.map(|bytes| bytes.map(axum::body::Bytes::from)))
        });
        super::logs::sse_response(stream)
    };
    Ok(stream.await)
}

/// The queue view.
#[derive(Debug, Serialize)]
struct QueueJson {
    work: Vec<WorkJson>,
    lanes: Vec<LaneJson>,
    pending: BTreeMap<&'static str, i64>,
    running: i64,
    running_tasks: Vec<QueueTaskJson>,
    next: Vec<QueueTaskJson>,
    finished: Vec<FinishedHourJson>,
}

/// Why a lane starts nothing now.
#[derive(Debug, Serialize)]
struct HoldJson {
    reason: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    until: Option<Timestamp>,
}

impl From<Hold> for HoldJson {
    fn from(hold: Hold) -> HoldJson {
        HoldJson {
            reason: hold.reason.as_str(),
            until: hold.until,
        }
    }
}

/// One kind of work.
#[derive(Debug, Serialize)]
struct WorkJson {
    id: &'static str,
    name: &'static str,
    state: &'static str,
    running: i64,
    limit: Option<i64>,
    waiting: i64,
    held: i64,
    #[serde(skip_serializing_if = "Option::is_none")]
    hold: Option<HoldJson>,
}

impl From<&tasks::WorkStat> for WorkJson {
    fn from(w: &tasks::WorkStat) -> WorkJson {
        let state = match w {
            w if w.running > 0 => "working",
            w if w.waiting == 0 => "idle",
            w if w.held == w.waiting => "on_hold",
            _ => "waiting",
        };
        WorkJson {
            id: w.work.as_str(),
            name: w.work.name(),
            state,
            running: w.running,
            limit: w.limit,
            waiting: w.waiting,
            held: w.held,
            hold: w.hold.map(HoldJson::from),
        }
    }
}

/// One lane's use.
#[derive(Debug, Serialize)]
struct LaneJson {
    name: String,
    used: i64,
    capacity: i64,
    waiting: i64,
    #[serde(skip_serializing_if = "Option::is_none")]
    hold: Option<HoldJson>,
}

impl From<tasks::LaneStat> for LaneJson {
    fn from(lane: tasks::LaneStat) -> LaneJson {
        LaneJson {
            name: lane.name,
            used: lane.used,
            capacity: lane.capacity,
            waiting: lane.waiting,
            hold: lane.hold.map(HoldJson::from),
        }
    }
}

/// One hour of finished work.
#[derive(Debug, Serialize)]
struct FinishedHourJson {
    start: Timestamp,
    work: Vec<FinishedJson>,
}

/// The tasks of one kind of work that finished in an hour.
#[derive(Debug, Serialize)]
struct FinishedJson {
    id: &'static str,
    done: i64,
    failed: i64,
}

/// The job of a task in the queue view.
#[derive(Debug, Clone, Serialize)]
pub struct QueueJobJson {
    /// Its kind.
    pub kind: String,
    /// What it runs on, in words.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub subject: Option<String>,
    /// Its tasks that succeeded or failed.
    pub done: i64,
    /// Its tasks so far.
    pub total: i64,
}

/// One running or waiting task, for the queue view.
#[derive(Debug, Clone, Serialize)]
pub struct QueueTaskJson {
    /// The task id.
    pub id: String,
    /// Its job; omitted for a standalone task.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub job_id: String,
    /// Its kind.
    pub kind: String,
    /// Its dedup key.
    pub key: String,
    /// Its kind of work.
    pub work: &'static str,
    /// What it works on, in words.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub subject: Option<String>,
    /// The priority it is ordered by.
    pub priority: &'static str,
    /// Its job; omitted for a standalone task.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub job: Option<QueueJobJson>,
    /// When it was claimed; omitted while it waits.
    #[serde(skip_serializing_if = "is_zero")]
    pub started_at: Timestamp,
}

impl QueueTaskJson {
    fn new(
        id: &str,
        job_id: &str,
        kind: &str,
        key: &str,
        priority: Priority,
        lanes: &[String],
    ) -> QueueTaskJson {
        QueueTaskJson {
            id: id.to_string(),
            job_id: job_id.to_string(),
            kind: kind.to_string(),
            key: key.to_string(),
            work: Work::of_lanes(lanes).as_str(),
            subject: None,
            priority: priority.as_str(),
            job: None,
            started_at: Timestamp::ZERO,
        }
    }
}
