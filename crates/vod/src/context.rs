//! Go's `context.Context`, reduced to what vod uses: cancellation, deadlines,
//! `WithoutCancel` and `AfterFunc`. Requests carry one through the blocking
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

    /// `context.AfterFunc`: runs `f` on its own task once the context is done.
    /// The returned handle's `stop` reports whether it stopped `f` from running.
    ///
    /// # Tokio runtime required
    ///
    /// Unlike Go's `context.AfterFunc` (which starts a goroutine), this calls
    /// `tokio::spawn`, so it **panics on a thread with no Tokio runtime** in
    /// scope — a plain `std::thread`, or the synchronous entry points a
    /// non-Tokio embedder uses. A blocking-only consumer (`Handler::handle`
    /// from its own thread) must not call it; it should release its resource
    /// with `Drop` when the request path returns, as the engine's
    /// `AssetLease` does. Inside `spawn_blocking` a runtime handle is in
    /// scope, so it is safe there. Go also fires the callback at the context's
    /// *deadline*; this port's `with_timeout` only reports
    /// [`Context::err`]/[`Context::done`] once the deadline passes, so an
    /// `AfterFunc` on a timeout context does not run on its own — pair it with
    /// `done()` or rely on the deadline in the caller. Cancellation, the
    /// common case, wakes the task at once.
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

    /// The embedding contract a transport relies on: a request context and its
    /// cancel handle cross threads (the handler runs on one, the connection's
    /// disconnect watcher on another), and a cancel handle can be cloned per
    /// request.
    fn send_sync_clone<T: Send + Sync + Clone + 'static>() {}
    #[test]
    fn context_and_cancel_func_cross_threads() {
        send_sync_clone::<Context>();
        send_sync_clone::<CancelFunc>();
        // Cloning the handle twice must not make the second call a no-op that
        // clears the first, and cancel from another thread must be visible.
        let (ctx, cancel) = Context::background().with_cancel();
        let second = cancel.clone();
        let spawned = ctx.clone();
        std::thread::spawn(move || second.cancel()).join().unwrap();
        assert!(spawned.err().unwrap().is(&CONTEXT_CANCELED));
        assert!(ctx.is_done());
        // Cancelling again is fine and keeps the first error.
        cancel.cancel();
        assert!(ctx.err().unwrap().is(&CONTEXT_CANCELED));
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

    /// `after_func` is `tokio::spawn`, not a goroutine: on a thread with no
    /// runtime it must panic rather than silently never run, and that panic is
    /// what a blocking-only embedder has to avoid (see its doc).
    #[test]
    fn after_func_panics_without_a_runtime() {
        let c = Context::background();
        let panicked = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let _af = c.after_func(|| {});
        }))
        .is_err();
        assert!(
            panicked,
            "after_func must not claim to schedule work with no runtime"
        );
    }

    /// A child's deadline error survives a later ancestor cancellation: Go's
    /// `WithTimeout` timer fires first and `cancelCtx.cancel` is once-only, so
    /// `httpfile`'s Canceled/TimedOut mapping and an embedder's `errors.Is` keep
    /// seeing `DeadlineExceeded` instead of flipping to `Canceled`.
    #[test]
    fn child_deadline_error_survives_a_later_parent_cancel() {
        let (parent, cancel) = Context::background().with_cancel();
        let (child, _child_cancel) = parent.with_timeout(Duration::from_millis(20));
        std::thread::sleep(Duration::from_millis(60));
        assert!(child.err().unwrap().is(&DEADLINE_EXCEEDED));
        cancel.cancel();
        assert!(parent.err().unwrap().is(&CONTEXT_CANCELED));
        assert!(
            child.err().unwrap().is(&DEADLINE_EXCEEDED),
            "a later parent cancel replaced the child's deadline error"
        );
        // A grandchild inherits the same first cause.
        let (grandchild, _) = child.with_cancel();
        assert!(grandchild.err().unwrap().is(&DEADLINE_EXCEEDED));
    }

    /// The converse ordering: a parent cancelled *before* the child's deadline
    /// is the first event, so the child reports `Canceled` even when it is read
    /// after its own deadline has passed — Go's propagated error and once-only
    /// `cancel` cannot be replaced by the timer either.
    #[test]
    fn parent_cancel_before_the_deadline_stays_canceled() {
        let (parent, cancel) = Context::background().with_cancel();
        let (child, _child_cancel) = parent.with_timeout(Duration::from_millis(20));
        cancel.cancel();
        assert!(child.err().unwrap().is(&CONTEXT_CANCELED));
        std::thread::sleep(Duration::from_millis(40));
        assert!(
            child.err().unwrap().is(&CONTEXT_CANCELED),
            "the child's passed deadline replaced the earlier parent cancel"
        );
    }

    /// The other half of the contract: a `spawn_blocking` task has the runtime
    /// in scope, so a blocking handler may register an `AfterFunc` there.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn after_func_is_callable_from_a_blocking_task() {
        let (ctx, cancel) = Context::background().with_cancel();
        let (started_tx, started_rx) = tokio::sync::oneshot::channel();
        let (ran_tx, ran_rx) = tokio::sync::oneshot::channel();
        let join = tokio::task::spawn_blocking(move || {
            let _af = ctx.after_func(move || {
                let _ = ran_tx.send(());
            });
            let _ = started_tx.send(());
            // Keep the registration alive until the async side cancels.
            std::thread::sleep(Duration::from_millis(200));
        });
        started_rx.await.unwrap();
        cancel.cancel();
        join.await.unwrap();
        assert!(ran_rx.await.is_ok(), "the callback runs on the runtime");
    }

    /// The synchronous embedder's wakeup: `on_done` runs on the cancelling
    /// thread with no runtime in sight, so a blocking wait can sleep on a
    /// condvar instead of polling `err()`.
    #[test]
    fn on_done_wakes_a_blocking_wait_without_a_runtime() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        let (ctx, cancel) = Context::background().with_cancel();
        let calls = Arc::new(AtomicUsize::new(0));
        let n = calls.clone();
        let _watch = ctx.on_done(move || {
            n.fetch_add(1, Ordering::SeqCst);
        });
        std::thread::spawn(move || cancel.cancel()).join().unwrap();
        assert_eq!(calls.load(Ordering::SeqCst), 1, "cancel must notify once");
    }

    /// A child context's wait is woken by an ancestor's cancellation, and a
    /// registration that outlives the cancellation is not left dangling.
    #[test]
    fn on_done_follows_the_parent_chain_and_unregisters_on_drop() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        let (parent, cancel) = Context::background().with_cancel();
        let (child, _child_cancel) = parent.with_timeout(Duration::from_secs(30));
        let calls = Arc::new(AtomicUsize::new(0));
        let n = calls.clone();
        let watch = child.on_done(move || {
            n.fetch_add(1, Ordering::SeqCst);
        });
        cancel.cancel();
        assert_eq!(calls.load(Ordering::SeqCst), 1, "parent cancel must wake");
        drop(watch);

        // Dropping the guard removes the registration: a later cancel of a
        // *live* context must not run it.
        let (ctx, cancel2) = Context::background().with_cancel();
        let hit = Arc::new(AtomicUsize::new(0));
        let h = hit.clone();
        let watch = ctx.on_done(move || {
            h.fetch_add(1, Ordering::SeqCst);
        });
        drop(watch);
        cancel2.cancel();
        assert_eq!(hit.load(Ordering::SeqCst), 0, "a dropped watch is silent");
    }

    /// Already-done registration and the deadline half of the contract: the
    /// callback fires inline for a done context, but a deadline alone is not a
    /// notification (there is no timer thread); a wait bounds itself by
    /// `deadline()` instead.
    #[test]
    fn on_done_is_immediate_when_done_but_a_deadline_is_not_a_timer() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        let (ctx, cancel) = Context::background().with_cancel();
        cancel.cancel();
        let calls = Arc::new(AtomicUsize::new(0));
        let n = calls.clone();
        let _watch = ctx.on_done(move || {
            n.fetch_add(1, Ordering::SeqCst);
        });
        assert_eq!(calls.load(Ordering::SeqCst), 1, "a done context is inline");

        let (timed, _tc) = Context::background().with_timeout(Duration::from_millis(10));
        assert!(timed.deadline().is_some(), "a timeout context has a bound");
        assert!(Context::background().deadline().is_none());
        let early = Arc::new(AtomicUsize::new(0));
        let e = early.clone();
        let _watch = timed.on_done(move || {
            e.fetch_add(1, Ordering::SeqCst);
        });
        std::thread::sleep(Duration::from_millis(30));
        assert!(timed.err().unwrap().is(&DEADLINE_EXCEEDED));
        assert_eq!(
            early.load(Ordering::SeqCst),
            0,
            "a deadline must not fire a cancellation callback"
        );
    }

    /// Registration races cancellation in both orders — a waiter that
    /// registers before `cancel` is called by the cancelling thread, one that
    /// registers after is called inline by `on_done` — and each registration
    /// runs exactly once, so no condvar wait can be left asleep and no callback
    /// fires twice.
    #[test]
    fn on_done_registration_races_cancel_without_a_lost_wakeup() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        use std::sync::Barrier;
        for round in 0..20 {
            let (parent, cancel) = Context::background().with_cancel();
            let calls: Vec<Arc<AtomicUsize>> =
                (0..8).map(|_| Arc::new(AtomicUsize::new(0))).collect();
            // Held until every thread has registered, so the drop below never
            // races the assertion: main cancels immediately after spawning,
            // which is the race being tested.
            let release = Arc::new(Barrier::new(9));
            let mut threads = Vec::new();
            for (i, cell) in calls.iter().enumerate() {
                let (ctx, _child_cancel) = parent.with_cancel();
                let cell = cell.clone();
                let release = release.clone();
                threads.push(std::thread::spawn(move || {
                    let _watch = ctx.on_done({
                        let cell = cell.clone();
                        move || {
                            cell.fetch_add(1, Ordering::SeqCst);
                        }
                    });
                    release.wait();
                    assert_eq!(
                        cell.load(Ordering::SeqCst),
                        1,
                        "round {round} waiter {i} was not notified exactly once"
                    );
                }));
            }
            cancel.cancel();
            release.wait();
            for t in threads {
                t.join().unwrap();
            }
        }
    }
}
