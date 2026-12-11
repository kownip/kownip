//! Database tier for transcoded init segments.
use super::initcache::{self, Key, Store, MAX_INIT_SIZE};
use crate::{
    database::{Column, Database, Dialect, Value},
    error::{Error, Result},
    transcode::log::Logger,
};
use std::{
    sync::Arc,
    time::{SystemTime, UNIX_EPOCH},
};

sentinel!(pub ERR_SCHEMA_TOO_NEW, "initcache: database schema is newer than this build");
const DEFAULT_TTL: i64 = 30 * 24 * 60 * 60 * 1_000_000_000;
const DEFAULT_MAX_ROWS: i64 = 10_000;
#[derive(Default)]
pub struct Config {
    /// Nanoseconds; zero selects the thirty-day default.
    pub ttl: i64,
    pub max_rows: i64,
    pub now: Option<Arc<dyn Fn() -> i64 + Send + Sync>>,
    /// Receives the sweep and corrupt-row lines; `None` is the default logger
    /// (stderr at Info), not silence.
    pub logger: Option<Logger>,
}
pub struct Sql {
    db: Arc<Database>,
    ttl: i64,
    max_rows: i64,
    now: Arc<dyn Fn() -> i64 + Send + Sync>,
    logger: Logger,
}
fn contextual(prefix: &str, error: Error) -> Error {
    Error::wrap(format!("{prefix}: {error}"), &error)
}
impl Sql {
    pub fn new(db: Arc<Database>, config: Config) -> Result<Self> {
        if config.ttl < 0 {
            return Err(Error::new(format!(
                "initcache: negative TTL {} ns",
                config.ttl
            )));
        }
        if config.max_rows < 0 {
            return Err(Error::new(format!(
                "initcache: negative MaxRows {}",
                config.max_rows
            )));
        }
        let store = Self {
            db,
            ttl: if config.ttl == 0 {
                DEFAULT_TTL
            } else {
                config.ttl
            },
            max_rows: if config.max_rows == 0 {
                DEFAULT_MAX_ROWS
            } else {
                config.max_rows
            },
            now: config.now.unwrap_or_else(|| {
                Arc::new(|| {
                    SystemTime::now()
                        .duration_since(UNIX_EPOCH)
                        .unwrap_or_default()
                        .as_nanos() as i64
                })
            }),
            logger: config.logger.unwrap_or_default(),
        };
        {
            let mut conn = store.db.lock();
            conn.execute("CREATE TABLE IF NOT EXISTS vod_transcode_init_meta (schema_version INTEGER NOT NULL)", &[]).map_err(|e| contextual("initcache: create metadata table", e))?;
            let row = conn
                .query_one(
                    "SELECT schema_version FROM vod_transcode_init_meta LIMIT 1",
                    &[],
                    &[Column::Int32],
                )
                .map_err(|e| contextual("initcache: read schema version", e))?;
            let create = format!("CREATE TABLE IF NOT EXISTS vod_transcode_init (key TEXT PRIMARY KEY, init {} NOT NULL, created_at {} NOT NULL)", store.db.dialect().blob_type(), store.db.dialect().int64_type());
            let mut migrate = false;
            if let Some(row) = row {
                let Value::Int(version) = row[0] else {
                    unreachable!()
                };
                if version > 1 {
                    return Err(Error::wrap(
                        format!(
                            "{}: database {version}, build 1",
                            ERR_SCHEMA_TOO_NEW.message()
                        ),
                        &ERR_SCHEMA_TOO_NEW,
                    ));
                }
                if version < 0 {
                    return Err(Error::new(format!(
                        "initcache: invalid schema version {version}"
                    )));
                }
                migrate = version == 0;
            } else {
                conn.execute(
                    "INSERT INTO vod_transcode_init_meta (schema_version) VALUES (1)",
                    &[],
                )
                .map_err(|e| contextual("initcache: record schema version", e))?;
            }
            conn.execute(&create, &[])
                .map_err(|e| contextual("initcache: create init table", e))?;
            conn.execute("CREATE INDEX IF NOT EXISTS vod_transcode_init_created_idx ON vod_transcode_init (created_at)", &[]).map_err(|e| contextual("initcache: create created_at index", e))?;
            if migrate {
                conn.execute("UPDATE vod_transcode_init_meta SET schema_version = 1", &[])
                    .map_err(|e| contextual("initcache: update schema version", e))?;
            }
        }
        store
            .sweep("")
            .map_err(|e| contextual("initcache: sweep on open", e))?;
        Ok(store)
    }
    fn cutoff(&self) -> i64 {
        (self.now)().wrapping_sub(self.ttl)
    }
    fn sweep(&self, keep: &str) -> Result<()> {
        let d = self.db.dialect();
        let mut conn = self.db.lock();
        conn.execute(
            &format!(
                "DELETE FROM vod_transcode_init WHERE created_at < {}",
                d.placeholder(1)
            ),
            &[Value::Int(self.cutoff())],
        )?;
        if keep.is_empty() {
            conn.execute(&format!("DELETE FROM vod_transcode_init WHERE key NOT IN (SELECT key FROM vod_transcode_init ORDER BY created_at DESC, key DESC LIMIT {})", d.placeholder(1)), &[Value::Int(self.max_rows)])?;
        } else {
            let sql = format!("DELETE FROM vod_transcode_init WHERE key <> {} AND key NOT IN (SELECT key FROM vod_transcode_init WHERE key <> {} ORDER BY created_at DESC, key DESC LIMIT {})", d.placeholder(1), if d == Dialect::Postgres { d.placeholder(1) } else { d.placeholder(2) }, if d == Dialect::Postgres { d.placeholder(2) } else { d.placeholder(3) });
            let args = if d == Dialect::Postgres {
                vec![Value::Text(keep.into()), Value::Int(self.max_rows - 1)]
            } else {
                vec![
                    Value::Text(keep.into()),
                    Value::Text(keep.into()),
                    Value::Int(self.max_rows - 1),
                ]
            };
            conn.execute(&sql, &args)?;
        }
        Ok(())
    }
}
impl Store for Sql {
    fn get(&self, key: &Key) -> Result<Option<Vec<u8>>> {
        let d = self.db.dialect();
        let hash = key.hash();
        let mut conn = self.db.lock();
        let sql = format!(
            "SELECT init, created_at FROM vod_transcode_init WHERE key = {}",
            d.placeholder(1)
        );
        let Some(row) = conn.query_one(
            &sql,
            &[Value::Text(hash.clone())],
            &[Column::Blob, Column::Int64],
        )?
        else {
            return Ok(None);
        };
        let [Value::Blob(init), Value::Int(created)]: [Value; 2] = row.try_into().unwrap() else {
            unreachable!()
        };
        let cutoff = self.cutoff();
        if created < cutoff {
            let sql = format!(
                "DELETE FROM vod_transcode_init WHERE key = {} AND created_at < {}",
                d.placeholder(1),
                d.placeholder(2)
            );
            if let Err(error) = conn.execute(&sql, &[Value::Text(hash), Value::Int(cutoff)]) {
                self.logger.debug(
                    "initcache: delete expired init",
                    &crate::transcode::log::attr("err", error.message()),
                );
            }
            return Ok(None);
        }
        if init.is_empty() || init.len() > MAX_INIT_SIZE {
            self.logger.debug(
                "initcache: corrupt init row",
                &format!(
                    "{} {}",
                    crate::transcode::log::attr("key", &hash),
                    crate::transcode::log::attr_int("bytes", init.len() as i64)
                ),
            );
            return Ok(None);
        }
        Ok(Some(init))
    }
    fn pin(&self, key: &Key, init: &[u8]) -> Result<(Vec<u8>, bool)> {
        initcache::validate(init)?;
        let hash = key.hash();
        let d = self.db.dialect();
        let (pinned, stored) = {
            let mut conn = self.db.lock();
            let sql = format!("DELETE FROM vod_transcode_init WHERE key = {} AND (length(init) = 0 OR length(init) > CAST({} AS BIGINT))", d.placeholder(1), d.placeholder(2));
            conn.execute(
                &sql,
                &[Value::Text(hash.clone()), Value::Int(MAX_INIT_SIZE as i64)],
            )?;
            let sql = format!("INSERT INTO vod_transcode_init (key, init, created_at) VALUES ({}, {}, {}) ON CONFLICT (key) DO NOTHING", d.placeholder(1), d.placeholder(2), d.placeholder(3));
            let count = conn.execute(
                &sql,
                &[
                    Value::Text(hash.clone()),
                    Value::Blob(init.into()),
                    Value::Int((self.now)()),
                ],
            )?;
            let sql = format!(
                "SELECT init FROM vod_transcode_init WHERE key = {}",
                d.placeholder(1)
            );
            let row = conn
                .query_one(&sql, &[Value::Text(hash.clone())], &[Column::Blob])?
                .ok_or_else(|| Error::new("initcache: pinned row disappeared"))?;
            let Value::Blob(value) = row.into_iter().next().unwrap() else {
                unreachable!()
            };
            if value.is_empty() {
                return Err(Error::new("initcache: pinned row is empty"));
            }
            (value, count > 0)
        };
        if let Err(error) = self.sweep(&hash) {
            self.logger.warn(
                "initcache: sweep after pin",
                &crate::transcode::log::attr("err", error.message()),
            );
        }
        Ok((pinned, stored))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::database::{Column, Value};
    use std::sync::atomic::{AtomicI64, Ordering};
    fn key(name: &str) -> Key {
        Key {
            stream: name.into(),
            ..Default::default()
        }
    }
    fn timed(db: Arc<Database>, time: Arc<AtomicI64>, ttl: i64, max_rows: i64) -> Sql {
        Sql::new(
            db,
            Config {
                ttl,
                max_rows,
                now: Some(Arc::new(move || time.load(Ordering::SeqCst))),
                ..Default::default()
            },
        )
        .unwrap()
    }

    fn init_rows(db: &Arc<Database>) -> i64 {
        let row = db
            .lock()
            .query_one(
                "SELECT COUNT(*) FROM vod_transcode_init",
                &[],
                &[Column::Int64],
            )
            .unwrap();
        match row.as_deref() {
            Some([Value::Int(n)]) => *n,
            other => panic!("COUNT(*) = {other:?}"),
        }
    }
}
