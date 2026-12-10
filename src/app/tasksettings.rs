//! The task scheduler settings that change while moss runs: lane sizes and
//! aging (read at each dispatch round), job and log retention (read at each
//! prune) and the TMDB limiter's rate. Port of `internal/app/tasksettings.go`.

use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::{Arc, Mutex};

use moss_config::Config;
use moss_jobs::tasks::{LaneSizes, PrunePolicy, Scheduler};
use moss_metadata::tmdb::limiter::{Limiter, LimiterConfig};
use moss_platform::config::SettingValue;
use moss_platform::timestamp::Duration;

/// Holds the live scheduler settings. The settings service calls [`set`].
pub struct TaskSettings {
    workers: AtomicI64,
    disk: AtomicI64,
    cpu: AtomicI64,
    tmdb_slots: AtomicI64,
    age_after_ns: AtomicI64,
    keep: AtomicI64,
    max_age_ns: AtomicI64,
    log_max_age_ns: AtomicI64,
    rate: AtomicI64,
    burst: AtomicI64,
    share_percent: AtomicI64,
    /// The TMDB limiter the client and the metadata task share.
    pub limiter: Arc<Limiter>,
    /// Set once the scheduler exists.
    scheduler: Mutex<Option<Arc<Scheduler>>>,
}

impl TaskSettings {
    /// Reads the settings `cfg` starts with.
    pub fn new(cfg: &Config) -> Arc<TaskSettings> {
        let (keep, max_age, log_max_age) = cfg.job_retention();
        let (rate, burst, share) = cfg.tmdb_limits();
        Arc::new(TaskSettings {
            workers: AtomicI64::new(cfg.task_workers),
            disk: AtomicI64::new(cfg.task_disk_slots),
            cpu: AtomicI64::new(cfg.task_cpu_slots),
            tmdb_slots: AtomicI64::new(cfg.task_tmdb_slots),
            age_after_ns: AtomicI64::new(cfg.task_age_after.0),
            keep: AtomicI64::new(keep),
            max_age_ns: AtomicI64::new(max_age.0),
            log_max_age_ns: AtomicI64::new(log_max_age.0),
            rate: AtomicI64::new(rate as i64),
            burst: AtomicI64::new(burst),
            share_percent: AtomicI64::new((share * 100.0 + 0.5) as i64),
            limiter: Arc::new(Limiter::new(LimiterConfig {
                rate,
                burst,
                task_share: share,
                now: None,
                sleep: None,
            })),
            scheduler: Mutex::new(None),
        })
    }

    /// Remembers the scheduler, so a change wakes its dispatcher.
    pub fn set_scheduler(&self, scheduler: Arc<Scheduler>) {
        *self.scheduler.lock().expect("tasksettings: lock") = Some(scheduler);
    }

    /// The lane sizes in effect.
    pub fn sizes(&self) -> LaneSizes {
        LaneSizes {
            workers: self.workers.load(Ordering::Relaxed),
            disk: self.disk.load(Ordering::Relaxed),
            cpu: self.cpu.load(Ordering::Relaxed),
            tmdb: self.tmdb_slots.load(Ordering::Relaxed),
        }
    }

    /// How long a background task may wait before it is ordered as normal.
    pub fn age_after(&self) -> Duration {
        Duration(self.age_after_ns.load(Ordering::Relaxed))
    }

    /// The retention in effect now. The log age never outlives the job age.
    pub fn prune_policy(&self) -> PrunePolicy {
        let max_age = Duration(self.max_age_ns.load(Ordering::Relaxed));
        PrunePolicy {
            keep_jobs: self.keep.load(Ordering::Relaxed),
            max_age,
            log_max_age: Duration(self.log_max_age_ns.load(Ordering::Relaxed).min(max_age.0)),
        }
    }

    /// Applies one changed setting.
    pub fn set(&self, key: &str, value: &SettingValue) {
        let duration = |default: Duration| -> i64 {
            match Duration::parse(value.text()) {
                Ok(d) if d.0 > 0 => d.0,
                _ => default.0,
            }
        };
        match key {
            "KOWNIP_JOBS_WORKERS" => self.workers.store(value.integer(), Ordering::Relaxed),
            "KOWNIP_JOBS_DISK_SLOTS" => self.disk.store(value.integer(), Ordering::Relaxed),
            "KOWNIP_JOBS_CPU_SLOTS" => self.cpu.store(value.integer(), Ordering::Relaxed),
            "KOWNIP_JOBS_TMDB_SLOTS" => self.tmdb_slots.store(value.integer(), Ordering::Relaxed),
            "KOWNIP_JOBS_AGE_AFTER" => self.age_after_ns.store(
                duration(moss_config::DEFAULT_TASK_AGE_AFTER),
                Ordering::Relaxed,
            ),
            "KOWNIP_JOBS_KEEP" => self.keep.store(value.integer().max(1), Ordering::Relaxed),
            "KOWNIP_JOBS_MAX_AGE" => self.max_age_ns.store(
                duration(moss_config::DEFAULT_JOB_MAX_AGE),
                Ordering::Relaxed,
            ),
            "KOWNIP_JOBS_LOG_MAX_AGE" => self.log_max_age_ns.store(
                duration(moss_config::DEFAULT_JOB_LOG_MAX_AGE),
                Ordering::Relaxed,
            ),
            "KOWNIP_METADATA_TMDB_RATE" => {
                self.rate.store(value.integer(), Ordering::Relaxed);
                self.apply_limiter();
            }
            "KOWNIP_METADATA_TMDB_BURST" => {
                self.burst.store(value.integer(), Ordering::Relaxed);
                self.apply_limiter();
            }
            "KOWNIP_METADATA_TMDB_TASK_SHARE" => {
                self.share_percent.store(value.integer(), Ordering::Relaxed);
                self.apply_limiter();
            }
            _ => return,
        }
        if let Some(scheduler) = self.scheduler.lock().expect("tasksettings: lock").as_ref() {
            // Lane sizes and aging are read at the next round.
            scheduler.wake();
        }
    }

    fn apply_limiter(&self) {
        self.limiter.set_rate(
            self.rate.load(Ordering::Relaxed) as f64,
            self.burst.load(Ordering::Relaxed),
            self.share_percent.load(Ordering::Relaxed) as f64 / 100.0,
        );
    }
}

impl TaskSettings {
    /// `KOWNIP_METADATA_TMDB_RATE` in effect, for the settings tests.
    pub fn rate(&self) -> i64 {
        self.rate.load(Ordering::Relaxed)
    }

    /// `KOWNIP_METADATA_TMDB_BURST` in effect.
    pub fn burst(&self) -> i64 {
        self.burst.load(Ordering::Relaxed)
    }

    /// `KOWNIP_METADATA_TMDB_TASK_SHARE` in effect, as a percentage.
    pub fn share_percent(&self) -> i64 {
        self.share_percent.load(Ordering::Relaxed)
    }
}
