//! The queue's values: priorities, states, jobs, tasks and the descriptions
//! that cross the store boundary. Port of `internal/platform/tasks/types.go`
//! and the value half of `kind.go`.

use std::sync::Arc;

use moss_platform::timestamp::{Duration, Timestamp, HOUR, MINUTE};

/// Orders work. A job has one priority, set from what triggered it, and its
/// tasks inherit it. Higher runs first.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Default)]
pub enum Priority {
    /// Runs only when nothing else wants the slot (automatic retries).
    #[default]
    Idle = 0,
    /// Can wait hours (purge, provider-data sweep).
    Background = 1,
    /// Automatic work that should finish soon (timed scan).
    Normal = 2,
    /// Work a person is waiting for.
    Requested = 3,
}

impl Priority {
    /// The level's API name.
    pub fn as_str(self) -> &'static str {
        match self {
            Priority::Idle => "idle",
            Priority::Background => "background",
            Priority::Normal => "normal",
            Priority::Requested => "requested",
        }
    }

    /// The stored integer.
    pub fn as_i64(self) -> i64 {
        self as i64
    }

    /// The inverse of [`Priority::as_str`].
    pub fn parse(s: &str) -> Option<Priority> {
        match s {
            "idle" => Some(Priority::Idle),
            "background" => Some(Priority::Background),
            "normal" => Some(Priority::Normal),
            "requested" => Some(Priority::Requested),
            _ => None,
        }
    }

    /// The next level up, capped at [`Priority::Requested`].
    pub fn bump(self) -> Priority {
        match self {
            Priority::Idle => Priority::Background,
            Priority::Background => Priority::Normal,
            Priority::Normal | Priority::Requested => Priority::Requested,
        }
    }

    /// From a stored integer; an unknown value reads as [`Priority::Idle`], as
    /// Go's cast of an out-of-range int does not (it stays invalid there).
    pub fn from_i64(value: i64) -> Priority {
        match value {
            1 => Priority::Background,
            2 => Priority::Normal,
            3 => Priority::Requested,
            _ => Priority::Idle,
        }
    }
}

/// Where a job is in its life. Queued, running and paused jobs are active: at
/// most one per (kind, key) exists.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum JobState {
    /// No task has been claimed yet.
    #[default]
    Queued,
    /// A task is or was claimed.
    Running,
    /// Dispatching is paused.
    Paused,
    /// No task pending or running.
    Completed,
    /// A task failed fatally.
    Failed,
    /// A person canceled it.
    Canceled,
}

impl JobState {
    /// The stored and API name.
    pub fn as_str(self) -> &'static str {
        match self {
            JobState::Queued => "queued",
            JobState::Running => "running",
            JobState::Paused => "paused",
            JobState::Completed => "completed",
            JobState::Failed => "failed",
            JobState::Canceled => "canceled",
        }
    }

    /// Reads a stored value.
    pub fn parse(s: &str) -> Option<JobState> {
        match s {
            "queued" => Some(JobState::Queued),
            "running" => Some(JobState::Running),
            "paused" => Some(JobState::Paused),
            "completed" => Some(JobState::Completed),
            "failed" => Some(JobState::Failed),
            "canceled" => Some(JobState::Canceled),
            _ => None,
        }
    }

    /// Whether the job still holds its (kind, key).
    pub fn active(self) -> bool {
        matches!(
            self,
            JobState::Queued | JobState::Running | JobState::Paused
        )
    }
}

/// Where a task is. A succeeded task is deleted, so there is no such state.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum TaskState {
    /// Waiting to be claimed.
    #[default]
    Pending,
    /// Held by a worker.
    Running,
    /// The attempt failed and the task's row stays for history.
    Failed,
    /// A person or a job end canceled it.
    Canceled,
}

impl TaskState {
    /// The stored and API name.
    pub fn as_str(self) -> &'static str {
        match self {
            TaskState::Pending => "pending",
            TaskState::Running => "running",
            TaskState::Failed => "failed",
            TaskState::Canceled => "canceled",
        }
    }

    /// Reads a stored value.
    pub fn parse(s: &str) -> Option<TaskState> {
        match s {
            "pending" => Some(TaskState::Pending),
            "running" => Some(TaskState::Running),
            "failed" => Some(TaskState::Failed),
            "canceled" => Some(TaskState::Canceled),
            _ => None,
        }
    }
}

/// Go's `json.RawMessage`: JSON text carried through unchanged, so a stored
/// payload keeps the field order it was serialised in (O24 — a
/// `serde_json::Value` would sort its object keys on the way back out).
#[derive(Debug, Clone)]
pub struct RawJson(Box<serde_json::value::RawValue>);

impl RawJson {
    /// The JSON text.
    pub fn get(&self) -> &str {
        self.0.get()
    }

    /// Parses `text` as one JSON value; `None` when it is not JSON.
    pub fn from_string(text: String) -> Option<RawJson> {
        serde_json::value::RawValue::from_string(text)
            .ok()
            .map(RawJson)
    }
}

impl Default for RawJson {
    fn default() -> RawJson {
        RawJson(serde_json::value::RawValue::NULL.to_owned())
    }
}

impl PartialEq for RawJson {
    fn eq(&self, other: &RawJson) -> bool {
        self.get() == other.get()
    }
}

impl Eq for RawJson {}

impl serde::Serialize for RawJson {
    fn serialize<S: serde::Serializer>(
        &self,
        serializer: S,
    ) -> std::result::Result<S::Ok, S::Error> {
        self.0.serialize(serializer)
    }
}

/// Serialises `value` as raw JSON, as Go's `json.Marshal` would. An
/// unserialisable value (a non-finite float) becomes `null`, which is what the
/// port's other writers do with one.
pub fn to_raw<T: serde::Serialize + ?Sized>(value: &T) -> RawJson {
    match serde_json::value::to_raw_value(value) {
        Ok(raw) => RawJson(raw),
        Err(_) => RawJson::default(),
    }
}

/// A stored job. Counters satisfy, at every commit:
/// `tasks_total = tasks_done +` (stored task rows of the job), and
/// `tasks_failed =` (stored tasks of the job in state failed). Succeeded tasks
/// are deleted, so only the counters remember them.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Job {
    /// The job id.
    pub id: String,
    /// Its kind.
    pub kind: String,
    /// Its dedup key.
    pub key: String,
    /// What it runs on, in words; `None` when the kind and key name it.
    pub subject: Option<String>,
    /// The priority it was created with.
    pub priority: Priority,
    /// Where it is in its life.
    pub state: JobState,
    /// The user id; empty when moss started the job.
    pub created_by: String,
    /// Kind-specific JSON.
    pub params: Option<serde_json::Value>,
    /// Kind-specific JSON.
    pub progress: Option<RawJson>,
    /// Kind-specific JSON.
    pub result: Option<RawJson>,
    /// A JSON array of warning strings.
    pub warnings: Option<serde_json::Value>,
    /// Why it failed.
    pub error: String,
    /// Tasks ever enqueued.
    pub tasks_total: i64,
    /// Tasks that succeeded.
    pub tasks_done: i64,
    /// Tasks that failed.
    pub tasks_failed: i64,
    /// When it was created.
    pub created_at: Timestamp,
    /// Zero until the first task is claimed.
    pub started_at: Timestamp,
    /// Zero while active.
    pub finished_at: Timestamp,
}

/// A stored task. `job_id` is empty for a standalone task.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Task {
    /// The task id.
    pub id: String,
    /// The job it belongs to; empty for a standalone task.
    pub job_id: String,
    /// Its kind.
    pub kind: String,
    /// Dedup key: one pending or running task per (kind, key).
    pub key: String,
    /// Kind-specific JSON.
    pub payload: Option<serde_json::Value>,
    /// Inherited from the job.
    pub priority: Priority,
    /// Sorts first at its level after a preemption.
    pub boost: bool,
    /// The one-level preemption bump was used.
    pub bumped: bool,
    /// Where it is.
    pub state: TaskState,
    /// Failed attempts so far.
    pub attempts: i64,
    /// Automatic idle retries started so far.
    pub idle_retries: i64,
    /// Not before this instant.
    pub run_after: Timestamp,
    /// Failed tasks only: when the idle retry is due; zero when none.
    pub retry_at: Timestamp,
    /// Kind-specific resume point.
    pub checkpoint: Option<serde_json::Value>,
    /// The last failure's message.
    pub last_error: String,
    /// When it was enqueued.
    pub created_at: Timestamp,
    /// When the claim happened.
    pub started_at: Timestamp,
    /// When it failed or was canceled.
    pub finished_at: Timestamp,
}

impl From<&Task> for PendingTask {
    fn from(t: &Task) -> PendingTask {
        PendingTask {
            id: t.id.clone(),
            job_id: t.job_id.clone(),
            kind: t.kind.clone(),
            key: t.key.clone(),
            priority: t.priority,
            boost: t.boost,
            run_after: t.run_after,
            created_at: t.created_at,
        }
    }
}

/// What the dispatcher's in-memory index needs about a pending task: no
/// payload.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct PendingTask {
    /// The task id.
    pub id: String,
    /// The job it belongs to; empty for a standalone task.
    pub job_id: String,
    /// Its kind.
    pub kind: String,
    /// Dedup key.
    pub key: String,
    /// Its level.
    pub priority: Priority,
    /// Sorts first at its level.
    pub boost: bool,
    /// Not before this instant.
    pub run_after: Timestamp,
    /// When it was enqueued.
    pub created_at: Timestamp,
}

/// Describes a job to insert. Kind and key are required.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct NewJob {
    /// The kind.
    pub kind: String,
    /// The dedup key.
    pub key: String,
    /// What it runs on, in words (a title, a request); `None` when the kind
    /// and key name it. A start that joins an active job fills the job's
    /// subject only when it has none.
    pub subject: Option<String>,
    /// The level.
    pub priority: Priority,
    /// The user id; empty for an automatic job.
    pub created_by: String,
    /// Kind-specific JSON.
    pub params: Option<serde_json::Value>,
}

/// Describes a task to enqueue. Kind and key are required; payload defaults to
/// `{}`. `skip_if_failed` is set by the scheduler from the kind.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct NewTask {
    /// The kind.
    pub kind: String,
    /// The dedup key.
    pub key: String,
    /// Kind-specific JSON.
    pub payload: Option<serde_json::Value>,
    /// Zero means now.
    pub run_after: Timestamp,
    /// Do nothing when a failed task has this (kind, key).
    pub skip_if_failed: bool,
}

impl NewTask {
    /// A task of `kind` and `key` with no payload.
    pub fn new(kind: &str, key: &str) -> NewTask {
        NewTask {
            kind: kind.to_string(),
            key: key.to_string(),
            ..NewTask::default()
        }
    }
}

/// Reports what a batch did.
#[derive(Debug, Clone, Default)]
pub struct EnqueueResult {
    /// Inserted.
    pub added: i64,
    /// Already pending elsewhere or lower, taken over and raised.
    pub moved: i64,
    /// Already pending or running at the same or a higher level, left alone.
    pub covered: i64,
    /// `skip_if_failed` hit.
    pub skipped: i64,
    /// The tasks the index must add or update.
    pub pending: Vec<PendingTask>,
}

/// Reports what canceling a job did. `running` lists tasks that were running:
/// the scheduler interrupts them, and each ends with `cancel_task`.
#[derive(Debug, Clone, Default)]
pub struct Cancellation {
    /// Pending tasks canceled.
    pub canceled: i64,
    /// Running tasks the scheduler must interrupt.
    pub running: Vec<String>,
}

/// Says how a running task returns to pending.
#[derive(Debug, Clone, Default)]
pub struct RequeueOptions {
    /// Raises the priority one level (once per task) and sets `boost`.
    pub preempted: bool,
    /// Delays the next run; zero means now.
    pub run_after: Timestamp,
}

/// Describes a task that stops failing.
#[derive(Debug, Clone, Default)]
pub struct FailSpec {
    /// The failure message.
    pub error: String,
    /// When the idle retry is due; zero means the task stops.
    pub retry_at: Timestamp,
}

/// Updates a job's JSON columns; `None` fields stay as they are.
#[derive(Debug, Clone, Default)]
pub struct JobData {
    /// The progress JSON.
    pub progress: Option<RawJson>,
    /// The result JSON.
    pub result: Option<RawJson>,
    /// The warnings JSON array.
    pub warnings: Option<serde_json::Value>,
}

// --- kinds -------------------------------------------------------------

/// A kind's attempt budget when `max_attempts` is zero.
pub const DEFAULT_MAX_ATTEMPTS: i64 = 3;

/// The handler of one task: what a kind does.
pub type Handler = Arc<
    dyn Fn(Task, super::Runtime) -> futures_future::BoxFuture<Result<(), TaskFailure>>
        + Send
        + Sync,
>;

/// Whether a task a timer is about to start has anything to do (see
/// [`Kind::has_work`]). An error is not an answer: the task then runs and
/// reports it.
pub type WorkCheck =
    Arc<dyn Fn(&NewTask) -> futures_future::BoxFuture<Result<bool, String>> + Send + Sync>;

/// Small alias module so `Handler` reads without naming the futures crate in
/// its signature.
pub mod futures_future {
    use std::future::Future;
    use std::pin::Pin;

    /// A boxed, sendable future.
    pub type BoxFuture<T> = Pin<Box<dyn Future<Output = T> + Send>>;
}

/// A registered task type. Registering happens once per kind, before the
/// scheduler runs.
#[derive(Clone)]
pub struct Kind {
    /// The kind's name.
    pub name: String,
    /// What it does.
    pub handle: Handler,
    /// The lanes the task holds besides the implicit `workers` lane.
    pub lanes: Vec<String>,
    /// Kinds this one lets go first, in every job: its tasks start only when
    /// no task of those kinds runs, and none is ready to run at the same or a
    /// higher priority.
    pub after: Vec<String>,
    /// Interrupted and requeued when its job is paused (and for a requested
    /// task that needs its lane).
    pub preemptible: bool,
    /// Makes a failed task with the same key block a new one.
    pub skip_if_failed: bool,
    /// Attempts before the task fails; 0 means [`DEFAULT_MAX_ATTEMPTS`].
    pub max_attempts: i64,
    /// The wait before attempt n+1 once n attempts failed; `None` means
    /// [`default_backoff`].
    pub backoff: Option<Arc<dyn Fn(i64) -> Duration + Send + Sync>>,
    /// Ends a task that runs longer than this; zero means none.
    pub timeout: Duration,
    /// Ends a task that has not reported progress, saved a checkpoint or
    /// enqueued children for this long; zero means no check.
    pub no_progress: Duration,
    /// Short timed upkeep (the download refresh, the sweeps): its task holds
    /// no `workers` slot, so it never waits behind long jobs, and a failure
    /// is not retried, since the next timed run is the retry.
    pub upkeep: bool,
    /// Asked by [`Scheduler::start_timed`](super::Scheduler::start_timed)
    /// for each seed task before any job row exists: a task that has nothing
    /// to do is dropped, and a timed start left with no task creates no job.
    /// `None`: a task always has work.
    pub has_work: Option<WorkCheck>,
}

impl std::fmt::Debug for Kind {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Kind").field("name", &self.name).finish()
    }
}

impl Kind {
    /// A kind with a name and a handler and every other field zero.
    pub fn new(
        name: &str,
        handle: impl Fn(Task, super::Runtime) -> futures_future::BoxFuture<Result<(), TaskFailure>>
            + Send
            + Sync
            + 'static,
    ) -> Kind {
        Kind {
            name: name.to_string(),
            handle: Arc::new(handle),
            lanes: Vec::new(),
            after: Vec::new(),
            preemptible: false,
            skip_if_failed: false,
            max_attempts: 0,
            backoff: None,
            timeout: Duration::ZERO,
            no_progress: Duration::ZERO,
            upkeep: false,
            has_work: None,
        }
    }

    /// Sets [`Kind::has_work`].
    pub fn with_work_check(
        mut self,
        check: impl Fn(&NewTask) -> futures_future::BoxFuture<Result<bool, String>>
            + Send
            + Sync
            + 'static,
    ) -> Kind {
        self.has_work = Some(Arc::new(check));
        self
    }

    /// This kind as short timed upkeep (see [`Kind::upkeep`]).
    pub fn upkeep(mut self) -> Kind {
        self.upkeep = true;
        self
    }

    /// The attempts this kind allows.
    pub fn max_attempts(&self) -> i64 {
        if self.max_attempts > 0 {
            self.max_attempts
        } else {
            DEFAULT_MAX_ATTEMPTS
        }
    }

    /// The wait before the next attempt.
    pub fn backoff(&self, failed: i64) -> Duration {
        match &self.backoff {
            Some(f) => f(failed),
            None => default_backoff(failed),
        }
    }
}

/// Waits one minute, then ten, then an hour.
pub fn default_backoff(failed: i64) -> Duration {
    steps(&[MINUTE, Duration(10 * MINUTE.0), HOUR])(failed)
}

/// Returns a backoff function that waits `d[0]` after the first failure,
/// `d[1]` after the second, and the last step from then on.
pub fn steps(d: &[Duration]) -> impl Fn(i64) -> Duration {
    let d = d.to_vec();
    move |failed: i64| -> Duration {
        if d.is_empty() {
            return Duration::ZERO;
        }
        let mut i = failed - 1;
        if i < 0 {
            i = 0;
        }
        if i >= d.len() as i64 {
            i = d.len() as i64 - 1;
        }
        d[i as usize]
    }
}

/// The automatic retry chain after a task fails for good: the delay before
/// idle retry n+1. After the last one the task stops.
pub fn idle_retry_delays() -> Vec<Duration> {
    vec![
        Duration(24 * HOUR.0),
        Duration(3 * 24 * HOUR.0),
        Duration(7 * 24 * HOUR.0),
    ]
}

/// Why a handler stopped.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Steer {
    /// Fail the task and retry by the kind's budget.
    #[default]
    Plain,
    /// Fail the task now, with no further attempts; idle retries follow.
    Permanent,
    /// Fail the task and the whole job (a missing library root).
    Fatal,
    /// A dependency is down (TMDB): requeue without using an attempt and pause
    /// the task's lanes.
    Unavailable,
}

/// A handler failure: Go's `error` plus the steer the kind's helpers attach.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{message}")]
pub struct TaskFailure {
    /// What went wrong.
    pub message: String,
    /// How the worker should treat it.
    pub steer: Steer,
}

impl TaskFailure {
    /// An ordinary failure: retried by the kind's budget.
    pub fn plain(message: impl Into<String>) -> TaskFailure {
        TaskFailure {
            message: message.into(),
            steer: Steer::Plain,
        }
    }

    /// Fails now, with no further attempts.
    pub fn permanent(message: impl Into<String>) -> TaskFailure {
        TaskFailure {
            message: message.into(),
            steer: Steer::Permanent,
        }
    }

    /// Fails the whole job.
    pub fn fatal(message: impl Into<String>) -> TaskFailure {
        TaskFailure {
            message: message.into(),
            steer: Steer::Fatal,
        }
    }

    /// A dependency is down: requeue without an attempt.
    pub fn unavailable(message: impl Into<String>) -> TaskFailure {
        TaskFailure {
            message: message.into(),
            steer: Steer::Unavailable,
        }
    }
}

/// Outcomes of a task attempt, for metrics.
pub const OUTCOME_SUCCEEDED: &str = "succeeded";
/// See [`OUTCOME_SUCCEEDED`].
pub const OUTCOME_FAILED: &str = "failed";
/// See [`OUTCOME_SUCCEEDED`].
pub const OUTCOME_RETRIED: &str = "retried";
/// See [`OUTCOME_SUCCEEDED`].
pub const OUTCOME_CANCELED: &str = "canceled";
/// See [`OUTCOME_SUCCEEDED`].
pub const OUTCOME_INTERRUPTED: &str = "interrupted";

/// Every outcome, for metrics that pre-register their labels.
pub const OUTCOMES: [&str; 5] = [
    OUTCOME_SUCCEEDED,
    OUTCOME_FAILED,
    OUTCOME_RETRIED,
    OUTCOME_CANCELED,
    OUTCOME_INTERRUPTED,
];
