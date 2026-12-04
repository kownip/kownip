//! One sliding-window rate limiter for the per-key limits: at most `limit`
//! hits per key in any `window`.

use std::collections::{HashMap, VecDeque};
use std::hash::Hash;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use crate::timestamp::Timestamp;

/// The clock a limiter reads.
pub type Clock = Arc<dyn Fn() -> Timestamp + Send + Sync>;

/// Hits per key in the last `window`. Expired hits and empty keys are
/// dropped on every touch, and the map keeps at most `max_keys` keys.
pub struct SlidingWindow<K> {
    window_ms: i64,
    max_keys: usize,
    clock: Clock,
    hits: Mutex<HashMap<K, VecDeque<Timestamp>>>,
}

impl<K: Hash + Eq + Clone> SlidingWindow<K> {
    /// A limiter over `window` on the system clock.
    pub fn new(window: Duration, max_keys: usize) -> SlidingWindow<K> {
        SlidingWindow::with_clock(window, max_keys, Arc::new(Timestamp::now))
    }

    /// A limiter over `window` that reads `clock`.
    pub fn with_clock(window: Duration, max_keys: usize, clock: Clock) -> SlidingWindow<K> {
        SlidingWindow {
            window_ms: i64::try_from(window.as_millis()).unwrap_or(i64::MAX),
            max_keys,
            clock,
            hits: Mutex::new(HashMap::new()),
        }
    }

    fn lock(&self) -> MutexGuard<'_, HashMap<K, VecDeque<Timestamp>>> {
        self.hits.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// `Ok` when `key` has fewer than `limit` hits in the window; else how
    /// long until the oldest leaves it. Records nothing. A `limit` of 0
    /// refuses every hit.
    pub fn check(&self, key: &K, limit: usize) -> Result<(), Duration> {
        let now = (self.clock)();
        let mut hits = self.lock();
        self.check_locked(&mut hits, key, limit, now)
    }

    /// Records one hit for `key`.
    pub fn record(&self, key: &K) {
        let now = (self.clock)();
        let mut hits = self.lock();
        self.record_locked(&mut hits, key, now);
    }

    /// [`check`](Self::check), then [`record`](Self::record) when it passes,
    /// under one lock.
    pub fn take(&self, key: &K, limit: usize) -> Result<(), Duration> {
        let now = (self.clock)();
        let mut hits = self.lock();
        self.check_locked(&mut hits, key, limit, now)?;
        self.record_locked(&mut hits, key, now);
        Ok(())
    }

    /// Forgets every hit of `key`.
    pub fn clear(&self, key: &K) {
        self.lock().remove(key);
    }

    /// How many keys hold hits now.
    pub fn keys(&self) -> usize {
        self.lock().len()
    }

    fn check_locked(
        &self,
        hits: &mut HashMap<K, VecDeque<Timestamp>>,
        key: &K,
        limit: usize,
        now: Timestamp,
    ) -> Result<(), Duration> {
        let Some(times) = hits.get_mut(key) else {
            return if limit == 0 {
                Err(Duration::from_millis(self.window_ms as u64))
            } else {
                Ok(())
            };
        };
        self.expire(times, now);
        if times.len() < limit {
            if times.is_empty() {
                hits.remove(key);
            }
            return Ok(());
        }
        let wait = times.front().map_or(self.window_ms, |oldest| {
            self.window_ms - now.since_ms(*oldest)
        });
        Err(Duration::from_millis(wait.max(0) as u64))
    }

    fn record_locked(&self, hits: &mut HashMap<K, VecDeque<Timestamp>>, key: &K, now: Timestamp) {
        let times = hits.entry(key.clone()).or_default();
        self.expire(times, now);
        times.push_back(now);
        if hits.len() > self.max_keys {
            self.shrink(hits, now);
        }
    }

    fn expire(&self, times: &mut VecDeque<Timestamp>, now: Timestamp) {
        while times
            .front()
            .is_some_and(|at| now.since_ms(*at) >= self.window_ms)
        {
            times.pop_front();
        }
    }

    fn shrink(&self, hits: &mut HashMap<K, VecDeque<Timestamp>>, now: Timestamp) {
        hits.retain(|_, times| {
            self.expire(times, now);
            !times.is_empty()
        });
        if hits.len() > self.max_keys {
            let mut by_last: Vec<(K, Timestamp)> = hits
                .iter()
                .filter_map(|(key, times)| times.back().map(|at| (key.clone(), *at)))
                .collect();
            by_last.sort_by_key(|(_, at)| *at);
            let excess = hits.len() - self.max_keys;
            for (key, _) in by_last.into_iter().take(excess) {
                hits.remove(&key);
            }
        }
        hits.shrink_to(self.max_keys);
    }
}

/// A wait as a `Retry-After` value: whole seconds, rounded up, at least 1.
pub fn retry_after_secs(wait: Duration) -> i64 {
    let ms = i64::try_from(wait.as_millis()).unwrap_or(i64::MAX);
    ms.saturating_add(999).max(1000) / 1000
}

#[cfg(test)]
mod tests;
