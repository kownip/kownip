use super::*;
use crate::indexstore::IndexStore;
use crate::source::Id;
use std::{
    ffi::OsStr,
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicUsize, Ordering},
        Arc,
    },
};

/// The corpus files whose Go-written index blobs the parity tests compare.
const ORACLE_CORPUS_NAMES: [&str; 5] = [
    "avc_aac.mkv",
    "avc_aac_nocues.mkv",
    "avc_aac_subs.mkv",
    "avc_flac.mkv",
    "vp9_opus.mkv",
];
struct CountingStore {
    db: crate::indexstore::Store,
    gets: AtomicUsize,
    puts: AtomicUsize,
}
impl IndexStore for CountingStore {
    fn get(&self, id: &Id, version: &str) -> crate::error::Result<Option<Vec<u8>>> {
        self.gets.fetch_add(1, Ordering::SeqCst);
        self.db.get(id, version)
    }
    fn put(&self, id: &Id, version: &str, format: &str, bytes: &[u8]) -> crate::error::Result<()> {
        self.puts.fetch_add(1, Ordering::SeqCst);
        self.db.put(id, version, format, bytes)
    }
}
fn engine(corpus: &std::ffi::OsStr, store: Arc<CountingStore>) -> Arc<Engine> {
    let mut engine = Engine::new(
        Arc::new(crate::source::DirSource::new(
            corpus.to_string_lossy().into_owned(),
        )),
        4000,
    )
    .unwrap();
    engine.set_index_store(store);
    Arc::new(engine)
}
#[test]
fn persistent_index_restores_assets_and_media_bodies() {
    let Some(corpus) = std::env::var_os("VOD_TEST_CORPUS") else {
        return;
    };
    let db = Arc::new(crate::database::Database::sqlite_memory().unwrap());
    let store = Arc::new(CountingStore {
        db: crate::indexstore::Store::new(db).unwrap(),
        gets: AtomicUsize::new(0),
        puts: AtomicUsize::new(0),
    });
    let cold = engine(&corpus, store.clone());
    let path = "/hlsfmp4/avc_aac_subs.mkv/seg-1-v1-a1.m4s";
    let req = Request {
        method: "GET".into(),
        path: path.into(),
        ..Default::default()
    };
    let original = cold.handle_request(&req);
    assert_eq!(original.status, 200);
    cold.flush_index_writes();
    assert_eq!(
        (
            store.gets.load(Ordering::SeqCst),
            store.puts.load(Ordering::SeqCst),
            cold.index_stats(),
            cold.index_parse_count()
        ),
        (1, 1, (0, 1), 1)
    );
    let warm = engine(&corpus, store.clone());
    let lease = warm
        .load_asset(&crate::context::Context::background(), "avc_aac_subs.mkv")
        .unwrap();
    assert_eq!(warm.index_stats(), (1, 0));
    assert_eq!(warm.index_parse_count(), 0);
    assert_eq!(warm.counters.read_bytes(), (0, 0));
    assert_eq!(lease.asset().subtitle_docs.len(), 3);
    drop(lease);
    let response = warm.handle_request(&req);
    assert_eq!(
        (response.status, response.body),
        (original.status, original.body)
    );
    warm.flush_index_writes();
    assert_eq!(store.puts.load(Ordering::SeqCst), 1);
}

/// Copy a SQLite database (and any WAL sidecars) so a test can exercise it
/// without changing the file it was given.
fn copy_sqlite_db(source: &Path, destination: &Path) {
    std::fs::copy(source, destination).unwrap_or_else(|e| {
        panic!(
            "copy {} -> {}: {e}",
            source.display(),
            destination.display()
        )
    });
    for suffix in ["-wal", "-shm"] {
        let from = PathBuf::from(format!("{}{suffix}", source.display()));
        if from.exists() {
            let to = PathBuf::from(format!("{}{suffix}", destination.display()));
            std::fs::copy(&from, &to).unwrap_or_else(|e| panic!("copy {}: {e}", from.display()));
        }
    }
}

/// Open a database read-only. A parity oracle is evidence, not a cache: any
/// accidental write must fail instead of silently replacing the Go bytes with
/// Rust ones.
fn open_read_only(path: &Path) -> Arc<crate::database::Database> {
    let conn =
        rusqlite::Connection::open_with_flags(path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)
            .unwrap_or_else(|e| panic!("open {} read-only: {e}", path.display()));
    Arc::new(crate::database::Database::from_sqlite(conn))
}

/// The `(id, version)` rows an oracle database holds, for mismatch messages.
fn oracle_rows(path: &Path) -> Vec<String> {
    let Ok(conn) =
        rusqlite::Connection::open_with_flags(path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)
    else {
        return Vec::new();
    };
    let Ok(mut stmt) = conn.prepare("select id, version from vod_index order by id") else {
        return Vec::new();
    };
    let rows = stmt.query_map([], |row| {
        Ok(format!(
            "{}@{}",
            row.get::<_, String>(0)?,
            row.get::<_, String>(1)?
        ))
    });
    match rows {
        Ok(rows) => rows.map(|r| r.unwrap()).collect(),
        Err(_) => Vec::new(),
    }
}

/// The load hook reports the save, and `close` returns only after both.
#[test]
fn close_finishes_the_save_and_its_load_hook() {
    let Some(corpus) = std::env::var_os("VOD_TEST_CORPUS") else {
        return;
    };
    let mut engine = Engine::new(
        Arc::new(crate::source::DirSource::new(
            corpus.to_string_lossy().into_owned(),
        )),
        4000,
    )
    .unwrap();
    let store = Arc::new(
        crate::indexstore::Store::new(Arc::new(
            crate::database::Database::sqlite_memory().unwrap(),
        ))
        .unwrap(),
    );
    engine.set_index_store(store.clone());
    let events = Arc::new(std::sync::Mutex::new(Vec::new()));
    let seen = events.clone();
    engine.set_load_hook(Arc::new(move |event| {
        seen.lock().unwrap().push(event.clone());
    }));
    let ctx = crate::context::Context::background();
    for name in ["avc_aac.mkv", "avc_flac.mkv"] {
        drop(engine.load_asset(&ctx, name).unwrap());
    }
    assert!(!engine.close(None));

    let events = events.lock().unwrap();
    assert_eq!(events.len(), 2);
    for (event, name) in events.iter().zip(["avc_aac.mkv", "avc_flac.mkv"]) {
        assert_eq!(event.id, Id::from(name));
        assert_eq!(event.source, "parse");
        assert!(event.index_saved, "{name}");
        assert!(
            store.get(&event.id, &event.version).unwrap().is_some(),
            "{name}"
        );
    }
}

pub(super) fn sample_index_asset() -> Asset {
    Asset {
        id: "a.mkv".into(),
        version: String::new(),
        file_size: 1,
        mod_time: crate::gotime::Time::zero(),
        data: Vec::new(),
        frame_window: Vec::new(),
        has_stss: false,
        format: crate::media::FormatId::MKV,
        doc_type: b"matroska".to_vec(),
        tracks: vec![crate::media::Track::default()],
        duration_millis: 0,
        subtitle: None,
        subtitle_docs: std::collections::HashMap::new(),
        index_presence: Default::default(),
        mkv_lazy: None,
        frame_marks: Default::default(),
    }
}

/// The asset in `testdata/index/first-writer.bin`.
fn fixture_asset() -> Asset {
    let mut asset = sample_index_asset();
    let mut offset = 100;
    let frames = (0..40u32).map(|i| {
        let size = 900 + (i * i * 37) % 700;
        offset += size as u64 + 11;
        crate::media::Frame {
            offset: offset - size as u64,
            size,
            duration: 3003,
            pts_delay: (i % 3) * 3003,
            key_frame: (i % 12 == 0) as _,
        }
    });
    asset.tracks[0].frames = frames.collect();
    asset.tracks[0].frame_count = 40;
    asset.tracks[0].media_info.frame_duration_ns = 41_708_333;
    asset.tracks[0].uri = "film é.mkv".into();
    asset.duration_millis = 5338;
    asset.subtitle_docs.insert(
        2,
        crate::subtitles::Doc {
            header: b"WEBVTT".to_vec(),
            duration_ms: 5000,
            cues: vec![crate::subtitles::Cue {
                id: b"1".to_vec(),
                start_ms: 1000,
                end_ms: 2500,
                tail: b"\nhello\n\n".to_vec(),
            }],
        },
    );
    asset
}

/// A stored blob of this format and parser version: the reader must keep
/// reading it until a version changes, and the writer must keep writing the
/// same payload. A new format or parser version makes it stale: record it
/// again with `RECORD_INDEX_FIXTURE=1 cargo test reads_a_stored_blob`. (Format
/// 4, V-S2, replaced the fixture of the writer before `flate2`: rows of format
/// 3 are re-parsed anyway.)
#[test]
fn reads_a_stored_blob_of_this_format() {
    let want = fixture_asset();
    let path = concat!(env!("CARGO_MANIFEST_DIR"), "/testdata/index/stored.bin");
    if std::env::var_os("RECORD_INDEX_FIXTURE").is_some() {
        std::fs::write(path, encode_index(&want).unwrap()).unwrap();
    }
    let got = decode_index(&std::fs::read(path).unwrap()).unwrap();
    assert_eq!(got.id, want.id);
    assert_eq!(got.duration_millis, want.duration_millis);
    assert_eq!(got.tracks, want.tracks);
    assert_eq!(got.subtitle_docs, want.subtitle_docs);
    assert_eq!(
        encode_index_payload(&got).unwrap(),
        encode_index_payload(&want).unwrap()
    );
}

/// Compares the field stream of each row with the one of the same file, and
/// with the one of the decoded row (which shows the nil-vs-empty wire bits).
fn compare_go_written_rows(path: &Path, corpus: &OsStr) -> usize {
    let conn =
        rusqlite::Connection::open_with_flags(path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)
            .unwrap_or_else(|e| panic!("open {} read-only: {e}", path.display()));
    let engine = Engine::new(
        Arc::new(crate::source::DirSource::new(
            corpus.to_string_lossy().into_owned(),
        )),
        4000,
    )
    .unwrap();
    let mut compared = 0;
    for name in ORACLE_CORPUS_NAMES {
        let mut stmt = conn
            .prepare("select blob from vod_index where id = ?1")
            .unwrap();
        let stored: Vec<u8> = match stmt.query_row([name], |row| row.get(0)) {
            Ok(b) => b,
            Err(rusqlite::Error::QueryReturnedNoRows) => continue,
            Err(e) => panic!("{name}: {e}"),
        };
        let lease = engine
            .load_asset(&crate::context::Context::background(), name)
            .unwrap();
        let asset = lease.asset();
        // nil vs empty: Go's wire bits must survive Rust's decoder, so an
        // empty-but-non-nil table cannot collapse into nil on re-encode.
        let decoded = decode_index(&stored)
            .unwrap_or_else(|e| panic!("{name}: Rust cannot decode the Go-written blob: {e}"));
        assert!(
            decoded.index_presence.tracks.is_some(),
            "{name}: decoded Go blob lost the track-table nil/empty bit"
        );
        let payload = encode_index_payload(asset).unwrap();
        let mut decoder = flate2::read::ZlibDecoder::new(&stored[20..]);
        let mut go_payload = Vec::new();
        std::io::Read::read_to_end(&mut decoder, &mut go_payload).unwrap();
        assert_eq!(
            payload, go_payload,
            "{name}: uncompressed field stream differs from Go's blob"
        );
        assert_eq!(
            encode_index_payload(&decoded).unwrap(),
            go_payload,
            "{name}: Go-written nil/empty bits did not survive decode/re-encode"
        );
        compared += 1;
    }
    compared
}

// ---------------------------------------------------------------------------
// Cross-implementation database interop (plan Task B item 5, V5-V7).
//
// The Go side of these checks is an out-of-tree overlay test driven by
// `tests/`-style shell commands; these are its Rust counterparts. Every test
// returns unless its environment is set, so the ordinary suite is unchanged.
//
//   VOD_TEST_GO_INDEX_DB          a SQLite database the Go binary wrote
//                                 (`-index-db`) after loading every corpus MKV
//   VOD_TEST_INTEROP_PG_SCHEMA    an existing Postgres schema the Go side wrote
//   VOD_TEST_INTEROP_PG_WRITE_SCHEMA
//                                 an existing, empty Postgres schema to write
//   VOD_TEST_INTEROP_IN / _OUT    the exchange JSON both sides write and read
//   VOD_TEST_POSTGRES_DSN         the DSN (same as the other Postgres tests)
// ---------------------------------------------------------------------------

/// The artifact set both sides request for every MKV in the interop checks.
const INTEROP_ARTIFACTS: [(&str, &str); 12] = [
    ("hls", "master.m3u8"),
    ("hls", "index.m3u8"),
    ("hls", "seg-0-v1-a1.ts"),
    ("hls", "seg-1-v1-a1.ts"),
    ("hlsfmp4", "index.m3u8"),
    ("hlsfmp4", "init-v1-a1.mp4"),
    ("hlsfmp4", "seg-1-v1-a1.m4s"),
    ("dash", "manifest.mpd"),
    ("dash", "init-v1.mp4"),
    ("dash", "fragment-1-v1-x3.m4s"),
    ("dash", "init-v1.webm"),
    ("dash", "fragment-1-v1.webm"),
];

const INTEROP_INIT_FIELDS: (&str, &str, &str) =
    ("interop-stream", "/usr/bin/ffmpeg", "-interop-args");
const INTEROP_INIT_BYTES: &[u8] = b"vod db interop init bytes";

/// What one side records and the other must reproduce: the status and body
/// SHA-256 of every artifact, and the init-cache row key and bytes.
#[derive(Default, serde::Serialize, serde::Deserialize)]
struct InteropReport {
    corpus: String,
    statuses: std::collections::BTreeMap<String, u16>,
    bodies: std::collections::BTreeMap<String, String>,
    init_key: String,
    init_bytes: String,
}

fn interop_init_key() -> crate::transcode::initcache::Key {
    crate::transcode::initcache::Key {
        stream: INTEROP_INIT_FIELDS.0.to_string(),
        ffmpeg: INTEROP_INIT_FIELDS.1.to_string(),
        args: INTEROP_INIT_FIELDS.2.to_string(),
    }
}

fn interop_sha(bytes: &[u8]) -> String {
    use sha2::Digest;
    use std::fmt::Write as _;
    let digest = sha2::Sha256::digest(bytes);
    let mut out = String::with_capacity(64);
    for byte in digest.iter() {
        let _ = write!(out, "{byte:02x}");
    }
    out
}

fn interop_hex(bytes: &[u8]) -> String {
    use std::fmt::Write as _;
    let mut out = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        let _ = write!(out, "{byte:02x}");
    }
    out
}

/// Requests the artifact set for every corpus MKV through the engine.
fn interop_collect(engine: &Arc<Engine>, corpus: &std::ffi::OsStr) -> InteropReport {
    let mut report = InteropReport {
        corpus: corpus.to_string_lossy().into_owned(),
        ..Default::default()
    };
    for name in ORACLE_CORPUS_NAMES {
        for (proto, file) in INTEROP_ARTIFACTS {
            let request = Request {
                method: "GET".into(),
                path: format!("/{proto}/{name}/{file}"),
                ..Default::default()
            };
            let response = engine.handle_request(&request);
            let key = format!("{name}|{proto}/{file}");
            report.statuses.insert(key.clone(), response.status);
            if response.status == 200 {
                report.bodies.insert(key, interop_sha(&response.body));
            }
        }
    }
    report.init_key = interop_init_key().hash();
    report.init_bytes = interop_hex(INTEROP_INIT_BYTES);
    report
}

/// Asserts every MKV of `engine` loaded from the index, not from a parse.
fn interop_require_index_hits(engine: &Arc<Engine>) {
    for name in ORACLE_CORPUS_NAMES {
        let before = engine.index_stats();
        drop(
            engine
                .load_asset(&crate::context::Context::background(), name)
                .unwrap(),
        );
        let after = engine.index_stats();
        assert_eq!(
            after.0 - before.0,
            1,
            "{name}: not an index hit ({before:?} -> {after:?})"
        );
        assert_eq!(after.1 - before.1, 0, "{name}: counted as a miss");
    }
    assert_eq!(engine.index_parse_count(), 0, "a lookup forced a re-parse");
}

fn interop_compare(want: &InteropReport, got: &InteropReport) {
    for (key, status) in &want.statuses {
        let got_status = got
            .statuses
            .get(key)
            .unwrap_or_else(|| panic!("{key}: the reader never requested it"));
        assert_eq!(got_status, status, "{key}: status");
    }
    for (key, sha) in &want.bodies {
        let got_sha = got
            .bodies
            .get(key)
            .unwrap_or_else(|| panic!("{key}: no 200 body from the reader"));
        assert_eq!(got_sha, sha, "{key}: served bytes differ");
    }
    assert_eq!(got.init_key, want.init_key, "init cache row key");
    assert_eq!(got.init_bytes, want.init_bytes, "init cache row bytes");
}

fn interop_read_json(path: &str) -> InteropReport {
    serde_json::from_str(&std::fs::read_to_string(path).unwrap())
        .unwrap_or_else(|e| panic!("decode {path}: {e}"))
}

/// Opens the DSN and pins the session to `schema` (one mutexed connection, so
/// `SET search_path` holds for every statement the store makes).
fn interop_postgres(schema_env: &str) -> Option<(Arc<crate::database::Database>, String)> {
    let dsn = std::env::var("VOD_TEST_POSTGRES_DSN").ok()?;
    let schema = std::env::var(schema_env).ok()?;
    let db = Arc::new(crate::database::Database::postgres(&dsn).unwrap());
    db.lock()
        .execute(&format!("SET search_path TO {schema}"), &[])
        .unwrap();
    Some((db, schema))
}

fn interop_counting_store(db: Arc<crate::database::Database>) -> Arc<CountingStore> {
    Arc::new(CountingStore {
        db: crate::indexstore::Store::new(db).unwrap(),
        gets: AtomicUsize::new(0),
        puts: AtomicUsize::new(0),
    })
}

/// A cold engine over the same corpus, for "the indexed bodies equal a parse".
fn engine_fresh(corpus: &std::ffi::OsStr) -> Arc<Engine> {
    let db = Arc::new(crate::database::Database::sqlite_memory().unwrap());
    engine(corpus, interop_counting_store(db))
}
