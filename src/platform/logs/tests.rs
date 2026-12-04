//! The log pipeline's tests. Each one builds its own subscriber and routes
//! its thread's events to it with [`crate::platform::testlog`], never
//! globally.

use std::path::Path;
use std::sync::Arc;

use tracing::Instrument as _;
use tracing_subscriber::layer::SubscriberExt as _;

use super::*;
use crate::platform::api::requestid::{self, RequestId};
use std::time::Instant;

const SECRET: &str = "s3cr3tVALUE42";

fn options(dir: &Path) -> Options {
    Options {
        level: Level::Info,
        stderr: false,
        db_path: Some(dir.join(DB_FILE)),
        log_dir: Some(dir.join("logs")),
        file_max_bytes: FILE_MAX_BYTES,
        file_count: FILE_COUNT,
        channel_rows: CHANNEL_ROWS,
    }
}

/// One stored row, as the tests read it.
#[derive(Debug, Default)]
struct Stored {
    level: i64,
    priority: i64,
    target: String,
    message: String,
    fields: Option<String>,
    request_id: Option<String>,
    client_request_id: Option<String>,
    user_id: Option<String>,
    job_id: Option<String>,
    task_id: Option<String>,
}

fn stored(dir: &Path) -> Vec<Stored> {
    let conn = rusqlite::Connection::open(dir.join(DB_FILE)).expect("open logs.db");
    let mut stmt = conn
        .prepare(
            "SELECT level, priority, target, message, fields, request_id, client_request_id, \
             user_id, job_id, task_id FROM logs ORDER BY id",
        )
        .expect("prepare");
    stmt.query_map([], |row| {
        Ok(Stored {
            level: row.get(0)?,
            priority: row.get(1)?,
            target: row.get(2)?,
            message: row.get(3)?,
            fields: row.get(4)?,
            request_id: row.get(5)?,
            client_request_id: row.get(6)?,
            user_id: row.get(7)?,
            job_id: row.get(8)?,
            task_id: row.get(9)?,
        })
    })
    .expect("query")
    .collect::<Result<Vec<_>, _>>()
    .expect("rows")
}

/// The rows written by the test, without the writer's own notes.
fn test_rows(dir: &Path) -> Vec<Stored> {
    stored(dir)
        .into_iter()
        .filter(|row| row.target != "moss::logs")
        .collect()
}

fn text_log(dir: &Path) -> String {
    std::fs::read_to_string(dir.join("logs").join(TEXT_FILE)).unwrap_or_default()
}

fn current_thread() -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("runtime")
}

#[test]
fn stores_events_with_level_priority_fields_and_task_ids() {
    let dir = tempfile::tempdir().expect("temp dir");
    let built = build(options(dir.path()));
    let guard = built.guard.expect("writer");
    crate::platform::testlog::with(built.subscriber, || {
        tracing::info!(target: "moss::scan", files = 12, "scan finished");
        tracing::debug!(target: "moss::scan", "filtered out at info");
        tracing::warn!(target: "moss::server", priority = 1u64, status = 404, "api request");
        tracing::error!(target: "moss::platform::tasks", task = "t1", job = "j1", "boom");
        tracing::debug!(target: "sqlx::query", "never stored");
    });
    guard.flush();
    let rows = test_rows(dir.path());
    assert_eq!(rows.len(), 3, "{rows:?}");
    assert_eq!(rows[0].message, "scan finished");
    assert_eq!(rows[0].level, 2);
    assert_eq!(rows[0].priority, priority::NORMAL as i64);
    assert_eq!(rows[0].fields.as_deref(), Some(r#"{"files":"12"}"#));
    assert_eq!(
        rows[1].priority,
        priority::NORMAL as i64,
        "an event sets its priority"
    );
    assert_eq!(rows[1].level, 3);
    assert_eq!(rows[2].priority, priority::HIGH as i64);
    assert_eq!(rows[2].job_id.as_deref(), Some("j1"));
    assert_eq!(rows[2].task_id.as_deref(), Some("t1"));
    assert!(rows[2].fields.is_none());
    let text = text_log(dir.path());
    assert!(
        text.contains("INFO  [-] moss::scan: scan finished files=12"),
        "{text}"
    );
    assert!(text.contains("job=j1 task=t1"), "{text}");
    guard.shutdown();
}

#[test]
fn request_rows_take_ids_from_the_span_and_the_task_local() {
    let dir = tempfile::tempdir().expect("temp dir");
    let built = build(options(dir.path()));
    let guard = built.guard.expect("writer");
    crate::platform::testlog::with(built.subscriber, || {
        current_thread().block_on(async {
            let ids = RequestId {
                id: "req-1".to_string(),
                client: Some("client-1".to_string()),
                addr: None,
            };
            requestid::scope(ids.clone(), async {
                let span = tracing::info_span!(
                    target: REQUEST_TARGET,
                    "request",
                    request_id = %ids.id,
                    client_request_id = ids.client.as_deref(),
                    user_id = tracing::field::Empty,
                );
                async {
                    tracing::Span::current().record("user_id", "user-7");
                    tracing::info!(target: "moss::server", "inside the span");
                    // A spawned task does not inherit the task-local; the
                    // span carries the ids.
                    tokio::spawn(
                        async { tracing::info!(target: "moss::server", "spawned") }
                            .in_current_span(),
                    )
                    .await
                    .expect("join");
                }
                .instrument(span)
                .await;
                tracing::info!(target: "moss::server", "outside the span");
            })
            .await;
        });
    });
    guard.flush();
    let rows = test_rows(dir.path());
    assert_eq!(rows.len(), 3, "{rows:?}");
    for row in &rows[..2] {
        assert_eq!(row.request_id.as_deref(), Some("req-1"), "{row:?}");
        assert_eq!(row.client_request_id.as_deref(), Some("client-1"));
        assert_eq!(row.user_id.as_deref(), Some("user-7"), "{row:?}");
    }
    assert_eq!(rows[2].request_id.as_deref(), Some("req-1"), "task-local");
    assert_eq!(rows[2].user_id, None);
    guard.shutdown();
}

#[derive(Debug)]
struct Inner;

impl std::fmt::Display for Inner {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "upstream said Authorization: Bearer {SECRET}")
    }
}

impl std::error::Error for Inner {}

#[derive(Debug)]
struct Outer(Inner);

impl std::fmt::Display for Outer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "tmdb: GET https://api.example/3/movie?api_key={SECRET}")
    }
}

impl std::error::Error for Outer {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        Some(&self.0)
    }
}

#[test]
fn secrets_never_reach_the_stored_log_or_the_file() {
    let dir = tempfile::tempdir().expect("temp dir");
    let built = build(options(dir.path()));
    let guard = built.guard.expect("writer");
    crate::platform::testlog::with(built.subscriber, || {
        let error = Outer(Inner);
        tracing::error!(target: "moss::metadata", token = SECRET, "field");
        tracing::error!(target: "moss::metadata", api_key = %SECRET, "named field");
        tracing::error!(target: "moss::metadata", "display: {error}");
        tracing::error!(
            target: "moss::metadata",
            error = &error as &(dyn std::error::Error + 'static),
            "chain"
        );
        tracing::warn!(target: "moss::server", path = %format!("/video/{SECRET}/hls/x.m3u8"), "video");
        tracing::warn!(target: "moss::server", path = %format!("/x/key1/{SECRET}/file1/Heat.mkv"), "export");
        tracing::warn!(target: "moss::server", "fetch https://x/y?token={SECRET}&a=1");
        tracing::warn!(target: "moss::server", "cookie: moss_session={SECRET}");
    });
    guard.shutdown();
    let rows = test_rows(dir.path());
    assert_eq!(rows.len(), 8);
    for row in &rows {
        let all = format!("{} {}", row.message, row.fields.as_deref().unwrap_or(""));
        assert!(!all.contains(SECRET), "stored a secret: {all}");
    }
    let chain = rows[3].fields.as_deref().unwrap_or("");
    assert!(
        chain.contains("upstream said"),
        "the chain is kept: {chain}"
    );
    let text = text_log(dir.path());
    assert!(!text.contains(SECRET), "the file holds a secret:\n{text}");
    assert_eq!(text.lines().count(), 8);
}

#[test]
fn writes_in_batches_and_flushes_on_shutdown() {
    let dir = tempfile::tempdir().expect("temp dir");
    let built = build(options(dir.path()));
    let guard = built.guard.expect("writer");
    crate::platform::testlog::with(built.subscriber, || {
        for i in 0..(BATCH_ROWS * 2 + 200) {
            tracing::info!(target: "moss::x", i, "row");
        }
    });
    // No flush: stopping writes what is pending.
    guard.shutdown();
    assert_eq!(test_rows(dir.path()).len(), BATCH_ROWS * 2 + 200);
    assert_eq!(text_log(dir.path()).lines().count(), BATCH_ROWS * 2 + 200);
}

#[test]
fn a_full_channel_drops_and_counts_without_waiting() {
    let (tx, _rx, _queued) = super::Feed::new(2);
    let stats = Arc::new(Stats::default());
    let subscriber =
        tracing_subscriber::Registry::default().with(StoreLayer::new(tx, Arc::clone(&stats)));
    let started = Instant::now();
    crate::platform::testlog::with(subscriber, || {
        for _ in 0..10 {
            tracing::info!("row");
        }
    });
    assert!(
        started.elapsed() < StdDuration::from_secs(1),
        "waited on the channel"
    );
    assert_eq!(stats.dropped.load(Ordering::Relaxed), 8);
}

#[test]
fn drops_are_reported_in_the_stored_log() {
    let dir = tempfile::tempdir().expect("temp dir");
    let built = build(options(dir.path()));
    let guard = built.guard.expect("writer");
    built.levels.stats().dropped.fetch_add(5, Ordering::Relaxed);
    guard.shutdown();
    let rows = stored(dir.path());
    assert!(
        rows.iter()
            .any(|row| row.message == "logs: 5 log events dropped" && row.level == 3),
        "{rows:?}"
    );
}

#[test]
fn a_startup_error_reaches_the_file() {
    let dir = tempfile::tempdir().expect("temp dir");
    let built = build(options(dir.path()));
    let guard = built.guard.expect("writer");
    crate::platform::testlog::with(built.subscriber, || {
        tracing::error!(target: STARTUP_TARGET, "moss: config: KOWNIP_SERVER_DB_DRIVER \"x\"");
    });
    guard.shutdown();
    let text = text_log(dir.path());
    assert!(
        text.contains("ERROR [-] moss::startup: moss: config:"),
        "{text}"
    );
    let rows = test_rows(dir.path());
    assert_eq!(rows[0].priority, priority::HIGH as i64);
}

#[test]
fn a_panic_in_a_spawned_task_reaches_the_file() {
    static HOOK: std::sync::Once = std::sync::Once::new();
    HOOK.call_once(install_panic_hook);
    let dir = tempfile::tempdir().expect("temp dir");
    let built = build(options(dir.path()));
    let guard = built.guard.expect("writer");
    crate::platform::testlog::with(built.subscriber, || {
        current_thread().block_on(async {
            let joined = tokio::spawn(async { panic!("kaboom in a task") }).await;
            assert!(joined.is_err());
        });
    });
    guard.shutdown();
    let text = text_log(dir.path());
    assert!(
        text.contains("moss::panic: panic: kaboom in a task"),
        "{text}"
    );
    assert!(text.contains("backtrace="), "{text}");
    let rows = test_rows(dir.path());
    let panic = rows
        .iter()
        .find(|row| row.target == PANIC_TARGET)
        .expect("panic row");
    assert_eq!(panic.priority, priority::HIGH as i64);
}

#[test]
fn the_debug_window_raises_the_stored_log_only_while_it_lasts() {
    let dir = tempfile::tempdir().expect("temp dir");
    let built = build(options(dir.path()));
    let guard = built.guard.expect("writer");
    let levels = Arc::clone(&built.levels);
    crate::platform::testlog::with(built.subscriber, || {
        tracing::debug!(target: "moss::scan", "before");
        let until = Timestamp::now().add(Duration(crate::timestamp::HOUR.0));
        levels.set_logs_setting(
            config::LOGS_DEBUG_UNTIL,
            &SettingValue::Text(until.rfc3339()),
        );
        assert_eq!(levels.debug_until(), Some(Timestamp(until.0 / 1000 * 1000)));
        tracing::debug!(target: "moss::scan", task = "t1", job = "j1", "during");
        tracing::debug!(target: "sqlx::query", "sqlx stays out");
        let past = Timestamp::now().sub(Duration(crate::timestamp::MINUTE.0));
        levels.set_logs_setting(
            config::LOGS_DEBUG_UNTIL,
            &SettingValue::Text(past.rfc3339()),
        );
        tracing::debug!(target: "moss::scan", "after");
    });
    guard.shutdown();
    let rows = test_rows(dir.path());
    let messages: Vec<&str> = rows.iter().map(|row| row.message.as_str()).collect();
    assert_eq!(messages, ["during"]);
    assert_eq!(rows[0].priority, priority::LOW as i64);
    assert_eq!(rows[0].job_id.as_deref(), Some("j1"));
}

#[test]
fn filters_keep_debug_to_moss_and_request_spans_off_stderr() {
    use tracing::Level as L;
    let stored = store_targets(Level::Debug);
    assert!(stored.would_enable("moss::scan", &L::DEBUG));
    assert!(!stored.would_enable("sqlx::query", &L::DEBUG));
    assert!(!stored.would_enable("hyper::proto", &L::INFO));
    assert!(stored.would_enable("hyper::proto", &L::WARN));
    assert!(store_targets(Level::Warn).would_enable(REQUEST_TARGET, &L::INFO));
    assert!(store_targets(Level::Error).would_enable("infinidysk_nntp::pool", &L::WARN));
    assert!(!stored.would_enable("infinidysk_stream", &L::INFO));

    let stderr = stderr_targets(Level::Info, true);
    assert!(stderr.would_enable("moss::scan", &L::INFO));
    assert!(!stderr.would_enable("moss::scan", &L::DEBUG));
    assert!(!stderr.would_enable(REQUEST_TARGET, &L::ERROR));
    assert!(!stderr.would_enable(PANIC_TARGET, &L::ERROR));
    assert!(!stderr_targets(Level::Info, false).would_enable("moss::scan", &L::ERROR));
}

#[test]
fn retention_settings_fall_back_to_defaults() {
    let retention = Retention::default();
    let defaults = retention.policy();
    retention.set("KOWNIP_LOGS_MAX_SIZE_MB", &SettingValue::Integer(10));
    retention.set(
        "KOWNIP_LOGS_MAX_AGE_LOW",
        &SettingValue::Text("1h0m0s".to_string()),
    );
    let policy = retention.policy();
    assert_eq!(policy.max_bytes, 10 * 1024 * 1024);
    assert_eq!(policy.ages_ms[0], 3_600_000);
    retention.set("KOWNIP_LOGS_MAX_SIZE_MB", &SettingValue::Integer(0));
    retention.set(
        "KOWNIP_LOGS_MAX_AGE_LOW",
        &SettingValue::Text("0s".to_string()),
    );
    assert_eq!(retention.policy(), defaults);
}

#[test]
fn options_read_the_environment_defaults() {
    let opts = Options::from_lookup(|key| match key {
        "KOWNIP_SERVER_DATA_DIR" => Some("/srv/moss".to_string()),
        "KOWNIP_LOGS_STDERR" => Some("false".to_string()),
        "KOWNIP_SERVER_LOG_LEVEL" => Some("debug".to_string()),
        _ => None,
    });
    assert_eq!(opts.db_path, Some(PathBuf::from("/srv/moss/logs.db")));
    assert_eq!(opts.log_dir, Some(PathBuf::from("/srv/moss/logs")));
    assert!(!opts.stderr);
    assert_eq!(opts.level, Level::Debug);
    let opts = Options::from_lookup(|key| {
        (key == "KOWNIP_SERVER_LOG_DIR").then(|| "/var/log/moss".to_string())
    });
    assert_eq!(opts.db_path, Some(PathBuf::from("data/logs.db")));
    assert_eq!(opts.log_dir, Some(PathBuf::from("/var/log/moss")));
    assert!(opts.stderr);
}

// --- logs.db ----------------------------------------------------------------

fn row(at: i64, level: u8, message: &str) -> LogRow {
    LogRow {
        at,
        level,
        priority: default_priority(level),
        target: "moss::x",
        message: message.to_string(),
        ..LogRow::default()
    }
}

fn count(db: &db::LogDb, sql: &str) -> i64 {
    db.conn().query_row(sql, [], |r| r.get(0)).expect("count")
}

#[test]
fn a_new_logs_db_uses_incremental_vacuum() {
    let dir = tempfile::tempdir().expect("temp dir");
    let (database, notes) = db::open(&dir.path().join(DB_FILE));
    let database = database.expect("opened");
    assert!(notes.is_empty(), "{notes:?}");
    assert_eq!(count(&database, "PRAGMA auto_vacuum"), 2);
    assert_eq!(count(&database, "PRAGMA user_version"), 1);
    drop(database);
    // Opening again applies nothing new.
    let (again, notes) = db::open(&dir.path().join(DB_FILE));
    assert!(again.is_some() && notes.is_empty());
}

#[test]
fn purge_deletes_by_age_per_priority() {
    let dir = tempfile::tempdir().expect("temp dir");
    let (database, _) = db::open(&dir.path().join(DB_FILE));
    let mut database = database.expect("opened");
    let day = 86_400_000;
    let now = 100 * day;
    database
        .insert(&[
            row(now - 3 * day, 1, "old debug"),
            row(now - day, 1, "new debug"),
            row(now - 20 * day, 2, "old info"),
            row(now - 10 * day, 2, "new info"),
            row(now - 100 * day, 4, "old error"),
            row(now - 50 * day, 4, "new error"),
        ])
        .expect("insert");
    let report = database
        .purge(Retention::default().policy(), now)
        .expect("purge");
    assert_eq!(report.by_age, 3);
    assert_eq!(report.by_size, 0);
    let mut stmt = database
        .conn()
        .prepare("SELECT message FROM logs ORDER BY id")
        .expect("prepare");
    let left: Vec<String> = stmt
        .query_map([], |r| r.get(0))
        .expect("query")
        .collect::<Result<_, _>>()
        .expect("rows");
    assert_eq!(left, ["new debug", "new info", "new error"]);
}

#[test]
fn purge_under_the_size_cap_deletes_low_priority_first() {
    let dir = tempfile::tempdir().expect("temp dir");
    let (database, _) = db::open(&dir.path().join(DB_FILE));
    let mut database = database.expect("opened");
    let now = Timestamp::now().0;
    let text = "x".repeat(500);
    let mut rows = Vec::new();
    for level in [1u8, 2, 4] {
        for _ in 0..2000 {
            rows.push(row(now, level, &text));
        }
    }
    database.insert(&rows).expect("insert");
    let before = database.used_bytes().expect("used");
    // Room for about the high rows only.
    let cap = (before / 3) as i64;
    let mut policy = Retention::default().policy();
    policy.max_bytes = cap;
    let report = database.purge(policy, now).expect("purge");
    assert!(report.by_size > 0);
    assert!(report.used_bytes <= cap as u64, "{report:?} cap {cap}");
    assert_eq!(
        count(&database, "SELECT COUNT(*) FROM logs WHERE priority = 0"),
        0
    );
    assert!(count(&database, "SELECT COUNT(*) FROM logs WHERE priority = 2") > 0);
    // Normal rows go before any high row does.
    let high = count(&database, "SELECT COUNT(*) FROM logs WHERE priority = 2");
    let normal = count(&database, "SELECT COUNT(*) FROM logs WHERE priority = 1");
    assert!(normal == 0 || high == 2000, "normal {normal} high {high}");
}

#[test]
fn size_is_measured_as_used_pages() {
    let dir = tempfile::tempdir().expect("temp dir");
    let (database, _) = db::open(&dir.path().join(DB_FILE));
    let database = database.expect("opened");
    let text = "y".repeat(1000);
    let rows: Vec<_> = (0..1000).map(|_| row(1, 2, &text)).collect();
    let mut database = database;
    database.insert(&rows).expect("insert");
    let full = database.used_bytes().expect("used");
    database
        .conn()
        .execute("DELETE FROM logs", [])
        .expect("delete");
    let page_size = count(&database, "PRAGMA page_size") as u64;
    let pages = count(&database, "PRAGMA page_count") as u64;
    let used = database.used_bytes().expect("used");
    assert!(used < full / 10, "used {used} full {full}");
    assert!(used < pages * page_size, "freed pages count as unused");
}

#[test]
fn a_corrupt_logs_db_is_moved_aside_and_startup_continues() {
    let dir = tempfile::tempdir().expect("temp dir");
    let path = dir.path().join(DB_FILE);
    std::fs::write(&path, b"this is not a sqlite database, not at all......").expect("write");
    let (database, notes) = db::open(&path);
    let mut database = database.expect("a new logs.db");
    assert_eq!(notes.len(), 1, "{notes:?}");
    assert!(notes[0].contains("moved it to"), "{notes:?}");
    let aside = std::fs::read_dir(dir.path())
        .expect("read dir")
        .filter_map(|e| e.ok())
        .any(|e| {
            e.file_name()
                .to_string_lossy()
                .starts_with("logs.db.corrupt-")
        });
    assert!(aside, "the corrupt file was not kept");
    database.insert(&[row(1, 2, "works")]).expect("insert");
}

// --- moss.log ---------------------------------------------------------------

#[test]
fn the_text_file_rotates_by_size_and_keeps_a_bounded_count() {
    let dir = tempfile::tempdir().expect("temp dir");
    let mut file = textfile::TextFile::open(dir.path(), 100, 3).expect("open");
    let line = "z".repeat(29); // 30 bytes with the newline
    for _ in 0..50 {
        file.write_line(&line).expect("write");
    }
    file.flush().expect("flush");
    let files = list_files(dir.path());
    let names: Vec<&str> = files.iter().map(|f| f.name.as_str()).collect();
    assert_eq!(names, ["moss.log", "moss.log.1", "moss.log.2"]);
    let total: u64 = files.iter().map(|f| f.size).sum();
    assert!(files.iter().all(|f| f.size <= 100), "{files:?}");
    assert!(total <= 300, "{files:?}");
    assert!(!dir.path().join("moss.log.3").exists());
}

#[test]
fn an_unwritable_log_folder_leaves_the_file_out() {
    let dir = tempfile::tempdir().expect("temp dir");
    let blocker = dir.path().join("not-a-dir");
    std::fs::write(&blocker, b"file").expect("write");
    let mut opts = options(dir.path());
    opts.log_dir = Some(blocker.join("logs"));
    let built = build(opts);
    assert_eq!(built.notes.len(), 1, "{:?}", built.notes);
    assert!(built.notes[0].contains("continuing without a log file"));
    let guard = built.guard.expect("logs.db still works");
    crate::platform::testlog::with(built.subscriber, || tracing::info!("still stored"));
    guard.shutdown();
    assert_eq!(test_rows(dir.path()).len(), 1);
}

#[test]
fn text_lines_escape_newlines_and_control_characters() {
    let line = textfile::format_line(&LogRow {
        at: 0,
        level: 4,
        target: "moss::scan",
        message: "probe failed\nffprobe: bad\r\u{1b}[31m".to_string(),
        fields: vec![("file", "a\nINFO forged".to_string())],
        request_id: Some("r1".to_string()),
        ..LogRow::default()
    });
    assert!(!line.contains('\n') && !line.contains('\r'), "{line}");
    assert_eq!(
        line,
        "1970-01-01T00:00:00.000Z ERROR [r1] moss::scan: probe failed\\nffprobe: bad\\r\\u{1b}[31m file=a\\nINFO forged"
    );
}
