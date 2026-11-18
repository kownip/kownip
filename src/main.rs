//! Command moss runs the media server. Port of `cmd/moss`.

use std::net::{IpAddr, SocketAddr};
use std::sync::Arc;

use moss::admin::dashboard::{Memory, MemoryStats};
use moss::app::{App, Deps};
use moss::platform::config::{self, Config};
use moss::platform::logging::{Handle, Level};
use tokio::net::TcpListener;
use tokio_util::sync::CancellationToken;
use tracing_subscriber::filter::LevelFilter;
use tracing_subscriber::layer::SubscriberExt as _;
use tracing_subscriber::util::SubscriberInitExt as _;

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
        eprintln!("moss: {error}");
        std::process::exit(1);
    }
}

/// Reads the flags, sets the data directory and serves until a signal.
fn run(args: Vec<String>) -> Result<(), String> {
    let mut ephemeral = false;
    for arg in &args {
        match arg.as_str() {
            "-ephemeral" | "--ephemeral" => ephemeral = true,
            other if other.starts_with('-') => {
                return Err(format!("flag provided but not defined: {other}"));
            }
            other => return Err(format!("unexpected argument {other:?}")),
        }
    }

    let temp_dir = if ephemeral {
        Some(use_temp_data_dir()?)
    } else {
        None
    };
    let result = run_server();
    if let Some(dir) = temp_dir {
        let _ = std::fs::remove_dir_all(dir);
    }
    result
}

/// Points the data directory (and so the database and the transcode work
/// folder) at a new temporary directory by setting `MOSS_DATA_DIR`, and returns
/// it for the caller to delete. It also sets a random signing key unless one is
/// configured.
fn use_temp_data_dir() -> Result<String, String> {
    if std::env::var("MOSS_DB_DRIVER").as_deref() == Ok("postgres") {
        return Err("--ephemeral needs the sqlite database, but MOSS_DB_DRIVER is postgres".into());
    }
    if std::env::var("MOSS_DB_DSN").is_ok_and(|dsn| !dsn.is_empty()) {
        return Err("--ephemeral stores the database in a temporary directory, so MOSS_DB_DSN must be unset".into());
    }
    let dir = std::env::temp_dir().join(format!(
        "moss-ephemeral-{}-{}",
        std::process::id(),
        moss_temp_suffix()
    ));
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let setup = || -> Result<(), String> {
        std::env::set_var("MOSS_DATA_DIR", &dir);
        if std::env::var("MOSS_SIGNING_KEY").is_ok_and(|v| !v.is_empty())
            || std::env::var("MOSS_SIGNING_KEY_FILE").is_ok_and(|v| !v.is_empty())
        {
            return Ok(());
        }
        let mut key = [0u8; 32];
        getrandom(&mut key)?;
        std::env::set_var("MOSS_SIGNING_KEY", hex::encode(key));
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

fn getrandom(buffer: &mut [u8]) -> Result<(), String> {
    use std::io::Read as _;
    std::fs::File::open("/dev/urandom")
        .map_err(|e| e.to_string())?
        .read_exact(buffer)
        .map_err(|e| e.to_string())
}

/// Loads the configuration, sets up logging and serves until a signal.
fn run_server() -> Result<(), String> {
    let cfg = config::load().map_err(|e| e.to_string())?;
    cfg.validate().map_err(|e| e.to_string())?;
    let handle = init_logging(&cfg.log_level);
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

/// The tracing subscriber: a reloadable level filter and a stderr fmt layer.
fn init_logging(level: &str) -> Arc<dyn Handle> {
    let (filter, reload) = tracing_subscriber::reload::Layer::new(LevelFilter::from_level(
        Level::parse(level).tracing(),
    ));
    let _ = tracing_subscriber::registry()
        .with(filter)
        .with(
            tracing_subscriber::fmt::layer()
                .with_writer(std::io::stderr)
                .with_target(false),
        )
        .try_init();
    Arc::new(ReloadHandle { reload })
}

/// The settings service's view of the reloadable filter.
struct ReloadHandle {
    reload: tracing_subscriber::reload::Handle<LevelFilter, tracing_subscriber::Registry>,
}

impl Handle for ReloadHandle {
    fn set_level(&self, level: Level) {
        let _ = self
            .reload
            .modify(|filter| *filter = LevelFilter::from_level(level.tracing()));
    }
}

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
    let router = server.into_router();
    let shutdown = shutdown.unwrap_or_default();
    let signal = shutdown.clone();
    tokio::spawn(async move {
        wait_for_signal().await;
        signal.cancel();
    });

    note(
        &format!("moss listening addr={local} data_dir={}", cfg.data_dir),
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
    use hyper_util::server::graceful::GracefulShutdown;
    use tower::ServiceExt as _;

    let graceful = GracefulShutdown::new();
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
        let connection = builder.serve_connection(io, service);
        let watched = graceful.watch(connection);
        connections.spawn(async move {
            let _ = watched.await;
        });
    }

    tokio::select! {
        _ = graceful.shutdown() => {}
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
