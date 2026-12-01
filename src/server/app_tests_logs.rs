//! The stored request log over the real router: request rows carry the
//! request id the client saw and the signed-in user. A normal request is a
//! debug line, so the `info` and `warn` levels store only failed ones.

use http::Method;

use super::app_tests::new_env;
use crate::platform::logging::{Handle as _, Level};
use crate::platform::logs;

/// The `api request` rows: (request id, user id, level, priority, fields).
fn request_rows(dir: &std::path::Path) -> Vec<(String, Option<String>, i64, i64, String)> {
    let conn = rusqlite::Connection::open(dir.join(logs::DB_FILE)).expect("open logs.db");
    let mut stmt = conn
        .prepare(
            "SELECT request_id, user_id, level, priority, fields FROM logs \
             WHERE message = 'api request' ORDER BY id",
        )
        .expect("prepare");
    stmt.query_map([], |row| {
        Ok((
            row.get::<_, Option<String>>(0)?.unwrap_or_default(),
            row.get(1)?,
            row.get(2)?,
            row.get(3)?,
            row.get::<_, Option<String>>(4)?.unwrap_or_default(),
        ))
    })
    .expect("query")
    .collect::<Result<_, _>>()
    .expect("rows")
}

fn options(dir: &std::path::Path, level: Level) -> logs::Options {
    logs::Options {
        level,
        stderr: false,
        db_path: Some(dir.join(logs::DB_FILE)),
        log_dir: None,
        file_max_bytes: logs::FILE_MAX_BYTES,
        file_count: logs::FILE_COUNT,
        channel_rows: logs::CHANNEL_ROWS,
    }
}

#[tokio::test]
async fn request_rows_carry_the_request_id_and_the_user() {
    let dir = tempfile::tempdir().expect("temp dir");
    let built = logs::build(options(dir.path(), Level::Debug));
    let guard = built.guard.expect("writer");
    let levels = built.levels;
    let _default = crate::platform::testlog::capture(built.subscriber);
    let mut env = new_env().await;
    env.use_tracing_request_log().await;
    // The app sets the configured level; keep the test's.
    levels.set_level(Level::Debug);
    let admin = env.user_id("admin").await;

    let (status, _, headers) = env.call(Method::GET, "/api/v1/libraries", None).await;
    assert_eq!(status, 200);
    let ok_id = headers["x-request-id"].to_str().expect("id").to_string();
    let (status, _, headers) = env.call(Method::GET, "/api/v1/nope", None).await;
    assert_eq!(status, 404);
    let missing_id = headers["x-request-id"].to_str().expect("id").to_string();
    let (status, _, _) = env
        .call_with(None, Method::GET, "/api/v1/server", None)
        .await;
    assert_eq!(status, 200);
    guard.flush();

    let rows = request_rows(dir.path());
    assert_eq!(rows.len(), 3, "{rows:?}");
    assert_eq!(rows[0].0, ok_id);
    assert_eq!(rows[0].1.as_deref(), Some(admin.as_str()));
    assert_eq!((rows[0].2, rows[0].3), (1, 1), "debug, normal priority");
    assert_eq!(rows[1].0, missing_id);
    assert_eq!(
        (rows[1].2, rows[1].3),
        (3, 1),
        "a failed request is a warning"
    );
    assert_eq!(rows[2].1, None, "no session, no user");
    // No bodies and no headers: method, path, status and duration only.
    assert!(
        rows[0].4.contains(r#""path":"/api/v1/libraries""#),
        "{}",
        rows[0].4
    );
    assert!(!rows[0].4.contains("Bearer") && !rows[0].4.contains(&env.token));
    drop(env);
    guard.shutdown();
}

#[tokio::test]
async fn info_stores_only_failed_requests() {
    only_failed_requests_at(Level::Info).await;
}

#[tokio::test]
async fn warn_stores_only_failed_requests() {
    only_failed_requests_at(Level::Warn).await;
}

async fn only_failed_requests_at(level: Level) {
    let dir = tempfile::tempdir().expect("temp dir");
    let built = logs::build(options(dir.path(), level));
    let guard = built.guard.expect("writer");
    let levels = built.levels;
    let _default = crate::platform::testlog::capture(built.subscriber);
    let mut env = new_env().await;
    env.use_tracing_request_log().await;
    // The app sets the configured level; keep the test's.
    levels.set_level(level);

    let (status, _, _) = env.call(Method::GET, "/api/v1/libraries", None).await;
    assert_eq!(status, 200);
    let (status, _, headers) = env.call(Method::GET, "/api/v1/nope", None).await;
    assert_eq!(status, 404);
    let missing_id = headers["x-request-id"].to_str().expect("id").to_string();
    guard.flush();

    let rows = request_rows(dir.path());
    assert_eq!(rows.len(), 1, "{rows:?}");
    assert_eq!(rows[0].0, missing_id);
    drop(env);
    guard.shutdown();
}
