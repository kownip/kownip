//! What a built-in client's downloader runs on beyond its connection: the speed
//! limit and the pause, and their checks.
//!
//! Each built-in client is a downloader of its own and keeps these in its body
//! ([`ClientSettings`](super::model::ClientSettings)), by mode: an on-demand
//! Usenet client has PAR2 repair and the unhealthy action; a client in download
//! mode has the speed limit and the pause.
//! Applying the speed limit and the pause to the running engine is not done
//! here: the caller reads them and tells the engine.

use std::time::{Duration as StdDuration, SystemTime};

use serde::Deserialize;

use moss_platform::api::{self, ErrorCode, Expected, Got, Invalid};
use moss_platform::timestamp::{Duration, Timestamp, MINUTE};

/// The smallest speed limit, in bytes per second (100 KiB/s).
pub const MIN_SPEED_LIMIT: u64 = 102_400;
/// The longest a pause for a duration may last, in minutes (a day).
pub const MAX_PAUSE_MINUTES: i64 = 1440;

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
