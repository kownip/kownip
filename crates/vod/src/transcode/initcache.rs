//! First-writer-wins cache for transcoded initialization segments.
use crate::transcode::log::Logger;
use crate::{error::Result, gofmt};
use sha2::{Digest, Sha256};
use std::{
    collections::{HashMap, VecDeque},
    sync::{Arc, Mutex},
};

sentinel!(pub ERR_MISMATCH, "initcache: init differs from the pinned one");
sentinel!(pub ERR_EMPTY_INIT, "initcache: init is empty");
sentinel!(pub ERR_INIT_TOO_LARGE, "initcache: init is larger than 1 MiB");
pub const MAX_INIT_SIZE: usize = 1 << 20;

#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub struct Key {
    pub stream: String,
    pub ffmpeg: String,
    pub args: String,
}
impl Key {
    pub fn hash(&self) -> String {
        let input = format!(
            "{} {} {}",
            gofmt::quote(&self.stream),
            gofmt::quote(&self.ffmpeg),
            gofmt::quote(&self.args)
        );
        format!("{:x}", Sha256::digest(input.as_bytes()))
    }
}
pub(super) fn validate(init: &[u8]) -> Result<()> {
    if init.is_empty() {
        return Err(ERR_EMPTY_INIT.clone());
    }
    if init.len() > MAX_INIT_SIZE {
        return Err(crate::error::Error::wrap(
            format!("{}: {} bytes", ERR_INIT_TOO_LARGE.message(), init.len()),
            &ERR_INIT_TOO_LARGE,
        ));
    }
    Ok(())
}
pub trait Store: Send + Sync {
    fn get(&self, key: &Key) -> Result<Option<Vec<u8>>>;
    fn pin(&self, key: &Key, init: &[u8]) -> Result<(Vec<u8>, bool)>;
}
#[derive(Default)]
struct State {
    items: HashMap<Key, Vec<u8>>,
    lru: VecDeque<Key>,
}
impl State {
    fn touch(&mut self, key: &Key) {
        if let Some(pos) = self.lru.iter().position(|k| k == key) {
            self.lru.remove(pos);
        }
        self.lru.push_front(key.clone());
    }
}
pub struct Memory {
    max_entries: usize,
    state: Mutex<State>,
}
impl Memory {
    pub fn new(max_entries: isize) -> Self {
        Self {
            max_entries: if max_entries <= 0 {
                4096
            } else {
                max_entries as usize
            },
            state: Mutex::new(State::default()),
        }
    }
}
impl Default for Memory {
    fn default() -> Self {
        Self::new(0)
    }
}
impl Store for Memory {
    fn get(&self, key: &Key) -> Result<Option<Vec<u8>>> {
        let mut state = self.state.lock().unwrap();
        let result = state.items.get(key).cloned();
        if result.is_some() {
            state.touch(key);
        }
        Ok(result)
    }
    fn pin(&self, key: &Key, init: &[u8]) -> Result<(Vec<u8>, bool)> {
        validate(init)?;
        let mut state = self.state.lock().unwrap();
        if let Some(existing) = state.items.get(key) {
            return Ok((existing.clone(), false));
        }
        state.items.insert(key.clone(), init.to_vec());
        state.touch(key);
        while state.items.len() > self.max_entries {
            let old = state.lru.pop_back().unwrap();
            state.items.remove(&old);
        }
        Ok((init.to_vec(), true))
    }
}
pub struct Tiered {
    pub memory: Arc<dyn Store>,
    pub database: Option<Arc<dyn Store>>,
    logger: Logger,
}
impl Tiered {
    pub fn new(memory: Option<Arc<dyn Store>>, database: Option<Arc<dyn Store>>) -> Self {
        Self::with_logger(memory, database, None)
    }
    /// Go's `NewTiered(mem, db, logger)`; `None` means `slog.Default()`.
    pub fn with_logger(
        memory: Option<Arc<dyn Store>>,
        database: Option<Arc<dyn Store>>,
        logger: Option<Logger>,
    ) -> Self {
        Self {
            memory: memory.unwrap_or_else(|| Arc::new(Memory::default())),
            database,
            logger: logger.unwrap_or_default(),
        }
    }
}
impl Store for Tiered {
    fn get(&self, key: &Key) -> Result<Option<Vec<u8>>> {
        match self.memory.get(key) {
            Ok(Some(value)) => return Ok(Some(value)),
            Ok(None) => {}
            Err(error) => self.logger.debug(
                "initcache: memory get",
                &crate::transcode::log::attr("err", error.message()),
            ),
        }
        let Some(db) = &self.database else {
            return Ok(None);
        };
        match db.get(key) {
            Ok(Some(value)) => {
                if let Err(error) = self.memory.pin(key, &value) {
                    self.logger.debug(
                        "initcache: memory pin after database hit",
                        &crate::transcode::log::attr("err", error.message()),
                    );
                }
                Ok(Some(value))
            }
            Ok(None) => Ok(None),
            Err(error) => {
                self.logger.warn(
                    "initcache: database get",
                    &crate::transcode::log::attr("err", error.message()),
                );
                Ok(None)
            }
        }
    }
    fn pin(&self, key: &Key, init: &[u8]) -> Result<(Vec<u8>, bool)> {
        validate(init)?;
        match self.memory.get(key) {
            Ok(Some(value)) => return Ok((value, false)),
            Ok(None) => {}
            Err(error) => self.logger.debug(
                "initcache: memory get",
                &crate::transcode::log::attr("err", error.message()),
            ),
        }
        if let Some(db) = &self.database {
            match db.pin(key, init) {
                Ok((value, stored)) => {
                    if let Err(error) = self.memory.pin(key, &value) {
                        self.logger.debug(
                            "initcache: memory pin after database pin",
                            &crate::transcode::log::attr("err", error.message()),
                        );
                    }
                    return Ok((value, stored));
                }
                Err(error) => self.logger.warn(
                    "initcache: database pin, falling back to memory",
                    &crate::transcode::log::attr("err", error.message()),
                ),
            }
        }
        self.memory.pin(key, init)
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    fn key(name: &str) -> Key {
        Key {
            stream: name.into(),
            ..Default::default()
        }
    }
    #[test]
    fn memory_first_writer_and_lru() {
        let m = Memory::new(2);
        assert!(m.get(&key("a")).unwrap().is_none());
        let mut input = b"first".to_vec();
        let (mut pinned, stored) = m.pin(&key("a"), &input).unwrap();
        assert!(stored);
        input[0] = b'X';
        pinned[0] = b'Y';
        assert_eq!(
            m.pin(&key("a"), b"second").unwrap(),
            (b"first".to_vec(), false)
        );
        m.pin(&key("b"), b"b").unwrap();
        m.get(&key("a")).unwrap();
        m.pin(&key("c"), b"c").unwrap();
        assert!(m.get(&key("b")).unwrap().is_none());
        assert_eq!(m.get(&key("a")).unwrap().unwrap(), b"first");
        assert!(m.pin(&key("d"), b"").unwrap_err().is(&ERR_EMPTY_INIT));
        assert!(m
            .pin(&key("d"), &vec![0; MAX_INIT_SIZE + 1])
            .unwrap_err()
            .is(&ERR_INIT_TOO_LARGE));
    }
    #[test]
    fn memory_default_capacity() {
        // MaxEntries 0 means the documented default; the tier must still store.
        let m = Memory::default();
        assert!(m.pin(&key("a"), b"a").unwrap().1);
    }
    #[test]
    fn concurrent_pin_keeps_first_result() {
        let m = Arc::new(Memory::default());
        let workers: Vec<_> = (0..16)
            .map(|n| {
                let m = m.clone();
                std::thread::spawn(move || m.pin(&key("a"), &[n]).unwrap())
            })
            .collect();
        let results: Vec<_> = workers.into_iter().map(|t| t.join().unwrap()).collect();
        assert_eq!(results.iter().filter(|r| r.1).count(), 1);
        assert!(results.iter().all(|r| r.0 == results[0].0));
    }
    #[test]
    fn tiered_pins_database_before_memory() {
        let db = Arc::new(Memory::default());
        db.pin(&key("a"), b"persisted").unwrap();
        let tiered = Tiered::new(None, Some(db));
        assert_eq!(
            tiered.pin(&key("a"), b"new").unwrap(),
            (b"persisted".to_vec(), false)
        );
        assert_eq!(tiered.get(&key("a")).unwrap().unwrap(), b"persisted");
    }
    /// Port of `TestStoreContract` for the memory, SQL/SQLite and tiered
    /// backends (Postgres runs only with `VOD_TEST_POSTGRES_DSN`, in
    /// `database::tests`).
    #[test]
    fn store_contract() {
        let backends: Vec<(&str, Arc<dyn Store>)> = vec![
            ("memory", Arc::new(Memory::default())),
            ("sql/sqlite", {
                let db = Arc::new(crate::database::Database::sqlite_memory().unwrap());
                Arc::new(
                    crate::transcode::initcache_sql::Sql::new(
                        db,
                        crate::transcode::initcache_sql::Config::default(),
                    )
                    .unwrap(),
                )
            }),
            ("tiered/memory+sqlite", {
                let db = Arc::new(crate::database::Database::sqlite_memory().unwrap());
                let sql = Arc::new(
                    crate::transcode::initcache_sql::Sql::new(
                        db,
                        crate::transcode::initcache_sql::Config::default(),
                    )
                    .unwrap(),
                );
                Arc::new(Tiered::new(
                    Some(Arc::new(Memory::default())),
                    Some(sql as Arc<dyn Store>),
                )) as Arc<dyn Store>
            }),
        ];
        for (name, store) in backends {
            contract_case(name, store);
        }
    }

    fn contract_case(name: &str, st: Arc<dyn Store>) {
        let key = |suffix: &str| Key {
            stream: suffix.into(),
            ffmpeg: "8.1".into(),
            args: "a".into(),
        };
        // miss
        assert!(st.get(&key("missing")).unwrap().is_none(), "{name}: miss");
        // pin then get
        let want = b"\x00\x00\x00\x18ftyp";
        let (pinned, stored) = st.pin(&key("pin-get"), want).unwrap();
        assert!(stored, "{name}: first pin stored");
        assert_eq!(pinned, want, "{name}: pinned bytes");
        assert_eq!(
            st.get(&key("pin-get")).unwrap().as_deref(),
            Some(want.as_slice()),
            "{name}: get"
        );
        // first pin wins
        let first = b"first init";
        assert!(st.pin(&key("first-wins"), first).unwrap().1);
        let (pinned, stored) = st.pin(&key("first-wins"), b"other init").unwrap();
        assert!(!stored, "{name}: second pin must not store");
        assert_eq!(pinned, first, "{name}: second pin returns the first");
        // returned bytes are copies
        let mut input = b"original bytes".to_vec();
        let (mut pinned, _) = st.pin(&key("copies"), &input).unwrap();
        input.fill(b'X');
        pinned.fill(b'Y');
        let mut got = st.get(&key("copies")).unwrap().unwrap();
        assert_eq!(got, b"original bytes", "{name}: caller mutation leaked");
        got[0] = b'Z';
        assert_eq!(
            st.get(&key("copies")).unwrap().unwrap(),
            b"original bytes",
            "{name}: mutating a Get result changed the store"
        );
        // distinct keys are independent
        st.pin(&key("independent-a"), b"a").unwrap();
        st.pin(&key("independent-b"), b"b").unwrap();
        assert_eq!(
            st.get(&key("independent-a")).unwrap().unwrap(),
            b"a",
            "{name}: a"
        );
        assert_eq!(
            st.get(&key("independent-b")).unwrap().unwrap(),
            b"b",
            "{name}: b"
        );
        // empty and oversized inits are rejected
        assert!(st
            .pin(&key("invalid"), b"")
            .unwrap_err()
            .is(&ERR_EMPTY_INIT));
        assert!(st
            .pin(&key("invalid"), &vec![0; MAX_INIT_SIZE + 1])
            .unwrap_err()
            .is(&ERR_INIT_TOO_LARGE));
        assert!(st.get(&key("invalid")).unwrap().is_none());
        // concurrent pins choose one winner
        let key = key("concurrent");
        let results: Vec<_> = (0..8)
            .map(|n| {
                let st = st.clone();
                let key = key.clone();
                std::thread::spawn(move || {
                    let want = format!("init-{n}");
                    st.pin(&key, want.as_bytes()).unwrap()
                })
            })
            .collect();
        let results: Vec<_> = results.into_iter().map(|t| t.join().unwrap()).collect();
        assert_eq!(
            results.iter().filter(|(_, stored)| *stored).count(),
            1,
            "{name}: stored count"
        );
        assert!(results.iter().all(|(bytes, _)| bytes == &results[0].0));
        assert_eq!(
            st.get(&key).unwrap().as_deref(),
            Some(results[0].0.as_slice()),
            "{name}: concurrent result"
        );
    }

    #[test]
    fn tiered_logs_database_failures_and_falls_back() {
        struct Failing;
        impl Store for Failing {
            fn get(&self, _key: &Key) -> Result<Option<Vec<u8>>> {
                Err(crate::error::Error::new("initcache: no such table"))
            }
            fn pin(&self, _key: &Key, _init: &[u8]) -> Result<(Vec<u8>, bool)> {
                Err(crate::error::Error::new("initcache: no such table"))
            }
        }
        let logs = Arc::new(Mutex::new(Vec::new()));
        let sink = logs.clone();
        let logger = Logger::new(Arc::new(move |level: &str, message: &str| {
            sink.lock().unwrap().push(format!("{level} {message}"));
        }));
        let memory: Arc<dyn Store> = Arc::new(Memory::default());
        let rail = Tiered::with_logger(
            Some(memory.clone()),
            Some(Arc::new(Failing)),
            Some(logger.clone()),
        );
        let k = key("db-down");
        // Go: a database error is a logged miss, never an error to the caller.
        assert_eq!(rail.get(&k).unwrap(), None);
        {
            let logs = logs.lock().unwrap();
            assert_eq!(
                logs[0],
                "WARN initcache: database get err=\"initcache: no such table\""
            );
        }
        // A failed database Pin degrades to memory, which succeeds here.
        assert_eq!(rail.pin(&k, b"init").unwrap(), (b"init".to_vec(), true));
        {
            let logs = logs.lock().unwrap();
            assert_eq!(
                logs[1],
                "WARN initcache: database pin, falling back to memory err=\"initcache: no such table\""
            );
        }
        // A failed memory tier is a debug line, then the database is tried.
        let broken_memory = Tiered::with_logger(
            Some(Arc::new(Failing)),
            Some(Arc::new(Memory::default())),
            Some(logger.clone()),
        );
        assert_eq!(broken_memory.get(&k).unwrap(), None);
        {
            let logs = logs.lock().unwrap();
            assert_eq!(
                logs[2],
                "DEBUG initcache: memory get err=\"initcache: no such table\""
            );
        }
        // Only the memory tier failing on pin is surfaced.
        let broken = Tiered::with_logger(Some(Arc::new(Failing)), None, Some(logger));
        assert!(broken.pin(&key("x"), b"init").is_err());
    }

    #[test]
    fn key_hash_keeps_fields_separate() {
        let base = Key {
            stream: "s".into(),
            ffmpeg: "8.1".into(),
            args: "a".into(),
        };
        assert_eq!(base.hash(), base.clone().hash());
        assert_eq!(base.hash().len(), 64);
        assert!(base.hash().bytes().all(|b| b.is_ascii_hexdigit()));
        for other in [
            Key {
                stream: "s2".into(),
                ..base.clone()
            },
            Key {
                ffmpeg: "8.2".into(),
                ..base.clone()
            },
            Key {
                args: "b".into(),
                ..base.clone()
            },
        ] {
            assert_ne!(base.hash(), other.hash());
        }
        let left = Key {
            stream: "a".into(),
            ffmpeg: "bc".into(),
            args: "d".into(),
        };
        let right = Key {
            stream: "ab".into(),
            ffmpeg: "c".into(),
            args: "d".into(),
        };
        assert_ne!(left.hash(), right.hash());
    }
}
