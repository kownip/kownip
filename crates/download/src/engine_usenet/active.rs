//! The line of active jobs. Every job of a downloader shares its connections, so jobs
//! that all run at once crawl together and finish together. This line lets only a few
//! be active (`active_jobs`): the others wait and start in the order they were added, so
//! the first episodes of a season finish first.
//!
//! A job is active from the start of its check until it ends, through its download,
//! repair and extraction. It holds no place while it waits to try the providers again.
//! Library health checks and their PAR2 repairs run outside this line. The limit can
//! change at any time: active jobs go on, the next ones start up to the new limit.

use std::collections::VecDeque;
use std::sync::{Arc, Mutex};

use tokio::sync::{oneshot, watch};

use crate::ActiveJobs;

/// The line of active jobs of one engine.
pub(super) struct JobQueue {
    inner: Arc<Mutex<Inner>>,
    changes: watch::Sender<u64>,
}

struct Inner {
    /// The most jobs that are active at once; `None` for no limit.
    limit: Option<usize>,
    /// Jobs that hold a place and were told to start.
    running: usize,
    next_ticket: u64,
    waiting: VecDeque<Waiter>,
}

struct Waiter {
    ticket: u64,
    job: String,
    start: oneshot::Sender<()>,
}

impl Inner {
    /// Starts waiting jobs, first added first, while there is room.
    fn dispatch(&mut self) {
        while self.limit.is_none_or(|limit| self.running < limit) {
            let Some(waiter) = self.waiting.pop_front() else {
                return;
            };
            // A job whose place was dropped is gone already; it takes no room.
            if waiter.start.send(()).is_ok() {
                self.running += 1;
            }
        }
    }
}

impl JobQueue {
    pub(super) fn new(limit: ActiveJobs) -> JobQueue {
        JobQueue {
            inner: Arc::new(Mutex::new(Inner {
                limit: limit.limit(),
                running: 0,
                next_ticket: 0,
                waiting: VecDeque::new(),
            })),
            changes: watch::channel(0).0,
        }
    }

    /// A signal that moves after every change of the line, and after
    /// [`JobQueue::changed`]: wait on it, then look at the state.
    pub(super) fn subscribe(&self) -> watch::Receiver<u64> {
        self.changes.subscribe()
    }

    /// Moves the signal of [`JobQueue::subscribe`] (a job's state changed).
    pub(super) fn changed(&self) {
        self.changes.send_modify(|n| *n = n.wrapping_add(1));
    }

    /// Changes the limit. Active jobs go on; waiting ones start when the
    /// new limit has room.
    pub(super) fn set_limit(&self, limit: ActiveJobs) {
        let mut inner = self.inner.lock().expect("job queue");
        inner.limit = limit.limit();
        inner.dispatch();
        self.changed();
    }

    /// Takes a place at the end of the line for `job`. The job may start
    /// when [`Place::start`] returns.
    pub(super) fn join(&self, job: &str) -> Place {
        let (start, started) = oneshot::channel();
        let mut inner = self.inner.lock().expect("job queue");
        let ticket = inner.next_ticket;
        inner.next_ticket += 1;
        inner.waiting.push_back(Waiter {
            ticket,
            job: job.to_string(),
            start,
        });
        inner.dispatch();
        self.changed();
        Place {
            queue: Arc::clone(&self.inner),
            changes: self.changes.clone(),
            ticket,
            started: Some(started),
        }
    }

    /// Whether `job` waits in the line (it has not started).
    pub(super) fn is_waiting(&self, job: &str) -> bool {
        let inner = self.inner.lock().expect("job queue");
        inner.waiting.iter().any(|w| w.job == job)
    }
}

/// A job's place in the line, then its right to be active. Dropping it
/// leaves the line or ends the job's turn, and starts the next job.
pub(super) struct Place {
    queue: Arc<Mutex<Inner>>,
    changes: watch::Sender<u64>,
    ticket: u64,
    started: Option<oneshot::Receiver<()>>,
}

impl Place {
    /// Resolves when the job may start. Safe to drop while it waits, and to
    /// call again once it resolved.
    pub(super) async fn start(&mut self) {
        if let Some(started) = self.started.as_mut() {
            // The sender lives in the line until it starts this place, and
            // the line lives as long as the place.
            let _ = started.await;
            self.started = None;
        }
    }
}

impl Drop for Place {
    fn drop(&mut self) {
        let mut inner = self.queue.lock().expect("job queue");
        match inner.waiting.iter().position(|w| w.ticket == self.ticket) {
            Some(at) => {
                inner.waiting.remove(at);
            }
            None => inner.running = inner.running.saturating_sub(1),
        }
        inner.dispatch();
        self.changes.send_modify(|n| *n = n.wrapping_add(1));
    }
}

#[cfg(test)]
mod tests {
    use futures_util::FutureExt as _;

    use super::*;

    /// Whether the place may start its check now.
    fn started(place: &mut Place) -> bool {
        place.start().now_or_never().is_some()
    }

    #[test]
    fn only_the_limit_runs_and_the_rest_start_in_the_order_they_joined() {
        let queue = JobQueue::new(ActiveJobs::Two);
        let mut a = queue.join("a");
        let mut b = queue.join("b");
        let mut c = queue.join("c");
        let mut d = queue.join("d");
        assert!(started(&mut a) && started(&mut b));
        assert!(!started(&mut c) && !started(&mut d));
        assert!(!queue.is_waiting("a") && queue.is_waiting("c") && queue.is_waiting("d"));

        drop(a);
        assert!(started(&mut c));
        assert!(!started(&mut d));
        drop(b);
        assert!(started(&mut d));
        assert!(!queue.is_waiting("c") && !queue.is_waiting("d"));
    }

    #[test]
    fn all_sets_no_limit() {
        let queue = JobQueue::new(ActiveJobs::All);
        let mut places: Vec<Place> = (0..20).map(|i| queue.join(&i.to_string())).collect();
        assert!(places.iter_mut().all(started));
    }

    #[test]
    fn leaving_the_line_frees_nothing_and_keeps_the_count() {
        let queue = JobQueue::new(ActiveJobs::One);
        let mut a = queue.join("a");
        let b = queue.join("b");
        let mut c = queue.join("c");
        assert!(started(&mut a));

        // A waiting check that is cancelled leaves the line; the check that runs keeps its place.
        drop(b);
        assert!(!queue.is_waiting("b") && queue.is_waiting("c"));
        assert!(!started(&mut c));
        drop(a);
        assert!(started(&mut c));
        let mut d = queue.join("d");
        assert!(!started(&mut d));
        drop(c);
        assert!(started(&mut d));
    }

    #[test]
    fn a_place_started_but_never_awaited_frees_its_room_when_dropped() {
        let queue = JobQueue::new(ActiveJobs::One);
        let a = queue.join("a");
        let mut b = queue.join("b");
        assert!(!started(&mut b));
        // `a` was started by the line at once; the job was cancelled before it looked.
        drop(a);
        assert!(started(&mut b));
    }

    #[test]
    fn a_higher_limit_starts_waiting_active_jobs() {
        let queue = JobQueue::new(ActiveJobs::One);
        let mut a = queue.join("a");
        let mut b = queue.join("b");
        let mut c = queue.join("c");
        let mut d = queue.join("d");
        assert!(started(&mut a));
        assert!(!started(&mut b));

        queue.set_limit(ActiveJobs::Three);
        assert!(started(&mut b) && started(&mut c));
        assert!(!started(&mut d));
        queue.set_limit(ActiveJobs::All);
        assert!(started(&mut d));
    }

    #[test]
    fn a_lower_limit_lets_active_jobs_finish_and_holds_the_next() {
        let queue = JobQueue::new(ActiveJobs::Three);
        let mut a = queue.join("a");
        let mut b = queue.join("b");
        let mut c = queue.join("c");
        assert!(started(&mut a) && started(&mut b) && started(&mut c));

        queue.set_limit(ActiveJobs::One);
        let mut d = queue.join("d");
        assert!(!started(&mut d));
        drop(a);
        drop(b);
        assert!(!started(&mut d), "one check still runs; the limit is one");
        drop(c);
        assert!(started(&mut d));
    }
}
