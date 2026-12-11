//! Go's `context.Context`, reduced to what vod uses: cancellation, deadlines,
//! and `WithoutCancel`. Requests carry one through the blocking
//! `File` reads and the async server code alike.
//!
//! # Cancellation notification: locking invariants
//!
//! Go can block on `<-ctx.Done()`; this port has no goroutines and no timer
//! thread, so a blocking wait registers a callback with `Context::on_done`,
//! parks on its own condvar, and is woken by `CancelFunc::cancel` on the
//! cancelling thread. That protocol is only deadlock- and lost-wakeup-free
//! because of the following, which every waiter (see the transcode session's
//! `Wake::wait`) relies on:
//!
//! 1. **`cancel_with` publishes the cause before it notifies.** It sets the
//!    cause under `cause`, drops that guard, cancels the token, drains the
//!    `listeners` vec *under the listeners lock*, drops that guard, and only
//!    then runs the callbacks. So no context lock is ever held while a callback
//!    runs, and a callback may take any lock the waiter holds. The reverse lock
//!    order (waiter's predicate lock, then `Context::err`) is therefore never
//!    inverted into an ABBA deadlock.
//! 2. **A waiter registers before it takes its predicate lock.** The callback
//!    locks the waiter's predicate mutex and notifies its condvar, so a cancel
//!    that lands after the waiter's predicate check blocks on that mutex until
//!    `wait_timeout` has parked the waiter atomically: the wakeup cannot be
//!    lost. Registering while *already holding* the predicate mutex would
//!    self-deadlock, because `on_done` runs the callback inline when the context
//!    is already done and `std::sync::Mutex` is not reentrant.
//! 3. **A registration runs exactly once.** Draining the list and the inline
//!    path for an already-done context can both reach one registration; the
//!    `ran` flag (a `SeqCst` swap) turns that race into a single wakeup.
//! 4. **Dropping the guard never waits for a callback.** `DoneWatch::drop` only
//!    removes the registration from the listeners vecs, and a canceller holds
//!    none of them while running callbacks, so a guard may be dropped while a
//!    cancel is in flight (the callback may still run once).

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use tokio_util::sync::CancellationToken;

use crate::error::{Error, CONTEXT_CANCELED, DEADLINE_EXCEEDED};

#[derive(Clone)]
pub struct Context {
    inner: Arc<Inner>,
}

/// Go's zero-value context is not usable, but a Rust `Default` is what lets a
/// request value default to `context.Background()`; every request carries one.
impl Default for Context {
    fn default() -> Context {
        Context::background()
    }
}

struct Inner {
    parent: Option<Context>,
    token: CancellationToken,
    deadline: Option<Instant>,
    /// The first cause this context ended with, and when. `None` while live.
    /// The instant is what keeps a child's own deadline and a later ancestor
    /// cancellation in the order Go's timer and its once-only `cancel` would
    /// have seen them.
    cause: Mutex<Option<Cause>>,
    /// Blocking-wait notifications, see [`Context::on_done`]. Each is called on
    /// the thread that cancels, once (the vec is emptied at that point).
    listeners: Mutex<Vec<ListenerRef>>,
}

/// One context's end: `Error` is `Canceled`, `DeadlineExceeded` or an
/// ancestor's cause, and `at` is when it happened (deadlines use the deadline
/// instant, not the moment anyone looked).
#[derive(Clone)]
struct Cause {
    at: Instant,
    err: Error,
}

/// A `Context::on_done` callback: wakes one blocking wait. Cheap and
/// non-blocking by contract, because it runs inside `cancel`.
///
/// A registration can be reached by both a `cancel` and the recheck below
/// (`on_done` on an already-done context), so it runs only once; the guard
/// turns those two racing paths into a single wakeup.
struct DoneListener {
    ran: AtomicBool,
    f: Box<dyn Fn() + Send + Sync>,
}

impl DoneListener {
    fn run(&self) {
        if !self.ran.swap(true, Ordering::SeqCst) {
            (self.f)();
        }
    }
}

type ListenerRef = Arc<DoneListener>;

/// The registration returned by [`Context::on_done`]. Dropping it removes the
/// callback from this context and its ancestors; dropping it while a `cancel`
/// is already notifying is safe (the callback may still run once).
pub(crate) struct DoneWatch {
    regs: Vec<(Arc<Inner>, ListenerRef)>,
}

impl Drop for DoneWatch {
    fn drop(&mut self) {
        for (inner, listener) in self.regs.drain(..) {
            inner
                .listeners
                .lock()
                .unwrap()
                .retain(|f| !Arc::ptr_eq(f, &listener));
        }
    }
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
                cause: Mutex::new(None),
                listeners: Mutex::new(Vec::new()),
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
                cause: Mutex::new(None),
                listeners: Mutex::new(Vec::new()),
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
        // Read the ancestors' cause *before* taking this context's lock: the
        // chain is then locked one context at a time, from child to parent,
        // with no recursion under a held lock.
        let parent_at = self.inner.parent.as_ref().and_then(|p| p.done_at());
        {
            let mut g = self.inner.cause.lock().unwrap();
            if g.is_none() {
                // A context whose deadline has passed reports the deadline, and
                // Go's `WithTimeout` timer has already called this context's
                // once-only `cancel` by then, so a cancel that runs afterwards
                // keeps `DeadlineExceeded`. Without a timer thread, the deadline
                // instant stands in for the timer firing.
                let now = Instant::now();
                let (at, err) = match self.inner.deadline {
                    Some(d) if now >= d => (d, DEADLINE_EXCEEDED.clone()),
                    _ => (now, err),
                };
                // An ancestor that ended earlier is the first event: Go's
                // `propagateCancel` reaches this context's `cancel` with the
                // parent's error before this call, and the once-only guard keeps
                // it. Compare instants so a child deadline that passed *before*
                // the parent's cancel still wins.
                if parent_at.is_none_or(|parent| parent.at >= at) {
                    *g = Some(Cause { at, err });
                }
            }
        }
        self.inner.token.cancel();
        // Wake every blocking wait registered on this context. The listeners
        // are drained first (so a cancellation notifies each wait once, and a
        // callback that re-enters this context cannot recurse) and run with no
        // context lock held, so a callback may take the waiter's own lock.
        let listeners: Vec<ListenerRef> =
            std::mem::take(&mut *self.inner.listeners.lock().unwrap());
        for listener in listeners {
            listener.run();
        }
    }

    /// Registers `f` to run when this context (or an ancestor) is cancelled,
    /// without a Tokio runtime: `cancel.cancel()` calls it on the cancelling
    /// thread. A blocking embedder uses it to wake its own condvar instead of
    /// polling `err()` on a timer.
    ///
    /// The callback must be quick and must not block; it runs inside `cancel`.
    /// If the context is already done when `on_done` is called, `f` runs inline
    /// before `on_done` returns. The returned guard unregisters `f` when
    /// dropped, so keep it alive exactly as long as the wait it serves.
    ///
    /// A deadline is **not** a notification: this port has no timer thread, so
    /// a wait on a timeout context must also bound itself by
    /// [`Context::deadline`] (see the transcode session's waits).
    pub(crate) fn on_done<F>(&self, f: F) -> DoneWatch
    where
        F: Fn() + Send + Sync + 'static,
    {
        let listener = Arc::new(DoneListener {
            ran: AtomicBool::new(false),
            f: Box::new(f),
        });
        let mut regs: Vec<(Arc<Inner>, ListenerRef)> = Vec::new();
        let mut node = Some(self.inner.clone());
        // Register on every ancestor too: a token's children inherit its
        // cancellation, but these listeners are plain callbacks.
        while let Some(inner) = node {
            inner.listeners.lock().unwrap().push(listener.clone());
            regs.push((inner.clone(), listener.clone()));
            node = inner.parent.as_ref().map(|p| p.inner.clone());
        }
        let watch = DoneWatch { regs };
        if self.is_done() {
            listener.run();
        }
        watch
    }

    /// The context's deadline, already merged with its ancestors'. A blocking
    /// wait uses it as its upper bound so a timeout context still ends on time
    /// without a timer notification.
    pub(crate) fn deadline(&self) -> Option<Instant> {
        self.inner.deadline
    }

    /// When this context ended and why, or `None` while it is live (the
    /// deadline is in the future). A cause is the first of: this context's own
    /// cancellation, its own deadline, or the earliest ancestor cause —
    /// whichever instant comes first, exactly as Go's timer and synchronous
    /// parent propagation would have decided it.
    fn done_at(&self) -> Option<Cause> {
        let recorded = self.inner.cause.lock().unwrap().clone();
        if let Some(cause) = recorded {
            return Some(cause);
        }
        let from_parent = self.inner.parent.as_ref().and_then(|p| p.done_at());
        let own_deadline = self.inner.deadline.map(|at| Cause {
            at,
            err: DEADLINE_EXCEEDED.clone(),
        });
        match (from_parent, own_deadline) {
            (Some(parent), Some(own)) => Some(if own.at < parent.at { own } else { parent }),
            (Some(cause), None) => Some(cause),
            (None, own) => own,
        }
    }

    /// `ctx.Err()`: nil while live, `Canceled` or `DeadlineExceeded` after.
    pub fn err(&self) -> Option<Error> {
        let cause = self.done_at()?;
        (Instant::now() >= cause.at).then_some(cause.err)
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

    /// A token that is cancelled when this context (or an ancestor) is
    /// cancelled, for code that waits with Tokio rather than on a `Context`.
    /// A deadline does not cancel it (this port has no timer thread): bound a
    /// wait on a timeout context by its deadline as well.
    pub fn cancel_token(&self) -> CancellationToken {
        self.inner.token.child_token()
    }
}

#[cfg(test)]
mod tests {

    /// The embedding contract a transport relies on: a request context and its
    /// cancel handle cross threads (the handler runs on one, the connection's
    /// disconnect watcher on another), and a cancel handle can be cloned per
    /// request.
    fn send_sync_clone<T: Send + Sync + Clone + 'static>() {}
}
