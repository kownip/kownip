//! Database tier for transcoded init segments.
use super::initcache::{self, Key, Store, MAX_INIT_SIZE};
use crate::{
    database::{Column, Database, Dialect, Value},
    error::{Error, Result},
    transcode::log::{duration_string, Logger},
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
    /// Receives the sweep and corrupt-row lines; `None` is Go's
    /// `slog.Default()` (stderr at Info), not silence.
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
                "initcache: negative TTL {}",
                duration_string(config.ttl)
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
            // Go logs the failed delete at Debug and still reports a miss.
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
    #[test]
    fn schema_creation_migration_and_bad_config() {
        let db = Arc::new(Database::sqlite_memory().unwrap());
        let time = Arc::new(AtomicI64::new(10_000));
        let first = timed(db.clone(), time.clone(), 100, 3);
        // TestNewSQLCreatesSchemaOnFirstUse: both tables, the created_at index
        // and the schema version are present after the first New.
        for (sql, want) in [
            (
                "SELECT COUNT(*) FROM sqlite_master WHERE type = 'table' AND name = 'vod_transcode_init'",
                1,
            ),
            (
                "SELECT COUNT(*) FROM sqlite_master WHERE type = 'table' AND name = 'vod_transcode_init_meta'",
                1,
            ),
            (
                "SELECT COUNT(*) FROM sqlite_master WHERE type = 'index' AND name = 'vod_transcode_init_created_idx'",
                1,
            ),
        ] {
            let row = db.lock().query_one(sql, &[], &[Column::Int64]).unwrap();
            assert_eq!(
                row.as_deref(),
                Some(&[Value::Int(want)][..]),
                "schema object missing: {sql}"
            );
        }
        let row = db
            .lock()
            .query_one(
                "SELECT schema_version FROM vod_transcode_init_meta",
                &[],
                &[Column::Int64],
            )
            .unwrap();
        assert_eq!(row.as_deref(), Some(&[Value::Int(1)][..]), "schema_version");
        let second = timed(db.clone(), time.clone(), 100, 3);
        first.pin(&key("a"), b"init").unwrap();
        assert_eq!(second.get(&key("a")).unwrap(), Some(b"init".to_vec()));
        assert!(Sql::new(
            db.clone(),
            Config {
                ttl: -1,
                ..Default::default()
            }
        )
        .is_err());
        assert!(Sql::new(
            db,
            Config {
                max_rows: -1,
                ..Default::default()
            }
        )
        .is_err());
        for version in [-1, 0, 1, 2] {
            let db = Arc::new(Database::sqlite_memory().unwrap());
            {
                let mut conn = db.lock();
                conn.execute(
                    "CREATE TABLE vod_transcode_init_meta (schema_version INTEGER NOT NULL)",
                    &[],
                )
                .unwrap();
                conn.execute(
                    &format!("INSERT INTO vod_transcode_init_meta VALUES ({version})"),
                    &[],
                )
                .unwrap();
            }
            let result = Sql::new(db, Config::default());
            if version > 1 {
                assert!(result.err().unwrap().is(&ERR_SCHEMA_TOO_NEW));
            } else if version < 0 {
                assert!(result.is_err());
            } else {
                assert!(result.unwrap().pin(&key("a"), b"init").unwrap().1);
            }
        }
    }
    #[test]
    fn ttl_boundary_sweep_and_repin() {
        let db = Arc::new(Database::sqlite_memory().unwrap());
        let time = Arc::new(AtomicI64::new(10_000));
        let store = timed(db.clone(), time.clone(), 100, 3);
        store.pin(&key("a"), b"init").unwrap();
        time.store(10_100, Ordering::SeqCst);
        assert_eq!(store.get(&key("a")).unwrap(), Some(b"init".to_vec()));
        time.store(10_101, Ordering::SeqCst);
        assert_eq!(store.get(&key("a")).unwrap(), None);
        assert!(store.pin(&key("a"), b"new").unwrap().1);
        store.pin(&key("b"), b"old").unwrap();
        time.store(10_202, Ordering::SeqCst);
        let restarted = timed(db.clone(), time, 100, 3);
        assert_eq!(restarted.get(&key("a")).unwrap(), None);
        assert_eq!(restarted.get(&key("b")).unwrap(), None);
        // The sweep runs once at open, not only on the first Get.
        assert_eq!(init_rows(&db), 0, "expired rows survived NewSQL");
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
    #[test]
    fn row_cap_and_tied_clock_keep_last_pin() {
        let db = Arc::new(Database::sqlite_memory().unwrap());
        let time = Arc::new(AtomicI64::new(10_000));
        let store = timed(db.clone(), time.clone(), 1000, 3);
        for i in 0..6 {
            store.pin(&key(&i.to_string()), &[i]).unwrap();
            time.fetch_add(1, Ordering::SeqCst);
        }
        assert_eq!(init_rows(&db), 3, "row cap left the wrong number of rows");
        for i in 0..6 {
            assert_eq!(store.get(&key(&i.to_string())).unwrap().is_some(), i >= 3);
        }
        let db = Arc::new(Database::sqlite_memory().unwrap());
        let store = timed(db, time, 1000, 1);
        store.pin(&key("first"), b"1").unwrap();
        store.pin(&key("second"), b"2").unwrap();
        assert_eq!(store.get(&key("second")).unwrap(), Some(b"2".to_vec()));
        assert_eq!(store.get(&key("first")).unwrap(), None);
    }
    #[test]
    fn corrupt_rows_are_misses_and_do_not_win() {
        let db = Arc::new(Database::sqlite_memory().unwrap());
        let time = Arc::new(AtomicI64::new(10_000));
        let store = timed(db.clone(), time, 1000, 5);
        for data in [vec![], vec![0; MAX_INIT_SIZE + 1]] {
            let k = key("corrupt");
            {
                let mut conn = db.lock();
                conn.execute("INSERT OR REPLACE INTO vod_transcode_init (key,init,created_at) VALUES (?,?,?)", &[Value::Text(k.hash()), Value::Blob(data), Value::Int(10_000)]).unwrap();
            }
            assert_eq!(store.get(&k).unwrap(), None);
            assert_eq!(store.pin(&k, b"good").unwrap(), (b"good".to_vec(), true));
        }
        assert!(store
            .pin(&key("empty"), b"")
            .unwrap_err()
            .is(&initcache::ERR_EMPTY_INIT));
        assert!(store
            .pin(&key("large"), &vec![0; MAX_INIT_SIZE + 1])
            .unwrap_err()
            .is(&initcache::ERR_INIT_TOO_LARGE));
    }
    #[test]
    fn corrupt_rows_are_logged_at_debug() {
        // Go's SQLConfig.Logger receives "initcache: corrupt init row" with
        // the key and byte count; the tiered cache treats it as a miss.
        let db = Arc::new(Database::sqlite_memory().unwrap());
        let time = Arc::new(AtomicI64::new(10_000));
        let logs = Arc::new(std::sync::Mutex::new(Vec::new()));
        let sink = logs.clone();
        let logger =
            crate::transcode::log::Logger::new(Arc::new(move |level: &str, message: &str| {
                sink.lock().unwrap().push(format!("{level} {message}"));
            }));
        let store = Sql::new(
            db.clone(),
            Config {
                ttl: 1000,
                max_rows: 5,
                now: Some(Arc::new(move || time.load(Ordering::SeqCst))),
                logger: Some(logger),
            },
        )
        .unwrap();
        let k = key("corrupt");
        {
            let mut conn = db.lock();
            conn.execute(
                "INSERT OR REPLACE INTO vod_transcode_init (key,init,created_at) VALUES (?,?,?)",
                &[
                    Value::Text(k.hash()),
                    Value::Blob(vec![]),
                    Value::Int(10_000),
                ],
            )
            .unwrap();
        }
        assert_eq!(store.get(&k).unwrap(), None);
        let logs = logs.lock().unwrap();
        assert_eq!(logs.len(), 1, "{logs:?}");
        assert_eq!(
            logs[0],
            format!("DEBUG initcache: corrupt init row key={} bytes=0", k.hash())
        );
    }
    #[test]
    fn concurrent_first_writer_wins() {
        let db = Arc::new(Database::sqlite_memory().unwrap());
        let store = Arc::new(Sql::new(db, Config::default()).unwrap());
        let threads: Vec<_> = (0..16)
            .map(|i| {
                let store = store.clone();
                std::thread::spawn(move || store.pin(&key("a"), &[i]).unwrap())
            })
            .collect();
        let values: Vec<_> = threads.into_iter().map(|t| t.join().unwrap()).collect();
        assert_eq!(values.iter().filter(|v| v.1).count(), 1);
        assert!(values.iter().all(|v| v.0 == values[0].0));
    }
    #[test]
    fn tiered_cache_survives_restart_and_eviction() {
        let db = Arc::new(Database::sqlite_memory().unwrap());
        let sql = Arc::new(Sql::new(db, Config::default()).unwrap());
        let tier =
            initcache::Tiered::new(Some(Arc::new(initcache::Memory::new(1))), Some(sql.clone()));
        assert!(tier.pin(&key("a"), b"one").unwrap().1);
        tier.pin(&key("b"), b"two").unwrap();
        assert_eq!(tier.get(&key("a")).unwrap(), Some(b"one".to_vec()));
        let restarted = initcache::Tiered::new(None, Some(sql));
        assert_eq!(
            restarted.pin(&key("a"), b"different").unwrap(),
            (b"one".to_vec(), false)
        );
    }
    #[test]
    fn closed_database_and_duration_format() {
        let db = Arc::new(Database::sqlite_memory().unwrap());
        let store = Sql::new(db.clone(), Config::default()).unwrap();
        db.close();
        assert!(store.get(&key("a")).is_err());
        assert!(store.pin(&key("a"), b"x").is_err());
        for (n, expected) in [
            (-1, "-1ns"),
            (-1500, "-1.5µs"),
            (-1_250_000, "-1.25ms"),
            (-3_661_125_000_000, "-1h1m1.125s"),
        ] {
            assert_eq!(duration_string(n), expected);
        }
    }
    #[test]
    fn first_writer_wins_across_separate_connections() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("init.db");
        let a = Arc::new(
            Sql::new(
                Arc::new(Database::sqlite(&path).unwrap()),
                Config::default(),
            )
            .unwrap(),
        );
        let b = Arc::new(
            Sql::new(
                Arc::new(Database::sqlite(&path).unwrap()),
                Config::default(),
            )
            .unwrap(),
        );
        let threads: Vec<_> = (0..16)
            .map(|i| {
                let s = if i % 2 == 0 { a.clone() } else { b.clone() };
                std::thread::spawn(move || s.pin(&key("shared"), &[i]).unwrap())
            })
            .collect();
        let results: Vec<_> = threads.into_iter().map(|t| t.join().unwrap()).collect();
        assert_eq!(results.iter().filter(|v| v.1).count(), 1);
        assert!(results.iter().all(|v| v.0 == results[0].0));
    }
}
