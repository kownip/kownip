//! The database-backed [`Locator`](super::Locator): a small synchronous
//! connection pool of its own, for the calls vod makes on its own threads
//! (handoff O13).
//!
//! vod's `Source::open` runs inside `spawn_blocking` and cannot await a sqlx
//! query, and sharing vod's single index connection would serialise every open
//! behind the index. So this opens about four connections of its own on the
//! same database: `rusqlite` on the SQLite file (WAL, `busy_timeout` 5000) or
//! `postgres` clients on the same DSN.

use std::sync::{Condvar, Mutex};

use crate::platform::db;

use super::Locator;

use crate::vodengine::{Error, Result, ERR_NOT_FOUND};

/// How many connections the locator keeps.
pub const POOL_SIZE: usize = 4;

/// Why the locator could not be built.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LocatorError {
    /// The driver is not "sqlite" or "postgres".
    UnsupportedDriver(String),
    /// The DSN is empty.
    EmptyDsn(String),
}

impl std::fmt::Display for LocatorError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            LocatorError::UnsupportedDriver(driver) => {
                write!(f, "storage/local: unsupported driver {driver:?}")
            }
            LocatorError::EmptyDsn(message) => write!(f, "storage/local: {message}"),
        }
    }
}

impl std::error::Error for LocatorError {}

enum Connection {
    Sqlite(Box<rusqlite::Connection>),
    Postgres(Box<postgres::Client>),
}

struct Pool {
    driver: db::Driver,
    dsn: String,
    /// Idle connections.
    idle: Vec<Connection>,
    /// Connections handed out.
    in_use: usize,
    closed: bool,
}

/// A [`Locator`] over the catalog tables.
pub struct DbLocator {
    pool: Mutex<Pool>,
    ready: Condvar,
}

impl Drop for Pool {
    fn drop(&mut self) {
        // A postgres client's `Drop` blocks on its own runtime, which panics on
        // a thread that is inside a tokio runtime; a destructor panic aborts the
        // process. The pool dies wherever the source is dropped, so the idle
        // connections are closed on a plain thread instead.
        let idle = std::mem::take(&mut self.idle);
        if idle.is_empty() {
            return;
        }
        std::thread::spawn(move || drop(idle));
    }
}

impl std::fmt::Debug for DbLocator {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("local::DbLocator").finish_non_exhaustive()
    }
}

impl DbLocator {
    /// A locator over `driver` and `dsn`, with no connection opened yet.
    pub fn new(driver: &str, dsn: &str) -> std::result::Result<DbLocator, LocatorError> {
        if dsn.is_empty() {
            return Err(LocatorError::EmptyDsn("no DSN".to_string()));
        }
        let driver = match driver {
            "sqlite" => db::Driver::Sqlite,
            "postgres" => db::Driver::Postgres,
            other => return Err(LocatorError::UnsupportedDriver(other.to_string())),
        };
        Ok(DbLocator {
            pool: Mutex::new(Pool {
                driver,
                dsn: dsn.to_string(),
                idle: Vec::new(),
                in_use: 0,
                closed: false,
            }),
            ready: Condvar::new(),
        })
    }

    fn open(&self, pool: &Pool) -> Result<Connection> {
        match pool.driver {
            db::Driver::Sqlite => {
                let filename = db::sqlite_filename(&pool.dsn);
                let conn = rusqlite::Connection::open(&filename).map_err(|e| {
                    Error::new(format!("storage/local: open {}: {e}", filename.display()))
                })?;
                conn.pragma_update(None, "journal_mode", "WAL")
                    .map_err(|e| Error::new(format!("storage/local: journal mode: {e}")))?;
                conn.busy_timeout(std::time::Duration::from_secs(5))
                    .map_err(|e| Error::new(format!("storage/local: busy timeout: {e}")))?;
                Ok(Connection::Sqlite(Box::new(conn)))
            }
            db::Driver::Postgres => {
                let client = db::connect_postgres_sync(&pool.dsn)
                    .map_err(|e| Error::new(format!("storage/local: connect: {e}")))?;
                Ok(Connection::Postgres(Box::new(client)))
            }
        }
    }

    fn query(
        &self,
        pool: &Pool,
        connection: &mut Connection,
        id: &str,
    ) -> Result<(String, String)> {
        let sql = match pool.driver {
            db::Driver::Sqlite => {
                "SELECT l.root_path, f.rel_path FROM video_files f \
                 JOIN libraries l ON l.id = f.library_id \
                 WHERE f.id = ? AND f.removed_at IS NULL"
            }
            db::Driver::Postgres => {
                "SELECT l.root_path, f.rel_path FROM video_files f \
                 JOIN libraries l ON l.id = f.library_id \
                 WHERE f.id = $1 AND f.removed_at IS NULL"
            }
        };
        match connection {
            Connection::Sqlite(conn) => {
                let mut statement = conn
                    .prepare(sql)
                    .map_err(|e| Error::new(format!("storage/local: locate: {e}")))?;
                let row = statement
                    .query_row(rusqlite::params![id], |row| {
                        Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
                    })
                    .optional()
                    .map_err(|e| Error::new(format!("storage/local: locate: {e}")))?;
                row.ok_or_else(|| ERR_NOT_FOUND.clone())
            }
            Connection::Postgres(client) => {
                let rows = client
                    .query(sql, &[&id])
                    .map_err(|e| Error::new(format!("storage/local: locate: {e}")))?;
                match rows.first() {
                    Some(row) => Ok((row.get(0), row.get(1))),
                    None => Err(ERR_NOT_FOUND.clone()),
                }
            }
        }
    }
}

/// `rusqlite`'s `OptionalExtension` is a separate trait import.
use rusqlite::OptionalExtension as _;

impl Locator for DbLocator {
    fn locate(&self, id: &str) -> Result<(String, String)> {
        let mut connection = {
            let mut pool = self
                .pool
                .lock()
                .map_err(|_| Error::new("storage/local: locator lock poisoned"))?;
            loop {
                if pool.closed {
                    return Err(Error::new("storage/local: locator closed"));
                }
                if let Some(connection) = pool.idle.pop() {
                    pool.in_use += 1;
                    break connection;
                }
                if pool.in_use < POOL_SIZE {
                    let connection = self.open(&pool)?;
                    pool.in_use += 1;
                    break connection;
                }
                pool = self
                    .ready
                    .wait(pool)
                    .map_err(|_| Error::new("storage/local: locator lock poisoned"))?;
            }
        };
        let result = {
            let pool = self
                .pool
                .lock()
                .map_err(|_| Error::new("storage/local: locator lock poisoned"))?;
            self.query(&pool, &mut connection, id)
        };
        if let Ok(mut pool) = self.pool.lock() {
            pool.in_use = pool.in_use.saturating_sub(1);
            pool.idle.push(connection);
            self.ready.notify_one();
        }
        result
    }
}

impl DbLocator {
    /// Closes every idle connection and refuses new lookups.
    pub fn close(&self) {
        if let Ok(mut pool) = self.pool.lock() {
            pool.closed = true;
            pool.idle.clear();
            self.ready.notify_all();
        }
    }
}
