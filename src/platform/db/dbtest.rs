//! Gives tests a migrated database. Port of `internal/platform/db/dbtest`.
//!
//! By default that is a fresh in-memory SQLite database. Set
//! `KOWNIP_TEST_POSTGRES_DSN` to run the same tests against Postgres instead:
//! each test gets its own schema, dropped when the guard is dropped, so tests
//! do not see each other's rows.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::OnceLock;

use sqlx::postgres::PgPoolOptions;

use super::{open, Db};

/// The Postgres server the suite runs against. It must allow `CREATE SCHEMA`
/// and `DROP SCHEMA` for the given user.
pub const ENV_POSTGRES_DSN: &str = "KOWNIP_TEST_POSTGRES_DSN";

static SCHEMA_SEQUENCE: AtomicU64 = AtomicU64::new(0);

/// A migrated database that cleans up after itself.
pub struct TestDb {
    db: Option<Db>,
    admin: Option<Db>,
    schema: Option<String>,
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
    open_test_db_with(None).await
}

/// As [`open_test_db`], with only the migrations before `version` applied,
/// for a test of migration `version` on the rows an older moss left.
pub async fn open_test_db_before(version: &'static str) -> TestDb {
    assert!(
        super::MIGRATIONS.iter().any(|(v, _)| *v == version),
        "dbtest: no migration {version}"
    );
    open_test_db_with(Some(version)).await
}

async fn open_test_db_with(before: Option<&'static str>) -> TestDb {
    let dsn = std::env::var(ENV_POSTGRES_DSN).unwrap_or_default();
    let db = if dsn.is_empty() {
        open_sqlite(before).await
    } else {
        open_postgres_schema(&dsn, before).await
    };
    // A running moss always has a sealing key (`platform::sealed`).
    db.db()
        .set_sealing_key(crate::platform::sealed::SealingKey::generate());
    db
}

/// Applies every migration, or those before `before`.
async fn migrate_test_db(db: &Db, before: Option<&'static str>) -> Result<(), super::Error> {
    let Some(before) = before else {
        return db.migrate().await;
    };
    super::migrate::create_migrations_table(db).await?;
    for (version, body) in super::MIGRATIONS {
        if *version == before {
            break;
        }
        super::migrate::apply_migration(db, version, body).await?;
    }
    Ok(())
}

async fn open_sqlite(before: Option<&'static str>) -> TestDb {
    let db = open(&super::super::config::Config {
        db_driver: "sqlite".to_string(),
        db_dsn: ":memory:".to_string(),
        ..super::super::config::Config::default()
    })
    .await
    .expect("dbtest: open sqlite");
    migrate_test_db(&db, before)
        .await
        .expect("dbtest: migrate sqlite");
    TestDb {
        db: Some(db),
        admin: None,
        schema: None,
    }
}

/// A small pool for the schema's housekeeping (`sweep`, `DROP SCHEMA`). The
/// app pool below and this one both hold server connections while a test
/// runs; the development container allows a hundred, and the earlier sizes
/// (ten and thirty-two) exhausted them when the Postgres suite ran with the
/// default thread count.
async fn open_admin(dsn: &str) -> Db {
    let options = <sqlx::postgres::PgConnectOptions as std::str::FromStr>::from_str(dsn)
        .expect("dbtest: parse postgres DSN");
    let pool = PgPoolOptions::new()
        .max_connections(2)
        .connect_with(options)
        .await
        .expect("dbtest: connect postgres admin");
    Db::from_postgres_pool(pool)
}

async fn open_postgres_schema(dsn: &str, before: Option<&'static str>) -> TestDb {
    let schema = new_schema_name();
    let admin = open_admin(dsn).await;
    sweep_stale_schemas(&admin).await;
    admin
        .execute(&format!("CREATE SCHEMA {schema}"))
        .await
        .expect("dbtest: create schema");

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
    migrate_test_db(&db, before)
        .await
        .expect("dbtest: migrate postgres");

    TestDb {
        db: Some(db),
        admin: Some(admin),
        schema: Some(schema),
    }
}

impl Drop for TestDb {
    fn drop(&mut self) {
        let db = self.db.take();
        let admin = self.admin.take();
        let schema = self.schema.take();
        cleanup_runtime().spawn(async move {
            if let (Some(admin), Some(schema)) = (admin, schema) {
                if let Err(error) = admin
                    .execute(&format!("DROP SCHEMA {schema} CASCADE"))
                    .await
                {
                    eprintln!("dbtest: drop schema {schema}: {error}");
                }
                admin.close().await;
            }
            if let Some(db) = db {
                db.close().await;
            }
        });
    }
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

/// The first Postgres test in this process sweeps; every other one waits for
/// that sweep to finish before it creates its own schema.
static SWEEP: tokio::sync::OnceCell<()> = tokio::sync::OnceCell::const_new();

/// Drops schemas a previous run left behind.
///
/// Go's `t.Cleanup` dropped each schema synchronously. Rust's `Drop` cannot
/// await, so [`TestDb::drop`] hands the drop to the runtime and the last test's
/// schema may outlive a run whose runtime shuts down first. Sweeping once, at
/// the start of the first Postgres test in this process, keeps repeated runs
/// from accumulating schemas. Run one suite at a time against
/// `KOWNIP_TEST_POSTGRES_DSN`; a concurrent suite would lose its schemas.
async fn sweep_stale_schemas(admin: &Db) {
    SWEEP
        .get_or_init(|| async { drop_leftover_schemas(admin).await })
        .await;
}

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
