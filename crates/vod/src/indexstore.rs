//! Persistent Matroska index blobs shared across engine instances.
use crate::{
    database::{Column, Database, Dialect, Value},
    error::{Error, Result},
    source::Id,
};
use std::{
    sync::Arc,
    time::{SystemTime, UNIX_EPOCH},
};

sentinel!(pub ERR_SCHEMA_TOO_NEW, "indexstore: database schema is newer than this build");
pub const SCHEMA_VERSION: i64 = 1;

pub trait IndexStore: Send + Sync {
    /// `id` carries the item ID bytes, including a non-UTF-8 Unix name.
    fn get(&self, id: &Id, version: &str) -> Result<Option<Vec<u8>>>;
    fn put(&self, id: &Id, version: &str, format: &str, blob: &[u8]) -> Result<()>;
}
pub struct Store {
    db: Arc<Database>,
}
fn contextual(prefix: &str, error: Error) -> Error {
    Error::wrap(format!("{prefix}: {error}"), &error)
}
impl Store {
    pub fn new(db: Arc<Database>) -> Result<Self> {
        let mut conn = db.lock();
        conn.execute(
            "CREATE TABLE IF NOT EXISTS vod_index_meta (schema_version INTEGER NOT NULL)",
            &[],
        )
        .map_err(|e| contextual("indexstore: create metadata table", e))?;
        let version = conn
            .query_one(
                "SELECT schema_version FROM vod_index_meta LIMIT 1",
                &[],
                &[Column::Int32],
            )
            .map_err(|e| contextual("indexstore: read schema version", e))?;
        let create = format!("CREATE TABLE IF NOT EXISTS vod_index (id TEXT NOT NULL, version TEXT NOT NULL, format TEXT NOT NULL, blob {} NOT NULL, created_at {} NOT NULL, PRIMARY KEY (id, version))", db.dialect().blob_type(), db.dialect().int64_type());
        if let Some(row) = version {
            let Value::Int(version) = row[0] else {
                unreachable!()
            };
            if version > SCHEMA_VERSION {
                return Err(Error::wrap(
                    format!(
                        "{}: database {version}, build {SCHEMA_VERSION}",
                        ERR_SCHEMA_TOO_NEW.message()
                    ),
                    &ERR_SCHEMA_TOO_NEW,
                ));
            }
            if version < 0 {
                return Err(Error::new(format!(
                    "indexstore: invalid schema version {version}"
                )));
            }
            if version < SCHEMA_VERSION {
                conn.execute(&create, &[])
                    .map_err(|e| contextual("indexstore: migrate schema 0", e))?;
                conn.execute("UPDATE vod_index_meta SET schema_version = 1", &[])
                    .map_err(|e| contextual("indexstore: update schema version", e))?;
            }
        } else {
            conn.execute(
                "INSERT INTO vod_index_meta (schema_version) VALUES (1)",
                &[],
            )
            .map_err(|e| contextual("indexstore: record schema version", e))?;
        }
        conn.execute(&create, &[])
            .map_err(|e| contextual("indexstore: create index table", e))?;
        drop(conn);
        Ok(Self { db })
    }
    pub fn database(&self) -> &Arc<Database> {
        &self.db
    }
}
/// The id column is TEXT in Go's schema (and can hold non-UTF-8 bytes on
/// SQLite). SQLite stores a parameter with its own storage class, so the ID is
/// bound as a BLOB and cast back to TEXT: `CAST(x'ff' AS TEXT)` is the same
/// one-byte text value Go writes, keeping Go/Rust rows interchangeable.
fn sqlite_id(id: &Id) -> Value {
    Value::Blob(id.as_bytes().to_vec())
}

/// PostgreSQL text cannot hold invalid UTF-8; Go's driver fails such a query
/// and the engine treats the index as a miss, so this reports the same outcome
/// before reaching the server.
fn postgres_id(id: &Id) -> Result<String> {
    id.as_str().map(str::to_string).ok_or_else(|| {
        Error::new("indexstore: postgres: id is not valid UTF-8 (the server rejects it)")
    })
}

impl Store {
    fn id_arg(&self, id: &Id) -> Result<Value> {
        match self.db.dialect() {
            Dialect::SQLite => Ok(sqlite_id(id)),
            Dialect::Postgres => Ok(Value::Text(postgres_id(id)?)),
        }
    }
}

impl IndexStore for Store {
    fn get(&self, id: &Id, version: &str) -> Result<Option<Vec<u8>>> {
        let d = self.db.dialect();
        let (id_sql, id_arg) = match d {
            Dialect::SQLite => ("CAST(? AS TEXT)".to_string(), sqlite_id(id)),
            Dialect::Postgres => (d.placeholder(1), Value::Text(postgres_id(id)?)),
        };
        let sql = format!(
            "SELECT blob FROM vod_index WHERE id = {id_sql} AND version = {}",
            d.placeholder(2)
        );
        let row = self.db.lock().query_one(
            &sql,
            &[id_arg, Value::Text(version.into())],
            &[Column::Blob],
        )?;
        Ok(row.map(|r| match r.into_iter().next().unwrap() {
            Value::Blob(b) => b,
            _ => unreachable!(),
        }))
    }
    fn put(&self, id: &Id, version: &str, format: &str, blob: &[u8]) -> Result<()> {
        let d = self.db.dialect();
        let id_arg = self.id_arg(id)?;
        let (id_sql, delete_id_sql) = match d {
            Dialect::SQLite => ("CAST(? AS TEXT)".to_string(), "CAST(? AS TEXT)".to_string()),
            Dialect::Postgres => (d.placeholder(1), d.placeholder(1)),
        };
        let delete = format!(
            "DELETE FROM vod_index WHERE id = {delete_id_sql} AND version <> {}",
            d.placeholder(2)
        );
        let excluded = if d == Dialect::Postgres {
            "EXCLUDED"
        } else {
            "excluded"
        };
        let insert = format!("INSERT INTO vod_index (id, version, format, blob, created_at) VALUES ({id_sql}, {}, {}, {}, {}) ON CONFLICT (id, version) DO UPDATE SET format = {excluded}.format, blob = {excluded}.blob, created_at = {excluded}.created_at", d.placeholder(2), d.placeholder(3), d.placeholder(4), d.placeholder(5));
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_err(|e| Error::new(e.to_string()))?
            .as_secs() as i64;
        let mut conn = self.db.lock();
        conn.execute("BEGIN", &[])?;
        let result = (|| {
            conn.execute(&delete, &[id_arg.clone(), Value::Text(version.into())])?;
            conn.execute(
                &insert,
                &[
                    id_arg,
                    Value::Text(version.into()),
                    Value::Text(format.into()),
                    Value::Blob(blob.into()),
                    Value::Int(now),
                ],
            )?;
            conn.execute("COMMIT", &[])?;
            Ok(())
        })();
        if result.is_err() {
            let _ = conn.execute("ROLLBACK", &[]);
        }
        result
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    fn store() -> Arc<Store> {
        Arc::new(Store::new(Arc::new(Database::sqlite_memory().unwrap())).unwrap())
    }
    fn sid(id: &str) -> Id {
        Id::from(id)
    }
}
