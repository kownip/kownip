//! Which files detection reads (`segment_scope`) and the daily read budget
//! (`segment_reads`).
//!
//! - A library is `all` (the default: no row), `new` (only files added at or
//!   after the moment it was set to `new`) or `off`.
//! - A series may be `include` (read even when its library is off or new) or
//!   `exclude` (never read). No row: the library decides.
//! - Scope picks the episodes that need segments. Their whole season is read,
//!   because detection compares an episode with the rest of its season.
//! - A library may set a daily budget in bytes. Every read adds its estimated
//!   bytes ([`read_bytes`]) to the day's total; scheduled reads of older files
//!   wait for the next day once the total reaches the budget. New files and
//!   "detect now" are never held back.

use std::collections::HashMap;

use moss_platform::db::{Db, Error};
use moss_platform::timestamp::Timestamp;

type Result<T> = std::result::Result<T, Error>;

/// What a library reads.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LibraryMode {
    Off,
    New,
    All,
}

impl LibraryMode {
    pub fn as_str(self) -> &'static str {
        match self {
            LibraryMode::Off => "off",
            LibraryMode::New => "new",
            LibraryMode::All => "all",
        }
    }

    pub fn parse(s: &str) -> Option<LibraryMode> {
        [LibraryMode::Off, LibraryMode::New, LibraryMode::All]
            .into_iter()
            .find(|m| m.as_str() == s)
    }
}

/// A library's scope row.
#[derive(Clone, Debug, PartialEq)]
pub struct LibraryScope {
    pub mode: LibraryMode,
    /// For [`LibraryMode::New`]: files added at or after this are read.
    pub since: Option<i64>,
    /// The daily read budget in bytes; `None` = no limit.
    pub budget_bytes: Option<i64>,
}

impl Default for LibraryScope {
    fn default() -> Self {
        LibraryScope {
            mode: LibraryMode::All,
            since: None,
            budget_bytes: None,
        }
    }
}

/// Every scope row.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Scope {
    pub libraries: HashMap<String, LibraryScope>,
    /// Series id to include (`true`) or exclude (`false`).
    pub series: HashMap<String, bool>,
}

impl Scope {
    /// The scope of a library (the default when it has no row).
    pub fn library(&self, library_id: &str) -> LibraryScope {
        self.libraries.get(library_id).cloned().unwrap_or_default()
    }

    /// Whether an episode file needs segments.
    pub fn wants(&self, library_id: &str, series_id: &str, added_at: i64) -> bool {
        if let Some(include) = self.series.get(series_id) {
            return *include;
        }
        let lib = self.library(library_id);
        match lib.mode {
            LibraryMode::Off => false,
            LibraryMode::All => true,
            LibraryMode::New => added_at >= lib.since.unwrap_or(0),
        }
    }

    /// Whether any file of the library could be wanted (the library is not
    /// off, or one of its series is included). `series_of` tells whether a
    /// series id belongs to the library.
    pub fn may_want(&self, library_id: &str, series_of: impl Fn(&str) -> bool) -> bool {
        self.library(library_id).mode != LibraryMode::Off
            || self.series.iter().any(|(id, inc)| *inc && series_of(id))
    }
}

/// Reads every scope row.
pub async fn load(db: &Db) -> Result<Scope> {
    let rows = db
        .query("SELECT owner_kind, owner_id, mode, since, budget_bytes FROM segment_scope")
        .fetch_all(db)
        .await?;
    let mut out = Scope::default();
    for r in &rows {
        let kind: String = r.get("owner_kind")?;
        let id: String = r.get("owner_id")?;
        let mode: String = r.get("mode")?;
        match kind.as_str() {
            "library" => {
                out.libraries.insert(
                    id,
                    LibraryScope {
                        mode: LibraryMode::parse(&mode).unwrap_or(LibraryMode::All),
                        since: r.get("since")?,
                        budget_bytes: r.get("budget_bytes")?,
                    },
                );
            }
            "series" => {
                out.series.insert(id, mode == "include");
            }
            _ => {}
        }
    }
    Ok(out)
}

/// Sets a library's mode and budget. Switching to [`LibraryMode::New`] sets
/// `since` to now; staying in `new` keeps it.
pub async fn set_library(
    db: &Db,
    library_id: &str,
    mode: LibraryMode,
    budget_bytes: Option<i64>,
) -> Result<LibraryScope> {
    let now = Timestamp::now().0;
    let old = load(db).await?.libraries.get(library_id).cloned();
    let since = match (mode, old) {
        (LibraryMode::New, Some(o)) if o.mode == LibraryMode::New => o.since.or(Some(now)),
        (LibraryMode::New, _) => Some(now),
        _ => None,
    };
    db.query(
        "INSERT INTO segment_scope (owner_kind, owner_id, mode, since, budget_bytes, updated_at) \
         VALUES ('library', ?, ?, ?, ?, ?) ON CONFLICT (owner_kind, owner_id) DO UPDATE SET \
         mode = excluded.mode, since = excluded.since, budget_bytes = excluded.budget_bytes, \
         updated_at = excluded.updated_at",
    )
    .bind(library_id)
    .bind(mode.as_str())
    .bind(since)
    .bind(budget_bytes)
    .bind(now)
    .execute(db)
    .await?;
    Ok(LibraryScope {
        mode,
        since,
        budget_bytes,
    })
}

/// Sets a series to include (`Some(true)`), exclude (`Some(false)`) or back
/// to its library's rule (`None`).
pub async fn set_series(db: &Db, series_id: &str, include: Option<bool>) -> Result<()> {
    match include {
        None => {
            db.query("DELETE FROM segment_scope WHERE owner_kind = 'series' AND owner_id = ?")
                .bind(series_id)
                .execute(db)
                .await?;
        }
        Some(inc) => {
            db.query(
                "INSERT INTO segment_scope (owner_kind, owner_id, mode, since, budget_bytes, updated_at) \
                 VALUES ('series', ?, ?, NULL, NULL, ?) ON CONFLICT (owner_kind, owner_id) DO UPDATE SET \
                 mode = excluded.mode, updated_at = excluded.updated_at",
            )
            .bind(series_id)
            .bind(if inc { "include" } else { "exclude" })
            .bind(Timestamp::now().0)
            .execute(db)
            .await?;
        }
    }
    Ok(())
}

/// The bytes a read of a file takes: the share of the file the read windows
/// cover (`window_ms` of `duration_ms`), at least 1 MB.
pub fn read_bytes(size: i64, duration_ms: i64, window_ms: i64) -> i64 {
    if duration_ms <= 0 {
        return size;
    }
    let share = (window_ms.min(duration_ms) as f64) / (duration_ms as f64);
    ((size as f64 * share) as i64)
        .max(1 << 20)
        .min(size.max(1 << 20))
}

/// The bytes read for a library on `day` (`YYYY-MM-DD`).
pub async fn bytes_read(db: &Db, library_id: &str, day: &str) -> Result<i64> {
    let row = db
        .query("SELECT bytes FROM segment_reads WHERE library_id = ? AND day = ?")
        .bind(library_id)
        .bind(day)
        .fetch_optional(db)
        .await?;
    Ok(match row {
        Some(r) => r.get("bytes")?,
        None => 0,
    })
}

/// Adds `bytes` to a library's total for `day`, and drops totals older than
/// a week.
pub async fn add_bytes_read(db: &Db, library_id: &str, day: &str, bytes: i64) -> Result<()> {
    db.query(
        "INSERT INTO segment_reads (library_id, day, bytes) VALUES (?, ?, ?) \
         ON CONFLICT (library_id, day) DO UPDATE SET bytes = segment_reads.bytes + excluded.bytes",
    )
    .bind(library_id)
    .bind(day)
    .bind(bytes)
    .execute(db)
    .await?;
    db.query("DELETE FROM segment_reads WHERE library_id = ? AND day < ?")
        .bind(library_id)
        .bind(week_before(day))
        .execute(db)
        .await?;
    Ok(())
}

fn week_before(day: &str) -> String {
    chrono::NaiveDate::parse_from_str(day, "%Y-%m-%d")
        .map(|d| {
            (d - chrono::Duration::days(7))
                .format("%Y-%m-%d")
                .to_string()
        })
        .unwrap_or_default()
}

/// Today in `zone`, as `YYYY-MM-DD`.
pub fn today(zone: chrono_tz::Tz, now: Timestamp) -> String {
    use chrono::TimeZone;
    chrono::Utc
        .timestamp_millis_opt(now.0)
        .single()
        .map(|t| t.with_timezone(&zone).format("%Y-%m-%d").to_string())
        .unwrap_or_default()
}
