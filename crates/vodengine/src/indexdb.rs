//! The vod index database: a second connection on moss's own database, wrapped
//! in vod's `Database` (handoff O5).
//!
//! Go shared one `*sql.DB` between moss and vod. vod's `Database` is a
//! synchronous single connection, not a sqlx pool, so moss opens its own: a
//! `rusqlite` connection on the same SQLite file (WAL, `busy_timeout` 5000) or
//! a `postgres::Client` on the same DSN. The vod tables live in the same schema,
//! so the connection sees exactly what moss's pool committed.

use std::sync::Arc;

use thiserror::Error;

use moss_platform::db::{self, Driver};

/// Why the index connection could not be opened.
#[derive(Debug, Error)]
pub enum Error {
    /// The configured driver is not "sqlite" or "postgres".
    #[error("vodengine: index database: unsupported driver {0}")]
    UnsupportedDriver(String),
    /// The DSN is empty.
    #[error("vodengine: index database: no DSN")]
    EmptyDsn,
    /// SQLite refused to open the file.
    #[error("vodengine: index database: sqlite: {0}")]
    Sqlite(String),
    /// Postgres refused the connection.
    #[error("vodengine: index database: postgres: {0}")]
    Postgres(String),
}

/// Opens the index database for `driver` (`"sqlite"` | `"postgres"`) and
/// `dsn`.
///
/// `None` means there is nothing to persist: an in-memory SQLite database is
/// private to one connection, so a second one would be a different database.
pub fn open(driver: &str, dsn: &str) -> Result<Option<Arc<vod::database::Database>>, Error> {
    if dsn.is_empty() {
        return Err(Error::EmptyDsn);
    }
    match driver {
        "sqlite" => open_sqlite(dsn),
        "postgres" => open_postgres(dsn),
        other => Err(Error::UnsupportedDriver(other.to_string())),
    }
}

/// The SQLite index connection: the same file, in WAL mode, waiting up to five
/// seconds for a write lock.
fn open_sqlite(dsn: &str) -> Result<Option<Arc<vod::database::Database>>, Error> {
    let filename = db::sqlite_filename(dsn);
    if filename.to_string_lossy().starts_with(":memory:") {
        return Ok(None);
    }
    let conn = rusqlite::Connection::open(&filename).map_err(|e| Error::Sqlite(e.to_string()))?;
    conn.pragma_update(None, "journal_mode", "WAL")
        .map_err(|e| Error::Sqlite(e.to_string()))?;
    conn.busy_timeout(std::time::Duration::from_secs(5))
        .map_err(|e| Error::Sqlite(e.to_string()))?;
    Ok(Some(Arc::new(vod::database::Database::from_sqlite(conn))))
}

/// The Postgres index client on the same DSN as the pool.
///
/// vod's `Database::postgres` does the connect on a plain thread and its `Drop`
/// and `close` move the `postgres::Client` to a plain thread as well (vod notes
/// V6), so the handle may be created and dropped on any thread, an async one
/// included. The engine owns it through `Options::index_db` and the connection
/// is released when the engine is dropped; nothing here keeps it alive for the
/// life of the process (O28, superseded).
///
/// Its statements still drive the client's own runtime, so they stay inside
/// `spawn_blocking` with every other vod call (O4).
fn open_postgres(dsn: &str) -> Result<Option<Arc<vod::database::Database>>, Error> {
    let index =
        vod::database::Database::postgres(dsn).map_err(|e| Error::Postgres(e.to_string()))?;
    Ok(Some(Arc::new(index)))
}

impl From<Error> for crate::Error {
    fn from(error: Error) -> crate::Error {
        crate::Error::new(error.to_string())
    }
}

/// The vod index dialect for a moss driver name.
pub fn dialect(driver: Driver) -> vod::api::IndexDialect {
    match driver {
        Driver::Sqlite => vod::api::IndexDialect::Sqlite,
        Driver::Postgres => vod::api::IndexDialect::Postgres,
    }
}
