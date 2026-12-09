//! Command moss runs the media server. Port of `cmd/moss`.

use std::sync::Arc;

use moss::admin::dashboard::{Memory, MemoryStats};
use moss::app::{App, Deps, SHUTDOWN_GRACE};
use moss::platform::config::{self, Config};
use moss::platform::logging::Handle;
use moss::platform::logs;
use moss::server::listener::Listeners;
use tokio_util::sync::CancellationToken;

/// The global allocator; its stats feed the dashboard (handoff O20).
#[cfg(test)]
#[path = "main_tests.rs"]
mod tests;

#[global_allocator]
static ALLOC: tikv_jemallocator::Jemalloc = tikv_jemallocator::Jemalloc;

fn main() {
    if let Err(error) = run(std::env::args().skip(1).collect()) {
        // A failure after logging started is in the log already, and on
        // stderr unless stderr is off.
        if error.print {
            eprintln!("system: {}", error.message);
        }
        std::process::exit(1);
    }
}

/// Why [`run`] failed, and whether `main` still has to print it.
#[derive(Debug)]
struct RunError {
    message: String,
    print: bool,
}

impl From<String> for RunError {
    fn from(message: String) -> Self {
        RunError {
            message,
            print: true,
        }
    }
}

/// Reads the flags, sets the data directory, starts logging and serves until
/// a signal. Logging starts before the configuration is read, so a
/// configuration error reaches `moss.log` and `logs.db` too.
fn run(args: Vec<String>) -> Result<(), RunError> {
    let mut ephemeral = false;
    for arg in &args {
        match arg.as_str() {
            "-ephemeral" | "--ephemeral" => ephemeral = true,
            other if other.starts_with('-') => {
                return Err(format!("flag provided but not defined: {other}").into());
            }
            other => return Err(format!("unexpected argument {other:?}").into()),
        }
    }

    let temp_dir = if ephemeral {
        Some(use_temp_data_dir()?)
    } else {
        None
    };
    let opts = logs::Options::from_env();
    let stderr = opts.stderr;
    let (levels, guard) = logs::init(opts);
    logs::install_panic_hook();
    let result = run_server(levels);
    if let Err(error) = &result {
        tracing::error!(target: logs::STARTUP_TARGET, "system: {error}");
    }
    // `process::exit` skips destructors: write the last lines now. The
    // writer also has to stop before the temporary directory goes.
    if let Some(guard) = guard {
        guard.shutdown();
    }
    if let Some(dir) = temp_dir {
        let _ = std::fs::remove_dir_all(dir);
    }
    result.map_err(|message| RunError {
        message,
        print: !stderr,
    })
}

/// Points the data directory (and so the database and the transcode work
/// folder) at a new temporary directory by setting `KOWNIP_SERVER_DATA_DIR`, and returns
/// it for the caller to delete. It also sets a random signing key unless one is
/// configured.
fn use_temp_data_dir() -> Result<String, String> {
    if std::env::var("KOWNIP_SERVER_DB_DRIVER").as_deref() == Ok("postgres") {
        return Err(
            "--ephemeral needs the sqlite database, but KOWNIP_SERVER_DB_DRIVER is postgres".into(),
        );
    }
    if std::env::var("KOWNIP_SERVER_DB_DSN").is_ok_and(|dsn| !dsn.is_empty()) {
        return Err("--ephemeral stores the database in a temporary directory, so KOWNIP_SERVER_DB_DSN must be unset".into());
    }
    let dir = std::env::temp_dir().join(format!(
        "moss-ephemeral-{}-{}",
        std::process::id(),
        moss_temp_suffix()
    ));
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let setup = || -> Result<(), String> {
        std::env::set_var("KOWNIP_SERVER_DATA_DIR", &dir);
        Ok(())
    };
    if let Err(e) = setup() {
        let _ = std::fs::remove_dir_all(&dir);
        return Err(e);
    }
    Ok(dir.to_string_lossy().into_owned())
}

fn moss_temp_suffix() -> u128 {
    use std::time::{SystemTime, UNIX_EPOCH};
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0)
}

/// Loads the configuration and serves until a signal. The app sets the level
/// and the other log settings once the stored settings are read.
fn run_server(handle: Arc<logs::Levels>) -> Result<(), String> {
    let cfg = config::load().map_err(|e| e.to_string())?;
    cfg.validate().map_err(|e| e.to_string())?;
    let handle: Arc<dyn Handle> = handle;
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .map_err(|e| e.to_string())?;
    let note: Note = Arc::new(|line: &str, warn: bool| {
        if warn {
            tracing::warn!("{line}");
        } else {
            tracing::info!("{line}");
        }
    });
    runtime.block_on(serve(cfg, handle, note))
}

/// Where the three startup lines go: Go's injected `*slog.Logger` in tests.
pub type Note = Arc<dyn Fn(&str, bool) + Send + Sync>;

/// Serves HTTP until `shutdown` ends, then shuts down in order: stop taking
/// requests, then stop the engine and the database.
async fn serve(cfg: Config, handle: Arc<dyn Handle>, note: Note) -> Result<(), String> {
    serve_until(cfg, handle, note, CancellationToken::new()).await
}

/// [`serve`], also until `shutdown` is cancelled.
async fn serve_until(
    cfg: Config,
    handle: Arc<dyn Handle>,
    note: Note,
    shutdown: CancellationToken,
) -> Result<(), String> {
    let app = App::new(
        cfg.clone(),
        Deps {
            log_handle: Some(Arc::clone(&handle)),
            memory: Some(Arc::new(JemallocStats)),
            ..Deps::default()
        },
    )
    .await
    .map_err(|e| e.to_string())?;

    let listeners = match Listeners::bind(&app).await {
        Ok(listeners) => listeners,
        Err(e) => {
            app.close().await?;
            return Err(e);
        }
    };

    let server = moss::server::from_app(&app).await;
    let signin = server.signin();
    let router = server.into_router();
    tokio::spawn(signin.run_cleanup(shutdown.clone()));
    let signal = shutdown.clone();
    tokio::spawn(async move {
        wait_for_signal().await;
        signal.cancel();
    });

    let local = listeners.plain_addr().map_err(|e| e.to_string())?;
    note(
        &format!("server listening addr={local} data_dir={}", cfg.data_dir),
        false,
    );
    if let Some(local) = listeners.https_addr() {
        note(&format!("https listening addr={local}"), false);
    }
    let served = listeners
        .serve(&app, router, shutdown, SHUTDOWN_GRACE)
        .await;

    note("shutting down", false);
    app.close().await?;
    served
}

/// Waits for SIGINT or SIGTERM.
async fn wait_for_signal() {
    #[cfg(unix)]
    {
        use tokio::signal::unix::{signal, SignalKind};
        let mut term = match signal(SignalKind::terminate()) {
            Ok(term) => term,
            Err(_) => {
                let _ = tokio::signal::ctrl_c().await;
                return;
            }
        };
        tokio::select! {
            _ = tokio::signal::ctrl_c() => {}
            _ = term.recv() => {}
        }
    }
    #[cfg(not(unix))]
    {
        let _ = tokio::signal::ctrl_c().await;
    }
}

/// The dashboard's process memory: jemalloc's allocated and resident bytes.
struct JemallocStats;

impl MemoryStats for JemallocStats {
    fn memory(&self) -> Option<Memory> {
        // jemalloc's stats cache is read after an epoch advance.
        tikv_jemalloc_ctl::epoch::advance().ok()?;
        let allocated = tikv_jemalloc_ctl::stats::allocated::read().ok()?;
        let resident = tikv_jemalloc_ctl::stats::resident::read().ok()?;
        Some(Memory {
            alloc_bytes: allocated as u64,
            sys_bytes: resident as u64,
        })
    }
}
