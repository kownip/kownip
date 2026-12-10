//! The app's timed upkeep, run as jobs (optimizations M-X1): the job history
//! prune, the stored title data sweep, the stored log purge and the daily
//! database snapshot. Each is a one-task job on the Schedules page with
//! "Run now"; a run that changed nothing leaves no history.

use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::Arc;

use serde_json::json;

use crate::metadata;
use moss_platform::background::Background;
use moss_platform::db::{self, Db};
use moss_platform::logging;
use moss_platform::schedules::{OneTaskJob, Registry};
use moss_platform::tasks::{self, Kind, Level, Priority, Scheduler, TaskFailure};
use moss_platform::timer::{First, Timer, When};
use moss_platform::timestamp::{Duration, Timestamp, DAY, HOUR, MINUTE};

use super::tasksettings::TaskSettings;

/// The job history prune.
pub const PRUNE: OneTaskJob = OneTaskJob {
    job: "tasks.prune",
    key: "tasks.prune",
    task: "tasks.prune",
    level: Priority::Background,
};

/// The stored title data sweep.
pub const SWEEP: OneTaskJob = OneTaskJob {
    job: "metadata.sweep",
    key: "metadata.sweep",
    task: "metadata.sweep",
    level: Priority::Background,
};

/// The stored log purge.
pub const PURGE: OneTaskJob = OneTaskJob {
    job: "logs.purge",
    key: "logs.purge",
    task: "logs.purge",
    level: Priority::Background,
};

/// The daily database snapshot (SQLite files only).
pub const SNAPSHOT: OneTaskJob = OneTaskJob {
    job: "db.backup",
    key: "db.backup",
    task: "db.backup",
    level: Priority::Background,
};

/// What the upkeep jobs work on.
#[derive(Clone)]
pub struct Deps {
    pub tasks: Arc<TaskSettings>,
    pub metadata: Arc<metadata::Service>,
    /// The provider-data max age in nanoseconds, read at each sweep.
    pub max_age: Arc<AtomicI64>,
    /// The provider-data cache limit in GB, read at each sweep.
    pub max_size: Arc<AtomicI64>,
    pub logs: Arc<dyn logging::Handle>,
    pub issues: crate::admin::issues::Store,
    /// The database and the snapshot folder, when snapshots apply.
    pub snapshots: Option<(Db, std::path::PathBuf)>,
}

fn upkeep(
    job: OneTaskJob,
    handler: impl Fn(tasks::Runtime) -> tasks::futures_future::BoxFuture<Result<(), TaskFailure>>
        + Send
        + Sync
        + 'static,
) -> Kind {
    Kind::new(job.task, move |_, rt| handler(rt)).upkeep()
}

/// Registers the upkeep kinds. Call it before the scheduler runs.
pub fn register(scheduler: &Arc<Scheduler>, deps: Deps) -> tasks::Result<()> {
    let store = Arc::clone(scheduler.store());
    let policy = Arc::clone(&deps.tasks);
    scheduler.register(upkeep(PRUNE, move |rt| {
        let store = Arc::clone(&store);
        let policy = policy.prune_policy();
        Box::pin(async move {
            let pruned = store
                .prune(policy)
                .await
                .map_err(|e| TaskFailure::plain(format!("tasks: prune: {e}")))?;
            if pruned.jobs + pruned.tasks + pruned.logs > 0 {
                rt.log(
                    Level::Info,
                    "pruned history",
                    vec![
                        ("jobs", json!(pruned.jobs)),
                        ("tasks", json!(pruned.tasks)),
                        ("log_lines", json!(pruned.logs)),
                    ],
                );
            }
            Ok(())
        })
    }))?;

    let d = deps.clone();
    scheduler.register(upkeep(SWEEP, move |rt| {
        let d = d.clone();
        Box::pin(async move { sweep(&d, &rt).await })
    }))?;

    let d = deps.clone();
    scheduler.register(upkeep(PURGE, move |rt| {
        let d = d.clone();
        Box::pin(async move { purge(&d, &rt).await })
    }))?;

    if let Some((database, dir)) = deps.snapshots {
        scheduler.register(upkeep(SNAPSHOT, move |rt| {
            let (database, dir) = (database.clone(), dir.clone());
            Box::pin(async move {
                let written = db::backup::snapshot(
                    &database,
                    &dir,
                    db::backup::LABEL_DAILY,
                    Timestamp::now(),
                )
                .await;
                if let Err(e) = db::backup::prune(&dir, db::backup::KEEP) {
                    rt.log(
                        Level::Warn,
                        "cannot prune old snapshots",
                        vec![("error", json!(e.to_string()))],
                    );
                }
                let path = written.map_err(|e| {
                    TaskFailure::plain(format!("db: the daily snapshot failed: {e}"))
                })?;
                rt.log(
                    Level::Info,
                    "wrote the daily snapshot",
                    vec![("path", json!(path.display().to_string()))],
                );
                Ok(())
            })
        }))?;
    }
    Ok(())
}

/// The title sweep: refreshes or deletes stale provider data, then keeps the
/// image cache and the stills under their limits.
async fn sweep(d: &Deps, rt: &tasks::Runtime) -> Result<(), TaskFailure> {
    let age = Duration(d.max_age.load(Ordering::Relaxed));
    let swept = d.metadata.sweep_titles(age, &rt.cancel_token()).await;
    let gigabytes = d.max_size.load(Ordering::Relaxed);
    match d
        .metadata
        .sweep_cache_size(gigabytes.saturating_mul(1_000_000_000))
        .await
    {
        Ok(0) => {}
        Ok(n) => rt.log(
            Level::Info,
            "cache size cleanup",
            vec![("removed", json!(n))],
        ),
        Err(e) => rt.log(
            Level::Warn,
            "cache size cleanup failed",
            vec![("error", json!(e.to_string()))],
        ),
    }
    match d.metadata.clean_stills().await {
        Ok(stats) if stats.evicted > 0 => rt.log(
            Level::Info,
            "still cleanup",
            vec![
                ("evicted", json!(stats.evicted)),
                ("freed_bytes", json!(stats.freed_bytes)),
            ],
        ),
        Ok(_) => {}
        Err(e) => rt.log(
            Level::Warn,
            "still cleanup failed",
            vec![("error", json!(e.to_string()))],
        ),
    }
    let result = swept.map_err(|e| {
        TaskFailure::plain(format!(
            "metadata: sweep of stored provider data failed: {e}"
        ))
    })?;
    if result.refreshed + result.deleted + result.failed > 0 {
        rt.log(
            Level::Info,
            "swept stored provider data",
            vec![
                ("refreshed", json!(result.refreshed)),
                ("deleted", json!(result.deleted)),
                ("failed", json!(result.failed)),
            ],
        );
    }
    Ok(())
}

/// The stored log purge, and resolved issues past their age.
async fn purge(d: &Deps, rt: &tasks::Runtime) -> Result<(), TaskFailure> {
    let logs = Arc::clone(&d.logs);
    let report = tokio::task::spawn_blocking(move || logs.purge())
        .await
        .map_err(|e| TaskFailure::plain(format!("logs: purge: {e}")))?;
    if let Some(r) = report.filter(|r| r.by_age + r.by_size > 0) {
        rt.log(
            Level::Info,
            "purged the stored log",
            vec![
                ("by_age", json!(r.by_age)),
                ("by_size", json!(r.by_size)),
                ("used_bytes", json!(r.used_bytes)),
            ],
        );
    }
    let before = Timestamp(Timestamp::now().0 - crate::admin::issues::RESOLVED_MAX_AGE_MS);
    match d.issues.purge_resolved(before).await {
        Ok(0) => {}
        Ok(n) => rt.log(
            Level::Info,
            "purged resolved issues",
            vec![("issues", json!(n))],
        ),
        Err(e) => rt.log(
            Level::Warn,
            "issues: purge failed",
            vec![("error", json!(format!("{e:?}")))],
        ),
    }
    Ok(())
}

/// The schedules the upkeep timers follow.
pub struct Plans {
    pub prune: Arc<moss_platform::schedule::Live>,
    pub sweep: Arc<moss_platform::schedule::Live>,
}

/// The prune's timer: at start, then as its schedule plans.
pub fn prune_timer(live: Arc<moss_platform::schedule::Live>) -> Timer {
    Timer::new(
        PRUNE.job,
        When::Live {
            live,
            fallback: Scheduler::PRUNE_EVERY.std(),
        },
    )
    .first(First::Now)
}

/// The sweep's timer: a minute after start (on an interval schedule), then
/// as its schedule plans.
pub fn sweep_timer(live: Arc<moss_platform::schedule::Live>) -> Timer {
    Timer::new(
        SWEEP.job,
        When::Live {
            live,
            fallback: DAY.std(),
        },
    )
    .first(First::After(MINUTE.std()))
}

/// The purge's timer: a minute after start, then an hour after each run.
pub fn purge_timer() -> Timer {
    Timer::new(PURGE.job, When::Every(HOUR.std())).first(First::After(MINUTE.std()))
}

/// The snapshot's timer: ten minutes after start, then a day after each run.
pub fn snapshot_timer() -> Timer {
    Timer::new(SNAPSHOT.job, When::Every(DAY.std())).first(First::After(10 * MINUTE.std()))
}

/// Registers the four schedules and starts their timers. `snapshots` is
/// whether the snapshot kind was registered.
pub fn start(
    scheduler: &Arc<Scheduler>,
    schedules: &Arc<Registry>,
    plans: Plans,
    snapshots: bool,
    background: &Background,
) {
    schedules.register(PRUNE.job, "Job history prune", &plans.prune.get(), true);
    schedules.register(
        SWEEP.job,
        "Stored title data sweep",
        &plans.sweep.get(),
        true,
    );
    schedules.register(
        PURGE.job,
        "Stored log purge",
        &moss_platform::schedule::Schedule::Every(Duration(HOUR.0)),
        true,
    );
    let timers = [
        (PRUNE, prune_timer(plans.prune)),
        (SWEEP, sweep_timer(plans.sweep)),
        (PURGE, purge_timer()),
    ];
    for (job, timer) in timers {
        job.every(
            timer,
            Arc::clone(scheduler),
            Arc::clone(schedules),
            background,
        );
    }
    if snapshots {
        schedules.register(
            SNAPSHOT.job,
            "Database snapshot",
            &moss_platform::schedule::Schedule::Every(Duration(DAY.0)),
            true,
        );
        SNAPSHOT.every(
            snapshot_timer(),
            Arc::clone(scheduler),
            Arc::clone(schedules),
            background,
        );
    }
}

#[cfg(test)]
mod tests;
