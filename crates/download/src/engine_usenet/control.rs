//! What an administrator can ask of the downloads of a [`super::UsenetRuntime`]: hold
//! them ([`Gate`]) and slow them ([`Limiter`]). Both act on downloads only. A stream, a
//! probe or a health check never waits for either.
//!
//! Both wait between two reads of a download, where the download holds no request slot
//! and no connection: a request already sent finishes, and the next one is not asked.

use std::time::SystemTime;

use tokio::sync::{watch, Mutex as AsyncMutex};
use tokio::time::{sleep, Duration, Instant};

/// Why downloads do not take new work.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Pause {
    /// Until the given time, then they go on by themselves.
    Until(SystemTime),
    /// Until [`UsenetRuntime::set_pause`](super::UsenetRuntime::set_pause) clears it.
    Indefinite,
}

/// Whether downloads may take new work. A held download waits in [`Gate::wait_open`].
pub(super) struct Gate {
    pause: watch::Sender<Option<Pause>>,
    /// Downloads and checks waiting in [`Gate::wait_open`] now.
    parked: watch::Sender<usize>,
}

impl Default for Gate {
    fn default() -> Self {
        Self {
            pause: watch::channel(None).0,
            parked: watch::channel(0).0,
        }
    }
}

/// Counts a waiter in [`Gate::parked`] while it lives.
struct Parked<'a>(&'a watch::Sender<usize>);

impl<'a> Parked<'a> {
    fn new(parked: &'a watch::Sender<usize>) -> Self {
        parked.send_modify(|n| *n += 1);
        Self(parked)
    }
}

impl Drop for Parked<'_> {
    fn drop(&mut self) {
        self.0.send_modify(|n| *n -= 1);
    }
}

impl Gate {
    /// Sets the pause. Setting what is set already wakes no one.
    pub(super) fn set(&self, pause: Option<Pause>) {
        self.pause.send_if_modified(|now| {
            let changed = *now != pause;
            *now = pause;
            changed
        });
    }

    /// The pause in force at `now`: a timed one whose time has come is over.
    pub(super) fn current(&self, now: SystemTime) -> Option<Pause> {
        (*self.pause.borrow()).filter(|pause| match pause {
            Pause::Until(at) => *at > now,
            Pause::Indefinite => true,
        })
    }

    pub(super) fn is_paused(&self) -> bool {
        self.current(SystemTime::now()).is_some()
    }

    /// Returns at once when not paused; otherwise when the pause is cleared or, for a
    /// timed pause, over. A new pause set while waiting is waited out too, also one set
    /// just as the timer of an older pause fires.
    pub(super) async fn wait_open(&self) {
        let mut changes = self.pause.subscribe();
        let _parked = Parked::new(&self.parked);
        loop {
            let pause = *changes.borrow_and_update();
            match pause {
                None => return,
                Some(Pause::Indefinite) => {
                    if changes.changed().await.is_err() {
                        return;
                    }
                }
                Some(Pause::Until(at)) => {
                    let Ok(left) = at.duration_since(SystemTime::now()) else {
                        return;
                    };
                    tokio::select! {
                        // Both arms can be ready when a new pause lands as the timer is due.
                        // The timer ends only the pause it was set for: if the pause in
                        // force is another, go round and wait that one out.
                        () = sleep(left) => {
                            if *changes.borrow() == Some(Pause::Until(at)) {
                                return;
                            }
                        }
                        changed = changes.changed() => if changed.is_err() { return },
                    }
                }
            }
        }
    }

    /// Returns once `n` waiters are parked in [`wait_open`](Self::wait_open).
    #[cfg(any(test, feature = "testing"))]
    pub(super) async fn wait_parked(&self, n: usize) {
        let mut parked = self.parked.subscribe();
        let _ = parked.wait_for(|now| *now == n).await;
    }
}

/// A token bucket shared by every download, charged by the bytes a download has read.
///
/// A read is charged whole and may take the bucket below zero; the download then waits
/// until the debt is paid, so the average over a few reads is the limit whatever their
/// size. One second of unused budget at most is kept, so an idle spell does not buy a
/// burst. Downloads are served in the order they ask.
pub(super) struct Limiter {
    state: std::sync::Mutex<Bucket>,
    /// Counts changes of the limit, so a download that waits learns of one at once.
    changes: watch::Sender<u64>,
    /// Whoever holds it is the download being paid for; the rest wait in order.
    turn: AsyncMutex<()>,
}

struct Bucket {
    /// Bytes per second; `None` is no limit.
    rate: Option<u64>,
    /// Bytes that may be read now; negative while a read is being paid for.
    tokens: f64,
    at: Instant,
}

impl Bucket {
    fn refill(&mut self, now: Instant) {
        if let Some(rate) = self.rate {
            let earned = now.saturating_duration_since(self.at).as_secs_f64() * rate as f64;
            self.tokens = (self.tokens + earned).min(rate as f64);
        }
        self.at = now;
    }
}

impl Default for Limiter {
    fn default() -> Self {
        Self {
            state: std::sync::Mutex::new(Bucket {
                rate: None,
                tokens: 0.0,
                at: Instant::now(),
            }),
            changes: watch::channel(0).0,
            turn: AsyncMutex::new(()),
        }
    }
}

impl Limiter {
    /// Sets the limit in bytes per second, `None` for none. Downloads waiting on the old
    /// one go by the new one at once.
    pub(super) fn set(&self, rate: Option<u64>) {
        {
            let mut bucket = self.state.lock().expect("limiter");
            bucket.refill(Instant::now());
            bucket.rate = rate.filter(|r| *r > 0);
            bucket.tokens = match bucket.rate {
                Some(rate) => bucket.tokens.min(rate as f64),
                None => 0.0,
            };
        }
        self.changes.send_modify(|n| *n += 1);
    }

    pub(super) fn rate(&self) -> Option<u64> {
        self.state.lock().expect("limiter").rate
    }

    /// Takes `bytes` from the budget, then waits until the budget is not in debt. Returns
    /// at once without a limit.
    pub(super) async fn charge(&self, bytes: u64) {
        if self.rate().is_none() {
            return;
        }
        let _turn = self.turn.lock().await;
        let mut changes = self.changes.subscribe();
        let mut charged = false;
        loop {
            let wait = {
                let mut bucket = self.state.lock().expect("limiter");
                let Some(rate) = bucket.rate else { return };
                bucket.refill(Instant::now());
                if !charged {
                    bucket.tokens -= bytes as f64;
                    charged = true;
                }
                if bucket.tokens >= 0.0 {
                    return;
                }
                Duration::from_secs_f64(-bucket.tokens / rate as f64)
            };
            tokio::select! {
                () = sleep(wait) => {}
                _ = changes.changed() => {}
            }
        }
    }
}
