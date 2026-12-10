//! The migration runner and the embedded migrations.
//!
//! `migrations/0001_baseline.sql` is the whole schema. In pre-alpha it is
//! edited in place and old databases are recreated (`moss/AGENTS.md`,
//! "Migrations"); after pre-alpha, a schema change adds the next numbered
//! file and an applied migration is never edited.
//!
//! `schema_migrations` records each applied migration with the SHA-256 of its
//! body. A database whose recorded body differs from the embedded one was made
//! from another version of that migration, and is refused: running on it
//! would mean running on a schema this build does not match.

use std::collections::{HashMap, HashSet};

use sha2::{Digest as _, Sha256};

use super::{Db, Error};

/// Every migration, in version order: the version (the file name without
/// `.sql`) and its body.
pub const MIGRATIONS: &[(&str, &str)] = &[(
    "0001_baseline",
    include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../migrations/0001_baseline.sql"
    )),
)];

const CREATE_MIGRATIONS_TABLE: &str = "CREATE TABLE IF NOT EXISTS schema_migrations (\n\tversion    TEXT PRIMARY KEY,\n\tapplied_at TEXT NOT NULL,\n\tchecksum   TEXT NOT NULL\n)";

/// What [`migrate`] would do to a database.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Plan {
    /// How many migrations the database records as applied.
    pub applied: usize,
    /// The versions still to apply, in order.
    pub pending: Vec<&'static str>,
}

/// Reads which migrations are still to apply. It fails where [`migrate`]
/// would refuse the database.
pub async fn plan(db: &Db) -> Result<Plan, Error> {
    plan_with(db, MIGRATIONS).await
}

/// [`plan`] against `migrations` instead of [`MIGRATIONS`].
pub async fn plan_with(
    db: &Db,
    migrations: &[(&'static str, &'static str)],
) -> Result<Plan, Error> {
    let applied = check_applied(db, migrations).await?;
    Ok(Plan {
        applied: applied.len(),
        pending: migrations
            .iter()
            .filter(|(version, _)| !applied.contains(*version))
            .map(|(version, _)| *version)
            .collect(),
    })
}

/// Applies every embedded migration not yet recorded in `schema_migrations`.
/// Each migration runs in its own transaction; running it twice applies
/// nothing new. It refuses a database that records a migration this build
/// does not have, or one whose recorded body differs from the embedded one.
pub async fn migrate(db: &Db) -> Result<(), Error> {
    migrate_with(db, MIGRATIONS).await
}

/// [`migrate`] with `migrations` instead of [`MIGRATIONS`].
pub async fn migrate_with(
    db: &Db,
    migrations: &[(&'static str, &'static str)],
) -> Result<(), Error> {
    let applied = check_applied(db, migrations).await?;
    for (version, body) in migrations {
        if applied.contains(*version) {
            continue;
        }
        apply_migration(db, version, body).await?;
    }
    Ok(())
}

/// Creates the version-tracking table, then checks what the database records
/// against `migrations` and returns the applied versions.
async fn check_applied(
    db: &Db,
    migrations: &[(&'static str, &'static str)],
) -> Result<HashSet<String>, Error> {
    db.execute(CREATE_MIGRATIONS_TABLE)
        .await
        .map_err(|e| Error::query("create schema_migrations", e))?;
    let applied = applied_versions(db).await?;
    // check_known runs first: a database from before the checksum column
    // records versions this build does not have (`0001_init` and on), and its
    // table has no `checksum` column to read. Checking the versions first
    // refuses it as another build's database instead of failing on the
    // missing column.
    check_known(&applied, migrations)?;
    if !has_checksum_column(db).await? {
        // An empty table from before the checksum column: no versions to
        // refuse, but the same older build made it.
        return Err(other_build("schema_migrations has no checksum column"));
    }
    check_checksums(db, migrations).await?;
    Ok(applied)
}

/// Whether `schema_migrations` has the `checksum` column. `CREATE TABLE IF
/// NOT EXISTS` leaves a table from an older build as it was.
async fn has_checksum_column(db: &Db) -> Result<bool, Error> {
    let query = if db.is_postgres() {
        "SELECT 1 FROM information_schema.columns \
         WHERE table_schema = current_schema() \
         AND table_name = 'schema_migrations' AND column_name = 'checksum'"
    } else {
        "SELECT 1 FROM pragma_table_info('schema_migrations') WHERE name = 'checksum'"
    };
    let row = db
        .fetch_optional(query)
        .await
        .map_err(|e| Error::query("read schema_migrations columns", e))?;
    Ok(row.is_some())
}

/// The refusal for a database another moss build wrote; `detail` says how
/// this one can tell.
fn other_build(detail: &str) -> Error {
    Error::Message(format!(
        "{detail}: a different moss build wrote the database; recreate the data folder \
         in pre-alpha (`./dev reset`), or restore a snapshot from the backups folder"
    ))
}

/// The SHA-256 of a migration body, in lowercase hex.
fn checksum(body: &str) -> String {
    hex::encode(Sha256::digest(body.as_bytes()))
}

/// Fails when `applied` holds a version that is not in `migrations`: another
/// build wrote the schema, and this build would run against tables it does
/// not know.
fn check_known(
    applied: &HashSet<String>,
    migrations: &[(&'static str, &'static str)],
) -> Result<(), Error> {
    let known: HashSet<&str> = migrations.iter().map(|(version, _)| *version).collect();
    let mut unknown: Vec<&str> = applied
        .iter()
        .map(String::as_str)
        .filter(|version| !known.contains(version))
        .collect();
    if unknown.is_empty() {
        return Ok(());
    }
    unknown.sort_unstable();
    Err(other_build(&format!(
        "the database records migrations this build does not have ({})",
        unknown.join(", ")
    )))
}

/// Fails when an applied migration's recorded checksum differs from the
/// embedded body's. Runs after [`check_known`], so every recorded version is
/// one of `migrations`.
async fn check_checksums(
    db: &Db,
    migrations: &[(&'static str, &'static str)],
) -> Result<(), Error> {
    let rows = db
        .fetch_all("SELECT version, checksum FROM schema_migrations")
        .await
        .map_err(|e| Error::query("read schema_migrations", e))?;
    let mut recorded = HashMap::with_capacity(rows.len());
    for row in rows {
        let version: String = row
            .get("version")
            .map_err(|e| Error::query("scan schema_migrations", e))?;
        let sum: String = row
            .get("checksum")
            .map_err(|e| Error::query("scan schema_migrations", e))?;
        recorded.insert(version, sum);
    }
    for (version, body) in migrations {
        if let Some(sum) = recorded.get(*version) {
            if *sum != checksum(body) {
                return Err(Error::Message(format!(
                    "the database was made from a different version of migration {version}: \
                     in pre-alpha, recreate the data folder (`./dev reset`)"
                )));
            }
        }
    }
    Ok(())
}

async fn applied_versions(db: &Db) -> Result<HashSet<String>, Error> {
    let rows = db
        .fetch_all("SELECT version FROM schema_migrations")
        .await
        .map_err(|e| Error::query("read schema_migrations", e))?;
    let mut applied = HashSet::with_capacity(rows.len());
    for row in rows {
        let version: String = row
            .get("version")
            .map_err(|e| Error::query("scan schema_migrations", e))?;
        applied.insert(version);
    }
    Ok(applied)
}

/// Applies one migration in its own transaction and records it with its
/// checksum.
async fn apply_migration(db: &Db, version: &str, body: &str) -> Result<(), Error> {
    let mut tx = db
        .begin()
        .await
        .map_err(|e| Error::query(format!("begin migration {version}"), e))?;

    // Migrations hold several statements, so they need the raw multi-statement
    // executor rather than a prepared query.
    tx.execute_raw(body)
        .await
        .map_err(|e| Error::query(format!("apply migration {version}"), e))?;

    let insert = tx
        .query(
            "INSERT INTO schema_migrations (version, applied_at, checksum) \
             VALUES (?, CURRENT_TIMESTAMP, ?)",
        )
        .bind(version)
        .bind(checksum(body));
    tx.execute(insert)
        .await
        .map_err(|e| Error::query(format!("record migration {version}"), e))?;

    tx.commit()
        .await
        .map_err(|e| Error::query(format!("commit migration {version}"), e))?;
    Ok(())
}
