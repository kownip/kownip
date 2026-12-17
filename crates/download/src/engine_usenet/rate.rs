//! The download rate of a job: how many bytes per second it wrote over the
//! last few seconds. The engine uses it only for the job's time left; it is
//! not in the job's item.
//!
//! The engine records a sample each time it writes bytes; there is no timer.
//! The rate is the bytes between the newest sample and an anchor at or before
//! the start of the window, divided by the time from that anchor to `now`.
//! Because the end of that span is `now` and not the newest sample, a stalled
//! download has a rate that falls to 0.

use std::collections::VecDeque;
use std::time::{Duration, Instant};

/// How far back the rate looks.
pub(super) const WINDOW: Duration = Duration::from_secs(5);

/// The shortest span that gives a rate. A shorter one is mostly noise from
/// the first chunks.
pub(super) const MIN_SPAN: Duration = Duration::from_secs(1);

/// Samples closer together than this are merged into one (the newest
/// count, at the newest time), so a job keeps at most about
/// `WINDOW / RESOLUTION` samples however small its reads are.
pub(super) const RESOLUTION: Duration = Duration::from_millis(100);

/// The recent `(when, bytes done)` samples of one job.
#[derive(Debug, Clone, Default)]
pub(super) struct RateMeter {
    samples: VecDeque<(Instant, u64)>,
}

impl RateMeter {
    /// Records that `done` bytes were written by `at`. A `done` lower than
    /// the last sample means the download started again: the old samples go.
    pub(super) fn record(&mut self, at: Instant, done: u64) {
        if self.samples.back().is_some_and(|&(_, last)| done < last) {
            self.samples.clear();
        }
        // The newest sample moves forward while it is within RESOLUTION of
        // the one before it; the first sample always stays as it is.
        let len = self.samples.len();
        let merge = len >= 2 && at.saturating_duration_since(self.samples[len - 2].0) < RESOLUTION;
        if merge {
            self.samples[len - 1] = (at, done);
        } else {
            self.samples.push_back((at, done));
        }
        self.trim(at);
    }

    /// How many samples are kept.
    #[cfg(test)]
    pub(super) fn len(&self) -> usize {
        self.samples.len()
    }

    /// Forgets every sample.
    pub(super) fn reset(&mut self) {
        self.samples.clear();
    }

    /// Bytes per second over the window that ends at `now`. `None` before
    /// the samples span [`MIN_SPAN`].
    pub(super) fn rate(&self, now: Instant) -> Option<u64> {
        let &(_, last) = self.samples.back()?;
        let (from, base) = self.anchor(now)?;
        let span = now.saturating_duration_since(from);
        if span < MIN_SPAN {
            return None;
        }
        let bytes = u128::from(last.saturating_sub(base));
        u64::try_from(bytes * 1000 / span.as_millis()).ok()
    }

    /// The newest sample at or before the start of the window, else the
    /// oldest sample.
    fn anchor(&self, now: Instant) -> Option<(Instant, u64)> {
        let first = *self.samples.front()?;
        let Some(start) = now.checked_sub(WINDOW) else {
            return Some(first);
        };
        Some(
            self.samples
                .iter()
                .take_while(|(at, _)| *at <= start)
                .last()
                .copied()
                .unwrap_or(first),
        )
    }

    /// Drops the samples older than the window, but keeps the one anchor at
    /// or before its start.
    fn trim(&mut self, now: Instant) {
        let Some(start) = now.checked_sub(WINDOW) else {
            return;
        };
        while self.samples.get(1).is_some_and(|&(at, _)| at <= start) {
            self.samples.pop_front();
        }
    }
}
