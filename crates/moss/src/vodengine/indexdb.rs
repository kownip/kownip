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

use crate::platform::db::{self, Driver};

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

impl From<Error> for crate::vodengine::Error {
    fn from(error: Error) -> crate::vodengine::Error {
        crate::vodengine::Error::new(error.to_string())
    }
}

/// The vod index dialect for a moss driver name.
pub fn dialect(driver: Driver) -> vod::api::IndexDialect {
    match driver {
        Driver::Sqlite => vod::api::IndexDialect::Sqlite,
        Driver::Postgres => vod::api::IndexDialect::Postgres,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_in_memory_database_has_no_second_connection() {
        assert!(open("sqlite", ":memory:").expect("memory index").is_none());
        assert!(open("sqlite", "file::memory:?cache=shared")
            .expect("shared memory index")
            .is_none());
    }

    #[test]
    fn sqlite_opens_a_second_connection_on_the_same_file() {
        let dir = tempfile::tempdir().expect("temp dir");
        let path = dir.path().join("moss.db");
        let path_text = path.to_string_lossy().into_owned();

        let index = open("sqlite", &path_text)
            .expect("open index")
            .expect("a file database has an index connection");
        assert_eq!(index.dialect(), vod::database::Dialect::SQLite);
        assert!(
            path.exists(),
            "the index connection did not create the file"
        );
        // vod's own schema creator is what proves the wrapper is usable, and
        // it is not public: the dialect and the file are what this test pins.
    }

    #[test]
    fn an_unknown_driver_is_an_error() {
        assert!(matches!(
            open("mysql", "whatever"),
            Err(Error::UnsupportedDriver(_))
        ));
        assert!(matches!(open("sqlite", ""), Err(Error::EmptyDsn)));
    }

    /// The `application_name` the DSN below sets, so the server can name the
    /// one connection this test is about apart from every other test's.
    const INDEX_APPLICATION_NAME: &str = "moss_indexdb_runtime_test";

    /// How many of this test's connections the server reports.
    ///
    /// Counted from a plain thread: a `postgres::Client` drives its own
    /// runtime, so it cannot be created, used or dropped on a runtime thread.
    fn index_connections(dsn: &str, application_name: &str) -> i64 {
        let dsn = dsn.to_string();
        let application_name = application_name.to_string();
        std::thread::spawn(move || {
            let mut client =
                postgres::Client::connect(&dsn, postgres::NoTls).expect("count connection");
            let row = client
                .query_one(
                    "SELECT count(*) FROM pg_stat_activity WHERE application_name = $1",
                    &[&application_name],
                )
                .expect("count query");
            row.get::<_, i64>(0)
        })
        .join()
        .expect("count thread")
    }

    /// Runs one statement from a plain thread, where a `postgres::Client` is
    /// safe (the counting helper's rule).
    fn run_statement(dsn: &str, statement: &str) {
        let dsn = dsn.to_string();
        let statement = statement.to_string();
        std::thread::spawn(move || {
            let mut client =
                postgres::Client::connect(&dsn, postgres::NoTls).expect("statement connection");
            client.batch_execute(&statement).expect("statement runs");
        })
        .join()
        .expect("statement thread")
    }

    /// Drops the schema holding the test's vod tables, pass or fail, as
    /// `platform::db::dbtest` does for the rest of the Postgres suite.
    struct SchemaGuard<'a> {
        dsn: &'a str,
        schema: String,
    }

    impl Drop for SchemaGuard<'_> {
        fn drop(&mut self) {
            run_statement(
                self.dsn,
                &format!("DROP SCHEMA IF EXISTS {} CASCADE", self.schema),
            );
        }
    }

    /// The Postgres index connection, end to end: created, used and dropped
    /// inside a tokio runtime without a panic, and released when the engine
    /// that owns it shuts down (vod V6; O28 superseded).
    ///
    /// `pg_stat_activity` is the evidence that the connection is one and that
    /// dropping the engine gives it back: the count must rise by exactly one
    /// while the engine lives and return to the baseline once it is gone.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_postgres_index_connection_lives_and_dies_inside_the_runtime() {
        // The `postgres` crate drives a runtime of its own: connecting,
        // querying or dropping on a thread inside a runtime used to panic with
        // "Cannot start a runtime from within a runtime". vod's `Database` now
        // keeps create and drop off every runtime (V6).
        let dsn = std::env::var(crate::platform::db::dbtest::ENV_POSTGRES_DSN).unwrap_or_default();
        if dsn.is_empty() {
            assert!(
                open("postgres", "postgres://nobody@127.0.0.1:1/none").is_err(),
                "an unreachable server is an error, not a panic"
            );
            return;
        }
        // The vod index tables go in a schema of this test's own, not the
        // shared database's `public`; `-csearch_path` is the only way to put
        // them there, since vod's `Database` exposes no statement API.
        let schema = format!("moss_indexdb_test_{}", std::process::id());
        run_statement(&dsn, &format!("DROP SCHEMA IF EXISTS {schema} CASCADE"));
        run_statement(&dsn, &format!("CREATE SCHEMA {schema}"));
        let _schema = SchemaGuard {
            dsn: &dsn,
            schema: schema.clone(),
        };
        let separator = if dsn.contains('?') { '&' } else { '?' };
        let index_dsn = format!(
            "{dsn}{separator}application_name={INDEX_APPLICATION_NAME}\
             &options=-csearch_path%3D{schema}"
        );
        let baseline = index_connections(&dsn, INDEX_APPLICATION_NAME);

        // Created on the runtime side, which is where `App::new` no longer has
        // to hide it.
        let index = open("postgres", &index_dsn)
            .expect("open the postgres index")
            .expect("postgres has an index connection");
        assert_eq!(index.dialect(), vod::database::Dialect::Postgres);
        assert_eq!(
            index_connections(&dsn, INDEX_APPLICATION_NAME),
            baseline + 1,
            "the index connection must be visible while it is open"
        );

        // Used on a blocking task, as every vod call is (O4). A statement must
        // not open another connection.
        let pinging = Arc::clone(&index);
        tokio::task::spawn_blocking(move || pinging.ping().expect("SELECT 1"))
            .await
            .expect("blocking task");
        assert_eq!(
            index_connections(&dsn, INDEX_APPLICATION_NAME),
            baseline + 1,
            "a statement must reuse the index connection"
        );

        // The engine takes the index over (`Options::index_db`) and reuses it.
        let engine = tokio::task::spawn_blocking(move || {
            crate::vodengine::adapter::open_engine(crate::vodengine::adapter::EngineOptions {
                index_db: Some(index),
                index_dialect: vod::api::IndexDialect::Postgres,
                ..crate::vodengine::adapter::EngineOptions::default()
            })
        })
        .await
        .expect("blocking task")
        .expect("build the engine over the index");
        assert_eq!(
            index_connections(&dsn, INDEX_APPLICATION_NAME),
            baseline + 1,
            "the engine must reuse the index connection, not open a second"
        );

        // Shutdown on the runtime side: the drop of the last clone is the R12
        // panic that used to abort the process.
        drop(engine);
        let mut remaining = baseline;
        for _ in 0..100 {
            remaining = index_connections(&dsn, INDEX_APPLICATION_NAME);
            if remaining == baseline {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        }
        assert_eq!(
            remaining, baseline,
            "engine shutdown must release the index connection"
        );
    }
}
