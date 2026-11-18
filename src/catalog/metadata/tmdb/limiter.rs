//! The request limiter: a token bucket that also caps background task traffic.
//! Port of `internal/catalog/metadata/tmdb/limiter.go`.
//!
//! TMDB documents an upper bound "somewhere in the 40 requests per second
//! range" and answers 429 beyond it. The default is the documented figure, a
//! little under what is believed to be enforced, so it leaves room. Image
//! downloads come from the image CDN, not the API, and do not count.

use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, Mutex};

use crate::catalog::metadata::Result;
use crate::gotime::{Duration, Timestamp, MILLISECOND, SECOND};

/// Requests per second, every caller.
pub const DEFAULT_RATE: f64 = 40.0;
/// Bucket size.
pub const DEFAULT_BURST: i64 = 40;
/// Task traffic may use this share of the rate.
pub const DEFAULT_TASK_SHARE: f64 = 0.8;

/// The sleep the limiter uses; a test injects one that just records the wait.
pub type Sleeper = Arc<dyn Fn(Duration) -> Pin<Box<dyn Future<Output = ()> + Send>> + Send + Sync>;

/// Configures a [`Limiter`]. Zero fields take the defaults.
#[derive(Clone, Default)]
pub struct LimiterConfig {
    /// Requests per second for every caller.
    pub rate: f64,
    /// The bucket size.
    pub burst: i64,
    /// The task share, `0 < share <= 1`.
    pub task_share: f64,
    /// The clock; tests inject a fake.
    pub now: Option<Arc<dyn Fn() -> Timestamp + Send + Sync>>,
    /// The sleep; tests inject a fake.
    pub sleep: Option<Sleeper>,
}

#[derive(Debug)]
struct Inner {
    rate: f64,
    burst: f64,
    share: f64,
    total: f64,
    task: f64,
    last: Timestamp,
}

/// A token bucket written for the TMDB client. Two buckets drain: a total one
/// every request takes from, and a smaller one only task traffic takes from.
/// A user-facing request takes its token at once (the bucket may dip below
/// zero), so it is served before task requests that are waiting.
pub struct Limiter {
    now: Arc<dyn Fn() -> Timestamp + Send + Sync>,
    sleep: Sleeper,
    inner: Mutex<Inner>,
}

impl std::fmt::Debug for Limiter {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Limiter").finish_non_exhaustive()
    }
}

impl Limiter {
    /// A full limiter.
    pub fn new(cfg: LimiterConfig) -> Limiter {
        let now = cfg.now.unwrap_or_else(|| Arc::new(Timestamp::now));
        let sleep: Sleeper = cfg.sleep.unwrap_or_else(|| {
            Arc::new(|delay: Duration| {
                Box::pin(async move {
                    if delay.0 > 0 {
                        tokio::time::sleep(delay.std()).await;
                    }
                })
            })
        });
        let limiter = Limiter {
            now,
            sleep,
            inner: Mutex::new(Inner {
                rate: DEFAULT_RATE,
                burst: DEFAULT_BURST as f64,
                share: DEFAULT_TASK_SHARE,
                total: 0.0,
                task: 0.0,
                last: Timestamp::ZERO,
            }),
        };
        limiter.set_rate(cfg.rate, cfg.burst, cfg.task_share);
        let (burst, share) = {
            let guard = limiter.inner.lock().expect("limiter lock");
            (guard.burst, guard.share)
        };
        if let Ok(mut guard) = limiter.inner.lock() {
            guard.total = burst;
            guard.task = burst * share;
            guard.last = (limiter.now)();
        }
        limiter
    }

    /// Changes the limits at runtime; zero values take the defaults. Tokens are
    /// clamped to the new bucket sizes.
    pub fn set_rate(&self, rate: f64, burst: i64, task_share: f64) {
        let rate = if rate <= 0.0 { DEFAULT_RATE } else { rate };
        let burst = if burst <= 0 { DEFAULT_BURST } else { burst };
        let share = if task_share <= 0.0 || task_share > 1.0 {
            DEFAULT_TASK_SHARE
        } else {
            task_share
        };
        if let Ok(mut guard) = self.inner.lock() {
            guard.rate = rate;
            guard.burst = burst as f64;
            guard.share = share;
            guard.total = guard.total.min(guard.burst);
            guard.task = guard.task.min(guard.burst * guard.share);
        }
    }

    /// Adds the tokens earned since last. Called with the lock held.
    fn refill(inner: &mut Inner, now: Timestamp) {
        // Timestamps are epoch milliseconds, so the seconds are the elapsed
        // milliseconds over a thousand.
        let elapsed = now.0 - inner.last.0;
        if elapsed > 0 {
            let seconds = elapsed as f64 / 1000.0;
            inner.total = (inner.total + seconds * inner.rate).min(inner.burst);
            inner.task =
                (inner.task + seconds * inner.rate * inner.share).min(inner.burst * inner.share);
            inner.last = now;
        }
    }

    /// Waits until a request may go. `task_traffic` selects the capped class.
    pub async fn wait(&self, task_traffic: bool) -> Result<()> {
        let never = tokio_util::sync::CancellationToken::new();
        self.wait_cancelled(task_traffic, &never).await
    }

    /// [`wait`](Self::wait), stopping with [`Error::Canceled`](crate::catalog::metadata::Error::Canceled)
    /// when `cancel` ends, as Go's limiter observed the request context.
    pub async fn wait_cancelled(
        &self,
        task_traffic: bool,
        cancel: &tokio_util::sync::CancellationToken,
    ) -> Result<()> {
        loop {
            if cancel.is_cancelled() {
                return Err(crate::catalog::metadata::Error::Canceled);
            }
            let wait;
            let mut wait_once = false;
            {
                let Ok(mut inner) = self.inner.lock() else {
                    return Ok(());
                };
                let now = (self.now)();
                Self::refill(&mut inner, now);
                if !task_traffic {
                    // User-facing: take now; a deficit delays this caller and
                    // every waiting task, never another user call more than
                    // the rate.
                    inner.total -= 1.0;
                    let seconds = if inner.total < 0.0 {
                        -inner.total / inner.rate
                    } else {
                        0.0
                    };
                    wait = Duration((seconds * SECOND.0 as f64) as i64);
                    // A user-facing call takes now and returns after the
                    // deficit wait, as Go's does.
                    wait_once = true;
                } else if inner.total >= 1.0 && inner.task >= 1.0 {
                    inner.total -= 1.0;
                    inner.task -= 1.0;
                    return Ok(());
                } else {
                    let mut seconds = 0.0_f64;
                    if inner.total < 1.0 {
                        seconds = (1.0 - inner.total) / inner.rate;
                    }
                    if inner.task < 1.0 {
                        seconds = seconds.max((1.0 - inner.task) / (inner.rate * inner.share));
                    }
                    wait = Duration((seconds * SECOND.0 as f64) as i64 + MILLISECOND.0);
                }
            }
            if wait.0 <= 0 {
                return Ok(());
            }
            let sleeper = Arc::clone(&self.sleep);
            tokio::select! {
                _ = cancel.cancelled() => {
                    return Err(crate::catalog::metadata::Error::Canceled);
                }
                _ = sleeper(wait) => {}
            }
            if wait_once {
                return Ok(());
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicI64, Ordering};

    /// A clock the test moves and a sleeper that records each wait and moves
    /// the clock by it, so a wait has the effect of real time without sleeping.
    struct Harness {
        now: Arc<AtomicI64>,
        waits: Arc<Mutex<Vec<Duration>>>,
    }

    impl Harness {
        fn new(start: i64) -> Harness {
            Harness {
                now: Arc::new(AtomicI64::new(start)),
                waits: Arc::new(Mutex::new(Vec::new())),
            }
        }

        fn limiter(&self, rate: f64, burst: i64, share: f64) -> Limiter {
            let now = Arc::clone(&self.now);
            let waits = Arc::clone(&self.waits);
            let clock_now = Arc::clone(&now);
            let clock: Arc<dyn Fn() -> Timestamp + Send + Sync> =
                Arc::new(move || Timestamp(clock_now.load(Ordering::SeqCst)));
            let sleeper: Sleeper = Arc::new(move |delay: Duration| {
                if let Ok(mut waits) = waits.lock() {
                    waits.push(delay);
                }
                let now = Arc::clone(&now);
                Box::pin(async move {
                    now.fetch_add(delay.0 / MILLISECOND.0, Ordering::SeqCst);
                })
            });
            Limiter::new(LimiterConfig {
                rate,
                burst,
                task_share: share,
                now: Some(clock),
                sleep: Some(sleeper),
            })
        }

        fn advance(&self, millis: i64) {
            self.now.fetch_add(millis, Ordering::SeqCst);
        }

        fn waits(&self) -> Vec<Duration> {
            self.waits.lock().map(|w| w.clone()).unwrap_or_default()
        }
    }

    #[tokio::test]
    async fn limiter_defaults() {
        let harness = Harness::new(0);
        let limiter = Limiter::new(LimiterConfig {
            now: Some({
                let now = Arc::clone(&harness.now);
                Arc::new(move || Timestamp(now.load(Ordering::SeqCst)))
            }),
            sleep: Some(Arc::new(|_| Box::pin(async {}))),
            ..LimiterConfig::default()
        });
        // A full burst of user calls goes through without waiting.
        for _ in 0..DEFAULT_BURST {
            limiter.wait(false).await.expect("wait");
        }
        let (rate, burst, share, total) = {
            let inner = limiter.inner.lock().expect("lock");
            (inner.rate, inner.burst, inner.share, inner.total)
        };
        assert_eq!(rate, DEFAULT_RATE);
        assert_eq!(burst, DEFAULT_BURST as f64);
        assert_eq!(share, DEFAULT_TASK_SHARE);
        assert!(total <= 0.0);
    }

    #[tokio::test]
    async fn limiter_burst_goes_through_without_waiting() {
        let harness = Harness::new(0);
        let limiter = harness.limiter(40.0, 40, 0.8);
        for _ in 0..40 {
            limiter.wait(false).await.expect("wait");
        }
        assert!(harness.waits().is_empty());
    }

    #[tokio::test]
    async fn limiter_holds_user_calls_to_the_rate() {
        let harness = Harness::new(0);
        let limiter = harness.limiter(10.0, 1, 0.8);
        limiter.wait(false).await.expect("first");
        limiter.wait(false).await.expect("second");
        let waits = harness.waits();
        assert_eq!(waits.len(), 1);
        assert!((90..=110).contains(&(waits[0].0 / MILLISECOND.0)));
    }

    #[tokio::test]
    async fn limiter_caps_task_traffic_at_its_share() {
        let harness = Harness::new(0);
        // 10/s, burst 10, so tasks may take 8 at once.
        let limiter = harness.limiter(10.0, 10, 0.8);
        for _ in 0..8 {
            limiter.wait(true).await.expect("task");
        }
        assert!(harness.waits().is_empty());
        limiter.wait(true).await.expect("task past the share");
        assert_eq!(harness.waits().len(), 1);
    }

    #[tokio::test]
    async fn limiter_leaves_room_for_user_calls_while_tasks_saturate() {
        let harness = Harness::new(0);
        let limiter = harness.limiter(10.0, 10, 0.8);
        for _ in 0..8 {
            limiter.wait(true).await.expect("task");
        }
        // Total is 2, so a user call goes through at once.
        limiter.wait(false).await.expect("user");
        assert!(harness.waits().is_empty());
    }

    #[tokio::test]
    async fn limiter_serves_user_calls_before_waiting_tasks() {
        let harness = Harness::new(1_000_000);
        let limiter = harness.limiter(10.0, 2, 1.0);
        for _ in 0..2 {
            limiter.wait(false).await.expect("user");
        }
        // The bucket is empty. A user call takes its token at once and owes the
        // wait; a task call after it sees the debt and waits behind it.
        limiter.wait(false).await.expect("user debt");
        let start = harness.now.load(Ordering::SeqCst);
        limiter.wait(true).await.expect("task");

        let waited = harness.now.load(Ordering::SeqCst) - start;
        assert!(
            waited >= 100,
            "a task call waited {waited}ms behind a user debt"
        );
    }

    #[tokio::test]
    async fn limiter_refills_over_time() {
        let harness = Harness::new(0);
        let limiter = harness.limiter(10.0, 10, 0.8);
        for _ in 0..10 {
            limiter.wait(false).await.expect("drain");
        }
        harness.advance(500);
        // Half a second at 10/s gives 5 tokens.
        for _ in 0..5 {
            limiter.wait(false).await.expect("refilled");
        }
        assert!(harness.waits().is_empty());
    }

    #[tokio::test]
    async fn limiter_set_rate_applies_at_once() {
        let harness = Harness::new(0);
        let limiter = harness.limiter(10.0, 10, 0.8);
        for _ in 0..10 {
            limiter.wait(false).await.expect("drain");
        }
        limiter.set_rate(100.0, 100, 0.5);
        // The tokens stay clamped, but the refill rate is the new one.
        harness.advance(100);
        for _ in 0..10 {
            limiter.wait(false).await.expect("refilled");
        }
        assert!(harness.waits().is_empty());
    }

    #[tokio::test]
    async fn limiter_stops_waiting_when_context_ends() {
        let harness = Harness::new(1000);
        let limiter = harness.limiter(1.0, 1, 1.0);
        limiter.wait(true).await.expect("first token");
        let cancel = tokio_util::sync::CancellationToken::new();
        cancel.cancel();
        let result = limiter.wait_cancelled(true, &cancel).await;
        assert!(
            matches!(result, Err(crate::catalog::metadata::Error::Canceled)),
            "{result:?}"
        );
    }

    #[test]
    fn zero_values_take_the_defaults() {
        let limiter = Limiter::new(LimiterConfig::default());
        let inner = limiter.inner.lock().expect("lock");
        assert_eq!(inner.rate, DEFAULT_RATE);
        assert_eq!(inner.burst, DEFAULT_BURST as f64);
        assert_eq!(inner.share, DEFAULT_TASK_SHARE);
    }
}
