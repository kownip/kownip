//! Starting timed scans of libraries whose interval has elapsed. Port of
//! `internal/catalog/scan/timer.go`.

use std::collections::HashMap;
use std::sync::Arc;

use tokio_util::sync::CancellationToken;

use crate::catalog::Library;
use crate::schedule::{library_due, ServerZone};
use crate::timestamp::{Duration, Timestamp, SECOND};

/// How often the timer checks for libraries that are due.
pub const DEFAULT_TICK: Duration = Duration(30 * SECOND.0);

/// Lists the libraries the timer considers.
#[async_trait::async_trait]
pub trait LibraryLister: Send + Sync {
    /// Every library.
    async fn list_libraries(&self) -> crate::catalog::Result<Vec<Library>>;
}

/// Starts a timed scan of one library.
#[async_trait::async_trait]
pub trait TimedStarter: Send + Sync {
    /// Whether a scan was started.
    async fn start_timed(&self, library_id: &str) -> crate::catalog::Result<bool>;
}

// The app composition wires the catalog and the scan starter straight in,
// as Go's `scan.NewTimer(store, scans, logger)` took them.
#[async_trait::async_trait]
impl LibraryLister for crate::catalog::Store {
    async fn list_libraries(&self) -> crate::catalog::Result<Vec<Library>> {
        crate::catalog::Store::list_libraries(self).await
    }
}

#[async_trait::async_trait]
impl TimedStarter for super::tasks::Starter {
    async fn start_timed(&self, library_id: &str) -> crate::catalog::Result<bool> {
        super::tasks::Starter::start_timed(self, library_id).await
    }
}

/// Starts scans, at the normal level, of libraries whose scan interval has
/// elapsed. Metadata refreshes are not started here.
pub struct Timer {
    store: Arc<dyn LibraryLister>,
    starter: Arc<dyn TimedStarter>,
    /// How often due libraries are checked.
    pub tick: Duration,
    /// The clock.
    pub now: Arc<dyn Fn() -> Timestamp + Send + Sync>,
    /// The server time zone, which cron schedules run in.
    pub zone: Arc<ServerZone>,
    /// Where warnings go; Go's `*slog.Logger` field, which its tests captured.
    pub warn: Arc<dyn Fn(&str) + Send + Sync>,
    /// When a scan was last started per library: a scan that fails never
    /// records `last_scan_at`, so without this a broken library would be
    /// retried every tick instead of every interval.
    attempted: std::sync::Mutex<HashMap<String, Timestamp>>,
}

impl Timer {
    /// A timer over the lister and the starter.
    pub fn new(store: Arc<dyn LibraryLister>, starter: Arc<dyn TimedStarter>) -> Timer {
        Timer {
            store,
            starter,
            tick: DEFAULT_TICK,
            now: Arc::new(Timestamp::now),
            zone: Arc::new(ServerZone::default()),
            warn: Arc::new(|message| tracing::warn!("{message}")),
            attempted: std::sync::Mutex::new(HashMap::new()),
        }
    }

    /// Checks for due libraries every `tick` until `cancel` ends.
    pub async fn run(&self, cancel: CancellationToken) {
        let tick = if self.tick.0 <= 0 {
            DEFAULT_TICK
        } else {
            self.tick
        };
        let mut interval = tokio::time::interval(tick.std());
        interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        // The first tick fires immediately; Go's ticker waits one period.
        interval.tick().await;
        loop {
            tokio::select! {
                _ = cancel.cancelled() => return,
                _ = interval.tick() => self.scan_due(&cancel).await,
            }
        }
    }

    /// Runs the timer in its own task. The returned [`Handle`] stops it and
    /// waits for it to exit, as Go's returned stop func does.
    pub fn start(self: &Arc<Self>, cancel: CancellationToken) -> Handle {
        let timer = Arc::clone(self);
        let token = cancel.child_token();
        let running = token.clone();
        let handle = tokio::spawn(async move { timer.run(running).await });
        Handle {
            cancel: token,
            handle,
        }
    }

    /// Checks every library once; Go's `scanDue`, which its tests called.
    pub(crate) async fn scan_due(&self, cancel: &CancellationToken) {
        let libraries = match self.store.list_libraries().await {
            Ok(libraries) => libraries,
            Err(e) => {
                if !cancel.is_cancelled() {
                    (self.warn)(&format!("scan: list libraries for schedule: {e}"));
                }
                return;
            }
        };
        let now = (self.now)();
        for mut lib in libraries {
            if cancel.is_cancelled() {
                return;
            }
            if let Ok(attempted) = self.attempted.lock() {
                if let Some(last) = attempted.get(&lib.id) {
                    if last.0 > lib.last_scan_at.0 {
                        lib.last_scan_at = *last;
                    }
                }
            }
            if !due(&lib, now, self.zone.get()) {
                continue;
            }
            let started = self.starter.start_timed(&lib.id).await;
            match started {
                Ok(true) => {}
                Ok(false) => continue,
                Err(e) => {
                    if let Ok(mut attempted) = self.attempted.lock() {
                        attempted.insert(lib.id.clone(), now);
                    }
                    (self.warn)(&format!(
                        "scan: scheduled scan: library_id={} error={e}",
                        lib.id
                    ));
                    continue;
                }
            }
            if let Ok(mut attempted) = self.attempted.lock() {
                attempted.insert(lib.id.clone(), now);
            }
        }
    }
}

/// A running timer: cancel it, then wait for it to exit.
pub struct Handle {
    cancel: CancellationToken,
    handle: tokio::task::JoinHandle<()>,
}

impl Handle {
    /// Stops the timer and waits for its task to end.
    pub async fn stop(self) {
        self.cancel.cancel();
        let _ = self.handle.await;
    }
}

/// Whether the library is due: its interval has elapsed since its last scan,
/// or a cron time has just come. A cron time that passed unnoticed is skipped.
pub fn due(lib: &Library, now: Timestamp, tz: chrono_tz::Tz) -> bool {
    library_due(&lib.schedule(), &lib.id, lib.last_scan_at, now, tz)
}
