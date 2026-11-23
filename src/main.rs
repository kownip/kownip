//! Command moss runs the media server. Port of `cmd/moss`.

use std::net::{IpAddr, SocketAddr};
use std::sync::Arc;

use moss::admin::dashboard::{Memory, MemoryStats};
use moss::app::{App, Deps};
use moss::platform::config::{self, Config};
use moss::platform::logging::Handle;
use moss::platform::logs;
use tokio::net::TcpListener;
use tokio_util::sync::CancellationToken;

/// The global allocator; its stats feed the dashboard (handoff O20).
#[cfg(test)]
#[path = "main_tests.rs"]
mod tests;

#[global_allocator]
static ALLOC: tikv_jemallocator::Jemalloc = tikv_jemallocator::Jemalloc;

/// How long a graceful shutdown may take before the remaining connections are
/// force-closed. Go's `serve` used 15 seconds.
const SHUTDOWN_GRACE: std::time::Duration = std::time::Duration::from_secs(15);

/// Go's `ReadHeaderTimeout`.
const HEADER_READ_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(10);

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
    serve_on(cfg, handle, note, None, None).await
}

/// [`serve`] over a listener the caller bound, as Go's `serve(ctx, cfg,
/// logger, ln)` took one in its tests.
async fn serve_on(
    cfg: Config,
    handle: Arc<dyn Handle>,
    note: Note,
    listener: Option<TcpListener>,
    shutdown: Option<CancellationToken>,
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

    let listener = match listener {
        Some(listener) => listener,
        None => TcpListener::bind(&cfg.http_addr)
            .await
            .map_err(|e| format!("listen {}: {e}", cfg.http_addr))?,
    };
    let local = listener.local_addr().map_err(|e| e.to_string())?;
    if !is_loopback(local) {
        note(
            "listening on a non-loopback address: anyone who can reach it can read and add \
             libraries and stream their files (no authentication is configured)",
            true,
        );
    }

    let server = moss::server::from_app(&app).await;
    let oidc = server.oidc_provider();
    let router = server.into_router();
    let shutdown = shutdown.unwrap_or_default();
    if let Some(provider) = oidc {
        tokio::spawn(provider.run_cleanup(shutdown.clone()));
    }
    let signal = shutdown.clone();
    tokio::spawn(async move {
        wait_for_signal().await;
        signal.cancel();
    });

    note(
        &format!("server listening addr={local} data_dir={}", cfg.data_dir),
        false,
    );
    let served = accept_loop(listener, router, shutdown.clone()).await;

    note("shutting down", false);
    app.close().await?;
    served
}

/// Accepts connections until `shutdown` fires, then waits up to
/// [`SHUTDOWN_GRACE`] for them to finish and force-closes the rest (long
/// media streams outlive the grace period).
async fn accept_loop(
    listener: TcpListener,
    router: axum::routing::Router,
    shutdown: CancellationToken,
) -> Result<(), String> {
    use hyper::service::service_fn;
    use hyper_util::rt::{TokioIo, TokioTimer};
    use tower::ServiceExt as _;

    let mut connections = tokio::task::JoinSet::new();
    let mut builder = hyper::server::conn::http1::Builder::new();
    builder
        .timer(TokioTimer::new())
        .header_read_timeout(HEADER_READ_TIMEOUT);

    loop {
        let accepted = tokio::select! {
            _ = shutdown.cancelled() => break,
            accepted = listener.accept() => accepted,
        };
        let (stream, peer) = match accepted {
            Ok(accepted) => accepted,
            Err(e) => {
                if shutdown.is_cancelled() {
                    break;
                }
                // A failed accept is not fatal: the next one may work.
                tracing::warn!("accept: {e}");
                continue;
            }
        };
        let io = TokioIo::new(stream);
        let router = router.clone();
        let builder = builder.clone();
        let service = service_fn(move |mut request: hyper::Request<hyper::body::Incoming>| {
            let router = router.clone();
            async move {
                // The loopback-only handlers read the real peer address.
                request
                    .extensions_mut()
                    .insert(axum::extract::connect_info::ConnectInfo(peer));
                router.oneshot(request.map(axum::body::Body::new)).await
            }
        });
        // `with_upgrades` lets the Lounge Room socket take over the stream.
        // hyper-util's `GracefulShutdown` does not watch such a connection,
        // so each one starts its own graceful shutdown.
        let mut connection = Box::pin(builder.serve_connection(io, service).with_upgrades());
        let stop = shutdown.clone();
        connections.spawn(async move {
            tokio::select! {
                _ = connection.as_mut() => return,
                _ = stop.cancelled() => connection.as_mut().graceful_shutdown(),
            }
            let _ = connection.await;
        });
    }

    tokio::select! {
        _ = async { while connections.join_next().await.is_some() {} } => {}
        _ = tokio::time::sleep(SHUTDOWN_GRACE) => {
            // Long streams outlived the grace period.
            connections.abort_all();
        }
    }
    while connections.join_next().await.is_some() {}
    Ok(())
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

/// Whether a host:port address only accepts local clients, as Go's
/// `isLoopback` for `net.Listen`'s address.
fn is_loopback(addr: SocketAddr) -> bool {
    let ip: IpAddr = addr.ip();
    moss::admin::peer::is_loopback(Some(SocketAddr::new(ip, 0)))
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
