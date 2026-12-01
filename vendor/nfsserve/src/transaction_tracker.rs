//! Retransmission detection for RPC calls.
//!
//! KOWNIP-PATCH: upstream ran a `HashMap::retain` over every remembered call
//! on every RPC, under the one mutex, so each call cost O(calls in the last
//! `retention_period`) and a sequential read slowed down as it went. This
//! version keeps the map for lookups and a queue of completed calls in
//! completion order beside it. Expiry pops from the front of the queue until
//! the front is young enough, so each call costs O(1) amortised: every
//! completed call is pushed once and popped once. The semantics are
//! upstream's: a call in progress is never forgotten, and a completed call
//! is forgotten `retention_period` after it completed. See
//! `KOWNIP-PATCH.md` at the crate root.

use std::collections::{hash_map, HashMap, VecDeque};
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// A call: its xid and the client's address.
type Key = (u32, String);

/// `TransactionTracker` tracks the state of transactions to detect retransmissions.
pub struct TransactionTracker {
    retention_period: Duration,
    now: Box<dyn Fn() -> Instant + Send + Sync>,
    inner: Mutex<Inner>,
}

struct Inner {
    /// Every remembered call.
    states: HashMap<Key, TransactionState>,
    /// The completed calls, oldest first, with the instant each completed.
    /// Instants are read under the lock, so the queue is in time order.
    expiry: VecDeque<(Instant, Key)>,
    /// Queue entries looked at by expiry, for the cost test.
    #[cfg(test)]
    examined: u64,
}

impl TransactionTracker {
    pub fn new(retention_period: Duration) -> Self {
        Self::with_clock(retention_period, Box::new(Instant::now))
    }

    /// A tracker on the clock `now`, for tests.
    pub(crate) fn with_clock(retention_period: Duration, now: Box<dyn Fn() -> Instant + Send + Sync>) -> Self {
        Self {
            retention_period,
            now,
            inner: Mutex::new(Inner {
                states: HashMap::new(),
                expiry: VecDeque::new(),
                #[cfg(test)]
                examined: 0,
            }),
        }
    }

    /// Checks if the transaction is a retransmission.
    /// If it's a new transaction, it is marked as `InProgress`.
    ///
    /// Returns `true` if the transaction is a retransmission, `false` otherwise.
    pub fn is_retransmission(&self, xid: u32, client_addr: &str) -> bool {
        let key = (xid, client_addr.to_string());
        let mut inner = self.inner.lock().expect("unable to unlock transactions mutex");
        let now = (self.now)();
        inner.expire(now, self.retention_period);
        if let hash_map::Entry::Vacant(e) = inner.states.entry(key) {
            e.insert(TransactionState::InProgress);
            false
        } else {
            true
        }
    }

    /// Marks the transaction as processed. Its entry is forgotten
    /// `retention_period` from now. A call that is not in progress (unknown,
    /// or already completed) is left as it is.
    pub fn mark_processed(&self, xid: u32, client_addr: &str) {
        let key = (xid, client_addr.to_string());
        let mut inner = self.inner.lock().expect("unable to unlock transactions mutex");
        let now = (self.now)();
        let Some(state) = inner.states.get_mut(&key) else {
            return;
        };
        if matches!(state, TransactionState::InProgress) {
            *state = TransactionState::Completed(now);
            inner.expiry.push_back((now, key));
        }
    }

    /// How many calls are remembered.
    #[cfg(test)]
    fn len(&self) -> usize {
        self.inner.lock().expect("lock").states.len()
    }
}

impl Inner {
    /// Forgets the calls that completed more than `retention` before `now`.
    fn expire(&mut self, now: Instant, retention: Duration) {
        while let Some((at, _)) = self.expiry.front() {
            #[cfg(test)]
            {
                self.examined += 1;
            }
            if now.saturating_duration_since(*at) <= retention {
                break;
            }
            let (at, key) = self.expiry.pop_front().expect("front exists");
            // Each completion is queued once and the key is only inserted
            // again after this removal, so the state matches; the check
            // keeps a mismatch from dropping a live entry.
            if matches!(self.states.get(&key), Some(TransactionState::Completed(done)) if *done == at) {
                self.states.remove(&key);
            }
        }
    }
}

pub enum TransactionState {
    InProgress,
    Completed(Instant),
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::sync::Arc;

    /// A tracker with `retention` on a clock the test moves, in milliseconds.
    fn tracker(retention: Duration) -> (TransactionTracker, Arc<AtomicU64>) {
        let base = Instant::now();
        let ms = Arc::new(AtomicU64::new(0));
        let clock = Arc::clone(&ms);
        let tracker = TransactionTracker::with_clock(
            retention,
            Box::new(move || base + Duration::from_millis(clock.load(Ordering::SeqCst))),
        );
        (tracker, ms)
    }

    #[test]
    fn a_retransmit_inside_the_window_is_detected() {
        let (t, ms) = tracker(Duration::from_secs(60));
        assert!(!t.is_retransmission(7, "a"));
        // In progress: a retransmit is dropped.
        assert!(t.is_retransmission(7, "a"));
        t.mark_processed(7, "a");
        ms.store(59_000, Ordering::SeqCst);
        assert!(t.is_retransmission(7, "a"));
        // The same xid from another client is a new call.
        assert!(!t.is_retransmission(7, "b"));
    }

    #[test]
    fn an_expired_entry_is_gone() {
        let (t, ms) = tracker(Duration::from_secs(60));
        assert!(!t.is_retransmission(1, "a"));
        t.mark_processed(1, "a");
        ms.store(60_000, Ordering::SeqCst);
        // Exactly at the edge it is still remembered.
        assert!(t.is_retransmission(1, "a"));
        ms.store(60_001, Ordering::SeqCst);
        assert!(!t.is_retransmission(2, "a"));
        assert_eq!(t.len(), 1, "the expired call is still in the map");
        // The xid is new again.
        assert!(!t.is_retransmission(1, "a"));
    }

    #[test]
    fn a_call_in_progress_never_expires() {
        let (t, ms) = tracker(Duration::from_secs(1));
        assert!(!t.is_retransmission(1, "a"));
        ms.store(3_600_000, Ordering::SeqCst);
        assert!(!t.is_retransmission(2, "a"));
        assert!(t.is_retransmission(1, "a"));
        // Completing it starts its retention then.
        t.mark_processed(1, "a");
        ms.store(3_600_500, Ordering::SeqCst);
        assert!(t.is_retransmission(1, "a"));
        ms.store(3_601_001, Ordering::SeqCst);
        assert!(!t.is_retransmission(1, "a"));
    }

    #[test]
    fn a_second_mark_does_not_queue_the_call_again() {
        let (t, ms) = tracker(Duration::from_secs(1));
        assert!(!t.is_retransmission(1, "a"));
        t.mark_processed(1, "a");
        ms.store(500, Ordering::SeqCst);
        t.mark_processed(1, "a");
        assert_eq!(t.inner.lock().unwrap().expiry.len(), 1);
        ms.store(1_001, Ordering::SeqCst);
        assert!(!t.is_retransmission(1, "a"));
    }

    /// 100k calls all inside the window: upstream walked every remembered
    /// call on every call (5e9 steps here); this looks at the queue's front
    /// once per call plus once per expired call.
    #[test]
    fn the_cost_stays_flat_at_100k_requests() {
        let (t, ms) = tracker(Duration::from_secs(60));
        const N: u32 = 100_000;
        for xid in 0..N {
            // 0.1 ms apart: all 100k fall inside one 60 s window.
            ms.store(u64::from(xid) / 10, Ordering::SeqCst);
            assert!(!t.is_retransmission(xid, "client"));
            t.mark_processed(xid, "client");
        }
        assert_eq!(t.len(), N as usize);
        let examined = t.inner.lock().unwrap().examined;
        assert!(examined <= u64::from(N), "examined {examined} queue entries for {N} calls");

        // Then 100k more 1 ms apart: the window slides, old calls go, and
        // the work is still one look per call plus one per expired call.
        let before = t.inner.lock().unwrap().examined;
        for i in 0..N {
            ms.store(10_000 + u64::from(i), Ordering::SeqCst);
            let xid = N + i;
            assert!(!t.is_retransmission(xid, "client"));
            t.mark_processed(xid, "client");
        }
        let inner = t.inner.lock().unwrap();
        let expired = 2 * u64::from(N) - inner.states.len() as u64;
        let work = inner.examined - before;
        assert!(work <= u64::from(N) + expired, "work {work} for {N} calls and {expired} expiries");
        // Only the last 60 s of calls are left.
        assert!(inner.states.len() <= 60_002, "{} remembered", inner.states.len());
        assert_eq!(inner.states.len(), inner.expiry.len());
    }
}
