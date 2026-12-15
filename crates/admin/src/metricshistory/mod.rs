//! A day of process samples in memory, served to the admin dashboard: CPU of
//! the moss process tree and of the host, and the media bytes moss sent on
//! `/video/` as a rate. Port of `internal/admin/metricshistory`.
//!
//! A sampler writes one sample every [`INTERVAL`] into a [`Ring`];
//! `GET /api/v1/admin/metrics` reads it. The ring is lost on restart; the
//! per-day peaks and bytes are kept in the database by [`daily`].

pub mod cpu;
pub mod daily;
pub mod http;
pub mod sampler;

pub use cpu::{new_cpu, CpuSource};
pub use daily::Daily;
pub use sampler::Sampler;

use std::sync::Mutex;

use moss_platform::timestamp::{Duration, Timestamp};

/// The sampling period. Samples sit on multiples of it, so a tick number
/// identifies a sample's slot.
pub const INTERVAL: Duration = Duration(10 * moss_platform::timestamp::SECOND.0);
/// How much history the ring holds: the largest window a request may ask for.
pub const RETENTION: Duration = Duration(24 * moss_platform::timestamp::HOUR.0);
/// The number of samples [`RETENTION`] spans.
pub const CAPACITY: usize = (RETENTION.0 / INTERVAL.0) as usize;

/// One reading. Optional values are absent when they are not known.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Sample {
    /// The sample's time.
    pub time: Timestamp,
    /// CPU of the moss process and its live children, in percent of one core,
    /// so it can exceed 100.
    pub process_pct: f64,
    /// Whole-machine CPU in percent, absent when it could not be read.
    pub host_pct: Option<f64>,
    /// The media bytes moss sent on `/video/` per second since the previous
    /// sample.
    pub out_bytes_per_s: f64,
    /// The media bytes moss sent since the previous sample, from the byte
    /// counter; absent when it was not read (an averaged bucket).
    pub bytes: Option<u64>,
    /// Playback viewers, absent until the count is wired in.
    pub streams: Option<i64>,
    /// Running transcodes, absent until the count is wired in.
    pub transcodes: Option<i64>,
}

/// Holds the last [`CAPACITY`] samples. A slot is keyed by its tick, so a tick
/// whose slot was never written, or was overwritten by a newer tick, reads as
/// missing. It is safe for concurrent use.
pub struct Ring {
    slots: Mutex<Vec<Slot>>,
}

#[derive(Clone, Default)]
struct Slot {
    tick: i64,
    sample: Sample,
    ok: bool,
}

impl Default for Ring {
    fn default() -> Self {
        Ring::new()
    }
}

impl Ring {
    /// An empty ring of [`CAPACITY`] slots.
    pub fn new() -> Ring {
        Ring {
            slots: Mutex::new(vec![Slot::default(); CAPACITY]),
        }
    }

    /// The slot `tick` maps to.
    fn index(&self, tick: i64) -> usize {
        let n = CAPACITY as i64;
        (((tick % n) + n) % n) as usize
    }

    /// Stores `sample` in the slot of its time.
    pub fn put(&self, sample: Sample) {
        let tick = tick_of(sample.time);
        let index = self.index(tick);
        let mut slots = self.slots.lock().expect("metricshistory: ring lock");
        slots[index] = Slot {
            tick,
            sample,
            ok: true,
        };
    }

    /// The samples for ticks `first` through `last`, oldest first. A tick with
    /// no sample is `None`.
    pub fn range(&self, first: i64, last: i64) -> Vec<Option<Sample>> {
        let capacity = (last - first + 1).max(0) as usize;
        let slots = self.slots.lock().expect("metricshistory: ring lock");
        let mut out = Vec::with_capacity(capacity);
        let mut tick = first;
        while tick <= last {
            let slot = &slots[self.index(tick)];
            if slot.ok && slot.tick == tick {
                out.push(Some(slot.sample.clone()));
            } else {
                out.push(None);
            }
            tick += 1;
        }
        out
    }

    /// The window that ends at `now`, cut into buckets of `step`. Each bucket
    /// averages the samples in it and is stamped with its last tick. A bucket
    /// with no samples is `None`. `window` and `step` are multiples of
    /// [`INTERVAL`] and `window` is a multiple of `step`; the handler arranges
    /// that.
    pub fn series(&self, now: Timestamp, window: Duration, step: Duration) -> Vec<Option<Sample>> {
        let per_bucket = step.0 / INTERVAL.0;
        let buckets = window.0 / step.0;
        let last = tick_of(now);
        let first = last - buckets * per_bucket + 1;
        let raw = self.range(first, last);
        let mut out = Vec::with_capacity(buckets.max(0) as usize);
        for b in 0..buckets {
            let start = (b * per_bucket) as usize;
            let end = ((b + 1) * per_bucket) as usize;
            let at = tick_time(first + (b + 1) * per_bucket - 1);
            out.push(average(&raw[start..end], at));
        }
        out
    }
}

/// The tick a time falls in: its whole number of intervals since the Unix
/// epoch.
pub fn tick_of(t: Timestamp) -> i64 {
    t.0.div_euclid(INTERVAL.0 / 1_000_000)
}

/// The start of `tick`'s slot.
pub fn tick_time(tick: i64) -> Timestamp {
    Timestamp(tick * (INTERVAL.0 / 1_000_000))
}

/// Folds the present samples of `group` into one stamped `at`. `None` when
/// none is present; an optional value only when some sample has it.
fn average(group: &[Option<Sample>], at: Timestamp) -> Option<Sample> {
    let mut n = 0i64;
    let mut host_n = 0i64;
    let mut stream_n = 0i64;
    let mut transcode_n = 0i64;
    let (mut proc, mut out, mut host, mut streams, mut transcodes) = (0.0, 0.0, 0.0, 0.0, 0.0);
    for sample in group.iter().flatten() {
        n += 1;
        proc += sample.process_pct;
        out += sample.out_bytes_per_s;
        if let Some(value) = sample.host_pct {
            host_n += 1;
            host += value;
        }
        if let Some(value) = sample.streams {
            stream_n += 1;
            streams += value as f64;
        }
        if let Some(value) = sample.transcodes {
            transcode_n += 1;
            transcodes += value as f64;
        }
    }
    if n == 0 {
        return None;
    }
    let mut avg = Sample {
        time: at,
        process_pct: proc / n as f64,
        out_bytes_per_s: out / n as f64,
        ..Sample::default()
    };
    if host_n > 0 {
        avg.host_pct = Some(host / host_n as f64);
    }
    if stream_n > 0 {
        avg.streams = Some((streams / stream_n as f64).round() as i64);
    }
    if transcode_n > 0 {
        avg.transcodes = Some((transcodes / transcode_n as f64).round() as i64);
    }
    Some(avg)
}

#[cfg(test)]
mod tests;
