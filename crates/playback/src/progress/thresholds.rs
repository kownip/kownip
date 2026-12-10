//! The resume and watched percentages of a title, read on every request so a
//! settings change applies at once. Port of
//! `internal/playback/progress/thresholds.go`.

use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::Arc;

/// The watched threshold moss has always used: a heartbeat at 90% of the
/// duration marks the item watched.
pub const DEFAULT_RESUME_MAX_PERCENT: i64 = 90;

/// The resume and watched percentages of a title. Below `min` percent a title
/// does not resume; at or above `max` percent it counts as watched.
#[derive(Debug)]
pub struct Thresholds {
    min: AtomicI64,
    max: AtomicI64,
}

impl Thresholds {
    /// Returns thresholds at `min_percent` and `max_percent`.
    pub fn new(min_percent: i64, max_percent: i64) -> Arc<Thresholds> {
        let thresholds = Arc::new(Thresholds {
            min: AtomicI64::new(0),
            max: AtomicI64::new(0),
        });
        thresholds.set_min(min_percent);
        thresholds.set_max(max_percent);
        thresholds
    }

    /// The resume minimum in percent of the duration.
    pub fn min(&self) -> i64 {
        self.min.load(Ordering::Relaxed)
    }

    /// The watched threshold in percent of the duration.
    pub fn max(&self) -> i64 {
        self.max.load(Ordering::Relaxed)
    }

    /// Sets the resume minimum.
    pub fn set_min(&self, percent: i64) {
        self.min.store(percent, Ordering::Relaxed);
    }

    /// Sets the watched threshold.
    pub fn set_max(&self, percent: i64) {
        self.max.store(percent, Ordering::Relaxed);
    }

    /// Whether a saved position of `position` ms in an item of `duration` ms is
    /// far enough in to resume from.
    pub fn resumable(&self, position: i64, duration: i64) -> bool {
        position * 100 >= duration * self.min()
    }

    /// Whether a position of `position` ms in an item of `duration` ms counts as
    /// watched.
    pub fn watched(&self, position: i64, duration: i64) -> bool {
        position * 100 >= duration * self.max()
    }
}

/// Returns `thresholds`, or the built-in thresholds when it is `None`.
pub fn or_default(thresholds: Option<&Arc<Thresholds>>) -> Arc<Thresholds> {
    match thresholds {
        Some(thresholds) => Arc::clone(thresholds),
        None => Thresholds::new(0, DEFAULT_RESUME_MAX_PERCENT),
    }
}

#[cfg(test)]
#[path = "thresholds_tests.rs"]
mod thresholds_tests;
