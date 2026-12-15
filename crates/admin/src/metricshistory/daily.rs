//! The daily record: per UTC day, the most playback sessions and transcodes
//! open at once, the peak send speed and the media bytes sent, folded from
//! the metrics samples and kept in `playback_daily`.
//!
//! The samples fold into days in memory ([`fold`]); about once a minute the
//! folded days are added to the stored rows ([`Daily::flush`]). Adding uses
//! the same rule in SQL as [`merge`] does in memory, so the stored day is the
//! fold of every sample recorded that day, across restarts.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

use moss_platform::db::{Db, Error};
use moss_platform::timestamp::{Duration, Timestamp, SECOND};

use super::{Sample, INTERVAL};

/// How often the folded days are written.
pub const FLUSH_INTERVAL: Duration = Duration(60 * SECOND.0);

/// One UTC day of the record.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DayRecord {
    /// The UTC day, `YYYY-MM-DD`.
    pub day: String,
    /// The most open playback sessions in one sample.
    pub peak_streams: i64,
    /// The most open transcodes in one sample.
    pub peak_transcodes: i64,
    /// The highest send speed of one sample, in bytes per second.
    pub peak_bytes_per_s: i64,
    /// The media bytes sent.
    pub bytes: i64,
    /// The first sample that saw `peak_streams`.
    pub peak_at: Timestamp,
}

/// The UTC day of `at`, `YYYY-MM-DD`.
pub fn utc_day(at: Timestamp) -> String {
    at.rfc3339()[..10].to_string()
}

/// The bytes a sample stands for: the byte counter's difference when the
/// sampler read it, else the rate times one interval.
///
/// Invariant: the result is ≥ 0.
pub fn sample_bytes(sample: &Sample) -> i64 {
    match sample.bytes {
        Some(bytes) => i64::try_from(bytes).unwrap_or(i64::MAX),
        None => (sample.out_bytes_per_s.max(0.0) * INTERVAL.seconds_f64()).round() as i64,
    }
}

/// The day one sample makes on its own. A sample without stream counts
/// counts as none open.
pub fn from_sample(sample: &Sample) -> DayRecord {
    DayRecord {
        day: utc_day(sample.time),
        peak_streams: sample.streams.unwrap_or(0).max(0),
        peak_transcodes: sample.transcodes.unwrap_or(0).max(0),
        peak_bytes_per_s: sample.out_bytes_per_s.max(0.0).round() as i64,
        bytes: sample_bytes(sample),
        peak_at: sample.time,
    }
}

/// Two records of the same day as one: the larger peaks, the bytes added,
/// and the earliest time the larger stream peak was seen.
///
/// Invariants: commutative and associative (so the order samples and writes
/// arrive in does not matter); each peak is the max and `bytes` the sum of
/// the two; `peak_at` belongs to a record whose `peak_streams` is the result's.
/// [`Daily::flush`]'s SQL applies the same rule.
pub fn merge(a: &DayRecord, b: &DayRecord) -> DayRecord {
    let peak_at = match a.peak_streams.cmp(&b.peak_streams) {
        std::cmp::Ordering::Greater => a.peak_at,
        std::cmp::Ordering::Less => b.peak_at,
        std::cmp::Ordering::Equal => a.peak_at.min(b.peak_at),
    };
    DayRecord {
        day: a.day.clone(),
        peak_streams: a.peak_streams.max(b.peak_streams),
        peak_transcodes: a.peak_transcodes.max(b.peak_transcodes),
        peak_bytes_per_s: a.peak_bytes_per_s.max(b.peak_bytes_per_s),
        bytes: a.bytes.saturating_add(b.bytes),
        peak_at,
    }
}

/// Folds `sample` into the day it belongs to.
///
/// Invariant: after folding samples `s1..sn` of one day in any order, the
/// day is `merge(from_sample(s1), ..., from_sample(sn))`.
pub fn fold(days: &mut BTreeMap<String, DayRecord>, sample: &Sample) {
    let record = from_sample(sample);
    match days.get_mut(&record.day) {
        Some(day) => *day = merge(day, &record),
        None => {
            days.insert(record.day.clone(), record);
        }
    }
}

/// Folds the samples and writes them to `playback_daily`.
pub struct Daily {
    db: Db,
    pending: Mutex<BTreeMap<String, DayRecord>>,
}

impl Daily {
    /// A record over the main database.
    pub fn new(db: Db) -> Daily {
        Daily {
            db,
            pending: Mutex::new(BTreeMap::new()),
        }
    }

    /// Folds one sample in memory; the next flush writes it.
    pub fn record(&self, sample: &Sample) {
        fold(&mut self.lock(), sample);
    }

    /// Adds the folded days to the stored rows. A day whose write fails is
    /// folded back, so the next flush writes it with what came since.
    pub async fn flush(&self) -> Result<(), Error> {
        let days = std::mem::take(&mut *self.lock());
        let mut first_error = None;
        for (day, record) in days {
            if let Err(error) = self.add(&record).await {
                let mut pending = self.lock();
                let merged = match pending.get(&day) {
                    Some(newer) => merge(newer, &record),
                    None => record,
                };
                pending.insert(day, merged);
                first_error.get_or_insert(error);
            }
        }
        match first_error {
            Some(error) => Err(error),
            None => Ok(()),
        }
    }

    /// Flushes every [`FLUSH_INTERVAL`] on `background` until it is
    /// cancelled, then once more.
    pub fn start(
        self: &Arc<Self>,
        background: &moss_platform::background::Background,
    ) -> tokio::task::JoinHandle<()> {
        let this = Arc::clone(self);
        let token = background.token();
        background.spawn("metrics.daily", async move {
            let mut timer = tokio::time::interval(FLUSH_INTERVAL.std());
            timer.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
            timer.tick().await;
            loop {
                tokio::select! {
                    _ = token.cancelled() => break,
                    _ = timer.tick() => {}
                }
                if let Err(error) = this.flush().await {
                    tracing::warn!(%error, "metricshistory: write the daily record");
                }
            }
            if let Err(error) = this.flush().await {
                tracing::warn!(%error, "metricshistory: write the daily record at shutdown");
            }
        })
    }

    async fn add(&self, record: &DayRecord) -> Result<(), Error> {
        self.db
            .query(
                "INSERT INTO playback_daily \
                 (day, peak_streams, peak_transcodes, peak_bytes_per_s, bytes, peak_at) \
                 VALUES (?, ?, ?, ?, ?, ?) \
                 ON CONFLICT (day) DO UPDATE SET \
                 peak_at = CASE WHEN excluded.peak_streams > playback_daily.peak_streams \
                   OR (excluded.peak_streams = playback_daily.peak_streams \
                       AND excluded.peak_at < playback_daily.peak_at) \
                   THEN excluded.peak_at ELSE playback_daily.peak_at END, \
                 peak_streams = CASE WHEN excluded.peak_streams > playback_daily.peak_streams \
                   THEN excluded.peak_streams ELSE playback_daily.peak_streams END, \
                 peak_transcodes = CASE WHEN excluded.peak_transcodes > playback_daily.peak_transcodes \
                   THEN excluded.peak_transcodes ELSE playback_daily.peak_transcodes END, \
                 peak_bytes_per_s = CASE WHEN excluded.peak_bytes_per_s > playback_daily.peak_bytes_per_s \
                   THEN excluded.peak_bytes_per_s ELSE playback_daily.peak_bytes_per_s END, \
                 bytes = playback_daily.bytes + excluded.bytes",
            )
            .bind(record.day.as_str())
            .bind(record.peak_streams)
            .bind(record.peak_transcodes)
            .bind(record.peak_bytes_per_s)
            .bind(record.bytes)
            .bind(record.peak_at.0)
            .execute(&self.db)
            .await?;
        Ok(())
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, BTreeMap<String, DayRecord>> {
        self.pending.lock().unwrap_or_else(|e| e.into_inner())
    }
}

/// The stored days from `first` through `last` (`YYYY-MM-DD`), oldest
/// first.
pub async fn read_days(db: &Db, first: &str, last: &str) -> Result<Vec<DayRecord>, Error> {
    let rows = db
        .query(
            "SELECT day, peak_streams, peak_transcodes, peak_bytes_per_s, bytes, peak_at \
             FROM playback_daily WHERE day >= ? AND day <= ? ORDER BY day",
        )
        .bind(first)
        .bind(last)
        .fetch_all(db)
        .await?;
    rows.iter()
        .map(|row| {
            Ok(DayRecord {
                day: row.get_index(0)?,
                peak_streams: row.get_index(1)?,
                peak_transcodes: row.get_index(2)?,
                peak_bytes_per_s: row.get_index(3)?,
                bytes: row.get_index(4)?,
                peak_at: Timestamp(row.get_index(5)?),
            })
        })
        .collect()
}

#[cfg(test)]
mod tests;
