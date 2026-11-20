//! What the queue looks like from outside: the admin queue view, a stored
//! task with the scheduler's additions, the lane table, the running tasks and
//! the history pruner. Port of `internal/platform/tasks/observe.go`.

use std::sync::Arc;

use tokio_util::sync::CancellationToken;

use crate::timestamp::{Duration, Timestamp, HOUR};

use super::{
    Error, LaneSizes, Priority, Result, Scheduler, Task, DEFAULT_MAX_ATTEMPTS, LANE_CPU, LANE_DISK,
    LANE_TMDB, LANE_WORKERS,
};

/// One lane's use. `capacity` is what the governor allows now.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct LaneStat {
    /// The lane's name.
    pub name: String,
    /// Slots in use.
    pub used: i64,
    /// Slots the governor allows now.
    pub capacity: i64,
    /// Zero unless the lane is paused.
    pub paused_until: Timestamp,
}

/// The dispatcher's view for the admin queue page.
#[derive(Debug, Clone, Default)]
pub struct QueueStat {
    /// Every sized lane, by name.
    pub lanes: Vec<LaneStat>,
    /// Tasks waiting to run, by their effective priority; a paused job's tasks
    /// are not counted.
    pub pending: std::collections::BTreeMap<Priority, i64>,
    /// Tasks running now.
    pub running: i64,
}

/// A stored task with what the scheduler adds: the kind's attempt budget and
/// whether aging raised it.
#[derive(Debug, Clone, Default)]
pub struct TaskInfo {
    /// The stored task.
    pub task: Task,
    /// The kind's attempt budget.
    pub max_attempts: i64,
    /// Whether aging raised it to normal.
    pub aged: bool,
}

impl Scheduler {
    /// The lanes, how many tasks wait at each priority and how many run.
    pub fn queue(&self) -> QueueStat {
        let mut q = QueueStat {
            lanes: self.lanes(),
            ..QueueStat::default()
        };
        let now = self.clock().now();
        let Ok(inner) = self.inner.lock() else {
            return q;
        };
        q.running = inner.running.len() as i64;
        for entry in inner.ix.entries() {
            if entry.loc == super::index::Loc::Held || inner.ix.is_paused(&entry.pending.job_id) {
                continue;
            }
            let priority = inner.ix.effective_at(entry, now);
            *q.pending.entry(priority).or_insert(0) += 1;
        }
        q
    }

    /// Reads a task, with the kind's attempt budget and whether aging raised
    /// it. A finished task is gone: a succeeded task's row is deleted.
    pub async fn describe(&self, id: &str) -> Result<TaskInfo> {
        let task = self.store().get_task(id).await?;
        let mut info = TaskInfo {
            task: task.clone(),
            max_attempts: DEFAULT_MAX_ATTEMPTS,
            aged: false,
        };
        let now = self.clock().now();
        let Ok(inner) = self.inner.lock() else {
            return Ok(info);
        };
        if let Some(kind) = inner.kinds.get(&task.kind) {
            info.max_attempts = kind.max_attempts();
        }
        if let Some(entry) = inner.ix.get(id) {
            info.aged = entry.pending.priority == Priority::Background
                && inner.ix.effective_at(entry, now) == Priority::Normal;
        }
        Ok(info)
    }

    /// The sized lanes, for metrics and the admin queue view.
    pub fn lanes(&self) -> Vec<LaneStat> {
        let Ok(inner) = self.inner.lock() else {
            return Vec::new();
        };
        let now = self.clock().now();
        let mut out = Vec::new();
        for (lane, capacity) in self.capacities() {
            let mut stat = LaneStat {
                name: lane.clone(),
                used: inner.used.get(&lane).copied().unwrap_or(0),
                capacity,
                paused_until: Timestamp::ZERO,
            };
            if let Some(until) = inner.lane_until.get(&lane) {
                if until.0 > now.0 {
                    stat.paused_until = *until;
                }
            }
            out.push(stat);
        }
        out.sort_by(|a, b| a.name.cmp(&b.name));
        out
    }
}

/// A task a worker holds.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct RunningTask {
    /// The task id.
    pub id: String,
    /// Its job; empty for a standalone task.
    pub job_id: String,
    /// Its kind.
    pub kind: String,
    /// Its dedup key.
    pub key: String,
    /// Its job's level now.
    pub priority: Priority,
    /// When it was claimed.
    pub started_at: Timestamp,
    /// The lanes it holds.
    pub lanes: Vec<String>,
}

impl Scheduler {
    /// The running tasks, oldest first.
    pub fn running_tasks(&self) -> Vec<RunningTask> {
        let Ok(inner) = self.inner.lock() else {
            return Vec::new();
        };
        let mut out: Vec<RunningTask> = inner
            .running
            .values()
            .map(|run| RunningTask {
                id: run.task.id.clone(),
                job_id: run.task.job_id.clone(),
                kind: run.task.kind.clone(),
                key: run.task.key.clone(),
                priority: run.level(),
                started_at: run.started,
                lanes: run.lanes.clone(),
            })
            .collect();
        out.sort_by(|a, b| {
            if a.started_at != b.started_at {
                return a.started_at.0.cmp(&b.started_at.0);
            }
            a.id.cmp(&b.id)
        });
        out
    }

    /// How often [`Scheduler::run_prune`] prunes by default.
    pub const PRUNE_EVERY: Duration = Duration(HOUR.0);

    /// Prunes finished jobs, tasks and log lines by the policy, once now and
    /// then on `schedule`, until `cancel` ends. `planned` hears of each next
    /// pass. The policy is read at each pass, so a settings change applies at
    /// the next one; a new schedule plans the wait again without a pass.
    pub async fn run_prune<F, P>(
        self: Arc<Self>,
        cancel: CancellationToken,
        schedule: Arc<crate::schedule::Live>,
        planned: P,
        policy: F,
    ) where
        F: Fn() -> super::PrunePolicy + Send + Sync,
        P: Fn(Timestamp) + Send + Sync,
    {
        loop {
            match self.store().prune(policy()).await {
                Ok(result) if result.jobs + result.tasks + result.logs > 0 => {
                    tracing::info!(
                        jobs = result.jobs,
                        tasks = result.tasks,
                        log_lines = result.logs,
                        "tasks: pruned history"
                    );
                }
                Ok(_) => {}
                Err(e) => {
                    if cancel.is_cancelled() {
                        return;
                    }
                    tracing::warn!(error = %e, "tasks: prune failed");
                }
            }
            // Wait for the next pass; a changed schedule plans the wait again.
            loop {
                let now = self.clock().now();
                let at = schedule.next(now).unwrap_or(now.add(Self::PRUNE_EVERY));
                planned(at);
                let wake = std::sync::Arc::new(tokio::sync::Notify::new());
                let notify = std::sync::Arc::clone(&wake);
                let stop = self.clock().at(at, Box::new(move || notify.notify_one()));
                let notified = wake.notified();
                tokio::select! {
                    _ = cancel.cancelled() => { stop.stop(); return; }
                    _ = notified => break,
                    _ = schedule.changed() => { stop.stop(); }
                }
            }
        }
    }

    /// The configured lane sizes this scheduler resolves.
    pub fn lane_sizes(&self) -> std::collections::BTreeMap<String, i64> {
        let _ = LaneSizes::default();
        (self.sizes)().resolve(self.procs)
    }
}

/// The four lane names, for a caller that renders the table in a fixed order.
pub const LANES: [&str; 4] = [LANE_WORKERS, LANE_DISK, LANE_CPU, LANE_TMDB];

/// A stored task or a not-found error, as the admin routes report it.
pub fn not_found() -> Error {
    Error::NotFound
}
