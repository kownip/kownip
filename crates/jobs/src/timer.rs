//! One loop for every timer (optimizations M-P1-3): plan the next run, show
//! it on the Schedules page, wait for that time, a wake or a schedule change,
//! run, record the run. The run is a closure, so a timer whose work becomes a
//! scheduler task kind later (M-X1) changes only its body: it enqueues the
//! task instead of doing the work inline.

use std::future::Future;
use std::sync::Arc;
use std::time::Duration;

use tokio::sync::Notify;
use tokio::task::JoinHandle;
use tokio::time::{sleep_until, Instant};
use tokio_util::sync::CancellationToken;

use crate::schedules::Registry;
use moss_platform::background::Background;
use moss_platform::schedule::Live;
use moss_platform::timestamp::Timestamp;

/// When the first run comes.
#[derive(Clone, Copy, Debug)]
pub enum First {
    /// At once, when the timer starts.
    Now,
    /// This long after the start when the timer runs on an interval. On a
    /// cron schedule the first run waits for the first planned time. A
    /// schedule change drops the delay.
    After(Duration),
    /// At the first planned time.
    Planned,
}

/// What plans each run after the first.
#[derive(Clone)]
pub enum When {
    /// This long after the last run ended.
    Every(Duration),
    /// The schedule's next time after the last run ended, or `fallback`
    /// after it when the schedule plans none. A change to the schedule (or
    /// to the server time zone) plans again without a run.
    Live { live: Arc<Live>, fallback: Duration },
    /// The schedule's next time after the last run ended. While the schedule
    /// plans none, the timer waits for a change (or a wake) and does not run.
    Planned(Arc<Live>),
    /// The next multiple of this period on the wall clock.
    Aligned(Duration),
}

/// A timer: what plans its runs and what else starts one.
#[derive(Clone)]
pub struct Timer {
    id: &'static str,
    name: &'static str,
    first: First,
    when: When,
    wake: Option<Arc<Notify>>,
    debounce: Option<(Duration, Duration)>,
    record_ran: bool,
    now: Arc<dyn Fn() -> Timestamp + Send + Sync>,
}

impl Timer {
    /// A timer that the Schedules page shows as `id` (`""`: not shown),
    /// planned by `when`, first run at the first planned time.
    pub fn new(id: &'static str, when: When) -> Timer {
        Timer {
            id,
            name: id,
            first: First::Planned,
            when,
            wake: None,
            debounce: None,
            record_ran: true,
            now: Arc::new(Timestamp::now),
        }
    }

    /// Names the task [`Timer::spawn`] starts (the Schedules id by default),
    /// for a timer the Schedules page does not show.
    pub fn named(mut self, name: &'static str) -> Timer {
        self.name = name;
        self
    }

    /// Replaces the wall clock (tests).
    pub fn with_clock(mut self, now: Arc<dyn Fn() -> Timestamp + Send + Sync>) -> Timer {
        self.now = now;
        self
    }

    /// Sets when the first run comes.
    pub fn first(mut self, first: First) -> Timer {
        self.first = first;
        self
    }

    /// Runs early when `wake` is notified. A wake during a run gives one
    /// more run after it (use `Notify::notify_one`).
    pub fn wake(mut self, wake: Arc<Notify>) -> Timer {
        self.wake = Some(wake);
        self
    }

    /// Waits after a wake until no wake came for `quiet`, but no longer
    /// than `cap` after the first one. Wakes in that wait are one run.
    pub fn debounce(mut self, quiet: Duration, cap: Duration) -> Timer {
        self.debounce = Some((quiet, cap));
        self
    }

    /// The run records its own runs on the Schedules page (it decides which
    /// count); the timer only records the planned times.
    pub fn run_records_ran(mut self) -> Timer {
        self.record_ran = false;
        self
    }

    /// Runs the timer on `background` until it is cancelled. `run` gets the
    /// planned time of the run (the wake time for a woken run).
    pub fn spawn<F, Fut>(
        self,
        background: &Background,
        schedules: Option<Arc<Registry>>,
        run: F,
    ) -> JoinHandle<()>
    where
        F: FnMut(Timestamp) -> Fut + Send + 'static,
        Fut: Future<Output = ()> + Send + 'static,
    {
        let name = if self.name.is_empty() {
            "timer"
        } else {
            self.name
        };
        background.spawn(name, self.run(schedules, background.token(), run))
    }

    /// The timer loop, for a caller that tracks its own tasks. Returns when
    /// `cancel` fires; a run in progress finishes first.
    pub async fn run<F, Fut>(
        self,
        schedules: Option<Arc<Registry>>,
        cancel: CancellationToken,
        mut run: F,
    ) where
        F: FnMut(Timestamp) -> Fut,
        Fut: Future<Output = ()>,
    {
        let schedules = schedules.filter(|_| !self.id.is_empty());
        let mut first = Some(self.first);
        loop {
            let now = (self.now)();
            let fire = match self.plan(first.take(), now) {
                Plan::Now => now,
                Plan::Never => {
                    tokio::select! {
                        _ = cancel.cancelled() => return,
                        _ = self.changed() => continue,
                        _ = self.woken() => {
                            if !self.settle(&cancel).await {
                                return;
                            }
                            (self.now)()
                        }
                    }
                }
                Plan::At(at) => {
                    if let Some(schedules) = &schedules {
                        schedules.planned(self.id, at);
                    }
                    let deadline = Instant::now() + millis(at.0.saturating_sub(now.0));
                    tokio::select! {
                        _ = cancel.cancelled() => return,
                        _ = self.changed() => continue,
                        _ = self.woken() => {
                            if !self.settle(&cancel).await {
                                return;
                            }
                            (self.now)()
                        }
                        _ = sleep_until(deadline) => at,
                    }
                }
            };
            if cancel.is_cancelled() {
                return;
            }
            run(fire).await;
            if self.record_ran {
                if let Some(schedules) = &schedules {
                    schedules.ran(self.id);
                }
            }
        }
    }

    /// When the next run comes.
    fn plan(&self, first: Option<First>, now: Timestamp) -> Plan {
        match first {
            Some(First::Now) => Plan::Now,
            Some(First::After(delay)) if self.on_interval() => Plan::At(after(now, delay)),
            _ => self.next(now).map_or(Plan::Never, Plan::At),
        }
    }

    fn on_interval(&self) -> bool {
        match &self.when {
            When::Every(_) | When::Aligned(_) => true,
            When::Live { live, .. } | When::Planned(live) => live.is_interval(),
        }
    }

    /// The planned time after `now`; `None` when the schedule plans none.
    fn next(&self, now: Timestamp) -> Option<Timestamp> {
        match &self.when {
            When::Every(every) => Some(after(now, *every)),
            When::Live { live, fallback } => {
                Some(live.next(now).unwrap_or_else(|| after(now, *fallback)))
            }
            When::Planned(live) => live.next(now),
            When::Aligned(period) => {
                let period = (period.as_millis() as i64).max(1);
                Some(Timestamp((now.0.div_euclid(period) + 1) * period))
            }
        }
    }

    async fn changed(&self) {
        match &self.when {
            When::Live { live, .. } | When::Planned(live) => live.changed().await,
            _ => std::future::pending().await,
        }
    }

    async fn woken(&self) {
        match &self.wake {
            Some(wake) => wake.notified().await,
            None => std::future::pending().await,
        }
    }

    /// The debounce after a wake. False when `cancel` fired in it.
    async fn settle(&self, cancel: &CancellationToken) -> bool {
        let (Some((quiet, cap)), Some(wake)) = (self.debounce, &self.wake) else {
            return true;
        };
        let started = Instant::now();
        let cap = started + cap;
        let mut until = (started + quiet).min(cap);
        loop {
            tokio::select! {
                _ = cancel.cancelled() => return false,
                _ = wake.notified() => until = (Instant::now() + quiet).min(cap),
                _ = sleep_until(until) => return true,
            }
        }
    }
}

/// When a timer's next run comes.
enum Plan {
    Now,
    At(Timestamp),
    /// The schedule plans none.
    Never,
}

fn after(now: Timestamp, d: Duration) -> Timestamp {
    Timestamp(now.0.saturating_add(d.as_millis() as i64))
}

fn millis(ms: i64) -> Duration {
    Duration::from_millis(ms.max(0) as u64)
}

#[cfg(test)]
mod tests;
