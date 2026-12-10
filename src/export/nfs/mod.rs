//! The library as a read-only NFSv3 export on `127.0.0.1`, for a local
//! mount (`mount_nfs -o vers=3,tcp,port=P,mountport=P,... localhost:/`):
//! the same tree as `/dav/library/` and the `.strm` export, shown as the
//! user of the mount key ([`MOUNT_KEY_KEY`]) sees it.
//!
//! The file system is [`fs::Fs`], a translation of the export tree
//! ([`crate::export::fstree`]); the handle scheme, which keeps a mounted
//! client's handles valid across restarts, is [`crate::export::fstree::ids`]. The protocol is the
//! vendored `nfsserve` crate (`vendor/nfsserve`, see its `KOWNIP-PATCH.md`);
//! the mount protocol is served on the same port.
//!
//! The settings apply at once: turning the export on binds the port and
//! starts the listener, turning it off stops it (and every connection),
//! changing the port moves it, changing the key changes what is shown.
//! The listener's state is the `export.nfs` entry of the server timers
//! (`listener`: listening, port, error).
//!
//! When a mount folder is set ([`PATH_KEY`]), the library mount
//! ([`crate::export::localmount`]) mounts the tree there, as its backend
//! needs ([`localmount::Needs`]): on macOS the export, while it listens (the
//! mount is taken down before the listener stops or moves); on Linux the
//! same tree over FUSE, which needs no listener.

pub mod fs;

use std::sync::{Arc, Mutex, OnceLock};

use nfsserve::tcp::NFSTcpListener;
use tokio::sync::watch;
use tokio_util::sync::CancellationToken;

use crate::admin::settings::service::BoxFuture;
use crate::admin::settings::workdir::LibraryRoots;
use crate::catalog::Store;
use crate::export::keys::Keys;
use crate::export::localmount::{self, MountBackend, Needs, Supervisor, Target};
use crate::platform::changes::Hook;
use crate::platform::config::{Config, Resolved, SettingValue};
use crate::platform::identity;
use crate::platform::schedules::{ListenerStatus, Registry};
use crate::platform::timer::{First, Timer, When};
use crate::playback::mediabytes::Counter;
use crate::storage::stream::Opener;

pub use crate::export::fstree::{ids, Shared};
pub use fs::Fs;
pub use localmount::PATH_KEY;

/// Whether the export is on.
pub const ENABLED_KEY: &str = "KOWNIP_EXPORT_NFS_ENABLED";
/// The port on `127.0.0.1`.
pub const PORT_KEY: &str = "KOWNIP_EXPORT_NFS_PORT";
/// The access key whose user's libraries a mount shows.
pub const MOUNT_KEY_KEY: &str = "KOWNIP_EXPORT_MOUNT_KEY";
/// The default port: not one of moss's (8080), kow's (5174), the site's
/// (5175) or the metadata stub's (18090), and not a well-known one.
pub const DEFAULT_PORT: u16 = 11111;
/// The address the export listens on: this machine only.
pub const ADDRESS: &str = "127.0.0.1";
/// The server timers' id of the export.
pub const SCHEDULE_ID: &str = "export.nfs";
/// How often opened files are checked for idleness.
const IDLE_SWEEP: std::time::Duration = std::time::Duration::from_secs(60);

/// The export settings in effect.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Settings {
    /// Whether the export listens.
    pub enabled: bool,
    /// The port on [`ADDRESS`].
    pub port: u16,
    /// The mount key's id; empty when unset.
    pub key: String,
    /// The folder to mount the export at (canonical); empty for no mount.
    pub mount_path: String,
}

impl Default for Settings {
    fn default() -> Settings {
        Settings {
            enabled: false,
            port: DEFAULT_PORT,
            key: String::new(),
            mount_path: String::new(),
        }
    }
}

impl Settings {
    /// The settings as the configuration has them.
    pub fn of_config(cfg: &Config) -> Settings {
        Settings {
            enabled: cfg.export_nfs_enabled,
            port: cfg.export_nfs_port,
            key: cfg.export_mount_key.clone(),
            mount_path: cfg.export_mount_path.clone(),
        }
    }

    /// The settings among `resolved`.
    pub fn of_resolved(resolved: &[Resolved]) -> Settings {
        let mut out = Settings::default();
        for r in resolved {
            out.set(r.key(), &r.value);
        }
        out
    }

    /// Sets the field of `key` to `value`; other keys are ignored. Returns
    /// whether `key` is one of the export's.
    /// The port is an integer value, the others text.
    pub fn set(&mut self, key: &str, value: &SettingValue) -> bool {
        match key {
            ENABLED_KEY => self.enabled = value.text() == "true",
            PORT_KEY => self.port = u16::try_from(value.integer()).unwrap_or(DEFAULT_PORT),
            MOUNT_KEY_KEY => self.key = value.text().trim().to_string(),
            PATH_KEY => self.mount_path = value.text().trim().to_string(),
            _ => return false,
        }
        true
    }
}

/// A listener that runs.
struct Running {
    port: u16,
    stop: watch::Sender<bool>,
    task: tokio::task::JoinHandle<()>,
    fs: Fs,
}

/// The export: its settings, the listener and its state.
pub struct Nfs {
    shared: Arc<Shared>,
    keys: Keys,
    settings: Mutex<Settings>,
    /// The listener; held while it is started or stopped, so changes apply
    /// one at a time in order.
    running: tokio::sync::Mutex<Option<Running>>,
    /// Set by [`Nfs::close`] under the `running` lock: a setting change
    /// applied after it starts nothing.
    closed: std::sync::atomic::AtomicBool,
    status: Arc<Mutex<ListenerStatus>>,
    schedules: OnceLock<Arc<Registry>>,
    /// The library mount.
    mount: Supervisor,
    /// The library folders and the data folder, which a mount folder must
    /// stay out of.
    roots: Option<Arc<dyn LibraryRoots>>,
    data_dir: String,
    background: crate::platform::background::Background,
}

impl Nfs {
    /// The export over the catalog `store` with `settings`; nothing listens
    /// until [`Nfs::apply`]. `access` limits what the key's user sees
    /// (`None`: every library); `opener` opens on-demand files (`None`: no
    /// engine); read bytes are counted by `counter`. Setting
    /// changes apply on `background`.
    pub fn new(
        store: Arc<Store>,
        access: Option<Arc<dyn identity::Access>>,
        counter: Arc<Counter>,
        opener: Option<Arc<dyn Opener>>,
        settings: Settings,
        background: crate::platform::background::Background,
    ) -> Nfs {
        let keys = Keys::new(store.db().clone());
        let shared = Arc::new(Shared::new(store, access, counter, opener, &settings.key));
        let mount = Supervisor::new(localmount::platform(&shared));
        Nfs {
            keys,
            status: Arc::new(Mutex::new(ListenerStatus {
                listening: false,
                port: settings.port,
                error: None,
            })),
            settings: Mutex::new(settings),
            running: tokio::sync::Mutex::new(None),
            closed: std::sync::atomic::AtomicBool::new(false),
            shared,
            schedules: OnceLock::new(),
            mount,
            roots: None,
            data_dir: String::new(),
            background,
        }
    }

    /// Mounts with `mount` instead of this platform's backend.
    pub fn with_mount(mut self, mount: Supervisor) -> Nfs {
        self.mount = mount;
        self
    }

    /// Keeps the mount folder out of the library folders (`roots`) and the
    /// data folder.
    pub fn with_folders(mut self, roots: Arc<dyn LibraryRoots>, data_dir: &str) -> Nfs {
        self.roots = Some(roots);
        self.data_dir = data_dir.to_string();
        self
    }

    /// The library mount.
    pub fn mount(&self) -> &Supervisor {
        &self.mount
    }

    /// Reports the listener's state as the `export.nfs` server timer. A
    /// second call is ignored.
    pub fn set_schedules(&self, schedules: Arc<Registry>) {
        schedules.register(
            SCHEDULE_ID,
            "NFS export",
            &crate::schedule::Schedule::Manual,
            false,
        );
        schedules.set_listener(SCHEDULE_ID, self.status());
        self.mount.set_schedules(Arc::clone(&schedules));
        let _ = self.schedules.set(schedules);
    }

    /// The settings in effect.
    pub fn settings(&self) -> Settings {
        self.settings.lock().expect("nfs settings").clone()
    }

    /// The listener's state.
    pub fn status(&self) -> ListenerStatus {
        self.status.lock().expect("nfs status").clone()
    }

    /// The shared file system state (tests).
    pub fn shared(&self) -> &Arc<Shared> {
        &self.shared
    }

    /// Applies a changed setting: the key at once, the rest by starting,
    /// stopping or moving the listener on a task. Other keys are ignored.
    pub fn set_setting(self: &Arc<Self>, key: &str, value: &SettingValue) {
        let changed = {
            let mut settings = self.settings.lock().expect("nfs settings");
            let before = settings.clone();
            settings.set(key, value);
            (before != *settings).then(|| settings.clone())
        };
        let Some(settings) = changed else {
            return;
        };
        if key == MOUNT_KEY_KEY {
            // What the tree shows changes at once; the mount itself only
            // when the key was set or cleared (see [`Nfs::apply`]).
            self.shared.set_key(&settings.key);
        }
        let nfs = Arc::clone(self);
        self.background
            .spawn("nfs.apply", async move { nfs.apply().await });
    }

    /// Something the export shows changed (the tree, library access, a
    /// user, a revoked key): what it keeps is read again.
    pub fn changed(&self) {
        self.shared.changed();
    }

    /// [`Nfs::changed`] as a hook for other components.
    pub fn change_hook(self: &Arc<Self>) -> Hook {
        let nfs = Arc::downgrade(self);
        Arc::new(move || {
            if let Some(nfs) = nfs.upgrade() {
                nfs.changed();
            }
        })
    }

    /// Makes the listener and the mount match the settings: the listener
    /// started on the port when on (moved when the port changed), stopped
    /// when off; the tree mounted at the mount folder when the backend has
    /// what it needs ([`mount_target`]). A mount of the export is taken
    /// down before the listener stops or moves.
    pub async fn apply(&self) {
        let needs = self.mount.backend().needs();
        let mut running = self.running.lock().await;
        if self.closed.load(std::sync::atomic::Ordering::SeqCst) {
            return;
        }
        let settings = self.settings();
        let want = settings.enabled.then_some(settings.port);
        let listening = running.as_ref().map(|r| r.port);
        if listening != want || want.is_none() {
            if listening.is_some() && needs.export {
                self.mount.set(None).await;
            }
            self.listen(&mut running, &settings, want).await;
        }
        let port = running.as_ref().map(|r| r.port);
        self.mount.set(mount_target(&settings, needs, port)).await;
    }

    /// Stops the listener in `running`, then starts one on `want`.
    async fn listen(&self, running: &mut Option<Running>, settings: &Settings, want: Option<u16>) {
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
        let fs = Fs::new(Arc::clone(&self.shared));
        match NFSTcpListener::bind(&format!("{ADDRESS}:{port}"), fs.clone()).await {
            Ok(listener) => {
                let (stop, stopped) = watch::channel(false);
                let status = Arc::clone(&self.status);
                let schedules = self.schedules.get().cloned();
                let sweep = fs.clone();
                let task = tokio::spawn(async move {
                    let idle = Timer::new("", When::Every(IDLE_SWEEP))
                        .first(First::Now)
                        .run(None, CancellationToken::new(), move |_| {
                            sweep.close_idle(std::time::Instant::now());
                            std::future::ready(())
                        });
                    let ended = tokio::select! {
                        ended = listener.handle_until(stopped) => ended,
                        () = idle => Ok(()),
                    };
                    if let Err(e) = ended {
                        tracing::error!(error = %e, port, "nfs: the listener stopped");
                        let failed = ListenerStatus {
                            listening: false,
                            port,
                            error: Some(format!("the listener stopped: {e}")),
                        };
                        *status.lock().expect("nfs status") = failed.clone();
                        if let Some(schedules) = schedules {
                            schedules.set_listener(SCHEDULE_ID, failed);
                        }
                    }
                });
                tracing::info!(address = ADDRESS, port, "nfs: listening");
                *running = Some(Running {
                    port,
                    stop,
                    task,
                    fs,
                });
                self.report(ListenerStatus {
                    listening: true,
                    port,
                    error: None,
                });
            }
            Err(e) => {
                tracing::error!(error = %e, port, "nfs: cannot listen");
                self.report(ListenerStatus {
                    listening: false,
                    port,
                    error: Some(format!("cannot listen on {ADDRESS}:{port}: {e}")),
                });
            }
        }
    }

    /// Unmounts the library, then stops the listener, if one runs, and
    /// waits for it.
    pub async fn close(&self) {
        let mut running = self.running.lock().await;
        self.closed.store(true, std::sync::atomic::Ordering::SeqCst);
        self.mount.set(None).await;
        if let Some(old) = running.take() {
            stop(old).await;
        }
        drop(running);
        let port = self.settings().port;
        self.report(ListenerStatus {
            listening: false,
            port,
            error: None,
        });
    }

    fn report(&self, status: ListenerStatus) {
        *self.status.lock().expect("nfs status") = status.clone();
        if let Some(schedules) = self.schedules.get() {
            schedules.set_listener(SCHEDULE_ID, status);
        }
    }

    /// Checks `settings` before they are stored: the key must exist and not
    /// be revoked, and the export can only be turned on with a key. The
    /// error names the setting and why.
    pub async fn check(&self, settings: &Settings) -> Result<(), (String, String)> {
        let refuse = |key: &str, why: &str| Err((key.to_string(), why.to_string()));
        if !settings.key.is_empty() {
            match self.keys.get(&settings.key).await {
                Err(e) => {
                    return refuse(MOUNT_KEY_KEY, &format!("cannot read the access key: {e}"))
                }
                Ok(None) => return refuse(MOUNT_KEY_KEY, "no access key has this id"),
                Ok(Some(key)) if key.revoked_at.is_some() => {
                    return refuse(MOUNT_KEY_KEY, "the access key is revoked")
                }
                Ok(Some(_)) => {}
            }
        }
        if settings.enabled && settings.key.is_empty() {
            return refuse(MOUNT_KEY_KEY, "the NFS export needs an access key");
        }
        let needs = self.mount.backend().needs();
        if !settings.mount_path.is_empty() && settings.mount_path != self.settings().mount_path {
            self.check_mount_path(settings, needs).await?;
        } else if !settings.mount_path.is_empty() && needs.key && settings.key.is_empty() {
            return refuse(MOUNT_KEY_KEY, "the library mount needs an access key");
        }
        Ok(())
    }

    /// Checks a new mount folder: what the backend needs must be set (the
    /// export on, a mount key), and the folder fit to mount at
    /// ([`localmount::check_path`]).
    async fn check_mount_path(
        &self,
        settings: &Settings,
        needs: Needs,
    ) -> Result<(), (String, String)> {
        let refuse = |why: String| (PATH_KEY.to_string(), why);
        if let Some(why) = missing(settings, needs) {
            return Err(refuse(why));
        }
        let roots = match &self.roots {
            Some(roots) => roots
                .root_paths()
                .await
                .map_err(|e| refuse(format!("cannot read the library folders: {e}")))?,
            None => Vec::new(),
        };
        let backend: &Arc<dyn MountBackend> = self.mount.backend();
        localmount::check_path(
            &settings.mount_path,
            &roots,
            &self.data_dir,
            backend.as_ref(),
        )
        .await
        .map_err(refuse)
    }
}

/// What the mount is at `settings`, given what the backend `needs` and the
/// port the export listens on (`None`: it does not): nothing without a
/// folder or a needed key, or when the export is needed and does not
/// listen.
fn mount_target(settings: &Settings, needs: Needs, port: Option<u16>) -> Option<Target> {
    if settings.mount_path.is_empty() || (needs.key && settings.key.is_empty()) {
        return None;
    }
    let port = match (needs.export, port) {
        (true, None) => return None,
        (true, Some(port)) => Some(port),
        (false, _) => None,
    };
    Some(Target {
        path: settings.mount_path.clone().into(),
        port,
    })
}

/// What a mount folder at `settings` still lacks, for people: the settings
/// the backend `needs` that are not set; `None` when nothing is missing.
fn missing(settings: &Settings, needs: Needs) -> Option<String> {
    let mut lacks = Vec::new();
    if needs.export && !settings.enabled {
        lacks.push(format!("the NFS export on ({ENABLED_KEY})"));
    }
    if needs.key && settings.key.is_empty() {
        lacks.push(format!("a mount key ({MOUNT_KEY_KEY})"));
    }
    if lacks.is_empty() {
        return None;
    }
    Some(format!(
        "mounting the library needs {}",
        lacks.join(" and ")
    ))
}

/// Stops `running` and waits for its task.
async fn stop(running: Running) {
    let _ = running.stop.send(true);
    running.fs.stop();
    if let Err(e) = running.task.await {
        tracing::error!(error = %e, "nfs: the listener task failed");
    }
    tracing::info!(port = running.port, "nfs: stopped");
}

impl crate::admin::settings::service::SettingsCheck for Nfs {
    fn covers(&self, key: &str) -> bool {
        matches!(key, ENABLED_KEY | PORT_KEY | MOUNT_KEY_KEY | PATH_KEY)
    }

    fn check<'a>(
        &'a self,
        resolved: &'a [Resolved],
    ) -> BoxFuture<'a, Result<(), (String, String)>> {
        Box::pin(async move { Nfs::check(self, &Settings::of_resolved(resolved)).await })
    }
}

#[cfg(test)]
mod tests;
