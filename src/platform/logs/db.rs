//! `logs.db`: the stored log. Always a local SQLite file written with
//! rusqlite by the writer thread, also when the main database is Postgres.

use std::path::{Path, PathBuf};

use rusqlite::{params, Connection};

use super::{LogRow, Policy, PurgeReport};
use crate::timestamp::Timestamp;

/// The migrations, in order. `PRAGMA user_version` counts the ones applied.
/// Levels: 0 trace, 1 debug, 2 info, 3 warn, 4 error. Priorities: 0 low,
/// 1 normal, 2 high. Times are epoch milliseconds.
const MIGRATIONS: &[&str] = &["CREATE TABLE logs (
    id                INTEGER PRIMARY KEY,
    at                INTEGER NOT NULL,
    level             INTEGER NOT NULL,
    priority          INTEGER NOT NULL,
    target            TEXT,
    message           TEXT NOT NULL,
    fields            TEXT,
    request_id        TEXT,
    client_request_id TEXT,
    user_id           TEXT,
    job_id            TEXT,
    task_id           TEXT
);
CREATE INDEX logs_at ON logs (at);
CREATE INDEX logs_request ON logs (request_id);
CREATE INDEX logs_job ON logs (job_id);
CREATE INDEX logs_priority_at ON logs (priority, at);"];

/// Rows the size purge deletes per statement.
const SIZE_CHUNK: i64 = 1000;

/// The open stored log.
pub(super) struct LogDb {
    conn: Connection,
}

/// Opens `path`, checking it first. A file that fails the check is renamed
/// to `logs.db.corrupt-<ms>` and a new one is made. Returns `None` with a
/// note when no stored log can be had; logging faults never stop startup.
pub(super) fn open(path: &Path) -> (Option<LogDb>, Vec<String>) {
    let mut notes = Vec::new();
    if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
        if let Err(e) = std::fs::create_dir_all(parent) {
            notes.push(format!(
                "logs: cannot create {}: {e}; continuing without logs.db",
                parent.display()
            ));
            return (None, notes);
        }
    }
    match try_open(path) {
        Ok(database) => (Some(database), notes),
        Err(first) => {
            let aside = corrupt_name(path);
            if let Err(e) = std::fs::rename(path, &aside) {
                notes.push(format!(
                    "logs: cannot open {} ({first}) nor move it aside ({e}); continuing without logs.db",
                    path.display()
                ));
                return (None, notes);
            }
            for suffix in ["-wal", "-shm"] {
                let mut side = path.as_os_str().to_owned();
                side.push(suffix);
                let _ = std::fs::remove_file(PathBuf::from(side));
            }
            notes.push(format!(
                "logs: {} failed its check ({first}); moved it to {} and started a new one",
                path.display(),
                aside.display()
            ));
            match try_open(path) {
                Ok(database) => (Some(database), notes),
                Err(e) => {
                    notes.push(format!(
                        "logs: cannot create {}: {e}; continuing without logs.db",
                        path.display()
                    ));
                    (None, notes)
                }
            }
        }
    }
}

fn corrupt_name(path: &Path) -> PathBuf {
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| super::DB_FILE.to_string());
    path.with_file_name(format!("{name}.corrupt-{}", Timestamp::now().0))
}

fn try_open(path: &Path) -> Result<LogDb, String> {
    let conn = Connection::open(path).map_err(|e| e.to_string())?;
    conn.busy_timeout(std::time::Duration::from_secs(5))
        .map_err(|e| e.to_string())?;
    let check: String = conn
        .query_row("PRAGMA quick_check", [], |row| row.get(0))
        .map_err(|e| e.to_string())?;
    if check != "ok" {
        return Err(format!("quick_check: {check}"));
    }
    migrate(&conn).map_err(|e| format!("migrate: {e}"))?;
    // Losing the last second of rows on a crash is acceptable.
    conn.query_row("PRAGMA journal_mode = WAL", [], |_| Ok(()))
        .map_err(|e| e.to_string())?;
    conn.execute_batch("PRAGMA synchronous = NORMAL")
        .map_err(|e| e.to_string())?;
    Ok(LogDb { conn })
}

/// Applies the migrations not yet applied. On a new file it first sets
/// incremental auto-vacuum, which only works before the first table exists.
fn migrate(conn: &Connection) -> rusqlite::Result<()> {
    let version: i64 = conn.query_row("PRAGMA user_version", [], |row| row.get(0))?;
    if version == 0 {
        conn.execute_batch("PRAGMA auto_vacuum = INCREMENTAL")?;
    }
    for (index, sql) in MIGRATIONS.iter().enumerate().skip(version.max(0) as usize) {
        conn.execute_batch(&format!(
            "BEGIN; {sql}; PRAGMA user_version = {}; COMMIT;",
            index + 1
        ))?;
    }
    Ok(())
}

impl LogDb {
    /// Writes `rows` in one transaction. They must be scrubbed already.
    pub(super) fn insert(&mut self, rows: &[LogRow]) -> rusqlite::Result<()> {
        let tx = self.conn.transaction()?;
        {
            let mut stmt = tx.prepare_cached(
                "INSERT INTO logs (at, level, priority, target, message, fields, request_id, \
                 client_request_id, user_id, job_id, task_id) \
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)",
            )?;
            for row in rows {
                stmt.execute(params![
                    row.at,
                    row.level,
                    row.priority,
                    row.target,
                    row.message,
                    fields_json(&row.fields),
                    row.request_id,
                    row.client_request_id,
                    row.user_id,
                    row.job_id,
                    row.task_id,
                ])?;
            }
        }
        tx.commit()
    }

    /// The used size: `(page_count - freelist_count) * page_size`, not the
    /// file size, which only shrinks on vacuum.
    pub(super) fn used_bytes(&self) -> rusqlite::Result<u64> {
        let pragma = |name: &str| -> rusqlite::Result<i64> {
            self.conn
                .query_row(&format!("PRAGMA {name}"), [], |row| row.get(0))
        };
        let used = pragma("page_count")? - pragma("freelist_count")?;
        Ok((used.max(0) * pragma("page_size")?) as u64)
    }

    /// Deletes rows older than the age of their priority; then, while over
    /// the size cap, the oldest rows by ascending priority; then gives free
    /// pages back with an incremental vacuum.
    pub(super) fn purge(&mut self, policy: Policy, now_ms: i64) -> rusqlite::Result<PurgeReport> {
        let mut report = PurgeReport::default();
        for (priority, age) in policy.ages_ms.iter().enumerate() {
            let n = self.conn.execute(
                "DELETE FROM logs WHERE priority = ?1 AND at < ?2",
                params![priority as i64, now_ms.saturating_sub(*age)],
            )?;
            report.by_age += n as u64;
        }
        let max = policy.max_bytes.max(0) as u64;
        let mut used = self.used_bytes()?;
        for priority in 0..=2i64 {
            while used > max {
                let n = self.conn.execute(
                    "DELETE FROM logs WHERE id IN \
                     (SELECT id FROM logs WHERE priority = ?1 ORDER BY id LIMIT ?2)",
                    params![priority, SIZE_CHUNK],
                )?;
                if n == 0 {
                    break;
                }
                report.by_size += n as u64;
                used = self.used_bytes()?;
            }
        }
        self.conn.execute_batch("PRAGMA incremental_vacuum")?;
        report.used_bytes = self.used_bytes()?;
        Ok(report)
    }

    #[cfg(test)]
    pub(super) fn conn(&self) -> &Connection {
        &self.conn
    }
}

/// The fields as a JSON object, or `None` when there are none.
fn fields_json(fields: &[(&'static str, String)]) -> Option<String> {
    if fields.is_empty() {
        return None;
    }
    let mut map = serde_json::Map::with_capacity(fields.len());
    for (key, value) in fields {
        map.insert((*key).to_string(), serde_json::Value::String(value.clone()));
    }
    Some(serde_json::Value::Object(map).to_string())
}
