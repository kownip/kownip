//! The scheduler's time source. Port of `internal/platform/tasks/clock.go`.
//!
//! The clock is injectable so tests can drive timers: [`RealClock`] sleeps on
//! the runtime's timer, and the test [`FakeClock`] fires callbacks when a test
//! advances it. Timers take absolute times, so a clock advanced between
//! computing a time and calling [`Clock::at`] cannot delay the timer.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
#[cfg(any(test, feature = "testing"))]
use std::sync::Mutex;

use moss_platform::timestamp::Timestamp;

/// A handle that cancels a timer.
pub struct Stop {
    kind: StopKind,
}

enum StopKind {
    Abort(tokio::task::JoinHandle<()>),
    #[cfg(any(test, feature = "testing"))]
    Flag(Arc<AtomicBool>),
    None,
}

impl Stop {
    /// A timer that cannot fire.
    pub fn none() -> Stop {
        Stop {
            kind: StopKind::None,
        }
    }

    /// Cancels the timer; true when it had not fired yet.
    pub fn stop(self) -> bool {
        match self.kind {
            StopKind::Abort(handle) => {
                let pending = !handle.is_finished();
                handle.abort();
                pending
            }
            #[cfg(any(test, feature = "testing"))]
            StopKind::Flag(flag) => !flag.swap(true, Ordering::SeqCst),
            StopKind::None => true,
        }
    }
}

/// The scheduler's time source.
pub trait Clock: Send + Sync {
    /// The current instant.
    fn now(&self) -> Timestamp;

    /// Runs `f` when the clock reaches `t`, in its own task. `f` must not
    /// block. A `t` in the past fires at once.
    fn at(&self, t: Timestamp, f: Box<dyn FnOnce() + Send + 'static>) -> Stop;
}

/// The real clock: `Timestamp::now` and the runtime's timer.
#[derive(Debug, Default)]
pub struct RealClock;

impl Clock for RealClock {
    fn now(&self) -> Timestamp {
        Timestamp::now()
    }

    fn at(&self, t: Timestamp, f: Box<dyn FnOnce() + Send + 'static>) -> Stop {
        let delay = t.since_ms(self.now()).max(0) as u64;
        let Ok(handle) = tokio::runtime::Handle::try_current() else {
            // No runtime (a store-only test): nothing to schedule on. The
            // callers that use `at` all run on a runtime.
            return Stop::none();
        };
        let flag = Arc::new(AtomicBool::new(false));
        let fired = Arc::clone(&flag);
        let join = handle.spawn(async move {
            tokio::time::sleep(std::time::Duration::from_millis(delay)).await;
            if !fired.swap(true, Ordering::SeqCst) {
                f();
            }
        });
        Stop {
            kind: StopKind::Abort(join),
        }
    }
}

/// A clock the tests drive. Not exported outside the crate: it exists so the
/// task and scan tests can advance time instead of sleeping.
#[cfg(any(test, feature = "testing"))]
#[derive(Default)]
pub struct FakeClock {
    inner: Mutex<FakeInner>,
}

/// One armed fake timer: when it fires, its order, and what it runs.
#[cfg(any(test, feature = "testing"))]
type FakeTimer = (Timestamp, u64, Box<dyn FnOnce() + Send>);

#[cfg(any(test, feature = "testing"))]
#[derive(Default)]
struct FakeInner {
    now: Timestamp,
    next: u64,
    timers: Vec<FakeTimer>,
}

#[cfg(any(test, feature = "testing"))]
impl std::fmt::Debug for FakeClock {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("FakeClock").finish_non_exhaustive()
    }
}

#[cfg(any(test, feature = "testing"))]
impl FakeClock {
    /// A fake clock starting at `now`.
    pub fn at_time(now: Timestamp) -> FakeClock {
        FakeClock {
            inner: Mutex::new(FakeInner {
                now,
                next: 0,
                timers: Vec::new(),
            }),
        }
    }

    /// The current fake instant.
    pub fn current(&self) -> Timestamp {
        self.inner.lock().map(|i| i.now).unwrap_or_default()
    }

    /// Moves time on and fires every timer that is now due, in time order, with
    /// the clock reading each timer's own due instant as it fires — Go's
    /// `fakeClock.Advance` exactly, including timers a callback re-arms inside
    /// the window.
    pub fn advance(&self, d: moss_platform::timestamp::Duration) {
        let target = Timestamp(self.current().0 + d.0 / 1_000_000);
        loop {
            let next: Option<Box<dyn FnOnce() + Send>> = {
                let mut inner = match self.inner.lock() {
                    Ok(inner) => inner,
                    Err(_) => return,
                };
                let mut due: Option<usize> = None;
                for (index, timer) in inner.timers.iter().enumerate() {
                    if timer.0 .0 > target.0 {
                        continue;
                    }
                    due = match due {
                        None => Some(index),
                        Some(current) => {
                            let (a, b) = (&inner.timers[index], &inner.timers[current]);
                            if (a.0 .0, a.1) < (b.0 .0, b.1) {
                                Some(index)
                            } else {
                                Some(current)
                            }
                        }
                    };
                }
                match due {
                    None => {
                        inner.now = target;
                        return;
                    }
                    Some(index) => {
                        let (when, _, f) = inner.timers.remove(index);
                        if when.0 > inner.now.0 {
                            inner.now = when;
                        }
                        Some(f)
                    }
                }
            };
            match next {
                Some(f) => f(),
                None => return,
            }
        }
    }

    /// Runs every timer regardless of its time, as Go's fake clock's
    /// `advance` does not, but `Run` does at shutdown.
    pub fn fire_all(&self) {
        let due: Vec<Box<dyn FnOnce() + Send>> = {
            let mut inner = match self.inner.lock() {
                Ok(inner) => inner,
                Err(_) => return,
            };
            let timers = std::mem::take(&mut inner.timers);
            timers.into_iter().map(|t| t.2).collect()
        };
        for f in due {
            f();
        }
    }

    /// Whether a timer is armed for exactly `when`, as the metadata tests waited
    /// for `RunTimed`'s timer.
    pub fn armed_at(&self, when: Timestamp) -> bool {
        self.inner
            .lock()
            .map(|i| i.timers.iter().any(|timer| timer.0 == when))
            .unwrap_or(false)
    }
}

#[cfg(any(test, feature = "testing"))]
impl Clock for FakeClock {
    fn now(&self) -> Timestamp {
        self.current()
    }

    fn at(&self, t: Timestamp, f: Box<dyn FnOnce() + Send + 'static>) -> Stop {
        let flag = Arc::new(AtomicBool::new(false));
        let fired = Arc::clone(&flag);
        let mut inner = match self.inner.lock() {
            Ok(inner) => inner,
            Err(_) => return Stop::none(),
        };
        let id = inner.next;
        inner.next += 1;
        if t <= inner.now {
            drop(inner);
            if !fired.swap(true, Ordering::SeqCst) {
                f();
            }
            return Stop {
                kind: StopKind::Flag(flag),
            };
        }
        inner.timers.push((
            t,
            id,
            Box::new(move || {
                if !fired.swap(true, Ordering::SeqCst) {
                    f();
                }
            }),
        ));
        Stop {
            kind: StopKind::Flag(flag),
        }
    }
}
