//! When recurring work last ran and next runs, and how "Run now" starts it.
//!
//! Timed work an admin follows runs as a job (optimizations M-X1): its timer
//! starts the job with [`Scheduler::start_timed`](crate::tasks::Scheduler::start_timed),
//! so a run that found nothing to do leaves no history, and its [`Runner`]
//! starts the same job for "Run now", at `requested` and kept. Each server
//! timer records its passes in a [`Registry`].

use std::collections::BTreeMap;
use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, Mutex};

use serde::Serialize;

use crate::tasks::{self, Job, JobSpec, NewTask, Priority, Scheduler};
use moss_platform::api;
use moss_platform::timestamp::Timestamp;

/// One recurring runner, as the route lists it.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Schedule {
    /// A stable id: `metadata.changes`, `metadata.sweep`, `tasks.prune`, `scan.<library id>`.
    pub id: String,
    /// A short name for people.
    pub label: String,
    /// `server` or `library`.
    pub scope: &'static str,
    /// The library a `library` schedule belongs to.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub library_id: String,
    /// The schedule as text: an interval such as `6h0m0s`, a cron schedule such
    /// as `0 3 * * *`, or `manual`.
    pub schedule: String,
    /// Seconds between passes; null when there is no fixed gap (a cron
    /// schedule, manual scans).
    pub cadence_s: Option<i64>,
    /// When it last ran; null when it has not.
    pub last_run: Option<Timestamp>,
    /// When it runs next; null when that is not known, with `next_run_reason`.
    pub next_run: Option<Timestamp>,
    /// Why `next_run` is null.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub next_run_reason: String,
    /// Whether a pass starts a job or task (it then shows on the Jobs page).
    pub runs_as_task: bool,
    /// How the last pass went, for a runner that reports it (the `.strm`
    /// export); absent for the others.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub status: Option<RunStatus>,
    /// The state of a server that listens rather than runs passes (the NFS
    /// export, `export.nfs`); absent for the others.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub listener: Option<ListenerStatus>,
    /// The state of the library mount (`export.mount`); absent for the
    /// others.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub mount: Option<MountStatus>,
}

/// The state of the library mount.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct MountStatus {
    /// `off`, `mounting`, `mounted`, `error` or `unsupported`.
    pub state: MountState,
    /// The folder it is mounted at, or would be; null when no folder is set
    /// or the export is off.
    pub path: Option<String>,
    /// When it entered this state.
    pub since: Timestamp,
    /// Why it is in `error` or `unsupported`; null in the other states.
    pub error: Option<String>,
    /// Something to know about the working mount, such as that only the
    /// user moss runs as can read it; null when there is nothing, and in
    /// the states other than `mounted`.
    pub note: Option<String>,
    /// The last error since moss started, also after a recovery; null when
    /// there was none.
    pub last_error: Option<String>,
    /// When the last error happened.
    pub last_error_at: Option<Timestamp>,
}

/// What the library mount is doing.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum MountState {
    /// No folder is set, or the export is off: nothing is mounted.
    Off,
    /// The first mount is being made.
    Mounting,
    /// Mounted, and the last health check passed.
    Mounted,
    /// Not mounted, or not answering; it is retried with backoff.
    Error,
    /// This platform, or this build, cannot mount.
    Unsupported,
}

/// The state of a listening server.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct ListenerStatus {
    /// Whether it accepts connections now.
    pub listening: bool,
    /// The port it listens on, or would when turned on.
    pub port: u16,
    /// Why it is not listening although it is turned on (the port is
    /// taken, the listener failed); null otherwise.
    pub error: Option<String>,
}

/// How a runner's last pass went.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct RunStatus {
    /// `ok`, `error` (the pass could not run, or some files failed) or `off`
    /// (the runner is turned off; the pass did nothing).
    pub state: &'static str,
    /// What happened, in words.
    pub message: String,
    /// The files the pass wrote.
    pub files_written: u64,
    /// The files the pass removed.
    pub files_removed: u64,
    /// The files the pass could not write or remove.
    pub errors: u64,
}

/// The jobs a run started, each with whether it was already active and
/// was raised instead.
pub type Started = Vec<(Job, bool)>;

/// A boxed future of a [`Runner`].
pub type RunFuture = Pin<Box<dyn Future<Output = Result<Started, RunError>> + Send>>;

/// Starts a schedule's job for "Run now", at `requested` and created by the
/// user it is given, or raises the active one.
pub type Runner = Arc<dyn Fn(String) -> RunFuture + Send + Sync>;

/// Starts a library's scan for "Run now": `(library id, user id)`.
pub type ScanRunner = Arc<dyn Fn(String, String) -> RunFuture + Send + Sync>;

/// The job of a schedule that runs one task: a `job` job keyed `key` with
/// one `task` task. A timer starts it at `level` with
/// [`Scheduler::start_timed`]; "Run now" at `requested`.
#[derive(Clone, Copy, Debug)]
pub struct OneTaskJob {
    pub job: &'static str,
    pub key: &'static str,
    pub task: &'static str,
    pub level: Priority,
}

impl OneTaskJob {
    fn spec(&self, priority: Priority, created_by: String) -> JobSpec {
        JobSpec {
            kind: self.job.to_string(),
            key: self.key.to_string(),
            subject: None,
            priority,
            created_by,
            params: None,
        }
    }

    /// Starts the job for its timer: none when its task kind says there is
    /// nothing to do, and kept only when the run did something.
    pub async fn start_timed(
        &self,
        scheduler: &Arc<Scheduler>,
    ) -> tasks::Result<Option<(Job, bool)>> {
        scheduler
            .start_timed(
                &self.spec(self.level, String::new()),
                vec![NewTask::new(self.task, self.key)],
            )
            .await
    }

    /// Starts the job for a person, or raises the active one.
    pub async fn start_for(
        &self,
        scheduler: &Arc<Scheduler>,
        user: String,
    ) -> tasks::Result<(Job, bool)> {
        scheduler
            .start_job(
                &self.spec(Priority::Requested, user),
                vec![NewTask::new(self.task, self.key)],
            )
            .await
    }

    /// Runs `timer`, starting the job at each of its runs and waiting for
    /// it to end, and sets the job's "Run now" in `schedules`. The timer's
    /// id is the schedule's.
    pub fn every(
        self,
        timer: crate::timer::Timer,
        scheduler: Arc<Scheduler>,
        schedules: Arc<Registry>,
        background: &moss_platform::background::Background,
    ) -> tokio::task::JoinHandle<()> {
        schedules.set_runner(self.job, self.runner(Arc::clone(&scheduler)));
        let cancel = background.token();
        timer.spawn(background, Some(schedules), move |_| {
            let (scheduler, cancel) = (Arc::clone(&scheduler), cancel.clone());
            async move { self.run_timed(&scheduler, &cancel).await }
        })
    }

    /// Starts the job for its timer and waits until it has ended or `cancel`
    /// is cancelled.
    pub async fn run_timed(
        &self,
        scheduler: &Arc<Scheduler>,
        cancel: &tokio_util::sync::CancellationToken,
    ) {
        match self.start_timed(scheduler).await {
            Ok(None) => {}
            Ok(Some((job, _))) => {
                tokio::select! {
                    _ = cancel.cancelled() => {}
                    _ = scheduler.until_job_done(&job.id) => {}
                }
            }
            Err(e) => tracing::warn!(job = self.job, error = %e, "schedules: cannot start the job"),
        }
    }

    /// The "Run now" runner of this job.
    pub fn runner(self, scheduler: Arc<Scheduler>) -> Runner {
        Arc::new(move |user| {
            let scheduler = Arc::clone(&scheduler);
            Box::pin(async move {
                self.start_for(&scheduler, user)
                    .await
                    .map(|started| vec![started])
                    .map_err(RunError::failed)
            })
        })
    }
}

/// Why "Run now" did not start anything.
#[derive(Debug, PartialEq)]
pub enum RunError {
    /// No schedule has the id.
    Unknown,
    /// The schedule is a listener or a mount, not a job.
    NotRunnable,
    /// The work is off; a 409 with the code.
    Off(api::ErrorCode, String),
    /// Starting the job failed.
    Failed(String),
}

impl RunError {
    /// A start that failed.
    pub fn failed(e: impl std::fmt::Display) -> RunError {
        RunError::Failed(e.to_string())
    }
}

/// The server timers' records.
pub struct Registry {
    now: Arc<dyn Fn() -> Timestamp + Send + Sync>,
    entries: Mutex<BTreeMap<String, Schedule>>,
    zone: Arc<moss_platform::schedule::ServerZone>,
    runners: Mutex<BTreeMap<String, Runner>>,
    scans: Mutex<Option<ScanRunner>>,
}

impl Registry {
    /// Uses `zone` for cron times.
    pub fn with_zone(mut self, zone: Arc<moss_platform::schedule::ServerZone>) -> Registry {
        self.zone = zone;
        self
    }

    /// The server time zone.
    pub fn zone(&self) -> chrono_tz::Tz {
        self.zone.get()
    }

    /// A registry on the real clock.
    pub fn new() -> Registry {
        Registry::with_clock(Arc::new(Timestamp::now))
    }

    /// A registry on `now`, for tests.
    pub fn with_clock(now: Arc<dyn Fn() -> Timestamp + Send + Sync>) -> Registry {
        Registry {
            now,
            entries: Mutex::new(BTreeMap::new()),
            zone: Arc::new(moss_platform::schedule::ServerZone::default()),
            runners: Mutex::new(BTreeMap::new()),
            scans: Mutex::new(None),
        }
    }

    /// Sets how "Run now" starts the job of the server timer `id`.
    pub fn set_runner(&self, id: &str, runner: Runner) {
        self.runners
            .lock()
            .expect("schedules")
            .insert(id.to_string(), runner);
    }

    /// Sets how "Run now" starts a library's scan.
    pub fn set_scan_runner(&self, runner: ScanRunner) {
        *self.scans.lock().expect("schedules") = Some(runner);
    }

    /// "Run now" for the server timer `id`.
    pub async fn run_now(&self, id: &str, user: &str) -> Result<Started, RunError> {
        if !self.entries.lock().expect("schedules").contains_key(id) {
            return Err(RunError::Unknown);
        }
        let runner = self.runners.lock().expect("schedules").get(id).cloned();
        let runner = runner.ok_or(RunError::NotRunnable)?;
        runner(user.to_string()).await
    }

    /// "Run now" for a library's scan.
    pub async fn scan_now(&self, library_id: &str, user: &str) -> Result<Started, RunError> {
        let runner = self.scans.lock().expect("schedules").clone();
        let runner = runner.ok_or(RunError::NotRunnable)?;
        runner(library_id.to_string(), user.to_string()).await
    }

    /// Adds a server timer on `schedule`. Until it reports, `next_run` is null.
    pub fn register(
        &self,
        id: &str,
        label: &str,
        schedule: &moss_platform::schedule::Schedule,
        runs_as_task: bool,
    ) {
        let entry = Schedule {
            id: id.to_string(),
            label: label.to_string(),
            scope: "server",
            library_id: String::new(),
            schedule: schedule.text(),
            cadence_s: cadence_of(schedule),
            last_run: None,
            next_run: None,
            next_run_reason: "Has not run yet".to_string(),
            runs_as_task,
            status: None,
            listener: None,
            mount: None,
        };
        self.entries
            .lock()
            .expect("schedules")
            .insert(id.to_string(), entry);
    }

    /// Records that the timer `id` is due to run first at `at`.
    pub fn planned(&self, id: &str, at: Timestamp) {
        if let Some(e) = self.entries.lock().expect("schedules").get_mut(id) {
            e.next_run = Some(at);
            e.next_run_reason.clear();
        }
    }

    /// Records a pass of `id` now.
    pub fn ran(&self, id: &str) {
        let now = (self.now)();
        if let Some(e) = self.entries.lock().expect("schedules").get_mut(id) {
            e.last_run = Some(now);
        }
    }

    /// Changes the schedule of `id`. The next run stays unknown until the timer plans it.
    pub fn set_schedule(&self, id: &str, schedule: &moss_platform::schedule::Schedule) {
        if let Some(e) = self.entries.lock().expect("schedules").get_mut(id) {
            e.schedule = schedule.text();
            e.cadence_s = cadence_of(schedule);
            e.next_run = None;
            e.next_run_reason = "Not planned yet".to_string();
        }
    }

    /// Records how the last pass of `id` went.
    pub fn set_status(&self, id: &str, status: RunStatus) {
        if let Some(e) = self.entries.lock().expect("schedules").get_mut(id) {
            e.status = Some(status);
        }
    }

    /// Records the state of the listening server `id`.
    pub fn set_listener(&self, id: &str, listener: ListenerStatus) {
        if let Some(e) = self.entries.lock().expect("schedules").get_mut(id) {
            e.listener = Some(listener);
        }
    }

    /// Records the state of the library mount `id`.
    pub fn set_mount(&self, id: &str, mount: MountStatus) {
        if let Some(e) = self.entries.lock().expect("schedules").get_mut(id) {
            e.mount = Some(mount);
        }
    }

    /// The server timers, by id.
    pub fn snapshot(&self) -> Vec<Schedule> {
        self.entries
            .lock()
            .expect("schedules")
            .values()
            .cloned()
            .collect()
    }

    /// The clock the registry reads.
    pub fn now(&self) -> Timestamp {
        (self.now)()
    }
}

impl Default for Registry {
    fn default() -> Registry {
        Registry::new()
    }
}

pub fn cadence_of(schedule: &moss_platform::schedule::Schedule) -> Option<i64> {
    match schedule.every_seconds() {
        0 => None,
        n => Some(n),
    }
}

#[cfg(test)]
mod tests;
