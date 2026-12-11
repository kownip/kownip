//! The log pipeline's tests. Each one builds its own subscriber and routes
//! its thread's events to it with [`crate::testlog`], never
//! globally.

use std::path::Path;
use std::sync::Arc;

use tracing::Instrument as _;

use super::*;
use crate::api::requestid::{self, RequestId};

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
    priority: i64,
    target: String,
    message: String,
    fields: Option<String>,
    request_id: Option<String>,
    client_request_id: Option<String>,
    user_id: Option<String>,
    job_id: Option<String>,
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
            priority: row.get(1)?,
            target: row.get(2)?,
            message: row.get(3)?,
            fields: row.get(4)?,
            request_id: row.get(5)?,
            client_request_id: row.get(6)?,
            user_id: row.get(7)?,
            job_id: row.get(8)?,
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
fn request_rows_take_ids_from_the_span_and_the_task_local() {
    let dir = tempfile::tempdir().expect("temp dir");
    let built = build(options(dir.path()));
    let guard = built.guard.expect("writer");
    crate::testlog::with(built.subscriber, || {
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
    crate::testlog::with(built.subscriber, || {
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
fn the_debug_window_raises_the_stored_log_only_while_it_lasts() {
    let dir = tempfile::tempdir().expect("temp dir");
    let built = build(options(dir.path()));
    let guard = built.guard.expect("writer");
    let levels = Arc::clone(&built.levels);
    crate::testlog::with(built.subscriber, || {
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
    assert!(store_targets(Level::Error).would_enable("moss_usenet::nntp::pool", &L::WARN));
    assert!(!stored.would_enable("moss_usenet::reader", &L::INFO));

    let stderr = stderr_targets(Level::Info, true);
    assert!(stderr.would_enable("moss::scan", &L::INFO));
    assert!(!stderr.would_enable("moss::scan", &L::DEBUG));
    assert!(!stderr.would_enable(REQUEST_TARGET, &L::ERROR));
    assert!(!stderr.would_enable(PANIC_TARGET, &L::ERROR));
    assert!(!stderr_targets(Level::Info, false).would_enable("moss::scan", &L::ERROR));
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
