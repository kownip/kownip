//! The settings of the whole built-in downloader, and its pause.
//!
//! The built-in Usenet clients are servers of one downloader. What the
//! downloader does with a release, how it checks and repairs it, and how it
//! streams, is not a server's setting, so it is kept here once, in the single
//! row of `downloader_settings`. A client keeps its connection, its routing
//! and what is its own alone (see [`ClientSettings`](super::model::ClientSettings)).
//!
//! The pause is stored with the settings so it survives a restart. Applying
//! the speed limit and the pause to the running engine is not done here: the
//! caller reads them from the [`Store`] and tells the engine.

use std::time::{Duration as StdDuration, SystemTime};

use serde::{Deserialize, Serialize};

use moss_download::fast_start;
use moss_download::{OnUnhealthy, Repair, Verify};
use moss_platform::api::{self, ErrorCode, Expected, Got, Invalid};
use moss_platform::db::{Db, Row};
use moss_platform::timestamp::{Duration, Timestamp, MINUTE};

use super::store::Error;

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

/// The downloader-wide settings. A value that was never set is the default of
/// its type.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct DownloaderSettings {
    /// The most bytes per second downloads may use; `None` is no limit.
    /// Playback and health checks are never throttled.
    pub speed_limit_bytes_per_second: Option<u64>,
    /// How many articles a grab checks.
    pub verify: Verify,
    /// Whether a failed health check repairs from PAR2 first.
    pub repair: Repair,
    /// What a failed health check does.
    pub on_unhealthy: OnUnhealthy,
    /// Fast start.
    pub fast_start: FastStartSettings,
    /// Download ahead.
    pub prefetch: PrefetchSettings,
}

impl Default for DownloaderSettings {
    fn default() -> DownloaderSettings {
        let d = fast_start::Settings::default();
        DownloaderSettings {
            speed_limit_bytes_per_second: None,
            verify: Verify::default(),
            repair: Repair::default(),
            on_unhealthy: OnUnhealthy::default(),
            fast_start: FastStartSettings {
                fast_start: d.fast_start,
                fast_start_bytes: d.fast_start_bytes,
                fast_start_head_bytes: d.fast_start_head_bytes,
                fast_start_tail_bytes: d.fast_start_tail_bytes,
                fast_start_max_age_days: d.fast_start_max_age_days,
            },
            prefetch: PrefetchSettings {
                prefetch_continue: d.prefetch_continue,
                prefetch_next_episode: d.prefetch_next_episode,
                prefetch_hover: d.prefetch_hover,
                prefetch_title_open: d.prefetch_title_open,
                prefetch_connections: d.prefetch_connections,
                prefetch_hover_dwell_ms: d.prefetch_hover_dwell_ms,
                prefetch_per_minute: d.prefetch_per_minute,
            },
        }
    }
}

impl DownloaderSettings {
    /// What the engine of one server runs on: these settings, the server's
    /// own `idle_connections` (`None`: its default) and `connections` in all.
    /// Download ahead never uses more connections than the server can spare.
    pub fn engine_settings(
        &self,
        connections: u32,
        idle_connections: Option<u32>,
    ) -> fast_start::Settings {
        let f = &self.fast_start;
        let p = &self.prefetch;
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
            idle_connections: idle_connections.unwrap_or(
                fast_start::DEFAULT_IDLE_CONNECTIONS
                    .min(fast_start::max_idle_connections(connections)),
            ),
        }
    }
}

/// The body of a settings replace, as sent. A field left out takes its
/// default.
#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DownloaderSettingsInput {
    #[serde(default)]
    speed_limit_bytes_per_second: Option<i64>,
    #[serde(default)]
    verify: Option<String>,
    #[serde(default)]
    repair: Option<String>,
    #[serde(default)]
    on_unhealthy: Option<String>,
    #[serde(default)]
    fast_start: FastStartInput,
    #[serde(default)]
    prefetch: PrefetchInput,
}

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct FastStartInput {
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

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct PrefetchInput {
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
                .error(crate::codes::INVALID_DOWNLOADER_SETTINGS, message())
        })
}

fn choice<T: Copy, const N: usize>(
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
                    crate::codes::INVALID_DOWNLOADER_SETTINGS,
                    format!("{field} must be one of {}", keys.join(", ")),
                )
        })
}

impl DownloaderSettingsInput {
    /// The checked settings. `ceiling` is the largest fast start budget the
    /// data volume allows ([`fast_start::ceiling`]; `None` when unknown),
    /// asked only when a budget is sent.
    pub fn check(
        &self,
        ceiling: impl FnOnce() -> Option<u64>,
    ) -> Result<DownloaderSettings, api::Error> {
        use fast_start::{GB, MIB};
        let d = DownloaderSettings::default();
        let speed_limit = match self.speed_limit_bytes_per_second {
            None => None,
            Some(v) => Some(
                u64::try_from(v)
                    .ok()
                    .filter(|v| *v >= MIN_SPEED_LIMIT)
                    .ok_or_else(|| {
                        Invalid::new(
                            "speed_limit_bytes_per_second",
                            Expected::Integer,
                            Got::OutOfRange,
                        )
                        .min(MIN_SPEED_LIMIT)
                        .error(
                            crate::codes::INVALID_DOWNLOADER_SETTINGS,
                            format!(
                                "speed_limit_bytes_per_second is at least {MIN_SPEED_LIMIT}; leave it out for no limit"
                            ),
                        )
                    })?,
            ),
        };
        let f = &self.fast_start;
        let max_bytes = match f.fast_start_bytes {
            Some(_) => ceiling().unwrap_or(u64::MAX),
            None => u64::MAX,
        };
        let fast_start_bytes = ranged(
            "fast_start_bytes",
            f.fast_start_bytes,
            d.fast_start.fast_start_bytes,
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
            d.fast_start.fast_start_head_bytes,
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
            d.fast_start.fast_start_tail_bytes,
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
            d.fast_start.fast_start_max_age_days.into(),
            0,
            fast_start::MAX_AGE_DAYS.into(),
            || {
                format!(
                    "fast_start_max_age_days runs from 0 (off) to {}",
                    fast_start::MAX_AGE_DAYS
                )
            },
        )? as u32;
        let p = &self.prefetch;
        let prefetch_connections = ranged(
            "prefetch_connections",
            p.prefetch_connections,
            d.prefetch.prefetch_connections.into(),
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
            d.prefetch.prefetch_hover_dwell_ms.into(),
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
            d.prefetch.prefetch_per_minute.into(),
            1,
            fast_start::MAX_PER_MINUTE.into(),
            || {
                format!(
                    "prefetch_per_minute runs from 1 to {}",
                    fast_start::MAX_PER_MINUTE
                )
            },
        )? as u32;
        Ok(DownloaderSettings {
            speed_limit_bytes_per_second: speed_limit,
            verify: choice(
                "verify",
                self.verify.as_deref(),
                d.verify,
                Verify::ALL,
                Verify::key,
            )?,
            repair: choice(
                "repair",
                self.repair.as_deref(),
                d.repair,
                Repair::ALL,
                Repair::key,
            )?,
            on_unhealthy: choice(
                "on_unhealthy",
                self.on_unhealthy.as_deref(),
                d.on_unhealthy,
                OnUnhealthy::ALL,
                OnUnhealthy::key,
            )?,
            fast_start: FastStartSettings {
                fast_start: f.fast_start.unwrap_or(d.fast_start.fast_start),
                fast_start_bytes,
                fast_start_head_bytes,
                fast_start_tail_bytes,
                fast_start_max_age_days,
            },
            prefetch: PrefetchSettings {
                prefetch_continue: p.prefetch_continue.unwrap_or(d.prefetch.prefetch_continue),
                prefetch_next_episode: p
                    .prefetch_next_episode
                    .unwrap_or(d.prefetch.prefetch_next_episode),
                prefetch_hover: p.prefetch_hover.unwrap_or(d.prefetch.prefetch_hover),
                prefetch_title_open: p
                    .prefetch_title_open
                    .unwrap_or(d.prefetch.prefetch_title_open),
                prefetch_connections,
                prefetch_hover_dwell_ms,
                prefetch_per_minute,
            },
        })
    }
}

/// Whether the downloader is paused, and until when.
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
        const CODE: ErrorCode = crate::codes::INVALID_DOWNLOADER_SETTINGS;
        Err(Invalid::new("minutes", Expected::Integer, Got::OutOfRange)
            .range(1, MAX_PAUSE_MINUTES as u64)
            .error(
                CODE,
                "minutes runs from 1 to 1440; leave it out to pause until resumed",
            ))
    }
}

/// Keeps the downloader settings and the pause.
#[derive(Clone)]
pub struct Store {
    db: Db,
}

fn corrupt(message: impl Into<String>) -> Error {
    Error::Corrupt {
        id: "downloader_settings".into(),
        message: message.into(),
    }
}

fn unsigned<T: TryFrom<i64>>(row: &Row, column: &str) -> Result<T, Error> {
    let v: i64 = row.get(column)?;
    T::try_from(v).map_err(|_| corrupt(format!("{column} is {v}")))
}

fn key_of<T: Copy, const N: usize>(
    row: &Row,
    column: &str,
    all: [T; N],
    key: fn(T) -> &'static str,
) -> Result<T, Error> {
    let stored: String = row.get(column)?;
    all.into_iter()
        .find(|v| key(*v) == stored)
        .ok_or_else(|| corrupt(format!("{column} is {stored:?}")))
}

fn scan(row: &Row) -> Result<(DownloaderSettings, Pause), Error> {
    let limit: Option<i64> = row.get("speed_limit")?;
    let settings = DownloaderSettings {
        speed_limit_bytes_per_second: limit
            .map(|v| u64::try_from(v).map_err(|_| corrupt(format!("speed_limit is {v}"))))
            .transpose()?,
        verify: key_of(row, "verify", Verify::ALL, Verify::key)?,
        repair: key_of(row, "repair", Repair::ALL, Repair::key)?,
        on_unhealthy: key_of(row, "on_unhealthy", OnUnhealthy::ALL, OnUnhealthy::key)?,
        fast_start: FastStartSettings {
            fast_start: row.get("fast_start")?,
            fast_start_bytes: unsigned(row, "fast_start_bytes")?,
            fast_start_head_bytes: unsigned(row, "fast_start_head_bytes")?,
            fast_start_tail_bytes: unsigned(row, "fast_start_tail_bytes")?,
            fast_start_max_age_days: unsigned(row, "fast_start_max_age_days")?,
        },
        prefetch: PrefetchSettings {
            prefetch_continue: row.get("prefetch_continue")?,
            prefetch_next_episode: row.get("prefetch_next_episode")?,
            prefetch_hover: row.get("prefetch_hover")?,
            prefetch_title_open: row.get("prefetch_title_open")?,
            prefetch_connections: unsigned(row, "prefetch_connections")?,
            prefetch_hover_dwell_ms: unsigned(row, "prefetch_hover_dwell_ms")?,
            prefetch_per_minute: unsigned(row, "prefetch_per_minute")?,
        },
    };
    let paused: bool = row.get("paused")?;
    let resume_at: Option<i64> = row.get("resume_at")?;
    let pause = match (paused, resume_at) {
        (false, None) => Pause::Running,
        (true, None) => Pause::Held,
        (true, Some(at)) => Pause::Until(Timestamp(at)),
        (false, Some(_)) => return Err(corrupt("resume_at is set while not paused")),
    };
    Ok((settings, pause))
}

impl Store {
    /// A store over `db`.
    pub fn new(db: Db) -> Store {
        Store { db }
    }

    async fn read(&self) -> Result<(DownloaderSettings, Pause), Error> {
        match self
            .db
            .query("SELECT * FROM downloader_settings WHERE id = 1")
            .fetch_optional(&self.db)
            .await?
        {
            Some(row) => scan(&row),
            None => Ok((DownloaderSettings::default(), Pause::Running)),
        }
    }

    /// The settings.
    pub async fn get(&self) -> Result<DownloaderSettings, Error> {
        Ok(self.read().await?.0)
    }

    /// The pause as it stands at `now`.
    pub async fn pause(&self, now: Timestamp) -> Result<Pause, Error> {
        Ok(self.read().await?.1.at(now))
    }

    /// What the running downloader is held to at `now`: the speed limit and the
    /// pause. A timed pause that has run out is cleared in the store here, so
    /// the stored row stops saying paused once somebody looks (a start, a
    /// sync). Everything else that reads a pause goes by [`Pause::at`], which
    /// needs no clearing. Only a row whose end has come is cleared, so a pause
    /// set between the read and the clear stays.
    pub async fn controls(&self, now: Timestamp) -> Result<(Option<u64>, Pause), Error> {
        let (settings, stored) = self.read().await?;
        let pause = stored.at(now);
        if pause != stored {
            self.db
                .query(
                    "UPDATE downloader_settings SET paused = ?, resume_at = NULL \
                     WHERE id = 1 AND resume_at <= ?",
                )
                .bind(false)
                .bind(now.0)
                .execute(&self.db)
                .await?;
        }
        Ok((settings.speed_limit_bytes_per_second, pause))
    }

    /// Replaces the settings; the pause stays.
    pub async fn put(&self, s: &DownloaderSettings) -> Result<(), Error> {
        let (f, p) = (&s.fast_start, &s.prefetch);
        self.db
            .query(
                "INSERT INTO downloader_settings (id, speed_limit, verify, repair, on_unhealthy, \
                 fast_start, fast_start_bytes, fast_start_head_bytes, fast_start_tail_bytes, \
                 fast_start_max_age_days, prefetch_continue, prefetch_next_episode, prefetch_hover, \
                 prefetch_title_open, prefetch_connections, prefetch_hover_dwell_ms, \
                 prefetch_per_minute) VALUES (1, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?) \
                 ON CONFLICT (id) DO UPDATE SET speed_limit = excluded.speed_limit, \
                 verify = excluded.verify, repair = excluded.repair, \
                 on_unhealthy = excluded.on_unhealthy, fast_start = excluded.fast_start, \
                 fast_start_bytes = excluded.fast_start_bytes, \
                 fast_start_head_bytes = excluded.fast_start_head_bytes, \
                 fast_start_tail_bytes = excluded.fast_start_tail_bytes, \
                 fast_start_max_age_days = excluded.fast_start_max_age_days, \
                 prefetch_continue = excluded.prefetch_continue, \
                 prefetch_next_episode = excluded.prefetch_next_episode, \
                 prefetch_hover = excluded.prefetch_hover, \
                 prefetch_title_open = excluded.prefetch_title_open, \
                 prefetch_connections = excluded.prefetch_connections, \
                 prefetch_hover_dwell_ms = excluded.prefetch_hover_dwell_ms, \
                 prefetch_per_minute = excluded.prefetch_per_minute",
            )
            .bind(s.speed_limit_bytes_per_second.map(|v| v as i64))
            .bind(s.verify.key())
            .bind(s.repair.key())
            .bind(s.on_unhealthy.key())
            .bind(f.fast_start)
            .bind(f.fast_start_bytes as i64)
            .bind(f.fast_start_head_bytes as i64)
            .bind(f.fast_start_tail_bytes as i64)
            .bind(i64::from(f.fast_start_max_age_days))
            .bind(p.prefetch_continue)
            .bind(p.prefetch_next_episode)
            .bind(p.prefetch_hover)
            .bind(p.prefetch_title_open)
            .bind(i64::from(p.prefetch_connections))
            .bind(i64::from(p.prefetch_hover_dwell_ms))
            .bind(i64::from(p.prefetch_per_minute))
            .execute(&self.db)
            .await?;
        Ok(())
    }

    /// Stores the pause; the settings stay.
    pub async fn set_pause(&self, pause: Pause) -> Result<(), Error> {
        self.db
            .query(
                "INSERT INTO downloader_settings (id, paused, resume_at) VALUES (1, ?, ?) \
                 ON CONFLICT (id) DO UPDATE SET paused = excluded.paused, \
                 resume_at = excluded.resume_at",
            )
            .bind(pause.paused())
            .bind(pause.resume_at().map(|at| at.0))
            .execute(&self.db)
            .await?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_defaults_are_what_the_engine_ran_on_before() {
        assert_eq!(
            DownloaderSettings::default().engine_settings(8, None),
            fast_start::Settings::default()
        );
    }

    #[test]
    fn a_small_server_gets_fewer_connections_for_download_ahead_and_idle() {
        let mut d = DownloaderSettings::default();
        d.prefetch.prefetch_connections = 8;
        let one = d.engine_settings(1, None);
        assert_eq!(one.prefetch_connections, 1);
        assert_eq!(one.idle_connections, 1);
        let four = d.engine_settings(4, Some(0));
        assert_eq!(four.prefetch_connections, 3);
        assert_eq!(four.idle_connections, 0);
        assert_eq!(d.engine_settings(100, Some(5)).prefetch_connections, 8);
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
