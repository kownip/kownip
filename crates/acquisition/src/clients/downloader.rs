//! What a built-in client's downloader runs on beyond its connection: fast
//! start, download ahead and the pause, and their checks.
//!
//! Each built-in client is a downloader of its own and keeps these in its body
//! ([`ClientSettings`](super::model::ClientSettings)), by mode: an on-demand
//! Usenet client has fast start, download ahead, PAR2 repair and the unhealthy
//! action; a client in download mode has the speed limit and the pause.
//! Applying the speed limit and the pause to the running engine is not done
//! here: the caller reads them and tells the engine.

use std::time::{Duration as StdDuration, SystemTime};

use serde::{Deserialize, Serialize};

use moss_download::fast_start;
use moss_platform::api::{self, ErrorCode, Expected, Got, Invalid};
use moss_platform::timestamp::{Duration, Timestamp, MINUTE};

/// The smallest speed limit, in bytes per second (100 KiB/s).
pub const MIN_SPEED_LIMIT: u64 = 102_400;
/// The longest a pause for a duration may last, in minutes (a day).
pub const MAX_PAUSE_MINUTES: i64 = 1440;

/// The fast start store: what is kept on disk for a start sequence.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct FastStartSettings {
    /// Store reads and writes; off leaves the store as it is.
    pub fast_start: bool,
    /// Store budget in bytes.
    pub fast_start_bytes: u64,
    /// Bytes kept from the start of each file.
    pub fast_start_head_bytes: u64,
    /// Bytes kept from the end of each file.
    pub fast_start_tail_bytes: u64,
    /// Entries not used for this many days are dropped; 0 is off.
    pub fast_start_max_age_days: u32,
}

/// Download ahead: what is warmed before a viewer presses play.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct PrefetchSettings {
    /// Continue Watching items.
    pub prefetch_continue: bool,
    /// The next episode of shows in Continue Watching.
    pub prefetch_next_episode: bool,
    /// Hover on desktop.
    pub prefetch_hover: bool,
    /// Opening a title page.
    pub prefetch_title_open: bool,
    /// Connections download ahead may use, inside a server's own (a server
    /// with fewer connections gets fewer).
    pub prefetch_connections: u32,
    /// Hover wait before download ahead, in ms.
    pub prefetch_hover_dwell_ms: u32,
    /// Warm requests per user per minute.
    pub prefetch_per_minute: u32,
}

impl Default for FastStartSettings {
    fn default() -> FastStartSettings {
        let d = fast_start::Settings::default();
        FastStartSettings {
            fast_start: d.fast_start,
            fast_start_bytes: d.fast_start_bytes,
            fast_start_head_bytes: d.fast_start_head_bytes,
            fast_start_tail_bytes: d.fast_start_tail_bytes,
            fast_start_max_age_days: d.fast_start_max_age_days,
        }
    }
}

impl Default for PrefetchSettings {
    fn default() -> PrefetchSettings {
        let d = fast_start::Settings::default();
        PrefetchSettings {
            prefetch_continue: d.prefetch_continue,
            prefetch_next_episode: d.prefetch_next_episode,
            prefetch_hover: d.prefetch_hover,
            prefetch_title_open: d.prefetch_title_open,
            prefetch_connections: d.prefetch_connections,
            prefetch_hover_dwell_ms: d.prefetch_hover_dwell_ms,
            prefetch_per_minute: d.prefetch_per_minute,
        }
    }
}

/// What an on-demand downloader's fast start store and download ahead run on.
/// Download ahead never uses more connections than the primary accounts
/// (`connections`, summed) can spare.
pub fn engine_settings(
    f: &FastStartSettings,
    p: &PrefetchSettings,
    connections: u32,
) -> fast_start::Settings {
    fast_start::Settings {
        fast_start: f.fast_start,
        fast_start_bytes: f.fast_start_bytes,
        fast_start_head_bytes: f.fast_start_head_bytes,
        fast_start_tail_bytes: f.fast_start_tail_bytes,
        fast_start_max_age_days: f.fast_start_max_age_days,
        prefetch_continue: p.prefetch_continue,
        prefetch_next_episode: p.prefetch_next_episode,
        prefetch_hover: p.prefetch_hover,
        prefetch_title_open: p.prefetch_title_open,
        prefetch_connections: p
            .prefetch_connections
            .min(fast_start::max_prefetch_connections(connections)),
        prefetch_hover_dwell_ms: p.prefetch_hover_dwell_ms,
        prefetch_per_minute: p.prefetch_per_minute,
    }
}

/// The fast start settings of a client create or replace, as sent. A field
/// left out takes its default.
#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FastStartInput {
    #[serde(default)]
    fast_start: Option<bool>,
    #[serde(default)]
    fast_start_bytes: Option<i64>,
    #[serde(default)]
    fast_start_head_bytes: Option<i64>,
    #[serde(default)]
    fast_start_tail_bytes: Option<i64>,
    #[serde(default)]
    fast_start_max_age_days: Option<i64>,
}

/// The download ahead settings of a client create or replace, as sent. A
/// field left out takes its default.
#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PrefetchInput {
    #[serde(default)]
    prefetch_continue: Option<bool>,
    #[serde(default)]
    prefetch_next_episode: Option<bool>,
    #[serde(default)]
    prefetch_hover: Option<bool>,
    #[serde(default)]
    prefetch_title_open: Option<bool>,
    #[serde(default)]
    prefetch_connections: Option<i64>,
    #[serde(default)]
    prefetch_hover_dwell_ms: Option<i64>,
    #[serde(default)]
    prefetch_per_minute: Option<i64>,
}

/// `value` when it runs from `min` to `max`; `default` when not sent.
fn ranged(
    field: &'static str,
    value: Option<i64>,
    default: u64,
    min: u64,
    max: u64,
    message: impl FnOnce() -> String,
) -> Result<u64, api::Error> {
    let Some(v) = value else {
        return Ok(default);
    };
    u64::try_from(v)
        .ok()
        .filter(|v| (min..=max).contains(v))
        .ok_or_else(|| {
            Invalid::new(field, Expected::Integer, Got::OutOfRange)
                .range(min, max)
                .error(crate::codes::INVALID_DOWNLOAD_CLIENT, message())
        })
}

/// One of `all` by its key; `default` when not sent.
pub fn choice<T: Copy, const N: usize>(
    field: &'static str,
    value: Option<&str>,
    default: T,
    all: [T; N],
    key: fn(T) -> &'static str,
) -> Result<T, api::Error> {
    let Some(value) = value else {
        return Ok(default);
    };
    all.into_iter()
        .find(|v| key(*v) == value.trim())
        .ok_or_else(|| {
            let keys = all.map(key);
            Invalid::new(field, Expected::OneOf, Got::Unknown)
                .allowed(keys)
                .error(
                    crate::codes::INVALID_DOWNLOAD_CLIENT,
                    format!("{field} must be one of {}", keys.join(", ")),
                )
        })
}

/// A speed limit as sent: `None` is no limit.
pub fn check_speed_limit(value: Option<i64>) -> Result<Option<u64>, api::Error> {
    let Some(v) = value else {
        return Ok(None);
    };
    u64::try_from(v)
        .ok()
        .filter(|v| *v >= MIN_SPEED_LIMIT)
        .map(Some)
        .ok_or_else(|| {
            Invalid::new(
                "speed_limit_bytes_per_second",
                Expected::Integer,
                Got::OutOfRange,
            )
            .min(MIN_SPEED_LIMIT)
            .error(
                crate::codes::INVALID_DOWNLOAD_CLIENT,
                format!(
                    "speed_limit_bytes_per_second is at least {MIN_SPEED_LIMIT}; leave it out for no limit"
                ),
            )
        })
}

impl FastStartInput {
    /// The checked settings. `ceiling` is the largest fast start budget the
    /// data volume allows ([`fast_start::ceiling`]; `None` when unknown),
    /// asked only when a budget is sent.
    pub fn check(
        &self,
        ceiling: impl FnOnce() -> Option<u64>,
    ) -> Result<FastStartSettings, api::Error> {
        use fast_start::{GB, MIB};
        let d = FastStartSettings::default();
        let f = self;
        let max_bytes = match f.fast_start_bytes {
            Some(_) => ceiling().unwrap_or(u64::MAX),
            None => u64::MAX,
        };
        let fast_start_bytes = ranged(
            "fast_start_bytes",
            f.fast_start_bytes,
            d.fast_start_bytes,
            fast_start::MIN_BYTES,
            max_bytes,
            || {
                if max_bytes < fast_start::MIN_BYTES {
                    format!(
                        "fast_start_bytes cannot be set: the data volume has less than {} GB free",
                        (fast_start::MIN_BYTES + fast_start::KEEP_FREE_BYTES) / GB
                    )
                } else {
                    format!(
                        "fast_start_bytes runs from {} GB to {max_bytes} bytes (the free space of the data volume plus what the store holds, less {} GB)",
                        fast_start::MIN_BYTES / GB,
                        fast_start::KEEP_FREE_BYTES / GB
                    )
                }
            },
        )?;
        let fast_start_head_bytes = ranged(
            "fast_start_head_bytes",
            f.fast_start_head_bytes,
            d.fast_start_head_bytes,
            fast_start::MIN_HEAD_BYTES,
            fast_start::MAX_HEAD_BYTES,
            || {
                format!(
                    "fast_start_head_bytes runs from {} MiB to {} MiB",
                    fast_start::MIN_HEAD_BYTES / MIB,
                    fast_start::MAX_HEAD_BYTES / MIB
                )
            },
        )?;
        let fast_start_tail_bytes = ranged(
            "fast_start_tail_bytes",
            f.fast_start_tail_bytes,
            d.fast_start_tail_bytes,
            0,
            fast_start::MAX_TAIL_BYTES,
            || {
                format!(
                    "fast_start_tail_bytes runs from 0 to {} MiB",
                    fast_start::MAX_TAIL_BYTES / MIB
                )
            },
        )?;
        let fast_start_max_age_days = ranged(
            "fast_start_max_age_days",
            f.fast_start_max_age_days,
            d.fast_start_max_age_days.into(),
            0,
            fast_start::MAX_AGE_DAYS.into(),
            || {
                format!(
                    "fast_start_max_age_days runs from 0 (off) to {}",
                    fast_start::MAX_AGE_DAYS
                )
            },
        )? as u32;
        Ok(FastStartSettings {
            fast_start: f.fast_start.unwrap_or(d.fast_start),
            fast_start_bytes,
            fast_start_head_bytes,
            fast_start_tail_bytes,
            fast_start_max_age_days,
        })
    }
}

impl PrefetchInput {
    /// The checked settings.
    pub fn check(&self) -> Result<PrefetchSettings, api::Error> {
        let d = PrefetchSettings::default();
        let p = self;
        let prefetch_connections = ranged(
            "prefetch_connections",
            p.prefetch_connections,
            d.prefetch_connections.into(),
            1,
            fast_start::MAX_PREFETCH_CONNECTIONS.into(),
            || {
                format!(
                    "prefetch_connections runs from 1 to {}",
                    fast_start::MAX_PREFETCH_CONNECTIONS
                )
            },
        )? as u32;
        let prefetch_hover_dwell_ms = ranged(
            "prefetch_hover_dwell_ms",
            p.prefetch_hover_dwell_ms,
            d.prefetch_hover_dwell_ms.into(),
            0,
            fast_start::MAX_HOVER_DWELL_MS.into(),
            || {
                format!(
                    "prefetch_hover_dwell_ms runs from 0 to {}",
                    fast_start::MAX_HOVER_DWELL_MS
                )
            },
        )? as u32;
        let prefetch_per_minute = ranged(
            "prefetch_per_minute",
            p.prefetch_per_minute,
            d.prefetch_per_minute.into(),
            1,
            fast_start::MAX_PER_MINUTE.into(),
            || {
                format!(
                    "prefetch_per_minute runs from 1 to {}",
                    fast_start::MAX_PER_MINUTE
                )
            },
        )? as u32;
        Ok(PrefetchSettings {
            prefetch_continue: p.prefetch_continue.unwrap_or(d.prefetch_continue),
            prefetch_next_episode: p.prefetch_next_episode.unwrap_or(d.prefetch_next_episode),
            prefetch_hover: p.prefetch_hover.unwrap_or(d.prefetch_hover),
            prefetch_title_open: p.prefetch_title_open.unwrap_or(d.prefetch_title_open),
            prefetch_connections,
            prefetch_hover_dwell_ms,
            prefetch_per_minute,
        })
    }
}

/// Whether a built-in client in download mode is paused, and until when.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Pause {
    /// Running.
    #[default]
    Running,
    /// Paused until someone resumes it.
    Held,
    /// Paused until the time, then running again.
    Until(Timestamp),
}

impl Pause {
    /// Whether it is paused.
    pub fn paused(self) -> bool {
        self != Pause::Running
    }

    /// When it resumes by itself; `None` when running or held.
    pub fn resume_at(self) -> Option<Timestamp> {
        match self {
            Pause::Until(at) => Some(at),
            _ => None,
        }
    }

    /// A pause that has run out reads as running.
    pub fn at(self, now: Timestamp) -> Pause {
        match self {
            Pause::Until(at) if at <= now => Pause::Running,
            other => other,
        }
    }

    /// What the engine is told: `None` runs. A timed pause is told as it
    /// stands; the engine ends it by itself at its time.
    pub fn engine(self) -> Option<moss_download::engine_usenet::Pause> {
        use moss_download::engine_usenet::Pause as Engine;
        match self {
            Pause::Running => None,
            Pause::Held => Some(Engine::Indefinite),
            Pause::Until(at) => Some(Engine::Until(
                SystemTime::UNIX_EPOCH + StdDuration::from_millis(at.0.max(0) as u64),
            )),
        }
    }

    /// A pause of `minutes` from `now`; `None` holds until resumed.
    pub fn for_minutes(minutes: Option<u32>, now: Timestamp) -> Pause {
        match minutes {
            None => Pause::Held,
            Some(m) => Pause::Until(now.add(Duration(MINUTE.0 * i64::from(m)))),
        }
    }
}

/// The body of a pause request: how long, in minutes (1 to 1440), `None` for
/// until resumed.
#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PauseInput {
    #[serde(default)]
    minutes: Option<i64>,
}

impl PauseInput {
    /// The checked number of minutes.
    pub fn check(&self) -> Result<Option<u32>, api::Error> {
        let Some(m) = self.minutes else {
            return Ok(None);
        };
        if (1..=MAX_PAUSE_MINUTES).contains(&m) {
            return Ok(Some(m as u32));
        }
        const CODE: ErrorCode = crate::codes::INVALID_DOWNLOAD_CLIENT;
        Err(Invalid::new("minutes", Expected::Integer, Got::OutOfRange)
            .range(1, MAX_PAUSE_MINUTES as u64)
            .error(
                CODE,
                "minutes runs from 1 to 1440; leave it out to pause until resumed",
            ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_defaults_are_what_the_engine_ran_on_before() {
        assert_eq!(
            engine_settings(
                &FastStartSettings::default(),
                &PrefetchSettings::default(),
                8
            ),
            fast_start::Settings::default()
        );
    }

    #[test]
    fn few_connections_get_fewer_for_download_ahead() {
        let p = PrefetchSettings {
            prefetch_connections: 8,
            ..PrefetchSettings::default()
        };
        let f = FastStartSettings::default();
        assert_eq!(engine_settings(&f, &p, 1).prefetch_connections, 1);
        assert_eq!(engine_settings(&f, &p, 4).prefetch_connections, 3);
        assert_eq!(engine_settings(&f, &p, 100).prefetch_connections, 8);
    }

    #[test]
    fn a_pause_for_minutes_ends_that_many_minutes_later() {
        let now = Timestamp(1_000);
        let p = Pause::for_minutes(Some(2), now);
        assert_eq!(p, Pause::Until(Timestamp(1_000 + 120_000)));
        assert!(p.paused());
        assert_eq!(p.at(Timestamp(1_000 + 119_999)), p);
        assert_eq!(p.at(Timestamp(1_000 + 120_000)), Pause::Running);
        assert_eq!(Pause::for_minutes(None, now), Pause::Held);
        assert_eq!(Pause::Held.at(Timestamp(i64::MAX)), Pause::Held);
        assert_eq!(Pause::Running.resume_at(), None);
    }
}
