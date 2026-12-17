//! Gives tests a migrated database. Port of `internal/platform/db/dbtest`.
//!
//! By default that is a fresh in-memory SQLite database. Set
//! `KOWNIP_TEST_POSTGRES_DSN` to run the same tests against Postgres instead:
//! each test gets its own schema, dropped when the guard is dropped, so tests
//! do not see each other's rows. A schema is made and dropped under a permit
//! ([`schema_permits`]), so a default server has the lock slots for it.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, OnceLock};

use sqlx::postgres::PgPoolOptions;
use tokio::sync::{OwnedSemaphorePermit, Semaphore};

use super::Db;

/// The Postgres server the suite runs against. It must allow `CREATE SCHEMA`
/// and `DROP SCHEMA` for the given user.
pub const ENV_POSTGRES_DSN: &str = "KOWNIP_TEST_POSTGRES_DSN";

static SCHEMA_SEQUENCE: AtomicU64 = AtomicU64::new(0);

/// The locks one schema operation holds until it commits: the worst of the
/// migration that makes a test's schema (about 850 with migrations 0001 to
/// 0008) and the `DROP SCHEMA ... CASCADE` that removes it (1,170), rounded up.
/// Both lock every table, index, sequence and type of the schema. Measure them
/// again when the schema grows a lot: `SELECT count(*) FROM pg_locks WHERE pid
/// = pg_backend_pid()` before the transaction commits.
const LOCKS_PER_SCHEMA_OP: i64 = 1_200;

/// How many schemas may be made or dropped at the same time.
///
/// All transactions of a Postgres server take their locks from one shared
/// table of `max_locks_per_transaction` × (`max_connections` +
/// `max_prepared_transactions`) slots: 64 × 100 on a default server. With no
/// bound, a dozen tests that start or end together fill it, the next statement
/// fails with "out of shared memory", and a test fails at random (a property
/// test reports it as a counterexample of its property, backlog U13). The
/// permits keep a quarter of the slots for the tests' own queries: 4 on a
/// default server.
///
/// The bound is per process. cargo runs one test binary at a time, and only
/// one suite may use the server at a time (see [`drop_leftover_schemas`]). A
/// runner that runs test processes side by side (nextest, `TODO.md` T5) needs
/// a bound across processes.
fn schema_permits(max_locks_per_transaction: i64, connections: i64) -> usize {
    let slots = max_locks_per_transaction * connections;
    usize::try_from(slots * 3 / 4 / LOCKS_PER_SCHEMA_OP)
        .unwrap_or(0)
        .max(1)
}

/// A migrated database that cleans up after itself.
pub struct TestDb {
    db: Option<Db>,
    /// The server and the schema to drop, on Postgres.
    dsn: Option<String>,
    schema: Option<String>,
    /// The permits a Postgres schema is made and dropped under.
    permits: Option<Arc<Semaphore>>,
    /// Held for the life of a database from [`open_empty_db`]: its test runs
    /// the migrations, so the permit covers them, and then the drop.
    held: Option<OwnedSemaphorePermit>,
}

impl TestDb {
    /// The database.
    pub fn db(&self) -> &Db {
        self.db.as_ref().expect("dbtest: database already closed")
    }
}

impl std::ops::Deref for TestDb {
    type Target = Db;

    fn deref(&self) -> &Db {
        self.db()
    }
}

/// A runtime of the harness's own, for tearing a test database down. A
/// `#[tokio::test]` runtime is dropped the moment its test returns, and a
/// Postgres pool's connections then survive the runtime (sqlx closes them from
/// spawned tasks). Handing the close and the `DROP SCHEMA` to this runtime
/// keeps every connection from outliving its test, which a hundred-connection
/// shared server needs.
fn cleanup_runtime() -> &'static tokio::runtime::Runtime {
    static CLEANUP: OnceLock<tokio::runtime::Runtime> = OnceLock::new();
    CLEANUP.get_or_init(|| {
        tokio::runtime::Builder::new_multi_thread()
            .worker_threads(1)
            .enable_all()
            .build()
            .expect("dbtest: cleanup runtime")
    })
}

/// Opens a database with the current schema applied. It is SQLite in memory
/// unless `KOWNIP_TEST_POSTGRES_DSN` is set.
pub async fn open_test_db() -> TestDb {
    open(true).await
}

/// Opens a database with no migration applied, for tests that run the
/// migrations themselves (an upgrade from an older schema, a refusal). The
/// same database as [`open_test_db`] otherwise.
///
/// On Postgres it holds a schema permit until it is dropped, since its test
/// migrates it. A test opens no other test database while it holds one:
/// tests that each hold a permit and wait for a second could take every
/// permit and wait forever.
pub async fn open_empty_db() -> TestDb {
    open(false).await
}

async fn open(migrate: bool) -> TestDb {
    let dsn = std::env::var(ENV_POSTGRES_DSN).unwrap_or_default();
    let db = if dsn.is_empty() {
        open_sqlite(migrate).await
    } else {
        open_postgres_schema(&dsn, migrate).await
    };
    // A running moss always has a sealing key (`platform::sealed`).
    db.db()
        .set_sealing_key(crate::sealed::SealingKey::generate());
    db
}

async fn open_sqlite(migrate: bool) -> TestDb {
    let db = super::open("sqlite", ":memory:")
        .await
        .expect("dbtest: open sqlite");
    if migrate {
        db.migrate().await.expect("dbtest: migrate sqlite");
    }
    TestDb {
        db: Some(db),
        dsn: None,
        schema: None,
        permits: None,
        held: None,
    }
}

/// One connection for the schema's housekeeping (the sweep, `CREATE SCHEMA`,
/// `DROP SCHEMA`), closed when that is done. The server allows a hundred
/// connections (the default and the development container), and the app pools
/// of the running tests use them too: nothing holds a connection while it
/// waits for a schema permit.
async fn open_admin(dsn: &str) -> Result<Db, sqlx::Error> {
    let options = <sqlx::postgres::PgConnectOptions as std::str::FromStr>::from_str(dsn)?;
    let pool = PgPoolOptions::new()
        .max_connections(1)
        .connect_with(options)
        .await?;
    Ok(Db::from_postgres_pool(pool))
}

async fn open_postgres_schema(dsn: &str, migrate: bool) -> TestDb {
    let permits = prepare_server(dsn).await;
    let permit = Arc::clone(&permits)
        .acquire_owned()
        .await
        .expect("dbtest: schema permits closed");
    let schema = new_schema_name();
    let admin = open_admin(dsn)
        .await
        .expect("dbtest: connect postgres admin");
    admin
        .execute(&format!("CREATE SCHEMA {schema}"))
        .await
        .expect("dbtest: create schema");
    admin.close().await;

    // Every connection in the pool starts with the test's schema first on the
    // search path, so unqualified table names in migrations and queries land
    // there.
    let options = <sqlx::postgres::PgConnectOptions as std::str::FromStr>::from_str(dsn)
        .expect("dbtest: parse postgres DSN");
    let schema_for_hook = schema.clone();
    let pool = PgPoolOptions::new()
        .max_connections(4)
        .after_connect(move |conn, _meta| {
            let schema = schema_for_hook.clone();
            Box::pin(async move {
                let statement = format!("SET search_path TO {schema}");
                sqlx::query(sqlx::AssertSqlSafe(statement))
                    .execute(conn)
                    .await?;
                Ok(())
            })
        })
        .connect_with(options)
        .await
        .expect("dbtest: connect postgres");

    let db = Db::from_postgres_pool(pool);
    let held = if migrate {
        db.migrate().await.expect("dbtest: migrate postgres");
        drop(permit);
        None
    } else {
        Some(permit)
    };

    TestDb {
        db: Some(db),
        dsn: Some(dsn.to_string()),
        schema: Some(schema),
        permits: Some(permits),
        held,
    }
}

impl Drop for TestDb {
    fn drop(&mut self) {
        let db = self.db.take();
        let dsn = self.dsn.take();
        let schema = self.schema.take();
        let permits = self.permits.take();
        let held = self.held.take();
        cleanup_runtime().spawn(async move {
            // The test's connections go first, so a drop that waits for a
            // permit holds none.
            if let Some(db) = db {
                db.close().await;
            }
            if let (Some(dsn), Some(schema)) = (dsn, schema) {
                // Held until the drop has committed (it runs on its own).
                let permit = match (held, permits) {
                    (Some(held), _) => Some(held),
                    (None, Some(permits)) => permits.acquire_owned().await.ok(),
                    (None, None) => None,
                };
                if let Err(error) = drop_schema(&dsn, &schema).await {
                    eprintln!("dbtest: drop schema {schema}: {error}");
                }
                drop(permit);
            }
        });
    }
}

async fn drop_schema(dsn: &str, schema: &str) -> Result<(), String> {
    let admin = open_admin(dsn).await.map_err(|e| e.to_string())?;
    let dropped = admin
        .execute(&format!("DROP SCHEMA {schema} CASCADE"))
        .await
        .map(|_| ())
        .map_err(|e| e.to_string());
    admin.close().await;
    dropped
}

/// A schema name unique to this test run: the process, a sequence number and a
/// nanosecond stamp.
fn new_schema_name() -> String {
    let sequence = SCHEMA_SEQUENCE.fetch_add(1, Ordering::Relaxed);
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.subsec_nanos())
        .unwrap_or(0);
    format!("moss_t_{}_{}_{}", std::process::id(), sequence, nanos)
}

/// The first Postgres test in this process sizes the schema permits and
/// sweeps; every other one waits for that before it creates its own schema.
static PREPARE: tokio::sync::OnceCell<Arc<Semaphore>> = tokio::sync::OnceCell::const_new();

/// The schema permits for this server ([`schema_permits`]), after the schemas
/// a previous run left behind are dropped.
async fn prepare_server(dsn: &str) -> Arc<Semaphore> {
    Arc::clone(
        PREPARE
            .get_or_init(|| async {
                let admin = open_admin(dsn)
                    .await
                    .expect("dbtest: connect postgres admin");
                let permits = Arc::new(Semaphore::new(server_schema_permits(&admin).await));
                drop_leftover_schemas(&admin).await;
                admin.close().await;
                permits
            })
            .await,
    )
}

async fn server_schema_permits(admin: &Db) -> usize {
    let row = admin
        .query(
            "SELECT CAST(current_setting('max_locks_per_transaction') AS BIGINT) AS locks, \
             CAST(current_setting('max_connections') AS BIGINT) \
             + CAST(current_setting('max_prepared_transactions') AS BIGINT) AS connections",
        )
        .fetch_one(admin)
        .await
        .expect("dbtest: read the server's lock settings");
    let read = |column: &str| -> i64 {
        row.get(column)
            .expect("dbtest: read the server's lock settings")
    };
    schema_permits(read("locks"), read("connections"))
}

/// Drops schemas a previous run left behind, one at a time.
///
/// Go's `t.Cleanup` dropped each schema synchronously. Rust's `Drop` cannot
/// await, so [`TestDb::drop`] hands the drop to the runtime and the last test's
/// schema may outlive a run whose runtime shuts down first. Sweeping once, at
/// the start of the first Postgres test in this process, keeps repeated runs
/// from accumulating schemas. Run one suite at a time against
/// `KOWNIP_TEST_POSTGRES_DSN`; a concurrent suite would lose its schemas.
async fn drop_leftover_schemas(admin: &Db) {
    let Ok(rows) = admin
        .fetch_all(
            "SELECT schema_name FROM information_schema.schemata \
             WHERE starts_with(schema_name, 'moss_t_')",
        )
        .await
    else {
        return;
    };
    for row in rows {
        let Ok(name) = row.get::<String>("schema_name") else {
            continue;
        };
        if name.is_empty()
            || !name
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
        {
            continue;
        }
        let _ = admin.execute(&format!("DROP SCHEMA {name} CASCADE")).await;
    }
}

#[cfg(test)]
mod tests {
    use super::schema_permits;

    /// A quarter of the lock slots stays free, and there is always a permit.
    #[test]
    fn the_schema_permits_follow_the_lock_slots() {
        assert_eq!(schema_permits(64, 100), 4, "a default server");
        assert_eq!(schema_permits(1024, 100), 64);
        assert_eq!(
            schema_permits(10, 3),
            1,
            "a tiny server still runs the tests"
        );
    }
}
