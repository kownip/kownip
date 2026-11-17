use super::*;
use crate::indexstore::IndexStore;
use crate::source::Id;
use std::{
    ffi::OsStr,
    io::{Read, Write},
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicUsize, Ordering},
        Arc,
    },
    time::{Duration, Instant},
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
#[test]
fn corrupt_indexes_are_misses_and_other_formats_are_memoized() {
    let Some(corpus) = std::env::var_os("VOD_TEST_CORPUS") else {
        return;
    };
    let db = Arc::new(crate::database::Database::sqlite_memory().unwrap());
    let store = Arc::new(CountingStore {
        db: crate::indexstore::Store::new(db).unwrap(),
        gets: AtomicUsize::new(0),
        puts: AtomicUsize::new(0),
    });
    let source = crate::source::DirSource::new(corpus.to_string_lossy().into_owned());
    let file = crate::source::Source::open(
        &source,
        &crate::context::Context::background(),
        &Id::from("avc_aac.mkv"),
    )
    .unwrap();
    store
        .put(
            &Id::from("avc_aac.mkv"),
            &file.version(),
            "matroska",
            b"corrupt",
        )
        .unwrap();
    store.puts.store(0, Ordering::SeqCst);
    let engine = engine(&corpus, store.clone());
    drop(
        engine
            .load_asset(&crate::context::Context::background(), "avc_aac.mkv")
            .unwrap(),
    );
    engine.flush_index_writes();
    assert_eq!(engine.index_stats(), (0, 1));
    assert_eq!(store.puts.load(Ordering::SeqCst), 1);
    let before = store.gets.load(Ordering::SeqCst);
    drop(
        engine
            .load_asset(&crate::context::Context::background(), "avc_aac.mp4")
            .unwrap(),
    );
    engine.invalidate("avc_aac.mp4");
    drop(
        engine
            .load_asset(&crate::context::Context::background(), "avc_aac.mp4")
            .unwrap(),
    );
    assert_eq!(store.gets.load(Ordering::SeqCst), before + 1);
}
#[test]
fn store_failure_does_not_fail_requests() {
    let Some(corpus) = std::env::var_os("VOD_TEST_CORPUS") else {
        return;
    };
    let db = Arc::new(crate::database::Database::sqlite_memory().unwrap());
    let store = Arc::new(CountingStore {
        db: crate::indexstore::Store::new(db.clone()).unwrap(),
        gets: AtomicUsize::new(0),
        puts: AtomicUsize::new(0),
    });
    db.close();
    let engine = engine(&corpus, store);
    assert!(engine
        .load_asset(&crate::context::Context::background(), "avc_aac.mkv")
        .is_ok());
    engine.flush_index_writes();
    assert_eq!(engine.index_stats(), (0, 1));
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

#[test]
fn reads_go_generated_index_when_supplied() {
    let Some(path) = std::env::var_os("VOD_TEST_GO_INDEX_DB") else {
        return;
    };
    let corpus = std::env::var_os("VOD_TEST_CORPUS").expect("VOD_TEST_CORPUS");
    let path = PathBuf::from(path);
    let original =
        std::fs::read(&path).unwrap_or_else(|e| panic!("read Go oracle {}: {e}", path.display()));
    // Never let the engine write into the supplied oracle: a cache miss here
    // (stale corpus, or a version key that changed with size/mtime/inode)
    // would turn Rust's own encoding into the "Go" evidence for later runs.
    let dir = tempfile::tempdir().unwrap();
    let copy = dir.path().join("go-index.db");
    copy_sqlite_db(&path, &copy);
    let store = Arc::new(CountingStore {
        db: crate::indexstore::Store::new(open_read_only(&copy)).unwrap(),
        gets: AtomicUsize::new(0),
        puts: AtomicUsize::new(0),
    });
    let engine = engine(&corpus, store.clone());
    let id = "avc_aac_subs.mkv";
    // The row key is the source's version (size + mtime + inode), so check it
    // up front and report a corpus/version mismatch instead of a bare miss.
    let source = crate::source::DirSource::new(corpus.to_string_lossy().into_owned());
    let id = Id::from(id);
    let file =
        crate::source::Source::open(&source, &crate::context::Context::background(), &id).unwrap();
    let version = file.version();
    drop(file);
    if store.db.get(&id, &version).unwrap().is_none() {
        panic!(
            "corpus/version mismatch: the Go oracle {} has no vod_index row for {} @ {version} \
             (corpus {corpus:?}). The oracle is parity evidence, not a cache; regenerate it \
             against this exact corpus, or unset VOD_TEST_GO_INDEX_DB. Rows in the oracle: {:?}",
            path.display(),
            crate::gofmt::quote_bytes(id.as_bytes()),
            oracle_rows(&copy)
        );
    }
    let lease = engine
        .load_asset(&crate::context::Context::background(), &id)
        .unwrap();
    assert_eq!(
        engine.index_stats(),
        (1, 0),
        "expected an index hit for {id} @ {version}"
    );
    assert_eq!(
        engine.index_parse_count(),
        0,
        "the oracle row forced a re-parse"
    );
    assert_eq!(store.gets.load(Ordering::SeqCst), 1);
    assert_eq!(
        store.puts.load(Ordering::SeqCst),
        0,
        "the supplied Go oracle was written to"
    );
    assert_eq!(engine.counters.read_bytes(), (0, 0));
    assert_eq!(lease.asset().subtitle_docs.len(), 3);
    drop(lease);
    engine.flush_index_writes();
    assert_eq!(
        store.puts.load(Ordering::SeqCst),
        0,
        "a background index write reached the supplied Go oracle"
    );
    assert_eq!(
        std::fs::read(&path).unwrap(),
        original,
        "the supplied Go oracle database changed on disk"
    );
}

#[test]
fn all_servable_bodies_match_after_index_round_trip() {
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
    for name in [
        "avc_aac.mkv",
        "avc_aac_nocues.mkv",
        "avc_aac_subs.mkv",
        "avc_flac.mkv",
        "vp9_opus.mkv",
    ] {
        drop(
            cold.load_asset(&crate::context::Context::background(), name)
                .unwrap(),
        );
        cold.flush_index_writes();
        let warm = engine(&corpus, store.clone());
        let mut compared = 0;
        for (proto, artifact) in [
            ("hls", "seg-0-v1-a1.ts"),
            ("hls", "seg-1-v1-a1.ts"),
            ("hlsfmp4", "init-v1-a1.mp4"),
            ("hlsfmp4", "seg-1-v1-a1.m4s"),
            ("dash", "init-v1.mp4"),
            ("dash", "fragment-1-v1-x3.m4s"),
            ("dash", "init-v1.webm"),
            ("dash", "fragment-1-v1.webm"),
        ] {
            let req = Request {
                method: "GET".into(),
                path: format!("/{proto}/{name}/{artifact}"),
                ..Default::default()
            };
            let original = cold.handle_request(&req);
            if original.status != 200 {
                continue;
            }
            let restored = warm.handle_request(&req);
            assert_eq!(restored.status, original.status, "{}", req.path);
            assert_eq!(restored.body, original.body, "{}", req.path);
            compared += 1;
        }
        assert!(compared > 0, "no servable body for {name}");
        assert_eq!(warm.index_stats(), (1, 0), "{name}");
    }
}
#[test]
fn close_waits_for_pending_index_write_and_obeys_deadline() {
    let Some(corpus) = std::env::var_os("VOD_TEST_CORPUS") else {
        return;
    };
    struct Delayed {
        state: std::sync::Mutex<(bool, bool)>,
        wake: std::sync::Condvar,
    }
    impl IndexStore for Delayed {
        fn get(&self, _: &Id, _: &str) -> crate::error::Result<Option<Vec<u8>>> {
            Ok(None)
        }
        fn put(&self, _: &Id, _: &str, _: &str, _: &[u8]) -> crate::error::Result<()> {
            let mut state = self.state.lock().unwrap();
            state.0 = true;
            self.wake.notify_all();
            while !state.1 {
                state = self.wake.wait(state).unwrap();
            }
            Ok(())
        }
    }
    let store = Arc::new(Delayed {
        state: std::sync::Mutex::new((false, false)),
        wake: std::sync::Condvar::new(),
    });
    let mut engine = Engine::new(
        Arc::new(crate::source::DirSource::new(
            corpus.to_string_lossy().into_owned(),
        )),
        4000,
    )
    .unwrap();
    engine.set_index_store(store.clone());
    drop(
        engine
            .load_asset(&crate::context::Context::background(), "avc_aac.mkv")
            .unwrap(),
    );
    let mut state = store.state.lock().unwrap();
    while !state.0 {
        state = store.wake.wait(state).unwrap();
    }
    drop(state);
    assert!(engine.close(Some(std::time::Duration::from_millis(10))));
    let mut state = store.state.lock().unwrap();
    state.1 = true;
    store.wake.notify_all();
    drop(state);
    engine.flush_index_writes();
    assert!(!engine.close(None));
}

fn sample_index_asset() -> Asset {
    Asset {
        id: "a.mkv".into(),
        version: String::new(),
        file_size: 1,
        mod_time: crate::gotime::Time::zero(),
        data: Vec::new(),
        frame_window: Vec::new(),
        moov: Vec::new(),
        has_stss: false,
        format: crate::media::FormatId::MKV,
        doc_type: b"matroska".to_vec(),
        tracks: vec![crate::media::Track::default()],
        duration_millis: 0,
        subtitle: None,
        subtitle_docs: std::collections::HashMap::new(),
        index_presence: Default::default(),
    }
}

/// The Go writer distinguishes nil from empty (`optBytes`, `Frames != nil`,
/// `SubtitleBlocks != nil`, `Tracks != nil`). Rust's `Vec` cannot, so a decoded
/// blob carries the wire bits and re-encoding it must reproduce them exactly.
#[test]
fn nil_and_empty_index_fields_round_trip_byte_identically() {
    // Cold-parse shape: empty tables are nil on the wire.
    let mut derived = sample_index_asset();
    derived.tracks.clear();
    let derived_blob = encode_index(&derived).unwrap();
    let derived_decoded = decode_index(&derived_blob).unwrap();
    assert_eq!(
        derived_decoded.index_presence.tracks,
        Some(false),
        "empty track table encodes as nil"
    );
    assert_eq!(
        encode_index(&derived_decoded).unwrap(),
        derived_blob,
        "derived presence re-encodes identically"
    );

    // Present-but-empty shape: every table is non-nil with length 0.
    let mut explicit = sample_index_asset();
    explicit.index_presence = IndexPresence {
        tracks: Some(true),
        tracks_detail: vec![IndexTrackPresence {
            extra_data: Some(true),
            frames: Some(true),
            raw_stsd: Some(true),
            subtitle_blocks: Some(true),
        }],
    };
    let explicit_blob = encode_index(&explicit).unwrap();
    assert_ne!(
        explicit_blob, derived_blob,
        "present-empty must differ from nil on the wire"
    );
    let explicit_decoded = decode_index(&explicit_blob).unwrap();
    assert_eq!(explicit_decoded.index_presence, explicit.index_presence);
    assert_eq!(
        encode_index(&explicit_decoded).unwrap(),
        explicit_blob,
        "present-empty survives a decode/re-encode"
    );
}

/// Full-blob byte parity: the field stream is the same one Rust encodes, Go's
/// own level-6 zlib compresses it, and the Rust blob must equal the header plus
/// those exact bytes.
#[test]
fn index_blobs_match_go_zlib_bytes_and_reencode_identically() {
    let Some(corpus) = std::env::var_os("VOD_TEST_CORPUS") else {
        return;
    };
    let engine = Arc::new(
        Engine::new(
            Arc::new(crate::source::DirSource::new(
                corpus.to_string_lossy().into_owned(),
            )),
            4000,
        )
        .unwrap(),
    );
    for name in ORACLE_CORPUS_NAMES {
        let lease = engine
            .load_asset(&crate::context::Context::background(), name)
            .unwrap();
        let asset = lease.asset();
        let blob = encode_index(asset).unwrap();
        let payload = encode_index_payload(asset).unwrap();
        assert_eq!(decode_index(&blob).unwrap().id, name);
        assert_eq!(
            encode_index(&decode_index(&blob).unwrap()).unwrap(),
            blob,
            "{name}: decoded blob must re-encode byte-identically"
        );

        let Some(results) =
            crate::goflate::go_zlib_roundtrip(&[(payload.clone(), blob[20..].to_vec())])
        else {
            eprintln!("skipping Go zlib comparison: go toolchain not found");
            return;
        };
        assert_eq!(results[0].1, 0, "{name}: Go could not read the Rust stream");
        let go = &results[0].0;
        let mut expected = Vec::new();
        expected.extend_from_slice(b"VODIDX\r\n");
        expected.extend_from_slice(&crate::httpx::indexblob::INDEX_FORMAT_VERSION.to_le_bytes());
        expected.extend_from_slice(&crate::httpx::indexblob::INDEX_PARSER_VERSION.to_le_bytes());
        expected.extend_from_slice(&(go.len() as u32).to_le_bytes());
        expected.extend_from_slice(&crc32fast::hash(go).to_le_bytes());
        expected.extend_from_slice(go);
        assert_eq!(blob, expected, "{name}: blob bytes differ from Go zlib");
    }
}

/// Full-stream parity against a Go-written database: the uncompressed field
/// stream, the header/CRC/zlib bytes, and the nil-vs-empty wire bits (Go's
/// blob must survive a Rust decode and re-encode unchanged).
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
        assert_eq!(
            encode_index(&decoded).unwrap(),
            stored,
            "{name}: Go-written nil/empty bits did not survive decode/re-encode"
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
            encode_index(asset).unwrap(),
            stored,
            "{name}: blob bytes differ from the Go-written index"
        );
        compared += 1;
    }
    compared
}

/// Strongest parity check: blobs written by the Go engine itself (its SQLite
/// `vod_index` table) must equal the bytes Rust encodes for the same corpus
/// asset, header, CRC, zlib stream and field stream included, and the blob's
/// nil-vs-empty bits must survive Rust's decoder. Set `VOD_TEST_GO_INDEX_DB` to
/// a database produced by the Go binary; it is copied and opened read-only so
/// a miss can never turn Rust's bytes into the oracle.
#[test]
fn stored_go_index_blobs_are_byte_identical_when_supplied() {
    let Some(path) = std::env::var_os("VOD_TEST_GO_INDEX_DB") else {
        return;
    };
    let Some(corpus) = std::env::var_os("VOD_TEST_CORPUS") else {
        return;
    };
    let path = PathBuf::from(path);
    let original =
        std::fs::read(&path).unwrap_or_else(|e| panic!("read Go oracle {}: {e}", path.display()));
    let dir = tempfile::tempdir().unwrap();
    let copy = dir.path().join("go-index.db");
    copy_sqlite_db(&path, &copy);
    let compared = compare_go_written_rows(&copy, &corpus);
    assert_eq!(
        compared,
        ORACLE_CORPUS_NAMES.len(),
        "the Go oracle {} has rows for {compared} of {} corpus MKVs (corpus {corpus:?}); \
         regenerate it against this exact corpus, or unset VOD_TEST_GO_INDEX_DB. Rows: {:?}",
        path.display(),
        ORACLE_CORPUS_NAMES.len(),
        oracle_rows(&copy)
    );
    assert_eq!(
        std::fs::read(&path).unwrap(),
        original,
        "the supplied Go oracle database changed on disk"
    );
}

/// The module root holding the Go sources, when this checkout has them.
fn go_module_root() -> Option<PathBuf> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).ancestors().nth(2)?;
    (root.join("go.mod").is_file() && root.join("cmd/vod/main.go").is_file())
        .then(|| root.to_path_buf())
}

fn go_toolchain_available() -> bool {
    std::process::Command::new("go")
        .arg("version")
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .map(|s| s.success())
        .unwrap_or(false)
}

fn build_go_oracle(root: &Path, binary: &Path) {
    let output = std::process::Command::new("go")
        .args(["build", "-o"])
        .arg(binary)
        .arg("./cmd/vod")
        .current_dir(root)
        .output()
        .expect("run go build");
    assert!(
        output.status.success(),
        "go build ./cmd/vod failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
}

fn http_get_status_line(port: u16, path: &str) -> String {
    let mut stream = std::net::TcpStream::connect(("127.0.0.1", port))
        .unwrap_or_else(|e| panic!("connect to the Go oracle for {path}: {e}"));
    stream
        .set_read_timeout(Some(Duration::from_secs(10)))
        .unwrap();
    write!(
        stream,
        "GET {path} HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n"
    )
    .unwrap();
    let mut response = Vec::new();
    let _ = stream.read_to_end(&mut response);
    assert!(!response.is_empty(), "{path}: empty HTTP response");
    let end = response
        .windows(2)
        .position(|w| w == b"\r\n")
        .unwrap_or(response.len());
    String::from_utf8_lossy(&response[..end]).into_owned()
}

fn oracle_row_count(path: &Path) -> i64 {
    rusqlite::Connection::open_with_flags(path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)
        .ok()
        .and_then(|conn| {
            conn.query_row("select count(*) from vod_index", [], |row| row.get(0))
                .ok()
        })
        .unwrap_or(0)
}

fn free_loopback_port() -> u16 {
    std::net::TcpListener::bind(("127.0.0.1", 0))
        .unwrap()
        .local_addr()
        .unwrap()
        .port()
}

/// Serve one corpus file with the Go binary and return its HTTP status line.
/// One file per process keeps the asynchronous index write uncontended: a
/// clean SIGTERM runs `Engine.Close`, which waits for the queued write, and
/// the next run appends its row to the same database. Reading the database
/// while a writer is alive would race both the commit and SQLite's locks (the
/// Go store has no busy timeout), so nothing reads it until every process has
/// exited.
fn go_oracle_request(binary: &Path, corpus: &OsStr, db: &Path, name: &str) -> String {
    let port = free_loopback_port();
    let mut child = std::process::Command::new(binary)
        .arg("-root")
        .arg(corpus)
        .arg("-listen")
        .arg(format!("127.0.0.1:{port}"))
        .arg("-index-db")
        .arg(db)
        .arg("-log-level")
        .arg("error")
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .expect("spawn the Go oracle server");
    let deadline = Instant::now() + Duration::from_secs(30);
    while std::net::TcpStream::connect(("127.0.0.1", port)).is_err() {
        if let Some(status) = child.try_wait().unwrap() {
            let mut stderr = String::new();
            let _ = child.stderr.take().unwrap().read_to_string(&mut stderr);
            panic!("Go oracle server exited before listening: {status}\n{stderr}");
        }
        assert!(
            Instant::now() < deadline,
            "Go oracle server did not listen on port {port}"
        );
        std::thread::sleep(Duration::from_millis(10));
    }
    let status = http_get_status_line(port, &format!("/hls/{name}/index.m3u8"));
    #[cfg(unix)]
    rustix::process::kill_process(
        rustix::process::Pid::from_raw(child.id() as i32).unwrap(),
        rustix::process::Signal::TERM,
    )
    .expect("SIGTERM the Go oracle");
    #[cfg(not(unix))]
    child.kill().unwrap();
    let exit = loop {
        if let Some(status) = child.try_wait().unwrap() {
            break status;
        }
        if Instant::now() >= deadline {
            child.kill().unwrap();
            child.wait().unwrap();
            panic!("Go oracle server did not shut down after {name}");
        }
        std::thread::sleep(Duration::from_millis(10));
    };
    let mut stderr = String::new();
    if let Some(mut pipe) = child.stderr.take() {
        let _ = pipe.read_to_string(&mut stderr);
    }
    assert!(
        exit.success(),
        "Go oracle server exited with {exit} after {name}; stderr: {stderr}"
    );
    status
}

/// The same byte parity as the supplied-oracle test, but the oracle is built
/// on the spot from this checkout's Go sources: build `cmd/vod`, then load
/// every corpus MKV through it with `-index-db` (one process per file, each
/// shut down cleanly so its queued index write lands), and compare the five
/// rows. Skips only when the corpus or a Go toolchain is absent, so the
/// strongest evidence no longer depends on a hand-made `VOD_TEST_GO_INDEX_DB`.
#[test]
fn go_written_index_matches_rust_without_supplied_db() {
    // Spawns a child process (Go oracle, helper or ffmpeg): one slot from
    // the shared child pool for the test's whole body.
    let _slot = vod_test_support::child_slot();
    let Some(corpus) = std::env::var_os("VOD_TEST_CORPUS") else {
        return;
    };
    let Some(root) = go_module_root() else {
        return;
    };
    if !go_toolchain_available() {
        eprintln!("skipping automatic Go index oracle: go toolchain not found");
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let binary = dir.path().join("vod-go-oracle");
    build_go_oracle(&root, &binary);
    let db = dir.path().join("index.db");
    let mut responses = Vec::new();
    for name in ORACLE_CORPUS_NAMES {
        let status = go_oracle_request(&binary, &corpus, &db, name);
        responses.push(format!("{name}: {status}"));
    }
    let rows = oracle_row_count(&db);
    assert_eq!(
        rows,
        ORACLE_CORPUS_NAMES.len() as i64,
        "Go oracle wrote {rows} of {} index rows; responses: {responses:?}",
        ORACLE_CORPUS_NAMES.len()
    );
    let compared = compare_go_written_rows(&db, &corpus);
    assert_eq!(
        compared,
        ORACLE_CORPUS_NAMES.len(),
        "the automatic Go oracle compared {compared} of {} corpus MKVs",
        ORACLE_CORPUS_NAMES.len()
    );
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

/// Go wrote the SQLite `-index-db`; every MKV must load as an index hit and
/// every servable body must equal a cold parse of the same corpus. The
/// supplied database is copied and opened read-only, so a miss cannot repair
/// the oracle with Rust's own bytes.
#[test]
fn sqlite_index_written_by_go_is_read_as_index() {
    let Ok(path) = std::env::var("VOD_TEST_GO_INDEX_DB") else {
        return;
    };
    let Some(corpus) = std::env::var_os("VOD_TEST_CORPUS") else {
        return;
    };
    let original = std::fs::read(&path).unwrap();
    let dir = tempfile::tempdir().unwrap();
    let copy = dir.path().join("go-index.db");
    copy_sqlite_db(Path::new(&path), &copy);
    let this = interop_counting_store(open_read_only(&copy));
    let engine = engine(&corpus, this.clone());
    interop_require_index_hits(&engine);
    assert_eq!(
        this.puts.load(Ordering::SeqCst),
        0,
        "an index hit wrote to the Go database"
    );
    let cold = engine_fresh(&corpus);
    let want = interop_collect(&cold, &corpus);
    let got = interop_collect(&engine, &corpus);
    interop_compare(&want, &got);
    assert_eq!(
        std::fs::read(&path).unwrap(),
        original,
        "the Go database changed on disk"
    );
}

/// Go wrote a Postgres schema (index rows and one init-cache row); every MKV
/// must load as an index hit, the served bytes must match the Go side's JSON,
/// and the init row must read back byte-identically.
#[test]
fn postgres_index_written_by_go_is_read_as_index() {
    let Some((db, _schema)) = interop_postgres("VOD_TEST_INTEROP_PG_SCHEMA") else {
        return;
    };
    let Some(corpus) = std::env::var_os("VOD_TEST_CORPUS") else {
        return;
    };
    let Ok(expected) = std::env::var("VOD_TEST_INTEROP_IN") else {
        return;
    };
    let want = interop_read_json(&expected);
    let this = interop_counting_store(db.clone());
    let engine = engine(&corpus, this.clone());
    interop_require_index_hits(&engine);
    assert_eq!(
        this.puts.load(Ordering::SeqCst),
        0,
        "an index hit wrote to the Go schema"
    );
    let got = interop_collect(&engine, &corpus);
    interop_compare(&want, &got);
    use crate::transcode::initcache::Store as _;
    let inits = crate::transcode::initcache_sql::Sql::new(db, Default::default()).unwrap();
    let row = inits
        .get(&interop_init_key())
        .unwrap()
        .expect("no Go-written init row for the shared key");
    assert_eq!(row, INTEROP_INIT_BYTES, "the Go-written init row differs");
}

/// Rust writes the Postgres schema the Go side then reads: cold parses queue
/// every index row, an init row is pinned, and the JSON records what was
/// served so the Go reader can match it.
#[test]
fn postgres_index_written_by_rust_is_read_by_go() {
    let Some((db, _schema)) = interop_postgres("VOD_TEST_INTEROP_PG_WRITE_SCHEMA") else {
        return;
    };
    let Some(corpus) = std::env::var_os("VOD_TEST_CORPUS") else {
        return;
    };
    let this = interop_counting_store(db.clone());
    let engine = engine(&corpus, this.clone());
    for name in ORACLE_CORPUS_NAMES {
        drop(
            engine
                .load_asset(&crate::context::Context::background(), name)
                .unwrap(),
        );
    }
    engine.flush_index_writes();
    assert!(
        this.puts.load(Ordering::SeqCst) >= ORACLE_CORPUS_NAMES.len(),
        "cold parses queued only {} index writes",
        this.puts.load(Ordering::SeqCst)
    );
    use crate::transcode::initcache::Store as _;
    let inits = crate::transcode::initcache_sql::Sql::new(db, Default::default()).unwrap();
    let (pinned, stored) = inits.pin(&interop_init_key(), INTEROP_INIT_BYTES).unwrap();
    assert_eq!(pinned, INTEROP_INIT_BYTES);
    assert!(stored, "the init row was already pinned");
    let report = interop_collect(&engine, &corpus);
    let out = std::env::var("VOD_TEST_INTEROP_OUT").unwrap();
    std::fs::write(&out, serde_json::to_string_pretty(&report).unwrap()).unwrap();
}
