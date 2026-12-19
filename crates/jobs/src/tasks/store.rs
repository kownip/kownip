//! The store: jobs, tasks and job logs in SQL, one transaction per method so
//! the task row, the job counters and the job state change together. Port of
//! `internal/platform/tasks/store.go`; the SQL is copied verbatim.
//!
//! Every state change takes the scheduler's serialisation lock first: the
//! Postgres advisory transaction lock, or an `UPDATE jobs ... WHERE 1 = 0` that
//! takes SQLite's write reservation before the first read. Enqueue can move a
//! task between jobs while completion and promotion touch the same rows, so
//! locking individual rows would allow both stale decisions and deadlocks.

use std::sync::{Arc, Mutex};

use moss_platform::changes::Change;
use moss_platform::db::{Db, Query, Row, Tx, Value};
use moss_platform::timestamp::Timestamp;

use super::{
    placeholders, Cancellation, EnqueueResult, Error, FailSpec, Job, JobData, JobState, NewJob,
    NewTask, PendingTask, Priority, RawJson, RecoveryResult, RequeueOptions, Result, Task,
    TaskState,
};

/// How the time source is injected, as Go's `Store.now` field lets its tests.
pub type NowFn = Arc<dyn Fn() -> Timestamp + Send + Sync>;

/// Persists jobs, tasks and job logs. Safe for concurrent use.
pub struct Store {
    db: Db,
    now: Mutex<NowFn>,
}

impl std::fmt::Debug for Store {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("tasks::Store").finish_non_exhaustive()
    }
}

/// The active job states, as a SQL list.
const ACTIVE_JOB_SQL: &str = "('queued', 'running', 'paused')";
/// The live task states, as a SQL list.
const LIVE_TASK_SQL: &str = "('pending', 'running')";
/// The dead job states, as a SQL list.
const DEAD_JOB_SQL: &str = "('canceled', 'failed')";

const JOB_COLS: &str =
    "id, kind, key, priority, state, created_by, params, progress, result, warnings, error, \
tasks_total, tasks_done, tasks_failed, created_at, started_at, finished_at, subject";

const TASK_COLS: &str =
    "id, job_id, kind, key, payload, priority, boost, bumped, state, attempts, idle_retries, \
run_after, retry_at, checkpoint, last_error, created_at, started_at, finished_at";

impl Store {
    /// A store over `database`, which must have the schema applied.
    pub fn new(database: Db) -> Store {
        Store {
            db: database,
            now: Mutex::new(Arc::new(Timestamp::now)),
        }
    }

    /// Replaces the time source; for tests.
    pub fn set_clock(&self, now: NowFn) {
        if let Ok(mut slot) = self.now.lock() {
            *slot = now;
        }
    }

    /// The database underneath, for a test that inspects rows.
    pub fn db(&self) -> &Db {
        &self.db
    }

    pub(super) fn now(&self) -> Timestamp {
        match self.now.lock() {
            Ok(slot) => (slot)(),
            Err(_) => Timestamp::now(),
        }
    }

    /// Runs `body` in a transaction under the scheduler lock.
    pub(super) async fn in_tx<T, F>(&self, name: &str, body: F) -> Result<T>
    where
        F: AsyncFnOnce(&mut Tx) -> Result<T>,
    {
        let mut tx = self
            .db
            .begin()
            .await
            .map_err(|e| Error::Message(format!("tasks: begin {name}: {e}")))?;
        let locked: Result<()> = async {
            if self.db.is_postgres() {
                tx.execute(
                    self.db()
                        .query("SELECT pg_advisory_xact_lock(1802465139, 1952543595)"),
                )
                .await
                .map_err(|e| Error::Message(format!("tasks: lock {name}: {e}")))?;
            } else {
                tx.execute(self.db.query("UPDATE jobs SET id = id WHERE 1 = 0"))
                    .await
                    .map_err(|e| Error::Message(format!("tasks: lock {name}: {e}")))?;
            }
            Ok(())
        }
        .await;
        if let Err(e) = locked {
            tx.rollback().await.ok();
            return Err(e);
        }
        let out = body(&mut tx).await;
        match out {
            Ok(value) => {
                tx.commit()
                    .await
                    .map_err(|e| Error::Message(format!("tasks: commit {name}: {e}")))?;
                Ok(value)
            }
            Err(e) => {
                tx.rollback().await.ok();
                Err(e)
            }
        }
    }

    // --- reads ---------------------------------------------------------

    /// The job, or [`Error::NotFound`].
    pub async fn get_job(&self, id: &str) -> Result<Job> {
        let row = self
            .db
            .query(&format!("SELECT {JOB_COLS} FROM jobs WHERE id = ?"))
            .bind(id)
            .fetch_optional(self.db())
            .await
            .map_err(|e| Error::Message(format!("tasks: get job: {e}")))?;
        match row {
            Some(row) => scan_job(&row).map_err(|e| Error::Message(format!("tasks: get job: {e}"))),
            None => Err(Error::NotFound),
        }
    }

    async fn get_job_in(tx: &mut Tx, id: &str) -> Result<Job> {
        let row = tx
            .query(&format!("SELECT {JOB_COLS} FROM jobs WHERE id = ?"))
            .bind(id)
            .fetch_optional_tx(tx)
            .await
            .map_err(|e| Error::Message(format!("tasks: get job: {e}")))?;
        match row {
            Some(row) => scan_job(&row),
            None => Err(Error::NotFound),
        }
    }

    /// The queued, running or paused job for (kind, key).
    pub async fn active_job(&self, kind: &str, key: &str) -> Result<Option<Job>> {
        let row = self
            .db
            .query(&format!(
                "SELECT {JOB_COLS} FROM jobs WHERE kind = ? AND key = ? AND state IN {ACTIVE_JOB_SQL}"
            ))
            .bind(kind)
            .bind(key)
            .fetch_optional(self.db())
            .await
            .map_err(|e| Error::Message(format!("tasks: active job: {e}")))?;
        row.as_ref()
            .map(scan_job)
            .transpose()
            .map_err(|e| Error::Message(format!("tasks: active job: {e}")))
    }

    /// Whether a task of (kind, key) is pending or running, so enqueueing
    /// it again would add nothing.
    pub async fn live_task(&self, kind: &str, key: &str) -> Result<bool> {
        let row = self
            .db
            .query(&format!(
                "SELECT 1 FROM tasks WHERE kind = ? AND key = ? AND state IN {LIVE_TASK_SQL} LIMIT 1"
            ))
            .bind(kind)
            .bind(key)
            .fetch_optional(self.db())
            .await
            .map_err(|e| Error::Message(format!("tasks: live task: {e}")))?;
        Ok(row.is_some())
    }

    /// The newest job of a kind and key, active or finished.
    pub async fn latest_job(&self, kind: &str, key: &str) -> Result<Option<Job>> {
        let row = self
            .db
            .query(&format!(
                "SELECT {JOB_COLS} FROM jobs WHERE kind = ? AND key = ? ORDER BY created_at DESC, id DESC LIMIT 1"
            ))
            .bind(kind)
            .bind(key)
            .fetch_optional(self.db())
            .await
            .map_err(|e| Error::Message(format!("tasks: latest job: {e}")))?;
        row.as_ref()
            .map(scan_job)
            .transpose()
            .map_err(|e| Error::Message(format!("tasks: latest job: {e}")))
    }

    /// The jobs of `ids` that exist, by id.
    pub async fn jobs_by_id(
        &self,
        ids: &std::collections::BTreeSet<String>,
    ) -> Result<std::collections::BTreeMap<String, Job>> {
        if ids.is_empty() {
            return Ok(std::collections::BTreeMap::new());
        }
        let mut built = self.db.query(&format!(
            "SELECT {JOB_COLS} FROM jobs WHERE id IN ({})",
            placeholders(ids.len())
        ));
        for id in ids {
            built = built.bind(id.as_str());
        }
        let rows = built
            .fetch_all(self.db())
            .await
            .map_err(|e| Error::Message(format!("tasks: jobs by id: {e}")))?;
        rows.iter()
            .map(|row| {
                let job =
                    scan_job(row).map_err(|e| Error::Message(format!("tasks: scan job: {e}")))?;
                Ok((job.id.clone(), job))
            })
            .collect()
    }

    /// Jobs in the given states (all when none), newest first.
    pub async fn list_jobs(&self, states: &[JobState]) -> Result<Vec<Job>> {
        let mut query = format!("SELECT {JOB_COLS} FROM jobs");
        if !states.is_empty() {
            query.push_str(" WHERE state IN (");
            query.push_str(&placeholders(states.len()));
            query.push(')');
        }
        query.push_str(" ORDER BY created_at DESC, id DESC");
        let mut built = self.db.query(&query);
        for state in states {
            built = built.bind(state.as_str());
        }
        let rows = built
            .fetch_all(self.db())
            .await
            .map_err(|e| Error::Message(format!("tasks: list jobs: {e}")))?;
        rows.iter()
            .map(|row| scan_job(row).map_err(|e| Error::Message(format!("tasks: scan job: {e}"))))
            .collect()
    }

    /// The task, or [`Error::NotFound`] (also for a succeeded task).
    pub async fn get_task(&self, id: &str) -> Result<Task> {
        let row = self
            .db
            .query(&format!("SELECT {TASK_COLS} FROM tasks WHERE id = ?"))
            .bind(id)
            .fetch_optional(self.db())
            .await
            .map_err(|e| Error::Message(format!("tasks: get task: {e}")))?;
        match row {
            Some(row) => {
                scan_task(&row).map_err(|e| Error::Message(format!("tasks: get task: {e}")))
            }
            None => Err(Error::NotFound),
        }
    }

    /// A job's stored tasks in a state, oldest first. `limit <= 0` means no
    /// limit.
    pub async fn job_tasks(&self, job_id: &str, state: TaskState, limit: i64) -> Result<Vec<Task>> {
        let mut query = format!(
            "SELECT {TASK_COLS} FROM tasks WHERE job_id = ? AND state = ? ORDER BY created_at, id"
        );
        if limit > 0 {
            query.push_str(" LIMIT ?");
        }
        let mut built = self.db.query(&query).bind(job_id).bind(state.as_str());
        if limit > 0 {
            built = built.bind(limit);
        }
        query_tasks(&self.db, built).await
    }

    /// The stored failed tasks of a kind, latest failure first, across jobs.
    pub async fn failed_tasks(&self, kind: &str, limit: i64) -> Result<Vec<Task>> {
        let mut query = format!(
            "SELECT {TASK_COLS} FROM tasks WHERE kind = ? AND state = ? ORDER BY finished_at DESC, id"
        );
        if limit > 0 {
            query.push_str(" LIMIT ?");
        }
        let mut built = self
            .db
            .query(&query)
            .bind(kind)
            .bind(TaskState::Failed.as_str());
        if limit > 0 {
            built = built.bind(limit);
        }
        query_tasks(&self.db, built).await
    }

    // --- job and task creation -----------------------------------------

    /// Creates a job in state queued and enqueues seed tasks into it, in one
    /// transaction. If an active job with the same (kind, key) exists, that
    /// job is returned and nothing changes.
    pub async fn insert_job(
        &self,
        nj: &NewJob,
        seed: &[NewTask],
    ) -> Result<(Job, EnqueueResult, Option<Error>)> {
        if nj.kind.is_empty() || nj.key.is_empty() {
            return Err(Error::Message(
                "tasks: job needs kind, key and a valid priority".to_string(),
            ));
        }
        // The request that asked for the job, when it runs in a request.
        let request_id = moss_platform::api::requestid::current_id().unwrap_or_default();
        self.in_tx("insert job", async |tx| {
            let now = self.now();
            let mut active_conflict: Option<Job> = None;
            let id = loop {
                let id = new_id();
                let n = tx
                    .execute(
                        self.db.query(
                            &("INSERT INTO jobs (id, kind, key, priority, state, created_by, params, created_at, request_id, subject) \
                             VALUES (?, ?, ?, ?, 'queued', ?, ?, ?, ?, ?) ON CONFLICT (kind, key) WHERE state IN "
                                .to_string()
                                + ACTIVE_JOB_SQL
                                + " DO NOTHING"),
                        )
                        .bind(&id)
                        .bind(&nj.kind)
                        .bind(&nj.key)
                        .bind(nj.priority.as_i64())
                        .bind(str_or_null(&nj.created_by))
                        .bind(json_or_null(nj.params.as_ref()))
                        .bind(ms(now))
                        .bind(str_or_null(&request_id))
                        .bind(str_or_null(nj.subject.as_deref().unwrap_or(""))),
                    )
                    .await
                    .map_err(|e| Error::Message(format!("tasks: insert job: {e}")))?;
                if n != 0 {
                    break id;
                }
                let row = tx
                    .query(&format!(
                        "SELECT id FROM jobs WHERE kind = ? AND key = ? AND state IN {ACTIVE_JOB_SQL}"
                    ))
                    .bind(&nj.kind)
                    .bind(&nj.key)
                    .fetch_optional_tx(tx)
                    .await
                    .map_err(|e| Error::Message(format!("tasks: check active job: {e}")))?;
                let Some(row) = row else {
                    // The conflicting job finished after the insert checked it.
                    continue;
                };
                let existing: String = row
                    .get_index(0)
                    .map_err(|e| Error::Message(format!("tasks: check active job: {e}")))?;
                if let Some(subject) = nj.subject.as_deref().filter(|s| !s.is_empty()) {
                    // The active job keeps its subject; one started without
                    // a subject gets this one.
                    tx.execute(
                        self.db
                            .query("UPDATE jobs SET subject = ? WHERE id = ? AND (subject IS NULL OR subject = '')")
                            .bind(subject)
                            .bind(&existing),
                    )
                    .await
                    .map_err(|e| Error::Message(format!("tasks: fill job subject: {e}")))?;
                    job_changed(tx, &existing);
                }
                active_conflict = Some(Store::get_job_in(tx, &existing).await?);
                break String::new();
            };
            if let Some(job) = active_conflict {
                return Ok((job, EnqueueResult::default(), Some(Error::JobActive)));
            }
            let res = self.enqueue_in(tx, &id, nj.priority, seed, now).await?;
            job_changed(tx, &id);
            let job = Store::get_job_in(tx, &id).await?;
            Ok((job, res, None))
        })
        .await
    }

    /// Adds tasks to an active job at the job's priority, one transaction for
    /// the batch.
    pub async fn enqueue(&self, job_id: &str, tasks: &[NewTask]) -> Result<EnqueueResult> {
        self.in_tx("enqueue", async |tx| {
            let job = Store::get_job_in(tx, job_id).await?;
            if !job.state.active() {
                return Err(Error::JobInactive);
            }
            self.enqueue_in(tx, job_id, job.priority, tasks, self.now())
                .await
        })
        .await
    }

    /// Adds tasks with no job at priority `p`, with the same deduplication.
    pub async fn enqueue_standalone(
        &self,
        p: Priority,
        tasks: &[NewTask],
    ) -> Result<EnqueueResult> {
        self.in_tx("enqueue", async |tx| {
            self.enqueue_in(tx, "", p, tasks, self.now()).await
        })
        .await
    }

    /// Must run under the transaction lock: its read-before-insert and task
    /// moves rely on serialisation with other enqueues and job transitions.
    async fn enqueue_in(
        &self,
        tx: &mut Tx,
        job_id: &str,
        prio: Priority,
        tasks: &[NewTask],
        now: Timestamp,
    ) -> Result<EnqueueResult> {
        let mut res = EnqueueResult::default();
        let mut totals: std::collections::BTreeMap<String, i64> = std::collections::BTreeMap::new();
        for nt in tasks {
            if nt.kind.is_empty() || nt.key.is_empty() {
                return Err(Error::Message("tasks: task needs kind and key".to_string()));
            }
            let existing = tx
                .query(&format!(
                    "SELECT id, job_id, priority, state, idle_retries FROM tasks WHERE kind = ? AND key = ? AND state IN {LIVE_TASK_SQL}"
                ))
                .bind(&nt.kind)
                .bind(&nt.key)
                .fetch_optional_tx(tx)
                .await
                .map_err(|e| Error::Message(format!("tasks: find active task: {e}")))?;
            if let Some(row) = existing {
                let existing_id: String = row
                    .get_index(0)
                    .map_err(|e| Error::Message(format!("tasks: find active task: {e}")))?;
                let existing_job: Option<String> = row
                    .get_index(1)
                    .map_err(|e| Error::Message(format!("tasks: find active task: {e}")))?;
                let existing_prio: i64 = row
                    .get_index(2)
                    .map_err(|e| Error::Message(format!("tasks: find active task: {e}")))?;
                let state: String = row
                    .get_index(3)
                    .map_err(|e| Error::Message(format!("tasks: find active task: {e}")))?;
                let idle_retries: i64 = row
                    .get_index(4)
                    .map_err(|e| Error::Message(format!("tasks: find active task: {e}")))?;
                let existing_job = existing_job.unwrap_or_default();
                // A task already in its automatic idle-recovery chain stays
                // with that chain. In particular, don't attach it to a fresh
                // scan: that would make the new scan wait on the retry delay.
                if nt.skip_if_failed && idle_retries > 0 {
                    res.covered += 1;
                    continue;
                }
                if state != TaskState::Pending.as_str()
                    || Priority::from_i64(existing_prio) >= prio
                    || (!job_id.is_empty() && existing_job == job_id)
                {
                    res.covered += 1;
                    continue;
                }
                tx.execute(
                    self.db()
                        .query("UPDATE tasks SET priority = ?, boost = 0, bumped = 0 WHERE id = ?")
                        .bind(prio.as_i64())
                        .bind(&existing_id),
                )
                .await
                .map_err(|e| Error::Message(format!("tasks: raise task: {e}")))?;
                if !job_id.is_empty() {
                    tx.execute(
                        self.db
                            .query("UPDATE tasks SET job_id = ? WHERE id = ?")
                            .bind(job_id)
                            .bind(&existing_id),
                    )
                    .await
                    .map_err(|e| Error::Message(format!("tasks: move task: {e}")))?;
                    *totals.entry(job_id.to_string()).or_insert(0) += 1;
                    if !existing_job.is_empty() {
                        *totals.entry(existing_job).or_insert(0) -= 1;
                    }
                }
                let pending = self.pending_task(tx, &existing_id).await?;
                res.moved += 1;
                res.pending.push(pending);
                continue;
            }

            if nt.skip_if_failed {
                let row = tx
                    .query(
                        "SELECT 1 FROM tasks WHERE kind = ? AND key = ? AND state = 'failed' LIMIT 1",
                    )
                    .bind(&nt.kind)
                    .bind(&nt.key)
                    .fetch_optional_tx(tx)
                    .await
                    .map_err(|e| Error::Message(format!("tasks: find failed task: {e}")))?;
                if row.is_some() {
                    res.skipped += 1;
                    continue;
                }
            }

            let run_after = if nt.run_after.is_zero() {
                now
            } else {
                nt.run_after
            };
            let payload = match &nt.payload {
                Some(value) => serde_json::to_string(value).unwrap_or_else(|_| "{}".to_string()),
                None => "{}".to_string(),
            };
            let id = new_id();
            tx.execute(
                self.db()
                    .query(
                        "INSERT INTO tasks (id, job_id, kind, key, payload, priority, state, run_after, created_at) \
                         VALUES (?, ?, ?, ?, ?, ?, 'pending', ?, ?)",
                    )
                    .bind(&id)
                    .bind(str_or_null(job_id))
                    .bind(&nt.kind)
                    .bind(&nt.key)
                    .bind(&payload)
                    .bind(prio.as_i64())
                    .bind(ms(run_after))
                    .bind(ms(now)),
            )
            .await
            .map_err(|e| Error::Message(format!("tasks: insert task: {e}")))?;
            if !job_id.is_empty() {
                *totals.entry(job_id.to_string()).or_insert(0) += 1;
            }
            res.added += 1;
            res.pending.push(PendingTask {
                id,
                job_id: job_id.to_string(),
                kind: nt.kind.clone(),
                key: nt.key.clone(),
                priority: prio,
                boost: false,
                run_after: Timestamp(ms(run_after)),
                created_at: Timestamp(ms(now)),
            });
        }

        for (id, change) in &totals {
            if *change == 0 {
                continue;
            }
            tx.execute(
                self.db()
                    .query("UPDATE jobs SET tasks_total = tasks_total + ? WHERE id = ?")
                    .bind(*change)
                    .bind(id),
            )
            .await
            .map_err(|e| Error::Message(format!("tasks: count tasks: {e}")))?;
            job_changed(tx, id);
        }
        Ok(res)
    }

    async fn pending_task(&self, tx: &mut Tx, id: &str) -> Result<PendingTask> {
        let row = tx
            .query(
                "SELECT id, job_id, kind, key, priority, boost, run_after, created_at FROM tasks WHERE id = ?",
            )
            .bind(id)
            .fetch_optional_tx(tx)
            .await
            .map_err(|e| Error::Message(format!("tasks: read pending task: {e}")))?
            .ok_or_else(|| Error::Message("tasks: read pending task: not found".to_string()))?;
        scan_pending(&row)
    }

    /// Every pending task, oldest first, to build the dispatcher's index at
    /// startup.
    pub async fn list_pending(&self) -> Result<Vec<PendingTask>> {
        let rows = self
            .db
            .query(
                "SELECT id, job_id, kind, key, priority, boost, run_after, created_at \
                 FROM tasks WHERE state = 'pending' ORDER BY created_at, id",
            )
            .fetch_all(self.db())
            .await
            .map_err(|e| Error::Message(format!("tasks: list pending: {e}")))?;
        rows.iter()
            .map(|row| {
                scan_pending(row)
                    .map_err(|e| Error::Message(format!("tasks: scan pending task: {e}")))
            })
            .collect()
    }

    /// Marks a pending task running and returns it. `None` means nothing
    /// changed: the task is no longer pending (a stale index entry) or its job
    /// is paused, canceled or failed.
    pub async fn claim(&self, id: &str) -> Result<Option<Task>> {
        self.in_tx("claim", async |tx| {
            let now = ms(self.now());
            let n = tx
                .execute(
                    self.db()
                        .query(
                            "UPDATE tasks SET state = 'running', started_at = ?, finished_at = NULL \
                             WHERE id = ? AND state = 'pending' AND (job_id IS NULL OR job_id IN \
                             (SELECT id FROM jobs WHERE state NOT IN ('paused', 'canceled', 'failed')))",
                        )
                        .bind(now)
                        .bind(id),
                )
                .await
                .map_err(|e| Error::Message(format!("tasks: claim: {e}")))?;
            if n == 0 {
                return Ok(None);
            }
            let row = tx
                .query(&format!("SELECT {TASK_COLS} FROM tasks WHERE id = ?"))
                .bind(id)
                .fetch_optional_tx(tx)
                .await
                .map_err(|e| Error::Message(format!("tasks: read claimed task: {e}")))?
                .ok_or_else(|| Error::Message("tasks: read claimed task: gone".to_string()))?;
            let task = scan_task(&row)?;
            if !task.job_id.is_empty() {
                tx.execute(
                    self.db()
                        .query(
                            "UPDATE jobs SET state = 'running', started_at = ? WHERE id = ? AND state = 'queued'",
                        )
                        .bind(now)
                        .bind(task.job_id.as_str()),
                )
                .await
                .map_err(|e| Error::Message(format!("tasks: start job: {e}")))?;
                job_changed(tx, &task.job_id);
            }
            Ok(Some(task))
        })
        .await
    }

    // --- task lifecycle -------------------------------------------------

    async fn running_task(tx: &mut Tx, id: &str) -> Result<(Task, Option<JobState>)> {
        let row = tx
            .query(&format!("SELECT {TASK_COLS} FROM tasks WHERE id = ?"))
            .bind(id)
            .fetch_optional_tx(tx)
            .await
            .map_err(|e| Error::Message(format!("tasks: read task: {e}")))?;
        let Some(row) = row else {
            return Err(Error::NotFound);
        };
        let task = scan_task(&row)?;
        if task.state != TaskState::Running {
            return Err(Error::NotRunning);
        }
        let mut job_state = None;
        if !task.job_id.is_empty() {
            let job_row = tx
                .query("SELECT state FROM jobs WHERE id = ?")
                .bind(task.job_id.as_str())
                .fetch_optional_tx(tx)
                .await
                .map_err(|e| Error::Message(format!("tasks: read job state: {e}")))?
                .ok_or_else(|| Error::Message("tasks: read job state: gone".to_string()))?;
            let state: String = job_row
                .get_index(0)
                .map_err(|e| Error::Message(format!("tasks: read job state: {e}")))?;
            job_state =
                Some(JobState::parse(&state).ok_or_else(|| {
                    Error::Message(format!("tasks: unknown job state {state:?}"))
                })?);
        }
        Ok((task, job_state))
    }

    /// Completes an active job with no pending or running task.
    async fn complete_if_done(&self, tx: &mut Tx, job_id: &str, now: i64) -> Result<()> {
        if job_id.is_empty() {
            return Ok(());
        }
        let n = tx
            .execute(
                self.db()
                    .query(&format!(
                        "UPDATE jobs SET state = 'completed', finished_at = ? WHERE id = ? AND state IN {ACTIVE_JOB_SQL} AND NOT EXISTS (SELECT 1 FROM tasks WHERE job_id = ? AND state IN {LIVE_TASK_SQL})"
                    ))
                    .bind(now)
                    .bind(job_id)
                    .bind(job_id),
            )
            .await
            .map_err(|e| Error::Message(format!("tasks: complete job: {e}")))?;
        if n > 0 {
            job_changed(tx, job_id);
        }
        Ok(())
    }

    /// Deletes a finished job with its tasks and log: a timed run that leaves
    /// no history ([`Scheduler::start_timed`](super::Scheduler::start_timed)).
    pub async fn delete_job(&self, id: &str) -> Result<()> {
        self.in_tx("delete job", async |tx| {
            for sql in [
                "DELETE FROM job_logs WHERE job_id = ?",
                "DELETE FROM tasks WHERE job_id = ?",
                "DELETE FROM jobs WHERE id = ?",
            ] {
                tx.execute(self.db.query(sql).bind(id))
                    .await
                    .map_err(|e| Error::Message(format!("tasks: delete job: {e}")))?;
            }
            job_changed(tx, id);
            Ok(())
        })
        .await
    }

    /// Completes an active job that has no pending or running task, as when a
    /// refresh found nothing to do.
    pub async fn complete_empty(&self, job_id: &str) -> Result<()> {
        self.in_tx("complete empty job", async |tx| {
            self.complete_if_done(tx, job_id, ms(self.now())).await
        })
        .await
    }

    /// Deletes a running task and adds one to its job's `tasks_done`.
    pub async fn succeed(&self, id: &str) -> Result<()> {
        self.in_tx("succeed", async |tx| {
            let (task, _) = Store::running_task(tx, id).await?;
            tx.execute(self.db.query("DELETE FROM tasks WHERE id = ?").bind(id))
                .await
                .map_err(|e| Error::Message(format!("tasks: delete task: {e}")))?;
            if task.job_id.is_empty() {
                return Ok(());
            }
            tx.execute(
                self.db()
                    .query("UPDATE jobs SET tasks_done = tasks_done + 1 WHERE id = ?")
                    .bind(task.job_id.as_str()),
            )
            .await
            .map_err(|e| Error::Message(format!("tasks: count done: {e}")))?;
            job_changed(tx, &task.job_id);
            self.complete_if_done(tx, &task.job_id, ms(self.now()))
                .await
        })
        .await
    }

    /// Returns a running task to pending after a failed attempt.
    pub async fn retry(&self, id: &str, error: &str, run_after: Timestamp) -> Result<()> {
        self.requeue_inner(id, true, error, false, run_after).await
    }

    /// Returns a running task to pending without using an attempt.
    pub async fn requeue(&self, id: &str, opts: &RequeueOptions) -> Result<()> {
        self.requeue_inner(id, false, "", opts.preempted, opts.run_after)
            .await
    }

    async fn requeue_inner(
        &self,
        id: &str,
        attempt: bool,
        error: &str,
        preempted: bool,
        run_after: Timestamp,
    ) -> Result<()> {
        self.in_tx("requeue", async |tx| {
            let (task, job_state) = Store::running_task(tx, id).await?;
            job_changed(tx, &task.job_id);
            let now = self.now();
            if job_state == Some(JobState::Canceled) || job_state == Some(JobState::Failed) {
                return Self::cancel_running(self, tx, id, ms(now)).await;
            }
            let run_after = if run_after.is_zero() { now } else { run_after };
            let (mut prio, mut boost, mut bumped) = (task.priority, task.boost, task.bumped);
            if preempted {
                if !bumped && prio < Priority::Requested {
                    prio = prio.bump();
                }
                boost = true;
                bumped = true;
            }
            let mut attempts = task.attempts;
            let mut last_error = str_or_null(&task.last_error);
            if attempt {
                attempts += 1;
                last_error = str_or_null(error);
            }
            tx.execute(
                self.db()
                    .query(
                        "UPDATE tasks SET state = 'pending', priority = ?, boost = ?, bumped = ?, attempts = ?, \
                         last_error = ?, run_after = ?, started_at = NULL WHERE id = ?",
                    )
                    .bind(prio.as_i64())
                    .bind(if boost { 1 } else { 0 })
                    .bind(if bumped { 1 } else { 0 })
                    .bind(attempts)
                    .bind(last_error)
                    .bind(ms(run_after))
                    .bind(id),
            )
            .await
            .map_err(|e| Error::Message(format!("tasks: requeue: {e}")))?;
            Ok(())
        })
        .await
    }

    async fn cancel_running(&self, tx: &mut Tx, id: &str, now: i64) -> Result<()> {
        tx.execute(
            self.db()
                .query("UPDATE tasks SET state = 'canceled', finished_at = ? WHERE id = ?")
                .bind(now)
                .bind(id),
        )
        .await
        .map_err(|e| Error::Message(format!("tasks: cancel task: {e}")))?;
        Ok(())
    }

    /// Ends a running task as failed: `attempts` goes up by one, the job's
    /// `tasks_failed` too, and `spec.retry_at` schedules the idle retry.
    pub async fn fail(&self, id: &str, spec: &FailSpec) -> Result<()> {
        self.in_tx("fail", async |tx| {
            let (task, _) = Store::running_task(tx, id).await?;
            let now = ms(self.now());
            self.fail_task(tx, &task, &spec.error, spec.retry_at, now)
                .await?;
            self.complete_if_done(tx, &task.job_id, now).await
        })
        .await
    }

    async fn fail_task(
        &self,
        tx: &mut Tx,
        task: &Task,
        error: &str,
        retry_at: Timestamp,
        now: i64,
    ) -> Result<()> {
        tx.execute(
            self.db()
                .query(
                    "UPDATE tasks SET state = 'failed', attempts = attempts + 1, last_error = ?, retry_at = ?, finished_at = ? WHERE id = ?",
                )
                .bind(str_or_null(error))
                .bind(ms_or_null(retry_at))
                .bind(now)
                .bind(task.id.as_str()),
        )
        .await
        .map_err(|e| Error::Message(format!("tasks: fail task: {e}")))?;
        if !task.job_id.is_empty() {
            tx.execute(
                self.db()
                    .query("UPDATE jobs SET tasks_failed = tasks_failed + 1 WHERE id = ?")
                    .bind(task.job_id.as_str()),
            )
            .await
            .map_err(|e| Error::Message(format!("tasks: count failed: {e}")))?;
            job_changed(tx, &task.job_id);
        }
        Ok(())
    }

    /// Ends a running task as failed with no retry and fails its whole job.
    pub async fn fail_fatal(&self, id: &str, error: &str) -> Result<Cancellation> {
        self.in_tx("fail fatal", async |tx| {
            let (task, job_state) = Store::running_task(tx, id).await?;
            let now = ms(self.now());
            self.fail_task(tx, &task, error, Timestamp::ZERO, now)
                .await?;
            if task.job_id.is_empty() || !job_state.map(|s| s.active()).unwrap_or(false) {
                return Ok(Cancellation::default());
            }
            self.end_job(tx, &task.job_id, JobState::Failed, error, now)
                .await
        })
        .await
    }

    /// Cancels a pending or running task.
    pub async fn cancel_task(&self, id: &str) -> Result<()> {
        self.in_tx("cancel task", async |tx| {
            let row = tx
                .query(&format!("SELECT {TASK_COLS} FROM tasks WHERE id = ?"))
                .bind(id)
                .fetch_optional_tx(tx)
                .await
                .map_err(|e| Error::Message(format!("tasks: read task: {e}")))?;
            let Some(row) = row else {
                return Err(Error::NotFound);
            };
            let task = scan_task(&row)?;
            if task.state != TaskState::Pending && task.state != TaskState::Running {
                return Err(Error::NotRunning);
            }
            let now = ms(self.now());
            Self::cancel_running(self, tx, id, now).await?;
            job_changed(tx, &task.job_id);
            self.complete_if_done(tx, &task.job_id, now).await
        })
        .await
    }

    /// Cancels an active job: its pending tasks are canceled, its failed tasks
    /// lose their scheduled retry, and running tasks are returned for the
    /// scheduler to interrupt.
    pub async fn cancel_job(&self, id: &str) -> Result<Cancellation> {
        self.in_tx("cancel job", async |tx| {
            let job = Store::get_job_in(tx, id).await?;
            if !job.state.active() {
                return Err(Error::JobInactive);
            }
            self.end_job(tx, id, JobState::Canceled, "", ms(self.now()))
                .await
        })
        .await
    }

    /// Moves an active job to a final state (canceled or failed).
    async fn end_job(
        &self,
        tx: &mut Tx,
        id: &str,
        state: JobState,
        error: &str,
        now: i64,
    ) -> Result<Cancellation> {
        let mut cancellation = Cancellation::default();
        tx.execute(
            self.db()
                .query("UPDATE jobs SET state = ?, error = ?, finished_at = ? WHERE id = ?")
                .bind(state.as_str())
                .bind(str_or_null(error))
                .bind(now)
                .bind(id),
        )
        .await
        .map_err(|e| Error::Message(format!("tasks: end job: {e}")))?;
        job_changed(tx, id);
        let n = tx
            .execute(
                self.db()
                    .query(
                        "UPDATE tasks SET state = 'canceled', finished_at = ? WHERE job_id = ? AND state = 'pending'",
                    )
                    .bind(now)
                    .bind(id),
            )
            .await
            .map_err(|e| Error::Message(format!("tasks: cancel pending: {e}")))?;
        cancellation.canceled = n as i64;
        tx.execute(
            self.db()
                .query(
                    "UPDATE tasks SET retry_at = NULL WHERE job_id = ? AND state = 'failed' AND retry_at IS NOT NULL",
                )
                .bind(id),
        )
        .await
        .map_err(|e| Error::Message(format!("tasks: clear retries: {e}")))?;
        let rows = tx
            .query("SELECT id FROM tasks WHERE job_id = ? AND state = 'running' ORDER BY id")
            .bind(id)
            .fetch_all_tx(tx)
            .await
            .map_err(|e| Error::Message(format!("tasks: list running: {e}")))?;
        for row in &rows {
            cancellation.running.push(
                row.get_index::<String>(0)
                    .map_err(|e| Error::Message(format!("tasks: list running: {e}")))?,
            );
        }
        Ok(cancellation)
    }

    /// Pauses a queued or running job; pausing a paused job is a no-op.
    pub async fn pause_job(&self, id: &str) -> Result<Job> {
        self.set_paused(id, true).await
    }

    /// Resumes a paused job, to running if a task was ever claimed in it and to
    /// queued otherwise.
    pub async fn resume_job(&self, id: &str) -> Result<Job> {
        self.set_paused(id, false).await
    }

    async fn set_paused(&self, id: &str, pause: bool) -> Result<Job> {
        self.in_tx("pause job", async |tx| {
            let job = Store::get_job_in(tx, id).await?;
            if !job.state.active() {
                return Err(Error::JobInactive);
            }
            if pause && job.state != JobState::Paused {
                tx.execute(
                    self.db()
                        .query("UPDATE jobs SET state = 'paused' WHERE id = ?")
                        .bind(id),
                )
                .await
                .map_err(|e| Error::Message(format!("tasks: set paused: {e}")))?;
                job_changed(tx, id);
            } else if !pause && job.state == JobState::Paused {
                tx.execute(
                    self.db.query(
                        "UPDATE jobs SET state = CASE WHEN started_at IS NULL THEN 'queued' ELSE 'running' END WHERE id = ?",
                    )
                    .bind(id),
                )
                .await
                .map_err(|e| Error::Message(format!("tasks: set paused: {e}")))?;
                job_changed(tx, id);
            }
            Store::get_job_in(tx, id).await
        })
        .await
    }

    /// Raises an active job's priority to `p`, and that of its pending tasks.
    /// It never lowers anything.
    pub async fn promote_job(&self, id: &str, p: Priority) -> Result<bool> {
        self.in_tx("promote job", async |tx| {
            let n = tx
                .execute(
                    self.db()
                        .query(&format!(
                        "UPDATE jobs SET priority = ? WHERE id = ? AND state IN {ACTIVE_JOB_SQL} AND priority < ?"
                    ))
                        .bind(p.as_i64())
                        .bind(id)
                        .bind(p.as_i64()),
                )
                .await
                .map_err(|e| Error::Message(format!("tasks: promote job: {e}")))?;
            if n == 0 {
                let job = Store::get_job_in(tx, id).await?;
                if !job.state.active() {
                    return Err(Error::JobInactive);
                }
                return Ok(false);
            }
            tx.execute(
                self.db()
                    .query(
                        "UPDATE tasks SET priority = ?, boost = 0, bumped = 0 WHERE job_id = ? AND state = 'pending' AND priority < ?",
                    )
                    .bind(p.as_i64())
                    .bind(id)
                    .bind(p.as_i64()),
            )
            .await
            .map_err(|e| Error::Message(format!("tasks: promote tasks: {e}")))?;
            job_changed(tx, id);
            Ok(true)
        })
        .await
    }

    /// Stores progress, result or warnings; `None` fields are unchanged.
    pub async fn update_job(&self, id: &str, d: &JobData) -> Result<()> {
        let mut set = String::new();
        let mut values: Vec<String> = Vec::new();
        let mut add = |column: &str, text: String| {
            if !set.is_empty() {
                set.push_str(", ");
            }
            set.push_str(column);
            set.push_str(" = ?");
            values.push(text);
        };
        if let Some(progress) = &d.progress {
            add("progress", progress.get().to_string());
        }
        if let Some(result) = &d.result {
            add("result", result.get().to_string());
        }
        if let Some(warnings) = &d.warnings {
            add(
                "warnings",
                serde_json::to_string(warnings).unwrap_or_default(),
            );
        }
        if values.is_empty() {
            return Ok(());
        }
        let query = format!("UPDATE jobs SET {set} WHERE id = ?");
        let mut built = self.db.query(&query);
        for value in values {
            built = built.bind(value);
        }
        let n = built
            .bind(id)
            .execute(self.db())
            .await
            .map_err(|e| Error::Message(format!("tasks: update job: {e}")))?;
        if n == 0 {
            return Err(Error::NotFound);
        }
        self.db.announce(vec![Change::job(id)]);
        Ok(())
    }

    /// Stores a running task's checkpoint.
    pub async fn save_checkpoint(
        &self,
        id: &str,
        checkpoint: Option<&serde_json::Value>,
    ) -> Result<()> {
        let n = self
            .db
            .query("UPDATE tasks SET checkpoint = ? WHERE id = ? AND state = 'running'")
            .bind(json_or_null(checkpoint))
            .bind(id)
            .execute(self.db())
            .await
            .map_err(|e| Error::Message(format!("tasks: save checkpoint: {e}")))?;
        if n == 0 {
            return Err(Error::NotRunning);
        }
        Ok(())
    }

    /// Returns a failed task to pending at priority `p`, with no backoff.
    /// `auto` is the idle retry.
    pub async fn retry_failed(&self, id: &str, p: Priority, auto: bool) -> Result<bool> {
        self.in_tx("retry failed", async |tx| {
            let row = tx
                .query(&format!("SELECT {TASK_COLS} FROM tasks WHERE id = ?"))
                .bind(id)
                .fetch_optional_tx(tx)
                .await
                .map_err(|e| Error::Message(format!("tasks: read task: {e}")))?;
            let Some(row) = row else {
                return Err(Error::NotFound);
            };
            let task = scan_task(&row)?;
            if task.state != TaskState::Failed {
                return Err(Error::NotFailed);
            }
            job_changed(tx, &task.job_id);
            if !task.job_id.is_empty() {
                let job_row = tx
                    .query("SELECT state FROM jobs WHERE id = ?")
                    .bind(task.job_id.as_str())
                    .fetch_optional_tx(tx)
                    .await
                    .map_err(|e| Error::Message(format!("tasks: read job state: {e}")))?
                    .ok_or_else(|| Error::Message("tasks: read job state: gone".to_string()))?;
                let state: String = job_row
                    .get_index(0)
                    .map_err(|e| Error::Message(format!("tasks: read job state: {e}")))?;
                if state == JobState::Canceled.as_str() || state == JobState::Failed.as_str() {
                    return Err(Error::JobInactive);
                }
            }
            let live = tx
                .query(&format!(
                    "SELECT 1 FROM tasks WHERE kind = ? AND key = ? AND state IN {LIVE_TASK_SQL} LIMIT 1"
                ))
                .bind(&task.kind)
                .bind(&task.key)
                .fetch_optional_tx(tx)
                .await
                .map_err(|e| Error::Message(format!("tasks: find active task: {e}")))?;
            if live.is_some() {
                tx.execute(
                    self.db()
                        .query("UPDATE tasks SET retry_at = NULL WHERE id = ?")
                        .bind(id),
                )
                .await
                .map_err(|e| Error::Message(format!("tasks: clear retry: {e}")))?;
                return Ok(false);
            }
            let (attempts, idle) = if auto {
                (task.attempts, task.idle_retries + 1)
            } else {
                (0, 0)
            };
            let now = ms(self.now());
            tx.execute(
                self.db()
                    .query(
                        "UPDATE tasks SET state = 'pending', priority = ?, boost = 0, bumped = 0, attempts = ?, idle_retries = ?, \
                         run_after = ?, retry_at = NULL, started_at = NULL, finished_at = NULL WHERE id = ?",
                    )
                    .bind(p.as_i64())
                    .bind(attempts)
                    .bind(idle)
                    .bind(now)
                    .bind(id),
            )
            .await
            .map_err(|e| Error::Message(format!("tasks: retry task: {e}")))?;
            if !task.job_id.is_empty() {
                tx.execute(
                    self.db()
                        .query("UPDATE jobs SET tasks_failed = tasks_failed - 1 WHERE id = ?")
                        .bind(task.job_id.as_str()),
                )
                .await
                .map_err(|e| Error::Message(format!("tasks: count failed: {e}")))?;
            }
            Ok(true)
        })
        .await
    }

    /// Clears a failed task's scheduled retry.
    pub async fn stop_retry(&self, id: &str) -> Result<()> {
        let row = self
            .db()
            .query(
                "UPDATE tasks SET retry_at = NULL WHERE id = ? AND state = 'failed' RETURNING job_id",
            )
            .bind(id)
            .fetch_optional(self.db())
            .await
            .map_err(|e| Error::Message(format!("tasks: stop retry: {e}")))?;
        let job_id: Option<String> = match row {
            Some(row) => row
                .get_index(0)
                .map_err(|e| Error::Message(format!("tasks: stop retry: {e}")))?,
            None => None,
        };
        if let Some(job_id) = job_id.filter(|j| !j.is_empty()) {
            self.db.announce(vec![Change::job(job_id)]);
        }
        Ok(())
    }

    /// Failed tasks whose `retry_at` has passed, oldest first.
    pub async fn due_retries(&self, limit: i64) -> Result<Vec<Task>> {
        let mut query = format!(
            "SELECT {TASK_COLS} FROM tasks WHERE state = 'failed' AND retry_at IS NOT NULL AND retry_at <= ? ORDER BY retry_at, id"
        );
        if limit > 0 {
            query.push_str(" LIMIT ?");
        }
        let mut built = self.db.query(&query).bind(ms(self.now()));
        if limit > 0 {
            built = built.bind(limit);
        }
        query_tasks(&self.db, built).await
    }

    /// The earliest `retry_at` among failed tasks.
    pub async fn next_retry(&self) -> Result<Option<Timestamp>> {
        let row = self
            .db
            .query(
                "SELECT MIN(retry_at) FROM tasks WHERE state = 'failed' AND retry_at IS NOT NULL",
            )
            .fetch_one(self.db())
            .await
            .map_err(|e| Error::Message(format!("tasks: next retry: {e}")))?;
        let at: Option<i64> = row
            .get_index(0)
            .map_err(|e| Error::Message(format!("tasks: next retry: {e}")))?;
        Ok(at.map(Timestamp))
    }

    // --- recovery and pruning ------------------------------------------

    /// Runs at startup, before the dispatcher: running tasks go back to
    /// pending, except those of a canceled or failed job, which are canceled;
    /// and paused jobs resume, because pause does not survive a restart.
    /// Attempts are unchanged.
    pub async fn recover(&self) -> Result<RecoveryResult> {
        self.in_tx("recover", async |tx| {
            let mut r = RecoveryResult::default();
            let now = ms(self.now());
            let touched = tx
                .fetch_all(self.db().query(
                    "SELECT DISTINCT job_id FROM tasks WHERE state = 'running' AND job_id IS NOT NULL \
                     UNION SELECT id FROM jobs WHERE state = 'paused'",
                ))
                .await
                .map_err(|e| Error::Message(format!("tasks: recover: {e}")))?;
            for row in &touched {
                let id: String = row
                    .get_index(0)
                    .map_err(|e| Error::Message(format!("tasks: recover: {e}")))?;
                job_changed(tx, &id);
            }
            let n = tx
                .execute(
                    self.db()
                        .query(&format!(
                            "UPDATE tasks SET state = 'canceled', finished_at = ? WHERE state = 'running' AND job_id IN (SELECT id FROM jobs WHERE state IN {DEAD_JOB_SQL})"
                        ))
                        .bind(now),
                )
                .await
                .map_err(|e| Error::Message(format!("tasks: recover canceled: {e}")))?;
            r.canceled = n as i64;
            let n = tx
                .execute(
                    self.db()
                        .query("UPDATE tasks SET state = 'pending', started_at = NULL WHERE state = 'running'"),
                )
                .await
                .map_err(|e| Error::Message(format!("tasks: recover running: {e}")))?;
            r.requeued = n as i64;
            let n = tx
                .execute(
                    self.db.query(
                        "UPDATE jobs SET state = CASE WHEN started_at IS NULL THEN 'queued' ELSE 'running' END WHERE state = 'paused'",
                    ),
                )
                .await
                .map_err(|e| Error::Message(format!("tasks: recover paused: {e}")))?;
            r.resumed = n as i64;
            Ok(r)
        })
        .await
    }
}

/// Records on `tx` that job `id` changed: its row, or its tasks. No job
/// (`""`, a standalone task) records nothing.
pub(super) fn job_changed(tx: &mut Tx, id: &str) {
    if !id.is_empty() {
        tx.announce(Change::job(id));
    }
}

fn scan_job(row: &Row) -> Result<Job> {
    let mut job = Job {
        id: row.get_index(0)?,
        kind: row.get_index(1)?,
        key: row.get_index(2)?,
        priority: Priority::from_i64(row.get_index(3)?),
        ..Job::default()
    };
    let state: String = row.get_index(4)?;
    job.state = JobState::parse(&state)
        .ok_or_else(|| Error::Message(format!("tasks: unknown job state {state:?}")))?;
    job.created_by = row.get_index::<Option<String>>(5)?.unwrap_or_default();
    job.params = raw_json(row, 6)?;
    job.progress = raw_text(row, 7)?;
    job.result = raw_text(row, 8)?;
    job.warnings = raw_json(row, 9)?;
    job.error = row.get_index::<Option<String>>(10)?.unwrap_or_default();
    job.tasks_total = row.get_index(11)?;
    job.tasks_done = row.get_index(12)?;
    job.tasks_failed = row.get_index(13)?;
    job.created_at = Timestamp(row.get_index(14)?);
    job.started_at = Timestamp(row.get_index::<Option<i64>>(15)?.unwrap_or(0));
    job.finished_at = Timestamp(row.get_index::<Option<i64>>(16)?.unwrap_or(0));
    job.subject = row.get_index::<Option<String>>(17)?;
    Ok(job)
}

fn scan_task(row: &Row) -> Result<Task> {
    let mut task = Task {
        id: row.get_index(0)?,
        job_id: row.get_index::<Option<String>>(1)?.unwrap_or_default(),
        kind: row.get_index(2)?,
        key: row.get_index(3)?,
        payload: raw_json(row, 4)?,
        priority: Priority::from_i64(row.get_index(5)?),
        boost: row.get_index::<i64>(6)? != 0,
        bumped: row.get_index::<i64>(7)? != 0,
        ..Task::default()
    };
    let state: String = row.get_index(8)?;
    task.state = TaskState::parse(&state)
        .ok_or_else(|| Error::Message(format!("tasks: unknown task state {state:?}")))?;
    task.attempts = row.get_index(9)?;
    task.idle_retries = row.get_index(10)?;
    task.run_after = Timestamp(row.get_index(11)?);
    task.retry_at = Timestamp(row.get_index::<Option<i64>>(12)?.unwrap_or(0));
    task.checkpoint = raw_json(row, 13)?;
    task.last_error = row.get_index::<Option<String>>(14)?.unwrap_or_default();
    task.created_at = Timestamp(row.get_index(15)?);
    task.started_at = Timestamp(row.get_index::<Option<i64>>(16)?.unwrap_or(0));
    task.finished_at = Timestamp(row.get_index::<Option<i64>>(17)?.unwrap_or(0));
    Ok(task)
}

fn scan_pending(row: &Row) -> Result<PendingTask> {
    Ok(PendingTask {
        id: row.get_index(0)?,
        job_id: row.get_index::<Option<String>>(1)?.unwrap_or_default(),
        kind: row.get_index(2)?,
        key: row.get_index(3)?,
        priority: Priority::from_i64(row.get_index(4)?),
        boost: row.get_index::<i64>(5)? != 0,
        run_after: Timestamp(row.get_index(6)?),
        created_at: Timestamp(row.get_index(7)?),
    })
}

async fn query_tasks(db: &Db, built: Query) -> Result<Vec<Task>> {
    let rows = built
        .fetch_all(db)
        .await
        .map_err(|e| Error::Message(format!("tasks: query tasks: {e}")))?;
    rows.iter()
        .map(|row| scan_task(row).map_err(|e| Error::Message(format!("tasks: scan task: {e}"))))
        .collect()
}

fn raw_json(row: &Row, index: usize) -> Result<Option<serde_json::Value>> {
    let text: Option<String> = row.get_index(index)?;
    let Some(text) = text else {
        return Ok(None);
    };
    if text.is_empty() {
        return Ok(None);
    }
    match serde_json::from_str(&text) {
        Ok(value) => Ok(Some(value)),
        Err(_) => Ok(Some(serde_json::Value::String(text))),
    }
}

/// A stored job payload, kept as text so its field order survives the round
/// trip (Go's `json.RawMessage`; O24).
fn raw_text(row: &Row, index: usize) -> Result<Option<RawJson>> {
    let text: Option<String> = row.get_index(index)?;
    let Some(text) = text else {
        return Ok(None);
    };
    if text.is_empty() {
        return Ok(None);
    }
    // The port's own encoder wrote these bytes; a hand-edited invalid value
    // reads as absent rather than breaking every job list.
    Ok(RawJson::from_string(text))
}

fn ms(t: Timestamp) -> i64 {
    t.0
}

fn ms_or_null(t: Timestamp) -> Value {
    if t.is_zero() {
        Value::NullI64
    } else {
        Value::I64(t.0)
    }
}

fn json_or_null(j: Option<&serde_json::Value>) -> Value {
    match j {
        None => Value::NullText,
        Some(value) => Value::Text(serde_json::to_string(value).unwrap_or_default()),
    }
}

fn str_or_null(s: &str) -> Value {
    if s.is_empty() {
        Value::NullText
    } else {
        Value::Text(s.to_string())
    }
}

fn new_id() -> String {
    moss_platform::random::uuid_v4()
}
