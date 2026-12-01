//! The admin routes of the task scheduler: the job list and controls, the job
//! log (stored, polled or streamed), the queue view and its live task log, task
//! detail and retry, the start routes of scans, metadata refreshes and index
//! rebuilds, per-title refresh, and a library's unprobed and failed files.
//! Port of `internal/admin/jobsapi`. Every route is admin only; the server's
//! gate applies it.

pub mod collaborators;
pub mod files;
pub mod logs;
pub mod queue;

#[cfg(test)]
mod tests;

use std::sync::Arc;

use axum::body::HttpBody as _;
use axum::extract::Request;
use axum::response::Response;
use http::StatusCode;
use serde::Serialize;

use crate::catalog::{self, is_zero_timestamp, Library, VideoFile};
use crate::platform::api::{self, Failure, Query};
use crate::platform::identity;
use crate::platform::tasks::{self, Job, JobState, Priority, RawJson, Scheduler, TaskState};

pub use files::{FailedProbe, FileJson, Probes};

/// A boxed, sendable future a collaborator answers with.
pub type JobFuture<'a, T> = std::pin::Pin<Box<dyn std::future::Future<Output = T> + Send + 'a>>;
pub use logs::{LogJson, LogPage};
pub use queue::{LaneJson, RunningJson, TaskJson};

/// Starts a scan job for a library at the requested level, or promotes the
/// active one.
pub trait ScanStarter: Send + Sync {
    /// The job and whether it already existed and was raised.
    fn start<'a>(
        &'a self,
        library_id: &'a str,
        created_by: &'a str,
    ) -> JobFuture<'a, crate::catalog::Result<(Job, bool)>>;

    /// The newest scan job of a library, or `None`.
    fn latest<'a>(
        &'a self,
        library_id: &'a str,
    ) -> JobFuture<'a, crate::catalog::Result<Option<Job>>>;
}

/// Starts library metadata jobs and per-title refreshes.
pub trait MetadataStarter: Send + Sync {
    /// Starts (or joins) a library-wide metadata job.
    fn start_library<'a>(
        &'a self,
        library_id: &'a str,
        priority: Priority,
        created_by: &'a str,
    ) -> JobFuture<'a, crate::catalog::Result<(Job, bool)>>;

    /// Queues one standalone refresh for a title.
    fn refresh_title<'a>(
        &'a self,
        kind: &'a str,
        id: &'a str,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = crate::catalog::Result<()>> + Send + 'a>>;

    /// The newest metadata job of a library, or `None`.
    fn latest_library<'a>(
        &'a self,
        library_id: &'a str,
    ) -> JobFuture<'a, crate::catalog::Result<Option<Job>>>;
}

/// Starts a search index rebuild.
pub trait ReindexStarter: Send + Sync {
    /// The job and whether it already existed and was raised.
    fn start<'a>(
        &'a self,
        created_by: &'a str,
    ) -> JobFuture<'a, crate::catalog::Result<(Job, bool)>>;
}

/// Starts a `.strm` export pass.
pub trait StrmStarter: Send + Sync {
    /// The job and whether it already existed and was raised; `None` when
    /// the export is off.
    fn start<'a>(
        &'a self,
        created_by: &'a str,
    ) -> JobFuture<'a, crate::platform::tasks::Result<Option<(Job, bool)>>>;
}

/// One title that uses a metadata row: what a per-title refresh queues.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TitleLinkRef {
    /// [`catalog::OWNER_MOVIE`] or [`catalog::OWNER_SERIES`].
    pub owner_kind: String,
    /// The movie's or series' id.
    pub owner_id: String,
}

/// Reads the stored provider records a per-title refresh starts from.
pub trait Titles: Send + Sync {
    /// Checks that a title metadata row exists; `NotFound` when it does not.
    fn title_exists<'a>(
        &'a self,
        id: &'a str,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = crate::catalog::Result<()>> + Send + 'a>>;

    /// The titles linked to one metadata row.
    fn title_links<'a>(
        &'a self,
        id: &'a str,
    ) -> std::pin::Pin<
        Box<
            dyn std::future::Future<Output = crate::catalog::Result<Vec<TitleLinkRef>>> + Send + 'a,
        >,
    >;
}

/// Reads what a library's file list needs.
pub trait Libraries: Send + Sync {
    /// One library.
    fn get_library<'a>(&'a self, id: &'a str) -> JobFuture<'a, crate::catalog::Result<Library>>;

    /// One video file.
    fn get_video_file<'a>(
        &'a self,
        id: &'a str,
    ) -> JobFuture<'a, crate::catalog::Result<VideoFile>>;

    /// A library's unprobed files by path, after `after`, and the total.
    fn unprobed_files<'a>(
        &'a self,
        library_id: &'a str,
        after: &'a str,
        limit: i64,
    ) -> JobFuture<'a, crate::catalog::Result<(Vec<VideoFile>, i64)>>;
}

/// Renders a job's kind-specific result (a scan's probe failures, a metadata
/// job's errors). The owner of the kind supplies it, because the shape is the
/// kind's, not the queue's.
pub trait JobResults: Send + Sync {
    /// The rendered result, or `None` to use the stored one.
    fn render<'a>(
        &'a self,
        job: &'a Job,
    ) -> JobFuture<'a, std::result::Result<Option<RawJson>, crate::platform::tasks::Error>>;
}

/// Serves the routes. Routes that need a collaborator are registered only when
/// it is set.
pub struct Handler {
    sched: Arc<Scheduler>,
    scans: Option<Arc<dyn ScanStarter>>,
    meta: Option<Arc<dyn MetadataStarter>>,
    reindex: Option<Arc<dyn ReindexStarter>>,
    strm: Option<Arc<dyn StrmStarter>>,
    titles: Option<Arc<dyn Titles>>,
    libraries: Option<Arc<dyn Libraries>>,
    probes: Option<Arc<dyn Probes>>,
    results: Option<Arc<dyn JobResults>>,
    /// How often a quiet stream writes a comment line.
    pub(crate) heartbeat: std::time::Duration,
    /// How often a job log stream looks for newly stored lines.
    pub(crate) poll: std::time::Duration,
}

impl std::fmt::Debug for Handler {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("jobsapi::Handler").finish_non_exhaustive()
    }
}

impl Handler {
    /// A handler over the scheduler.
    pub fn new(sched: Arc<Scheduler>) -> Handler {
        Handler {
            sched,
            scans: None,
            meta: None,
            reindex: None,
            strm: None,
            titles: None,
            libraries: None,
            probes: None,
            results: None,
            heartbeat: logs::DEFAULT_HEARTBEAT,
            poll: logs::DEFAULT_POLL,
        }
    }

    /// Serves the scan routes from `s`.
    pub fn with_scans(mut self, s: Arc<dyn ScanStarter>) -> Handler {
        self.scans = Some(s);
        self
    }

    /// Serves the metadata refresh routes from `m`.
    pub fn with_metadata(mut self, m: Arc<dyn MetadataStarter>) -> Handler {
        self.meta = Some(m);
        self
    }

    /// Serves `POST /api/v1/admin/search/reindex` from `r`.
    pub fn with_reindex(mut self, r: Arc<dyn ReindexStarter>) -> Handler {
        self.reindex = Some(r);
        self
    }

    /// Serves `POST /api/v1/admin/exports/strm/rebuild` from `s`.
    pub fn with_strm(mut self, s: Arc<dyn StrmStarter>) -> Handler {
        self.strm = Some(s);
        self
    }

    /// Serves `POST /api/v1/metadata/{id}/refresh`; needs metadata too.
    pub fn with_titles(mut self, t: Arc<dyn Titles>) -> Handler {
        self.titles = Some(t);
        self
    }

    /// Serves `GET /api/v1/libraries/{id}/files`.
    pub fn with_libraries(mut self, l: Arc<dyn Libraries>) -> Handler {
        self.libraries = Some(l);
        self
    }

    /// Marks failed probes in the file list; needs libraries too.
    pub fn with_probes(mut self, p: Arc<dyn Probes>) -> Handler {
        self.probes = Some(p);
        self
    }

    /// Renders the kind-specific job results.
    pub fn with_results(mut self, r: Arc<dyn JobResults>) -> Handler {
        self.results = Some(r);
        self
    }

    /// Replaces the stream timings, so a test does not wait 15 seconds.
    pub fn with_stream_timings(
        mut self,
        heartbeat: std::time::Duration,
        poll: std::time::Duration,
    ) -> Handler {
        self.heartbeat = heartbeat;
        self.poll = poll;
        self
    }

    /// The scheduler underneath.
    pub fn scheduler(&self) -> &Arc<Scheduler> {
        &self.sched
    }

    /// The library reader, when the file list is registered.
    pub(super) fn libraries_handle(&self) -> Option<Arc<dyn Libraries>> {
        self.libraries.clone()
    }

    /// The failed-probe reader, when the file list is registered.
    pub(super) fn probes_handle(&self) -> Option<Arc<dyn Probes>> {
        self.probes.clone()
    }

    /// Registers the endpoints, gated admin by the server.
    pub fn routes(self, mux: &mut api::Mux) {
        Arc::new(self).register(mux);
    }

    /// [`routes`](Self::routes) for a caller that keeps the handler to read
    /// [`summary`](Self::summary) too, as the dashboard does.
    pub fn register(self: Arc<Self>, mux: &mut api::Mux) {
        let handler = self;
        // Every route is a method on the shared handler, so registration is a
        // table of pattern -> call.
        let h = Arc::clone(&handler);
        macro_rules! route {
            ($pattern:literal, $method:ident) => {{
                let h = Arc::clone(&h);
                crate::server::add(mux, $pattern, crate::server::Level::Admin, move |request| {
                    let h = Arc::clone(&h);
                    async move { h.$method(request).await }
                });
            }};
        }
        route!("GET /api/v1/jobs", list);
        route!("GET /api/v1/jobs/{id}", get);
        route!("GET /api/v1/jobs/{id}/logs", logs);
        route!("GET /api/v1/jobs/{id}/tasks", job_tasks);
        route!("POST /api/v1/jobs/{id}/cancel", cancel);
        route!("POST /api/v1/jobs/{id}/pause", pause);
        route!("POST /api/v1/jobs/{id}/resume", resume);
        route!("POST /api/v1/jobs/{id}/promote", promote);
        route!("GET /api/v1/tasks/{id}", get_task);
        route!("POST /api/v1/tasks/{id}/retry", retry_task);
        route!("GET /api/v1/admin/queue", queue);
        route!("GET /api/v1/admin/queue/logs/stream", queue_logs);
        if handler.scans.is_some() {
            route!("POST /api/v1/libraries/{id}/scan", start_scan);
            route!("GET /api/v1/libraries/{id}/scan", latest_scan);
        }
        if handler.meta.is_some() {
            route!(
                "POST /api/v1/libraries/{id}/metadata/refresh",
                start_metadata
            );
            route!(
                "GET /api/v1/libraries/{id}/metadata/refresh",
                latest_metadata
            );
            if handler.titles.is_some() {
                route!("POST /api/v1/metadata/{id}/refresh", refresh_title);
            }
        }
        if handler.reindex.is_some() {
            route!("POST /api/v1/admin/search/reindex", start_reindex);
        }
        if handler.strm.is_some() {
            route!("POST /api/v1/admin/exports/strm/rebuild", start_strm);
        }
        if handler.libraries.is_some() && handler.probes.is_some() {
            route!("GET /api/v1/libraries/{id}/files", library_files);
        }
    }
}

// --- wire shapes -------------------------------------------------------

/// A job's task counters.
#[derive(Debug, Clone, Default, Serialize)]
pub struct TaskCounts {
    /// Tasks ever added.
    pub total: i64,
    /// Tasks that succeeded.
    pub done: i64,
    /// Tasks that failed.
    pub failed: i64,
}

/// The wire shape of a job.
#[derive(Debug, Clone, Default, Serialize)]
pub struct JobJson {
    /// The job id.
    pub id: String,
    /// Its kind.
    pub kind: String,
    /// Its dedup key.
    pub key: String,
    /// What it runs on, in words; null when the kind and key name it.
    pub subject: Option<String>,
    /// Its state.
    pub state: String,
    /// Its priority.
    pub priority: String,
    /// The user who started it; omitted when moss did.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub created_by: String,
    /// When it was created.
    pub created_at: crate::timestamp::Timestamp,
    /// When its first task was claimed; omitted when unset.
    #[serde(skip_serializing_if = "is_zero_timestamp")]
    pub started_at: crate::timestamp::Timestamp,
    /// When it finished; omitted while active.
    #[serde(skip_serializing_if = "is_zero_timestamp")]
    pub finished_at: crate::timestamp::Timestamp,
    /// Its counters.
    pub tasks: TaskCounts,
    /// Kind-specific progress.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub progress: Option<RawJson>,
    /// The result; omitted when unset.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub result: Option<RawJson>,
    /// Warning strings; omitted when empty.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub warnings: Option<Vec<String>>,
    /// Why it failed; omitted when empty.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub error: String,
}

/// A start route's answer: the job and whether it already existed and was
/// raised instead of created.
#[derive(Debug, Clone, Serialize)]
pub struct StartedJson {
    /// The job's fields.
    #[serde(flatten)]
    pub job: JobJson,
    /// Whether the job already existed and was raised.
    pub promoted: bool,
}

/// Caps the failures a job result lists.
pub const MAX_LISTED_ERRORS: i64 = 100;

impl Handler {
    /// Renders `job`, reading what its result needs from the store.
    pub async fn job(&self, job: &Job) -> Result<JobJson, Failure> {
        let mut out = JobJson {
            id: job.id.clone(),
            kind: job.kind.clone(),
            key: job.key.clone(),
            subject: job.subject.clone(),
            state: job.state.as_str().to_string(),
            priority: job.priority.as_str().to_string(),
            created_by: job.created_by.clone(),
            created_at: job.created_at,
            started_at: job.started_at,
            finished_at: job.finished_at,
            tasks: TaskCounts {
                total: job.tasks_total,
                done: job.tasks_done,
                failed: job.tasks_failed,
            },
            progress: job.progress.clone(),
            result: None,
            warnings: None,
            error: job.error.clone(),
        };
        if let Some(serde_json::Value::Array(items)) = &job.warnings {
            let warnings: Vec<String> = items
                .iter()
                .filter_map(|v| v.as_str().map(|s| s.to_string()))
                .collect();
            if !warnings.is_empty() {
                out.warnings = Some(warnings);
            }
        }
        let started = !job.started_at.is_zero() || !job.state.active();
        if started {
            if let Some(results) = &self.results {
                if let Some(rendered) = results.render(job).await.map_err(internal)? {
                    out.result = Some(rendered);
                    return Ok(out);
                }
            }
        }
        if let Some(result) = &job.result {
            out.result = Some(result.clone());
        }
        Ok(out)
    }

    /// Counts the jobs by state and renders the newest `recent`, for the
    /// dashboard.
    pub async fn summary(&self, recent: usize) -> Result<(i64, i64, i64, Vec<JobJson>), Failure> {
        let jobs = self.sched.store().list_jobs(&[]).await.map_err(internal)?;
        let (mut running, mut paused, mut queued) = (0, 0, 0);
        for job in &jobs {
            match job.state {
                JobState::Running => running += 1,
                JobState::Paused => paused += 1,
                JobState::Queued => queued += 1,
                _ => {}
            }
        }
        let mut items = Vec::new();
        for job in jobs.iter().take(recent.min(jobs.len())) {
            items.push(self.job(job).await?);
        }
        Ok((running, paused, queued, items))
    }
}

// --- jobs --------------------------------------------------------------

impl Handler {
    pub(super) async fn load_job_by_id(&self, id: &str) -> Result<Job, Failure> {
        match self.sched.store().get_job(id).await {
            Ok(job) => Ok(job),
            Err(tasks::Error::NotFound) => Err(api::not_found("job", id, "job not found").into()),
            Err(e) => Err(internal(e)),
        }
    }

    async fn list(&self, request: Request) -> Response {
        api::finish(self.list_inner(request).await)
    }

    async fn list_inner(&self, request: Request) -> Result<Response, Failure> {
        let mut states: Vec<JobState> = Vec::new();
        if let Some(raw) = query_param(&request, "state")? {
            if !raw.is_empty() {
                for part in raw.split(',') {
                    let part = part.trim();
                    match JobState::parse(part) {
                        Some(state) => states.push(state),
                        None => {
                            return Err(api::Invalid::new(
                                "state",
                                api::Expected::OneOf,
                                api::Got::Unknown,
                            )
                            .allowed([
                                "queued",
                                "running",
                                "paused",
                                "completed",
                                "failed",
                                "canceled",
                            ])
                            .error(
                                api::ErrorCode::InvalidState,
                                "state must be a comma-separated list of queued, running, paused, completed, failed, canceled",
                            )
                            .into())
                        }
                    }
                }
            }
        }
        let jobs = self
            .sched
            .store()
            .list_jobs(&states)
            .await
            .map_err(internal)?;
        let mut items = Vec::with_capacity(jobs.len());
        for job in &jobs {
            items.push(self.job(job).await?);
        }
        #[derive(Serialize)]
        struct Body {
            items: Vec<JobJson>,
        }
        Ok(api::write_json(StatusCode::OK, &Body { items }))
    }

    async fn get(&self, request: Request) -> Response {
        api::finish(self.get_inner(request).await)
    }

    async fn get_inner(&self, request: Request) -> Result<Response, Failure> {
        let job = {
            let id = path_param(&request, "id");
            self.load_job_by_id(&id).await?
        };
        let out = self.job(&job).await?;
        Ok(api::write_json(StatusCode::OK, &out))
    }

    /// Runs one of cancel, pause and resume.
    async fn control(
        &self,
        request: Request,
        code: api::ErrorCode,
        message: &'static str,
        ok: fn(JobState) -> bool,
        action: ControlAction,
    ) -> Response {
        api::finish(self.control_inner(request, code, message, ok, action).await)
    }

    async fn control_inner(
        &self,
        request: Request,
        code: api::ErrorCode,
        message: &'static str,
        ok: fn(JobState) -> bool,
        action: ControlAction,
    ) -> Result<Response, Failure> {
        let job = {
            let id = path_param(&request, "id");
            self.load_job_by_id(&id).await?
        };
        let conflict = |job: &Job| -> Result<Failure, Failure> {
            Ok(conflict_failure(code, message, job.state.as_str()))
        };
        if !ok(job.state) {
            let value = self.job(&job).await?;
            return Err(conflict_failure_with(
                code,
                message,
                job.state.as_str(),
                &value,
            ));
        }
        let result = match action {
            ControlAction::Cancel => self.sched.cancel_job(&job.id).await,
            ControlAction::Pause => self.sched.pause_job(&job.id).await,
            ControlAction::Resume => self.sched.resume_job(&job.id).await,
        };
        match result {
            Err(tasks::Error::JobInactive) => {
                let value = self.job(&job).await?;
                return Err(conflict_failure_with(
                    code,
                    message,
                    job.state.as_str(),
                    &value,
                ));
            }
            Err(tasks::Error::NotFound) => {
                return Err(api::not_found("job", &job.id, "job not found").into())
            }
            Err(e) => return Err(internal(e)),
            Ok(()) => {}
        }
        let _ = conflict;
        // The work stops asynchronously, so the body is the job as it was when
        // the request arrived.
        let out = self.job(&job).await?;
        Ok(api::write_json(StatusCode::ACCEPTED, &out))
    }

    async fn cancel(&self, request: Request) -> Response {
        self.control(
            request,
            api::ErrorCode::NotRunning,
            "job is already %s",
            |state| state.active(),
            ControlAction::Cancel,
        )
        .await
    }

    async fn pause(&self, request: Request) -> Response {
        self.control(
            request,
            api::ErrorCode::NotRunning,
            "job is already %s",
            |state| matches!(state, JobState::Queued | JobState::Running),
            ControlAction::Pause,
        )
        .await
    }

    async fn resume(&self, request: Request) -> Response {
        self.control(
            request,
            api::ErrorCode::NotPaused,
            "job is %s, not paused",
            |state| state == JobState::Paused,
            ControlAction::Resume,
        )
        .await
    }

    async fn promote(&self, request: Request) -> Response {
        api::finish(self.promote_inner(request).await)
    }

    async fn promote_inner(&self, request: Request) -> Result<Response, Failure> {
        #[derive(serde::Deserialize, Default)]
        struct PromoteRequest {
            priority: Option<String>,
        }
        let mut wanted = Priority::Requested;
        let id = path_param(&request, "id");
        // Go reads `r.ContentLength`; a request built in-process carries its
        // size in the body, not in a header, so ask the body.
        let content_length = request.body().size_hint().exact().unwrap_or(1);
        if content_length != 0 {
            let body: PromoteRequest = api::decode_json(request).await?;
            if let Some(priority) = body.priority {
                if !priority.is_empty() {
                    wanted = Priority::parse(&priority).ok_or_else(|| {
                        api::Invalid::new("priority", api::Expected::OneOf, api::Got::Unknown)
                            .allowed(["idle", "background", "normal", "requested"])
                            .error(
                                api::ErrorCode::InvalidPriority,
                                "priority must be one of idle, background, normal, requested",
                            )
                    })?;
                }
            }
        }
        let job = self.load_job_by_id(&id).await?;
        if !job.state.active() {
            let value = self.job(&job).await?;
            return Err(conflict_failure_with(
                api::ErrorCode::NotRunning,
                "job is already %s",
                job.state.as_str(),
                &value,
            ));
        }
        match self.sched.promote(&job.id, wanted).await {
            Err(tasks::Error::NotFound) => {
                return Err(api::not_found("job", &job.id, "job not found").into())
            }
            Err(tasks::Error::JobInactive) => {}
            Err(e) => return Err(internal(e)),
            Ok(()) => {}
        }
        let job = self
            .sched
            .store()
            .get_job(&job.id)
            .await
            .map_err(internal)?;
        let out = self.job(&job).await?;
        Ok(api::write_json(StatusCode::OK, &out))
    }
}

enum ControlAction {
    Cancel,
    Pause,
    Resume,
}

fn conflict_failure(code: api::ErrorCode, message: &'static str, state: &str) -> Failure {
    api::conflict(code, format_message(message, state)).into()
}

fn conflict_failure_with(
    code: api::ErrorCode,
    message: &'static str,
    state: &str,
    details: &JobJson,
) -> Failure {
    let failure: Failure = api::conflict(code, format_message(message, state)).into();
    match failure {
        Failure::Api(error) => Failure::Api(error.with_details(details)),
        other => other,
    }
}

/// Go's `fmt.Sprintf` with one `%s`.
fn format_message(message: &'static str, state: &str) -> String {
    message.replacen("%s", state, 1)
}

// --- start routes ------------------------------------------------------

/// A start route's failure for library `id`.
fn library_failure(id: &str, error: crate::catalog::Error) -> Failure {
    match error {
        crate::catalog::Error::NotFound => {
            api::not_found("library", id, "library not found").into()
        }
        other => internal(other),
    }
}

impl Handler {
    async fn accepted(
        &self,
        location: &str,
        job: &Job,
        promoted: bool,
        error: Option<Failure>,
    ) -> Result<Response, Failure> {
        if let Some(error) = error {
            return Err(error);
        }
        let out = self.job(job).await?;
        let body = StartedJson { job: out, promoted };
        let mut response = api::write_json(StatusCode::ACCEPTED, &body);
        if let Ok(value) = http::HeaderValue::from_str(location) {
            response.headers_mut().insert(http::header::LOCATION, value);
        }
        Ok(response)
    }

    async fn start_scan(&self, request: Request) -> Response {
        api::finish(self.start_scan_inner(request).await)
    }

    async fn start_scan_inner(&self, request: Request) -> Result<Response, Failure> {
        let Some(scans) = &self.scans else {
            return Err(api::no_endpoint().into());
        };
        let id = path_param(&request, "id");
        let created_by = created_by(&request);
        let (job, promoted, error) = match scans.start(&id, &created_by).await {
            Ok((job, promoted)) => (job, promoted, None),
            Err(e) => (Job::default(), false, Some(library_failure(&id, e))),
        };
        self.accepted(
            &format!("/api/v1/libraries/{id}/scan"),
            &job,
            promoted,
            error,
        )
        .await
    }

    async fn start_metadata(&self, request: Request) -> Response {
        api::finish(self.start_metadata_inner(request).await)
    }

    async fn start_metadata_inner(&self, request: Request) -> Result<Response, Failure> {
        let Some(meta) = &self.meta else {
            return Err(api::no_endpoint().into());
        };
        let id = path_param(&request, "id");
        let created_by = created_by(&request);
        let (job, promoted, error) = match meta
            .start_library(&id, Priority::Requested, &created_by)
            .await
        {
            Ok((job, promoted)) => (job, promoted, None),
            Err(e) => (Job::default(), false, Some(library_failure(&id, e))),
        };
        self.accepted(
            &format!("/api/v1/libraries/{id}/metadata/refresh"),
            &job,
            promoted,
            error,
        )
        .await
    }

    async fn start_reindex(&self, request: Request) -> Response {
        api::finish(self.start_reindex_inner(request).await)
    }

    async fn start_reindex_inner(&self, request: Request) -> Result<Response, Failure> {
        let Some(reindex) = &self.reindex else {
            return Err(api::no_endpoint().into());
        };
        let created_by = created_by(&request);
        let (job, promoted) = reindex.start(&created_by).await.map_err(internal)?;
        let location = format!("/api/v1/jobs/{}", job.id);
        self.accepted(&location, &job, promoted, None).await
    }

    async fn start_strm(&self, request: Request) -> Response {
        api::finish(self.start_strm_inner(request).await)
    }

    async fn start_strm_inner(&self, request: Request) -> Result<Response, Failure> {
        let Some(strm) = &self.strm else {
            return Err(api::no_endpoint().into());
        };
        let created_by = created_by(&request);
        let Some((job, promoted)) = strm.start(&created_by).await.map_err(internal)? else {
            return Err(api::conflict(
                api::ErrorCode::ExportOff,
                "the .strm export is off; turn on KOWNIP_EXPORT_STRM_ENABLED first",
            )
            .into());
        };
        let location = format!("/api/v1/jobs/{}", job.id);
        self.accepted(&location, &job, promoted, None).await
    }

    /// Answers with the newest job of a kind for a library. An unknown library
    /// and a library that never ran one are the same 404.
    async fn latest(
        &self,
        request: Request,
        latest: Latest,
        missing: &'static str,
    ) -> Result<Response, Failure> {
        let id = path_param(&request, "id");
        let job = match latest {
            Latest::Scan => match &self.scans {
                Some(scans) => scans.latest(&id).await.map_err(internal)?,
                None => None,
            },
            Latest::Metadata => match &self.meta {
                Some(meta) => meta.latest_library(&id).await.map_err(internal)?,
                None => None,
            },
        };
        let Some(job) = job else {
            return Err(api::not_found(latest.resource(), &id, missing).into());
        };
        let out = self.job(&job).await?;
        Ok(api::write_json(StatusCode::OK, &out))
    }

    async fn latest_scan(&self, request: Request) -> Response {
        api::finish(
            self.latest(request, Latest::Scan, "no scan has run for this library")
                .await,
        )
    }

    async fn latest_metadata(&self, request: Request) -> Response {
        api::finish(
            self.latest(
                request,
                Latest::Metadata,
                "no metadata refresh has run for this library",
            )
            .await,
        )
    }

    /// Queues one standalone refresh task for every movie or series that uses
    /// the stored provider record, at the requested level.
    async fn refresh_title(&self, request: Request) -> Response {
        api::finish(self.refresh_title_inner(request).await)
    }

    async fn refresh_title_inner(&self, request: Request) -> Result<Response, Failure> {
        let (Some(meta), Some(titles)) = (&self.meta, &self.titles) else {
            return Err(api::no_endpoint().into());
        };
        let id = path_param(&request, "id");
        match titles.title_exists(&id).await {
            Ok(_) => {}
            Err(crate::catalog::Error::NotFound) => {
                return Err(api::not_found("title", &id, "title not found").into())
            }
            Err(e) => return Err(internal(e)),
        }
        let links = titles.title_links(&id).await.map_err(internal)?;
        let mut queued = 0;
        for link in links {
            if link.owner_kind != catalog::OWNER_MOVIE && link.owner_kind != catalog::OWNER_SERIES {
                continue;
            }
            meta.refresh_title(&link.owner_kind, &link.owner_id)
                .await
                .map_err(internal)?;
            queued += 1;
        }
        if queued == 0 {
            return Err(api::conflict(
                api::ErrorCode::NotInLibrary,
                "no library holds this title, so there is nothing to refresh",
            )
            .into());
        }
        #[derive(Serialize)]
        struct Body {
            queued: i64,
        }
        Ok(api::write_json(StatusCode::ACCEPTED, &Body { queued }))
    }
}

enum Latest {
    Scan,
    Metadata,
}

impl Latest {
    /// The `details.resource` of the 404 when no such job ran.
    fn resource(&self) -> &'static str {
        match self {
            Latest::Scan => "scan",
            Latest::Metadata => "metadata_refresh",
        }
    }
}

// --- helpers -----------------------------------------------------------

pub(crate) fn path_param(request: &Request, name: &str) -> String {
    crate::http::path_value(request.extensions(), name)
        .unwrap_or_default()
        .to_string()
}

fn created_by(request: &Request) -> String {
    identity::user_from(request.extensions())
        .map(|user| user.id.clone())
        .unwrap_or_default()
}

/// One query parameter of a request, refusing a malformed query string.
pub(crate) fn query_param(request: &Request, name: &str) -> Result<Option<String>, Failure> {
    let query = Query::parse(request.uri().query().unwrap_or_default())?;
    Ok(query.get(name).map(|v| v.to_string()))
}

/// The parsed query string of a request.
pub(crate) fn query_of(request: &Request) -> Result<Query, Failure> {
    Query::parse(request.uri().query().unwrap_or_default())
}

/// An internal failure from a store or catalog error. The client sees the
/// generic 500; the cause goes to the request log.
pub(crate) fn internal(error: impl std::fmt::Display) -> Failure {
    Failure::internal(api::Error::new(api::ErrorCode::Internal, error.to_string()))
}

/// A task state from a query value, or `invalid_state`.
pub(crate) fn task_state(raw: &str) -> Result<TaskState, Failure> {
    TaskState::parse(raw).ok_or_else(|| {
        api::Invalid::new("state", api::Expected::OneOf, api::Got::Unknown)
            .allowed(["pending", "running", "failed", "canceled"])
            .error(
                api::ErrorCode::InvalidState,
                "state must be pending, running, failed or canceled",
            )
            .into()
    })
}

/// A paged `limit` query value: between 1 and `max`.
pub(crate) fn parse_limit(query: &Query, default: i64, max: i64) -> Result<i64, Failure> {
    let Some(raw) = query.get("limit") else {
        return Ok(default);
    };
    match raw.parse::<i64>() {
        Ok(n) if (1..=max).contains(&n) => Ok(n),
        _ => Err(
            api::Invalid::new("limit", api::Expected::Integer, api::Got::of_integer(raw))
                .range(1, max)
                .error(
                    api::ErrorCode::InvalidLimit,
                    format!("limit must be between 1 and {max}"),
                )
                .into(),
        ),
    }
}
