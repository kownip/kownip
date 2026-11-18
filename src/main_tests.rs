//! The Go tests of `cmd/moss/main_test.go` that need the binary's internals.

use std::sync::{Arc, Mutex};

use super::*;

/// The environment is process-wide, so the temp-dir tests take turns.
static ENV_LOCK: Mutex<()> = Mutex::new(());

/// Collects the note lines, as Go's `syncBuf` logger did.
#[derive(Default, Clone)]
struct Notes(Arc<Mutex<Vec<String>>>);

impl Notes {
    fn note(&self) -> Note {
        let lines = Arc::clone(&self.0);
        Arc::new(move |line: &str, _warn: bool| {
            lines.lock().expect("notes lock").push(line.to_string());
        })
    }

    fn captured(&self) -> String {
        self.0.lock().expect("notes lock").join("\n")
    }
}

/// A valid configuration over a fresh data directory.
fn test_config(dir: &std::path::Path) -> Config {
    let mut cfg = Config {
        http_addr: "127.0.0.1:0".to_string(),
        data_dir: dir.to_string_lossy().into_owned(),
        db_driver: "sqlite".to_string(),
        db_dsn: dir.join("moss.db").to_string_lossy().into_owned(),
        log_level: "info".to_string(),
        signing_key: moss::platform::secrets::Secret::new("k"),
        session_idle: config::DEFAULT_SESSION_IDLE,
        session_drop: config::DEFAULT_SESSION_DROP,
        auth_session_ttl: config::DEFAULT_AUTH_SESSION_TTL,
        auth_session_max_age: config::DEFAULT_AUTH_SESSION_MAX_AGE,
        playback_link_ttl: config::DEFAULT_PLAYBACK_LINK_TTL,
        library_scan_interval: "manual".to_string(),
        ..Config::default()
    };
    let _ = &mut cfg;
    cfg
}

/// `TestIsLoopback`.
#[test]
fn is_loopback() {
    let cases: &[(&str, bool)] = &[
        ("127.0.0.1:8080", true),
        ("127.1.2.3:8080", true),
        ("[::1]:8080", true),
        ("0.0.0.0:8080", false),
        ("[::]:8080", false),
        ("192.168.1.5:8080", false),
    ];
    for (addr, want) in cases {
        let addr: SocketAddr = addr.parse().expect("socket addr");
        assert_eq!(super::is_loopback(addr), *want, "is_loopback({addr})");
    }
}

/// `TestNewLoggerLevels`: anything but debug/warn/error is info, and a filter
/// at error logs no warning.
#[test]
fn new_logger_levels() {
    for (level, want_debug) in [
        ("debug", true),
        ("info", false),
        ("warn", false),
        ("error", false),
        ("bogus", false),
    ] {
        let filter = LevelFilter::from_level(Level::parse(level).tracing());
        assert_eq!(
            filter == LevelFilter::DEBUG,
            want_debug,
            "level {level:?} logs debug"
        );
    }
    let error = LevelFilter::from_level(Level::Error.tracing());
    assert_eq!(error, LevelFilter::ERROR, "level error logs a warning");
}

async fn serve_test(
    addr: &str,
) -> (
    Notes,
    tokio::task::JoinHandle<Result<(), String>>,
    CancellationToken,
) {
    let listener = TcpListener::bind(addr).await.expect("listen");
    let dir = tempfile::tempdir().expect("temp dir");
    let cfg = test_config(dir.path());
    let notes = Notes::default();
    let shutdown = CancellationToken::new();
    let note = notes.note();
    let token = shutdown.clone();
    let handle = tokio::spawn(async move {
        // The temp directory lives with the task.
        let _dir = dir;
        serve_on(cfg, Arc::new(NoLevel), note, Some(listener), Some(token)).await
    });
    (notes, handle, shutdown)
}

struct NoLevel;

impl Handle for NoLevel {
    fn set_level(&self, _level: Level) {}
}

/// `TestServeWarnsOnNonLoopbackAndStopsOnCancel`.
#[tokio::test]
async fn serve_warns_on_non_loopback_and_stops_on_cancel() {
    let (notes, handle, shutdown) = serve_test("0.0.0.0:0").await;
    let notes_seen = notes.clone();
    tokio::time::timeout(std::time::Duration::from_secs(10), async {
        loop {
            if notes_seen.captured().contains("moss listening") {
                return;
            }
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("the listening line");
    assert!(
        notes.captured().contains("no authentication"),
        "no warning for a non-loopback listener:\n{}",
        notes.captured()
    );
    shutdown.cancel();
    let result = tokio::time::timeout(std::time::Duration::from_secs(10), handle)
        .await
        .expect("serve did not return after cancel")
        .expect("join");
    assert!(result.is_ok(), "serve returned {result:?} after cancel");
}

/// `TestServeStaysQuietOnLoopback`.
#[tokio::test]
async fn serve_stays_quiet_on_loopback() {
    let (notes, handle, shutdown) = serve_test("127.0.0.1:0").await;
    let notes_seen = notes.clone();
    tokio::time::timeout(std::time::Duration::from_secs(10), async {
        loop {
            if notes_seen.captured().contains("moss listening") {
                return;
            }
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("the listening line");
    shutdown.cancel();
    let _ = handle.await.expect("join");
    assert!(
        !notes.captured().contains("no authentication"),
        "warned about a loopback listener:\n{}",
        notes.captured()
    );
}

/// `TestUseTempDataDir`.
#[test]
fn use_temp_data_dir() {
    let _env = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    std::env::remove_var("MOSS_DB_DRIVER");
    std::env::remove_var("MOSS_DB_DSN");
    let dir = super::use_temp_data_dir().expect("temp dir");
    assert_eq!(std::env::var("MOSS_DATA_DIR").as_deref(), Ok(dir.as_str()));
    assert!(std::path::Path::new(&dir).exists(), "temporary directory");
    let _ = std::fs::remove_dir_all(&dir);
}

/// `TestUseTempDataDirSigningKey`.
#[test]
fn use_temp_data_dir_signing_key() {
    let _env = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    std::env::remove_var("MOSS_DB_DRIVER");
    std::env::remove_var("MOSS_DB_DSN");
    std::env::remove_var("MOSS_SIGNING_KEY_FILE");
    std::env::remove_var("MOSS_SIGNING_KEY");

    let dir = super::use_temp_data_dir().expect("temp dir");
    let _ = std::fs::remove_dir_all(&dir);
    let key = std::env::var("MOSS_SIGNING_KEY").expect("generated key");
    assert_eq!(
        key.len(),
        64,
        "generated key {key:?}, want 64 hex characters"
    );

    std::env::set_var("MOSS_SIGNING_KEY", "mine");
    let dir = super::use_temp_data_dir().expect("temp dir");
    let _ = std::fs::remove_dir_all(&dir);
    assert_eq!(std::env::var("MOSS_SIGNING_KEY").as_deref(), Ok("mine"));
    std::env::remove_var("MOSS_SIGNING_KEY");
}

/// `TestUseTempDataDirRefusesOtherStorage`.
#[test]
fn use_temp_data_dir_refuses_other_storage() {
    let _env = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    for (key, value) in [
        ("MOSS_DB_DRIVER", "postgres"),
        ("MOSS_DB_DSN", "/var/lib/moss.db"),
    ] {
        std::env::remove_var("MOSS_DB_DRIVER");
        std::env::remove_var("MOSS_DB_DSN");
        std::env::set_var(key, value);
        assert!(
            super::use_temp_data_dir().is_err(),
            "accepted settings that keep data outside the temporary directory ({key})"
        );
        std::env::remove_var(key);
    }
}

/// `TestRunRejectsUnknownArguments`.
#[test]
fn run_rejects_unknown_arguments() {
    assert!(
        run(vec!["serve".to_string()]).is_err(),
        "positional argument"
    );
    assert!(run(vec!["--nope".to_string()]).is_err(), "unknown flag");
}
