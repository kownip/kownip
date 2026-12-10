//! Times one API request through the request id middleware and the request
//! log, with the stored log off, at `warn` (the fast path: a 200 is not
//! written), at `info` (every request is a row) and with debug logging on.
//! Run with `cargo bench --bench request_logging`. A plain `main`: it prints
//! nanoseconds per request.

use std::sync::Arc;
use std::time::Instant;

use axum::body::Body;
use axum::extract::Request;
use axum::middleware::{from_fn, Next};
use axum::response::Response;
use axum::routing::get;
use moss::server::{RequestLog, TracingRequestLog};
use moss_platform::api::requestid;
use moss_platform::logging::{Handle as _, Level};
use moss_platform::logs;
use tower::ServiceExt as _;

const REQUESTS: u32 = 20_000;

/// What `server::access_log` does per request.
async fn access_log(request: Request, next: Next) -> Response {
    let log = TracingRequestLog;
    if !log.wants_api_log() {
        return next.run(request).await;
    }
    let every = log.wants_every_request();
    let method = request.method().clone();
    let uri = request.uri().clone();
    let started = Instant::now();
    let response = next.run(request).await;
    let duration_ms = started.elapsed().as_millis() as i64;
    let status = response.status().as_u16();
    if !every && status < 400 {
        return response;
    }
    let ids = requestid::current().unwrap_or_default();
    log.api_request(&ids, method.as_str(), uri.path(), status, None, duration_ms);
    response
}

fn router() -> axum::Router {
    axum::Router::new()
        .route("/api/v1/x", get(|| async { "ok" }))
        .layer(from_fn(access_log))
        .layer(from_fn(requestid::assign))
}

fn run(name: &str, runtime: &tokio::runtime::Runtime) {
    let router = router();
    let start = Instant::now();
    runtime.block_on(async {
        for _ in 0..REQUESTS {
            let request = Request::get("/api/v1/x")
                .body(Body::empty())
                .expect("request");
            let response = router.clone().oneshot(request).await.expect("response");
            std::hint::black_box(response);
        }
    });
    let per = start.elapsed().as_nanos() / u128::from(REQUESTS);
    println!("{name:<28} {per:>8} ns/request");
}

fn with_logs(name: &str, level: Level, debug: bool, runtime: &tokio::runtime::Runtime) {
    let dir = tempfile::tempdir().expect("temp dir");
    let built = logs::build(logs::Options {
        level,
        stderr: false,
        db_path: Some(dir.path().join(logs::DB_FILE)),
        log_dir: Some(dir.path().join("logs")),
        file_max_bytes: logs::FILE_MAX_BYTES,
        file_count: logs::FILE_COUNT,
        channel_rows: logs::CHANNEL_ROWS,
    });
    let levels: Arc<logs::Levels> = built.levels;
    let guard = built.guard.expect("writer");
    tracing::subscriber::with_default(built.subscriber, || {
        if debug {
            let until = moss_platform::timestamp::Timestamp::now().add(
                moss_platform::timestamp::Duration(moss_platform::timestamp::HOUR.0),
            );
            levels.set_logs_setting(
                moss_platform::config::LOGS_DEBUG_UNTIL,
                &moss_platform::config::SettingValue::Text(until.rfc3339()),
            );
        }
        run(name, runtime);
    });
    let dropped = levels
        .stats()
        .dropped
        .load(std::sync::atomic::Ordering::Relaxed);
    if dropped > 0 {
        println!("{:<28} {dropped:>8} rows dropped", "");
    }
    guard.shutdown();
}

fn main() {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("runtime");
    run("no subscriber", &runtime);
    with_logs("stored log at warn", Level::Warn, false, &runtime);
    with_logs("stored log at info", Level::Info, false, &runtime);
    with_logs("stored log, debug window", Level::Info, true, &runtime);
}
