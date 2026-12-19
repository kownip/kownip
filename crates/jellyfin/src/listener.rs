//! The listener for Jellyfin apps. Its settings apply at once: turning it on
//! binds the port and starts serving, turning it off stops it and every
//! connection, and a new port moves it. Its state is the `jellyfin` entry of the
//! services ([`moss_jobs::services::Services`]: listening, port, error).
//!
//! The listener binds the port; how connections are served (limits, idle
//! timeouts, the router) is the [`Serve`] the app gives, so every port of moss
//! serves connections the same way.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};

use futures_util::future::BoxFuture;
use moss_jobs::services::{ListenerStatus, Services};
use moss_platform::background::Background;
use moss_platform::config::jellyfin::{DEFAULT_PORT, ENABLED_KEY, PORT_KEY};
use moss_platform::config::{Resolved, SettingValue};
use tokio::net::TcpListener;
use tokio_util::sync::CancellationToken;

/// Serves the connections of a bound port until the token is cancelled, then
/// ends them.
pub type Serve =
    Arc<dyn Fn(TcpListener, CancellationToken) -> BoxFuture<'static, ()> + Send + Sync>;

/// The listener settings in effect.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Settings {
    /// Whether it listens.
    pub enabled: bool,
    /// The port.
    pub port: u16,
}

impl Default for Settings {
    fn default() -> Settings {
        Settings {
            enabled: false,
            port: DEFAULT_PORT,
        }
    }
}

impl Settings {
    /// The settings among `resolved`.
    pub fn of_resolved(resolved: &[Resolved]) -> Settings {
        let mut out = Settings::default();
        for r in resolved {
            out.set(r.key(), &r.value);
        }
        out
    }

    /// Sets the field of `key` to `value`; other keys are ignored. Returns
    /// whether `key` is one of the listener's.
    pub fn set(&mut self, key: &str, value: &SettingValue) -> bool {
        match key {
            ENABLED_KEY => self.enabled = value.text() == "true",
            PORT_KEY => self.port = u16::try_from(value.integer()).unwrap_or(DEFAULT_PORT),
            _ => return false,
        }
        true
    }
}

/// A port that is served.
struct Running {
    port: u16,
    stop: CancellationToken,
    task: tokio::task::JoinHandle<()>,
}

/// The listener: its settings, the served port and its state.
pub struct Listener {
    /// The host to bind, such as `0.0.0.0` or `127.0.0.1`.
    host: String,
    serve: Serve,
    settings: Mutex<Settings>,
    /// The served port; held while it starts or stops, so changes apply one
    /// at a time in order.
    running: tokio::sync::Mutex<Option<Running>>,
    /// Set by [`Listener::close`] under the `running` lock: a change applied
    /// after it starts nothing.
    closed: AtomicBool,
    status: Mutex<ListenerStatus>,
    services: OnceLock<Arc<Services>>,
    background: Background,
}

impl Listener {
    /// A listener on `host` with `settings`, whose connections `serve`
    /// serves. Nothing listens until [`Listener::apply`]. Setting changes
    /// apply on `background`.
    pub fn new(host: &str, settings: Settings, serve: Serve, background: Background) -> Listener {
        Listener {
            host: host.to_string(),
            serve,
            status: Mutex::new(ListenerStatus {
                listening: false,
                port: settings.port,
                error: None,
            }),
            settings: Mutex::new(settings),
            running: tokio::sync::Mutex::new(None),
            closed: AtomicBool::new(false),
            services: OnceLock::new(),
            background,
        }
    }

    /// Reports the listener's state to `services`. A second call is ignored.
    pub fn set_services(&self, services: Arc<Services>) {
        services.set_jellyfin(self.status());
        let _ = self.services.set(services);
    }

    /// The settings in effect.
    pub fn settings(&self) -> Settings {
        *self.settings.lock().expect("jellyfin settings")
    }

    /// The listener's state.
    pub fn status(&self) -> ListenerStatus {
        self.status.lock().expect("jellyfin status").clone()
    }

    /// Applies a changed setting by starting, stopping or moving the
    /// listener on a task. Other keys are ignored.
    pub fn set_setting(self: &Arc<Self>, key: &str, value: &SettingValue) {
        let changed = {
            let mut settings = self.settings.lock().expect("jellyfin settings");
            let before = *settings;
            settings.set(key, value);
            before != *settings
        };
        if changed {
            let listener = Arc::clone(self);
            self.background
                .spawn("jellyfin.apply", async move { listener.apply().await });
        }
    }

    /// Makes the listener match the settings: started on the port when on
    /// (moved when the port changed), stopped when off.
    pub async fn apply(&self) {
        let mut running = self.running.lock().await;
        if self.closed.load(Ordering::SeqCst) {
            return;
        }
        let settings = self.settings();
        let want = settings.enabled.then_some(settings.port);
        if running.as_ref().map(|r| r.port) == want && want.is_some() {
            return;
        }
        if let Some(old) = running.take() {
            stop(old).await;
        }
        let Some(port) = want else {
            self.report(ListenerStatus {
                listening: false,
                port: settings.port,
                error: None,
            });
            return;
        };
        match TcpListener::bind((self.host.as_str(), port)).await {
            Ok(listener) => {
                let stop = CancellationToken::new();
                let task = tokio::spawn((self.serve)(listener, stop.clone()));
                tracing::info!(host = %self.host, port, "jellyfin: listening");
                *running = Some(Running { port, stop, task });
                self.report(ListenerStatus {
                    listening: true,
                    port,
                    error: None,
                });
            }
            Err(e) => {
                tracing::error!(error = %e, host = %self.host, port, "jellyfin: cannot listen");
                self.report(ListenerStatus {
                    listening: false,
                    port,
                    error: Some(format!("cannot listen on {}:{port}: {e}", self.host)),
                });
            }
        }
    }

    /// Stops the listener, if it runs, and waits for it.
    pub async fn close(&self) {
        let mut running = self.running.lock().await;
        self.closed.store(true, Ordering::SeqCst);
        if let Some(old) = running.take() {
            stop(old).await;
        }
        drop(running);
        self.report(ListenerStatus {
            listening: false,
            port: self.settings().port,
            error: None,
        });
    }

    fn report(&self, status: ListenerStatus) {
        *self.status.lock().expect("jellyfin status") = status.clone();
        if let Some(services) = self.services.get() {
            services.set_jellyfin(status);
        }
    }
}

/// Stops a served port and waits for its connections to end.
async fn stop(running: Running) {
    running.stop.cancel();
    if let Err(e) = running.task.await {
        tracing::warn!(error = %e, port = running.port, "jellyfin: the listener task failed");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A serve that answers every connection with one line, until stopped.
    fn hello() -> Serve {
        Arc::new(|listener: TcpListener, stop: CancellationToken| {
            Box::pin(async move {
                loop {
                    tokio::select! {
                        () = stop.cancelled() => return,
                        accepted = listener.accept() => {
                            if let Ok((mut stream, _)) = accepted {
                                use tokio::io::AsyncWriteExt as _;
                                let _ = stream.write_all(b"hello\n").await;
                            }
                        }
                    }
                }
            })
        })
    }

    fn free_port() -> u16 {
        std::net::TcpListener::bind("127.0.0.1:0")
            .expect("bind")
            .local_addr()
            .expect("addr")
            .port()
    }

    fn connects(port: u16) -> bool {
        std::net::TcpStream::connect(("127.0.0.1", port)).is_ok()
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn the_listener_follows_its_settings() {
        let background = Background::new();
        let listener = Arc::new(Listener::new(
            "127.0.0.1",
            Settings::default(),
            hello(),
            background.clone(),
        ));
        listener.apply().await;
        assert!(!listener.status().listening);

        let (first, second) = (free_port(), free_port());
        listener.set_setting(PORT_KEY, &SettingValue::Integer(i64::from(first)));
        listener.set_setting(ENABLED_KEY, &SettingValue::Text("true".to_string()));
        listener.apply().await;
        assert_eq!(
            listener.status(),
            ListenerStatus {
                listening: true,
                port: first,
                error: None
            }
        );
        assert!(connects(first));

        listener.set_setting(PORT_KEY, &SettingValue::Integer(i64::from(second)));
        listener.apply().await;
        assert_eq!(listener.status().port, second);
        assert!(connects(second));
        assert!(!connects(first), "the old port is closed");

        listener.set_setting(ENABLED_KEY, &SettingValue::Text("false".to_string()));
        listener.apply().await;
        assert!(!listener.status().listening);
        assert!(!connects(second));

        listener.close().await;
        background.cancel();
    }

    #[tokio::test]
    async fn a_taken_port_is_reported() {
        let taken = std::net::TcpListener::bind("127.0.0.1:0").expect("bind");
        let port = taken.local_addr().expect("addr").port();
        let listener = Listener::new(
            "127.0.0.1",
            Settings {
                enabled: true,
                port,
            },
            hello(),
            Background::new(),
        );
        listener.apply().await;
        let status = listener.status();
        assert!(!status.listening);
        assert_eq!(status.port, port);
        assert!(status.error.is_some_and(|e| e.contains("cannot listen")));
    }

    #[tokio::test]
    async fn the_state_reaches_the_services() {
        let taken = std::net::TcpListener::bind("127.0.0.1:0").expect("bind");
        let port = taken.local_addr().expect("addr").port();
        let services = Arc::new(Services::new());
        let listener = Listener::new(
            "127.0.0.1",
            Settings {
                enabled: true,
                port,
            },
            hello(),
            Background::new(),
        );
        listener.set_services(Arc::clone(&services));
        assert_eq!(services.snapshot().jellyfin, Some(listener.status()));
        listener.apply().await;
        let reported = services.snapshot().jellyfin.expect("reported");
        assert!(!reported.listening);
        assert!(reported.error.is_some_and(|e| e.contains("cannot listen")));
        assert!(services.snapshot().nfs.is_none());
    }
}
