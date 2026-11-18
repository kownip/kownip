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
    #[test]
    fn schema_put_get_and_replace_versions() {
        let db = Arc::new(Database::sqlite_memory().unwrap());
        let s = Store::new(db.clone()).unwrap();
        Store::new(db.clone()).unwrap();
        assert_eq!(s.get(&sid("missing"), "1").unwrap(), None);
        s.put(&sid("a"), "1", "matroska", &[0, 255]).unwrap();
        assert_eq!(s.get(&sid("a"), "1").unwrap(), Some(vec![0, 255]));
        s.put(&sid("empty"), "1", "matroska", &[]).unwrap();
        assert_eq!(s.get(&sid("empty"), "1").unwrap(), Some(vec![]));
        s.put(&sid("b"), "1", "matroska", b"other").unwrap();
        s.put(&sid("a"), "2", "matroska", b"two").unwrap();
        s.put(&sid("a"), "2", "webm", b"updated").unwrap();
        assert_eq!(s.get(&sid("a"), "1").unwrap(), None);
        assert_eq!(s.get(&sid("a"), "2").unwrap(), Some(b"updated".to_vec()));
        assert_eq!(s.get(&sid("b"), "1").unwrap(), Some(b"other".to_vec()));
    }
    #[test]
    fn newer_and_older_schema() {
        for version in [-1, 0, 1, 2] {
            let db = Arc::new(Database::sqlite_memory().unwrap());
            {
                let mut conn = db.lock();
                conn.execute(
                    "CREATE TABLE vod_index_meta (schema_version INTEGER NOT NULL)",
                    &[],
                )
                .unwrap();
                conn.execute(
                    &format!("INSERT INTO vod_index_meta VALUES ({version})"),
                    &[],
                )
                .unwrap();
            }
            let result = Store::new(db.clone());
            if version > 1 {
                assert!(result.err().unwrap().is(&ERR_SCHEMA_TOO_NEW));
            } else if version < 0 {
                assert!(result.is_err());
            } else {
                let store = result.unwrap();
                store.put(&sid("a"), "v", "mkv", b"ok").unwrap();
                assert_eq!(store.get(&sid("a"), "v").unwrap(), Some(b"ok".to_vec()));
            }
        }
    }
    #[test]
    fn concurrent_writers_leave_one_version() {
        let s = store();
        let workers: Vec<_> = (0..8)
            .map(|i| {
                let s = s.clone();
                std::thread::spawn(move || {
                    for n in 0..20 {
                        let version = format!("{i}-{n}");
                        s.put(&sid("shared"), &version, "matroska", version.as_bytes())
                            .unwrap();
                        let id = sid(&i.to_string());
                        s.put(&id, &version, "matroska", version.as_bytes())
                            .unwrap();
                        assert_eq!(s.get(&id, &version).unwrap(), Some(version.into_bytes()));
                    }
                })
            })
            .collect();
        for worker in workers {
            worker.join().unwrap();
        }
        let count = s
            .database()
            .lock()
            .query_one(
                "SELECT COUNT(*) FROM vod_index WHERE id = 'shared'",
                &[],
                &[Column::Int64],
            )
            .unwrap()
            .unwrap();
        assert_eq!(count, vec![Value::Int(1)]);
    }
    #[test]
    fn non_utf8_ids_round_trip_as_text() {
        let s = store();
        let id = Id::from(&b"movie-\xff.mkv"[..]);
        s.put(&id, "v1", "matroska", b"blob").unwrap();
        assert_eq!(s.get(&id, "v1").unwrap(), Some(b"blob".to_vec()));
        s.put(&id, "v2", "matroska", b"blob2").unwrap();
        assert_eq!(s.get(&id, "v1").unwrap(), None);
        assert_eq!(s.get(&id, "v2").unwrap(), Some(b"blob2".to_vec()));
        // The ID is stored as TEXT with its exact bytes, which is what Go's
        // string binding writes; a BLOB would not compare equal to this cast.
        let count = s
            .database()
            .lock()
            .query_one(
                "SELECT COUNT(*) FROM vod_index WHERE id = CAST(x'6d6f7669652dff2e6d6b76' AS TEXT)",
                &[],
                &[Column::Int64],
            )
            .unwrap()
            .unwrap();
        assert_eq!(count, vec![Value::Int(1)]);
    }

    #[test]
    fn closed_database_returns_errors() {
        let s = store();
        s.database().close();
        assert!(s.get(&sid("a"), "v").is_err());
        assert!(s.put(&sid("a"), "v", "mkv", b"x").is_err());
        assert!(Store::new(s.database().clone()).is_err());
    }
    #[test]
    fn restart_preserves_index() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("index.db");
        let store = Store::new(Arc::new(Database::sqlite(&path).unwrap())).unwrap();
        store.put(&sid("a"), "v1", "mkv", b"index").unwrap();
        drop(store);
        let reopened = Store::new(Arc::new(Database::sqlite(&path).unwrap())).unwrap();
        assert_eq!(
            reopened.get(&sid("a"), "v1").unwrap(),
            Some(b"index".to_vec())
        );
    }
}
