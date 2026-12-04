//! Task detail and retry, the job's task list, and the admin queue view with
//! its live log stream. Port of `internal/admin/jobsapi/queue.go`.

use axum::extract::Request;
use axum::response::Response;
use http::StatusCode;
use serde::Serialize;

fn is_zero(value: &Timestamp) -> bool {
    value.is_zero()
}

use crate::platform::api::{self, Failure};
use crate::platform::tasks::{self, Priority, TaskState};
use crate::timestamp::Timestamp;

use super::{internal, path_param, query_of, query_param, Handler};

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
    pub(super) async fn job_tasks(&self, request: Request) -> Response {
        api::finish(self.job_tasks_inner(request).await)
    }

    async fn job_tasks_inner(&self, request: Request) -> Result<Response, Failure> {
        let query = query_of(&request)?;
        let mut state = TaskState::Failed;
        if let Some(raw) = query.get("state") {
            if !raw.is_empty() {
                state = super::task_state(raw)?;
            }
        }
        let limit = super::parse_limit(&query, 100, 500)?;
        let job_id = path_param(&request, "id");
        let job = self.load_job_by_id(&job_id).await?;
        let list = self
            .scheduler()
            .store()
            .job_tasks(&job.id, state, limit)
            .await
            .map_err(internal)?;
        let mut items = Vec::with_capacity(list.len());
        for task in &list {
            match self.scheduler().describe(&task.id).await {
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

    pub(super) async fn get_task(&self, request: Request) -> Response {
        api::finish(self.get_task_inner(request).await)
    }

    async fn get_task_inner(&self, request: Request) -> Result<Response, Failure> {
        let id = path_param(&request, "id");
        match self.scheduler().describe(&id).await {
            Ok(info) => Ok(api::write_json(StatusCode::OK, &task_json(&info))),
            Err(tasks::Error::NotFound) => {
                Err(api::not_found("task", &id, "task not found").into())
            }
            Err(e) => Err(internal(e)),
        }
    }

    pub(super) async fn retry_task(&self, request: Request) -> Response {
        api::finish(self.retry_task_inner(request).await)
    }

    async fn retry_task_inner(&self, request: Request) -> Result<Response, Failure> {
        let id = path_param(&request, "id");
        match self.scheduler().retry_task(&id).await {
            Err(tasks::Error::NotFound) => {
                return Err(api::not_found("task", &id, "task not found").into())
            }
            Err(tasks::Error::NotFailed) => {
                return Err(api::conflict(api::ErrorCode::NotFailed, "task is not failed").into())
            }
            Err(tasks::Error::JobInactive) => {
                return Err(api::conflict(
                    api::ErrorCode::JobInactive,
                    "the task's job was canceled or failed",
                )
                .into())
            }
            Err(e) => return Err(internal(e)),
            Ok(()) => {}
        }
        let info = self.scheduler().describe(&id).await.map_err(internal)?;
        Ok(api::write_json(StatusCode::ACCEPTED, &task_json(&info)))
    }

    pub(super) async fn queue(&self, _request: Request) -> Response {
        let q = self.scheduler().queue();
        let lanes: Vec<LaneJson> = q
            .lanes
            .iter()
            .map(|lane| LaneJson {
                name: lane.name.clone(),
                used: lane.used,
                capacity: lane.capacity,
                paused_until: lane.paused_until,
            })
            .collect();
        let mut pending = std::collections::BTreeMap::new();
        for priority in [
            Priority::Idle,
            Priority::Background,
            Priority::Normal,
            Priority::Requested,
        ] {
            pending.insert(
                priority.as_str().to_string(),
                q.pending.get(&priority).copied().unwrap_or(0),
            );
        }
        let running: Vec<RunningJson> = self
            .scheduler()
            .running_tasks()
            .iter()
            .map(|task| RunningJson {
                id: task.id.clone(),
                job_id: task.job_id.clone(),
                kind: task.kind.clone(),
                key: task.key.clone(),
            })
            .collect();
        #[derive(Serialize)]
        struct Body {
            lanes: Vec<LaneJson>,
            pending: std::collections::BTreeMap<String, i64>,
            running: i64,
            running_tasks: Vec<RunningJson>,
        }
        api::write_json(
            StatusCode::OK,
            &Body {
                lanes,
                pending,
                running: q.running,
                running_tasks: running,
            },
        )
    }

    /// Streams every task's live log lines (all levels, stored or not),
    /// filtered by job, task, kind and minimum level. It replays the lines the
    /// running tasks remember, then follows.
    pub(super) async fn queue_logs(&self, request: Request) -> Response {
        let filter = match self.queue_filter(&request) {
            Ok(filter) => filter,
            Err(failure) => return api::finish(Err(failure)),
        };
        let recent = self.scheduler().recent(&filter);
        let (mut subscription, cancel) = self.scheduler().subscribe_cancellable(filter);
        let heartbeat = self.heartbeat;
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
        stream.await
    }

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
                        api::ErrorCode::InvalidLevel,
                        "level must be debug, info, warn or error",
                    )
                    .into(),
            ),
        }
    }
}

/// One lane's use, for the queue view.
#[derive(Debug, Clone, Default, Serialize)]
pub struct LaneJson {
    /// The lane's name.
    pub name: String,
    /// Slots in use.
    pub used: i64,
    /// Slots the governor allows now.
    pub capacity: i64,
    /// When the lane resumes; omitted when it is not paused.
    #[serde(skip_serializing_if = "is_zero", rename = "paused_until")]
    pub paused_until: Timestamp,
}

/// One running task, for the queue view.
#[derive(Debug, Clone, Default, Serialize)]
pub struct RunningJson {
    /// The task id.
    pub id: String,
    /// Its job; omitted for a standalone task.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub job_id: String,
    /// Its kind.
    pub kind: String,
    /// Its dedup key.
    pub key: String,
}
