//! Go's `context.Context`, reduced to what vod uses: cancellation, deadlines,
//! `WithoutCancel` and `AfterFunc`. Requests carry one through the blocking
//! `File` reads and the async server code alike.

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use tokio_util::sync::CancellationToken;

use crate::error::{Error, CONTEXT_CANCELED, DEADLINE_EXCEEDED};

#[derive(Clone)]
pub struct Context {
    inner: Arc<Inner>,
}

struct Inner {
    parent: Option<Context>,
    token: CancellationToken,
    deadline: Option<Instant>,
    err: Mutex<Option<Error>>,
}

/// The `CancelFunc` returned by [`Context::with_cancel`] and friends. Calling
/// it more than once is fine.
#[derive(Clone)]
pub struct CancelFunc {
    ctx: Context,
}

impl CancelFunc {
    pub fn cancel(&self) {
        self.ctx.cancel_with(CONTEXT_CANCELED.clone());
    }
}

impl Context {
    /// `context.Background()`.
    pub fn background() -> Context {
        Context {
            inner: Arc::new(Inner {
                parent: None,
                token: CancellationToken::new(),
                deadline: None,
                err: Mutex::new(None),
            }),
        }
    }

    fn child(&self, deadline: Option<Instant>) -> Context {
        let deadline = match (self.inner.deadline, deadline) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (a, b) => a.or(b),
        };
        Context {
            inner: Arc::new(Inner {
                parent: Some(self.clone()),
                token: self.inner.token.child_token(),
                deadline,
                err: Mutex::new(None),
            }),
        }
    }

    /// `context.WithCancel`.
    pub fn with_cancel(&self) -> (Context, CancelFunc) {
        let c = self.child(None);
        (c.clone(), CancelFunc { ctx: c })
    }

    /// `context.WithTimeout`.
    pub fn with_timeout(&self, d: Duration) -> (Context, CancelFunc) {
        let c = self.child(Some(Instant::now() + d));
        (c.clone(), CancelFunc { ctx: c })
    }

    /// `context.WithoutCancel`: keeps nothing of the parent's cancellation.
    pub fn without_cancel(&self) -> Context {
        Context::background()
    }

    fn cancel_with(&self, err: Error) {
        {
            let mut g = self.inner.err.lock().unwrap();
            if g.is_none() && self.parent_err().is_none() {
                // A context whose deadline has passed reports the deadline,
                // even when cancel runs after it (Go's timer fires first).
                let deadline_passed = self.inner.deadline.is_some_and(|d| Instant::now() >= d);
                *g = Some(if deadline_passed { DEADLINE_EXCEEDED.clone() } else { err });
            }
        }
        self.inner.token.cancel();
    }

    fn parent_err(&self) -> Option<Error> {
        self.inner.parent.as_ref().and_then(|p| p.err())
    }

    /// `ctx.Err()`: nil while live, `Canceled` or `DeadlineExceeded` after.
    pub fn err(&self) -> Option<Error> {
        if let Some(e) = self.inner.err.lock().unwrap().clone() {
            return Some(e);
        }
        if let Some(e) = self.parent_err() {
            return Some(e);
        }
        if self.inner.deadline.is_some_and(|d| Instant::now() >= d) {
            return Some(DEADLINE_EXCEEDED.clone());
        }
        None
    }

    pub fn is_done(&self) -> bool {
        self.err().is_some()
    }

    /// `<-ctx.Done()`.
    pub async fn done(&self) {
        match self.inner.deadline {
            Some(d) => {
                tokio::select! {
                    _ = self.inner.token.cancelled() => {}
                    _ = tokio::time::sleep_until(tokio::time::Instant::from_std(d)) => {}
                }
            }
            None => self.inner.token.cancelled().await,
        }
    }

    /// `context.AfterFunc`: runs `f` on its own task once the context is done.
    /// The returned handle's `stop` reports whether it stopped `f` from running.
    pub fn after_func<F: FnOnce() + Send + 'static>(&self, f: F) -> AfterFunc {
        let stopped = CancellationToken::new();
        let ran = Arc::new(Mutex::new(false));
        let (ctx, st, r) = (self.clone(), stopped.clone(), ran.clone());
        tokio::spawn(async move {
            tokio::select! {
                _ = ctx.done() => {
                    let mut g = r.lock().unwrap();
                    if !st.is_cancelled() {
                        *g = true;
                        drop(g);
                        f();
                    }
                }
                _ = st.cancelled() => {}
            }
        });
        AfterFunc { stopped, ran }
    }
}

pub struct AfterFunc {
    stopped: CancellationToken,
    ran: Arc<Mutex<bool>>,
}

impl AfterFunc {
    /// True when the call stopped `f` before it started.
    pub fn stop(&self) -> bool {
        let g = self.ran.lock().unwrap();
        if *g {
            return false;
        }
        let already = self.stopped.is_cancelled();
        self.stopped.cancel();
        !already
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cancel_and_deadline() {
        let bg = Context::background();
        assert!(bg.err().is_none());
        let (c, cancel) = bg.with_cancel();
        let (g, _gc) = c.with_cancel();
        assert!(g.err().is_none());
        cancel.cancel();
        assert!(c.err().unwrap().is(&CONTEXT_CANCELED));
        assert!(g.err().unwrap().is(&CONTEXT_CANCELED));
        assert!(bg.err().is_none());

        let (t, _tc) = bg.with_timeout(Duration::from_millis(1));
        std::thread::sleep(Duration::from_millis(5));
        assert!(t.err().unwrap().is(&DEADLINE_EXCEEDED));
        let (t2, tc2) = bg.with_timeout(Duration::from_millis(1));
        std::thread::sleep(Duration::from_millis(5));
        tc2.cancel();
        assert!(t2.err().unwrap().is(&DEADLINE_EXCEEDED));
    }

    #[test]
    fn without_cancel_ignores_parent() {
        let (c, cancel) = Context::background().with_cancel();
        let w = c.without_cancel();
        cancel.cancel();
        assert!(w.err().is_none());
    }

    #[tokio::test]
    async fn done_and_after_func() {
        let (c, cancel) = Context::background().with_cancel();
        let (tx, rx) = tokio::sync::oneshot::channel();
        let _af = c.after_func(move || {
            let _ = tx.send(());
        });
        cancel.cancel();
        rx.await.unwrap();
        c.done().await;

        let (c2, _cancel2) = Context::background().with_cancel();
        let af = c2.after_func(|| panic!("must not run"));
        assert!(af.stop());
    }
}
