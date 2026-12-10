//! The library mount: moss mounts its own read-only library tree
//! ([`super::fstree`]) at the folder `KOWNIP_EXPORT_MOUNT_PATH` names, keeps
//! the mount healthy, and unmounts it on stop.
//!
//! The [`Supervisor`] owns one mount. [`super::nfs::Nfs`] tells it what to
//! mount ([`Supervisor::set`]), from what the backend [`Needs`]: on macOS a
//! folder and the NFS export's port while the export listens (the mount is
//! taken down before the listener stops or moves, so it never points at a
//! closed port); on Linux a folder only, as the tree is served in-process
//! over FUSE.
//!
//! - **Start:** a mount already at the folder (moss was killed, or the
//!   setting was left on) is checked: one that answers is kept, a stale one
//!   is force-unmounted first. Then the folder is mounted.
//! - **Health:** every [`CHECK_EVERY`] a cheap check runs, bounded by
//!   [`CHECK_TIMEOUT`] (the backend runs it on a blocking thread, so a hung
//!   mount never blocks the runtime). A failed check means the mount is
//!   stale or hung while the export listens: it is force-unmounted and
//!   mounted again, with backoff ([`BACKOFF_MIN`] doubling to
//!   [`BACKOFF_MAX`]). The backoff resets only when a check passes.
//! - **State:** off, mounting, mounted, error, unsupported, reported as the
//!   `export.mount` server timer ([`SCHEDULE_ID`]). A state change is logged
//!   once; a retry that fails the same way logs nothing.
//!
//! The platform part is a [`MountBackend`], chosen once in [`platform`]:
//! macOS mounts the NFS export with `mount_nfs` ([`macos`]); Linux serves
//! the tree over FUSE (`linux`, with the `fuse` cargo feature); other
//! platforms, and Linux builds without the feature, report
//! [`MountState::Unsupported`].

#[cfg(any(target_os = "macos", all(target_os = "linux", feature = "fuse")))]
mod blocking;
#[cfg(any(test, all(target_os = "linux", feature = "fuse")))]
pub mod fuseops;
#[cfg(all(target_os = "linux", feature = "fuse"))]
pub mod linux;
#[cfg(target_os = "macos")]
pub mod macos;
#[cfg(any(test, all(target_os = "linux", feature = "fuse")))]
pub mod mountinfo;

use std::io::ErrorKind;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use async_trait::async_trait;
use tokio::sync::watch;
use tokio::time::Instant;

use crate::export::fstree::Shared;
use crate::platform::schedules::{MountState, MountStatus, Registry};
use crate::timestamp::Timestamp;

/// The folder to mount the library at; empty for no mount.
pub const PATH_KEY: &str = "KOWNIP_EXPORT_MOUNT_PATH";
/// The server timers' id of the mount.
pub const SCHEDULE_ID: &str = "export.mount";
/// How often a mounted folder is checked.
pub const CHECK_EVERY: Duration = Duration::from_secs(10);
/// How long a check or a look at the mount table may take before the mount
/// counts as not answering.
pub const CHECK_TIMEOUT: Duration = Duration::from_secs(5);
/// How long a mount or unmount command may run before it is killed.
pub const COMMAND_TIMEOUT: Duration = Duration::from_secs(30);
/// How long `fusermount` or `umount` may run before it is killed.
pub const UNMOUNT_COMMAND_TIMEOUT: Duration = Duration::from_secs(10);
/// The first wait before a failed mount is tried again.
pub const BACKOFF_MIN: Duration = Duration::from_secs(1);
/// The longest wait between tries.
pub const BACKOFF_MAX: Duration = Duration::from_secs(60);

/// What to mount: the library at `path` (canonical), through the export on
/// `port` when the backend mounts the export.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Target {
    /// The mount folder.
    pub path: PathBuf,
    /// The NFS export's port on `127.0.0.1`; `None` for a backend that does
    /// not mount the export ([`Needs::export`]).
    pub port: Option<u16>,
}

/// What a backend needs before it can mount; the settings check and
/// [`super::nfs::Nfs::apply`] follow it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Needs {
    /// The NFS export on and listening: the mount is of the export.
    pub export: bool,
    /// A mount key: without one the tree shows nothing.
    pub key: bool,
    /// The mount folder owned by the user moss runs as (or creatable under
    /// a folder that user owns): the mount runs without `sudo`.
    pub own_folder: bool,
}

/// What the mount table has at a folder.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Found {
    /// Nothing is mounted there (the folder may not exist).
    Nothing,
    /// A kownip mount (the export, from `localhost:/`), mounted by the user
    /// `owner`.
    Kownip {
        /// The uid that mounted it.
        owner: u32,
    },
    /// Something else is mounted there; what, for people.
    Other(String),
    /// The folder does not answer (a dead or hung mount); why.
    Unanswered(String),
}

/// One platform's way to mount the export. The calls may take long (a hung
/// mount); the [`Supervisor`] bounds each with a timeout and drops the
/// future when it passes, so a backend must stay correct when dropped (a
/// command it ran is killed, a blocking call left to finish on its own).
#[async_trait]
pub trait MountBackend: Send + Sync {
    /// Why this platform cannot mount, or `None` when it can.
    fn unsupported(&self) -> Option<String>;
    /// What a mount needs (see [`Needs`]).
    fn needs(&self) -> Needs;
    /// How a person clears a mount that does not answer, for messages.
    fn unmount_advice(&self) -> &'static str;
    /// Something to know about a working mount (who can read it), shown
    /// in the status while it is mounted; `None` when there is nothing.
    fn note(&self) -> Option<String> {
        None
    }
    /// What is mounted at `path`, from the mount table.
    async fn probe(&self, path: &Path) -> Found;
    /// Mounts `target`. The folder exists and is empty.
    async fn mount(&self, target: &Target) -> Result<(), String>;
    /// Unmounts `path`; `force` also when the mount is busy or dead. A
    /// folder with nothing mounted is not an error.
    async fn unmount(&self, path: &Path, force: bool) -> Result<(), String>;
    /// A cheap check that the mount at `target` is ours and answers.
    async fn check(&self, target: &Target) -> Result<(), String>;
}

/// The backend of this platform, serving `shared` where the backend serves
/// the tree itself. The one place that picks a backend by platform.
pub fn platform(shared: &Arc<Shared>) -> Arc<dyn MountBackend> {
    #[cfg(target_os = "macos")]
    {
        let _ = shared;
        Arc::new(macos::MacOs::default())
    }
    #[cfg(all(target_os = "linux", feature = "fuse"))]
    {
        Arc::new(linux::Linux::new(Arc::clone(shared)))
    }
    #[cfg(all(target_os = "linux", not(feature = "fuse")))]
    {
        let _ = shared;
        Arc::new(Unsupported(NO_FUSE))
    }
    #[cfg(not(any(target_os = "macos", target_os = "linux")))]
    {
        let _ = shared;
        Arc::new(Unsupported(UNSUPPORTED))
    }
}

/// A platform (or build) that cannot mount: every target reports
/// [`MountState::Unsupported`] with the reason it holds.
pub struct Unsupported(pub &'static str);

/// What [`Unsupported`] reports on a platform with no backend.
pub const UNSUPPORTED: &str = "mounting the library is not supported on this platform yet";

/// What [`Unsupported`] reports on Linux when moss was built without FUSE.
pub const NO_FUSE: &str =
    "this build of kownip has no FUSE support (built without the `fuse` feature), so it cannot mount the library";

#[async_trait]
impl MountBackend for Unsupported {
    fn unsupported(&self) -> Option<String> {
        Some(self.0.to_string())
    }

    fn needs(&self) -> Needs {
        // Nothing to wait for: a set folder reports the reason at once.
        Needs {
            export: false,
            key: false,
            own_folder: false,
        }
    }

    fn unmount_advice(&self) -> &'static str {
        "unmount it and try again"
    }

    async fn probe(&self, _path: &Path) -> Found {
        Found::Nothing
    }

    async fn mount(&self, _target: &Target) -> Result<(), String> {
        Err(self.0.to_string())
    }

    async fn unmount(&self, _path: &Path, _force: bool) -> Result<(), String> {
        Ok(())
    }

    async fn check(&self, _target: &Target) -> Result<(), String> {
        Err(self.0.to_string())
    }
}

/// The time source of the status.
pub type Clock = Arc<dyn Fn() -> Timestamp + Send + Sync>;

/// The wanted mount, numbered so [`Supervisor::set`] can wait for it.
#[derive(Debug, Clone, Default)]
struct Want {
    generation: u64,
    target: Option<Target>,
}

/// The loop's ends of the channels, until the loop starts.
struct Ends {
    want: watch::Receiver<Want>,
    applied: watch::Sender<u64>,
}

/// Keeps one mount as wanted (see the module docs).
pub struct Supervisor {
    backend: Arc<dyn MountBackend>,
    want: watch::Sender<Want>,
    applied: watch::Receiver<u64>,
    /// Taken by the loop when it starts (on the first change).
    ends: Mutex<Option<Ends>>,
    reporter: Arc<Reporter>,
}

impl Supervisor {
    /// A supervisor over `backend`; nothing is mounted until
    /// [`Supervisor::set`].
    pub fn new(backend: Arc<dyn MountBackend>) -> Supervisor {
        Supervisor::with_clock(backend, Arc::new(Timestamp::now))
    }

    /// [`Supervisor::new`] with the status times from `now`.
    pub fn with_clock(backend: Arc<dyn MountBackend>, now: Clock) -> Supervisor {
        let (want, want_rx) = watch::channel(Want::default());
        let (applied_tx, applied) = watch::channel(0);
        Supervisor {
            backend,
            want,
            applied,
            ends: Mutex::new(Some(Ends {
                want: want_rx,
                applied: applied_tx,
            })),
            reporter: Arc::new(Reporter::new(now)),
        }
    }

    /// The backend (the settings check reads the mount table with it).
    pub fn backend(&self) -> &Arc<dyn MountBackend> {
        &self.backend
    }

    /// Reports the state as the `export.mount` server timer. A second call
    /// is ignored.
    pub fn set_schedules(&self, schedules: Arc<Registry>) {
        schedules.register(
            SCHEDULE_ID,
            "Library mount",
            &crate::schedule::Schedule::Manual,
            false,
        );
        self.reporter.set_schedules(schedules);
    }

    /// The state now.
    pub fn status(&self) -> MountStatus {
        self.reporter.status()
    }

    /// The state, as it changes.
    pub fn changes(&self) -> watch::Receiver<MountStatus> {
        self.reporter.status.subscribe()
    }

    /// Wants `target` mounted (`None`: nothing) and waits until the loop
    /// has taken it: the old mount is unmounted, and the new one is tried
    /// right after (see [`Supervisor::status`]).
    pub async fn set(&self, target: Option<Target>) {
        if self.want.borrow().target == target {
            return;
        }
        self.start();
        let mut generation = 0;
        self.want.send_modify(|want| {
            want.generation += 1;
            want.target = target;
            generation = want.generation;
        });
        let mut applied = self.applied.clone();
        // An error means the loop ended (the runtime shuts down).
        let _ = applied.wait_for(|done| *done >= generation).await;
    }

    /// Starts the loop on the first change.
    fn start(&self) {
        let Some(ends) = self.ends.lock().expect("mount ends").take() else {
            return;
        };
        let runner = Runner {
            backend: Arc::clone(&self.backend),
            reporter: Arc::clone(&self.reporter),
            current: None,
            mounted: false,
            backoff: BACKOFF_MIN,
            next: None,
        };
        tokio::spawn(runner.run(ends));
    }
}

/// The state and where it is reported.
struct Reporter {
    now: Clock,
    status: watch::Sender<MountStatus>,
    schedules: OnceLock<Arc<Registry>>,
}

impl Reporter {
    fn new(now: Clock) -> Reporter {
        let status = MountStatus {
            state: MountState::Off,
            path: None,
            since: now(),
            error: None,
            note: None,
            last_error: None,
            last_error_at: None,
        };
        Reporter {
            now,
            status: watch::Sender::new(status),
            schedules: OnceLock::new(),
        }
    }

    fn set_schedules(&self, schedules: Arc<Registry>) {
        schedules.set_mount(SCHEDULE_ID, self.status());
        let _ = self.schedules.set(schedules);
    }

    fn status(&self) -> MountStatus {
        self.status.borrow().clone()
    }

    /// Moves to `state` at `path` with `error`. Logs and reports only a
    /// change: the same state, folder and error again changes nothing.
    fn report(&self, state: MountState, path: Option<&Path>, error: Option<String>) {
        self.report_with(state, path, error, None);
    }

    /// [`Reporter::report`] with the `note` of a working mount.
    fn report_with(
        &self,
        state: MountState,
        path: Option<&Path>,
        error: Option<String>,
        note: Option<String>,
    ) {
        let path = path.map(|p| p.to_string_lossy().into_owned());
        let changed = self.status.send_if_modified(|status| {
            if status.state == state
                && status.path == path
                && status.error == error
                && status.note == note
            {
                return false;
            }
            let now = (self.now)();
            status.state = state;
            status.since = now;
            status.path = path;
            status.note = note;
            if state == MountState::Error {
                status.last_error = error.clone();
                status.last_error_at = Some(now);
            }
            status.error = error;
            true
        });
        if !changed {
            return;
        }
        let status = self.status();
        let path = status.path.as_deref().unwrap_or("");
        match (state, status.error.as_deref()) {
            (MountState::Error, Some(error)) => {
                tracing::warn!(path, error, "mount: not mounted");
            }
            (MountState::Unsupported, Some(error)) => {
                tracing::warn!(path, error, "mount: unsupported");
            }
            (MountState::Mounted, _) => match status.note.as_deref() {
                Some(note) => tracing::info!(path, note, "mount: mounted"),
                None => tracing::info!(path, "mount: mounted"),
            },
            (MountState::Mounting, _) => tracing::info!(path, "mount: mounting"),
            _ => tracing::info!(path, "mount: off"),
        }
        if let Some(schedules) = self.schedules.get() {
            schedules.set_mount(SCHEDULE_ID, status);
        }
    }
}

/// The loop's state.
struct Runner {
    backend: Arc<dyn MountBackend>,
    reporter: Arc<Reporter>,
    /// What it is responsible for: mounted, or being retried.
    current: Option<Target>,
    /// Whether `current` is mounted by this loop (or adopted).
    mounted: bool,
    /// The wait before the next try after a failure.
    backoff: Duration,
    /// When the next check (mounted) or try (not mounted) is due.
    next: Option<Instant>,
}

impl Runner {
    async fn run(mut self, mut ends: Ends) {
        loop {
            let next = self.next;
            let due = async move {
                match next {
                    Some(at) => tokio::time::sleep_until(at).await,
                    None => std::future::pending().await,
                }
            };
            tokio::select! {
                changed = ends.want.changed() => {
                    if changed.is_err() {
                        // The supervisor is gone.
                        return;
                    }
                    let want = ends.want.borrow_and_update().clone();
                    self.retarget(want.target).await;
                    let _ = ends.applied.send(want.generation);
                }
                () = due => self.due().await,
            }
        }
    }

    /// Moves to `target`: the old mount unmounted, the first try due.
    async fn retarget(&mut self, target: Option<Target>) {
        if target == self.current {
            return;
        }
        if self.mounted {
            if let Some(old) = self.current.take() {
                self.unmount(&old.path).await;
            }
            self.mounted = false;
        }
        self.current = target;
        self.backoff = BACKOFF_MIN;
        self.next = None;
        let Some(target) = self.current.clone() else {
            self.reporter.report(MountState::Off, None, None);
            return;
        };
        if let Some(why) = self.backend.unsupported() {
            self.reporter
                .report(MountState::Unsupported, Some(&target.path), Some(why));
            return;
        }
        self.reporter
            .report(MountState::Mounting, Some(&target.path), None);
        // The first try runs once the change is acknowledged, so a caller
        // waits for the unmount but not for a slow mount.
        self.next = Some(Instant::now());
    }

    /// A check or a retry is due.
    async fn due(&mut self) {
        let Some(target) = self.current.clone() else {
            self.next = None;
            return;
        };
        if !self.mounted {
            self.attempt(&target).await;
            return;
        }
        match self.check(&target).await {
            Ok(()) => {
                self.backoff = BACKOFF_MIN;
                self.next = Some(Instant::now() + CHECK_EVERY);
            }
            Err(why) => {
                self.mounted = false;
                self.fail(
                    &target,
                    format!("the mount does not answer ({why}); it is mounted again"),
                );
                self.force_unmount(&target.path).await;
            }
        }
    }

    /// One try at mounting `target`: a mount already there is kept when it
    /// answers and force-unmounted when it does not, then the folder is
    /// mounted. A failure schedules the next try.
    async fn attempt(&mut self, target: &Target) {
        let found =
            match tokio::time::timeout(CHECK_TIMEOUT, self.backend.probe(&target.path)).await {
                Ok(found) => found,
                Err(_) => Found::Unanswered("the mount table look-up timed out".to_string()),
            };
        match found {
            Found::Nothing => {}
            Found::Kownip { .. } => {
                if self.check(target).await.is_ok() {
                    // A mount left by an earlier run that answers again.
                    self.mounted(target);
                    return;
                }
                self.force_unmount(&target.path).await;
            }
            Found::Unanswered(_) => self.force_unmount(&target.path).await,
            Found::Other(what) => {
                return self.fail(
                    target,
                    format!("something else is mounted at the folder: {what}"),
                );
            }
        }
        if let Err(why) = prepare(&target.path) {
            return self.fail(target, why);
        }
        match tokio::time::timeout(COMMAND_TIMEOUT, self.backend.mount(target)).await {
            Ok(Ok(())) => self.mounted(target),
            Ok(Err(why)) => self.fail(target, format!("cannot mount: {why}")),
            Err(_) => self.fail(target, "cannot mount: the mount command timed out".into()),
        }
    }

    /// `target` is mounted: checks start.
    fn mounted(&mut self, target: &Target) {
        self.mounted = true;
        self.next = Some(Instant::now() + CHECK_EVERY);
        self.reporter.report_with(
            MountState::Mounted,
            Some(&target.path),
            None,
            self.backend.note(),
        );
    }

    /// A try failed with `why`: the next one after the backoff, which
    /// doubles up to [`BACKOFF_MAX`].
    fn fail(&mut self, target: &Target, why: String) {
        self.next = Some(Instant::now() + self.backoff);
        self.backoff = (self.backoff * 2).min(BACKOFF_MAX);
        self.reporter
            .report(MountState::Error, Some(&target.path), Some(why));
    }

    async fn check(&self, target: &Target) -> Result<(), String> {
        match tokio::time::timeout(CHECK_TIMEOUT, self.backend.check(target)).await {
            Ok(result) => result,
            Err(_) => Err(format!("no answer in {} s", CHECK_TIMEOUT.as_secs())),
        }
    }

    /// Unmounts `path` on a stop or a change: plainly, then forced.
    async fn unmount(&self, path: &Path) {
        match tokio::time::timeout(COMMAND_TIMEOUT, self.backend.unmount(path, false)).await {
            Ok(Ok(())) => tracing::info!(path = %path.display(), "mount: unmounted"),
            Ok(Err(why)) => {
                tracing::info!(path = %path.display(), error = %why, "mount: unmount refused; forcing");
                self.force_unmount(path).await;
            }
            Err(_) => {
                tracing::info!(path = %path.display(), "mount: unmount timed out; forcing");
                self.force_unmount(path).await;
            }
        }
    }

    /// Unmounts a stale, hung or busy mount at `path`.
    async fn force_unmount(&self, path: &Path) {
        let result = tokio::time::timeout(COMMAND_TIMEOUT, self.backend.unmount(path, true)).await;
        match result {
            Ok(Ok(())) => tracing::info!(path = %path.display(), "mount: force-unmounted"),
            Ok(Err(why)) => {
                tracing::error!(path = %path.display(), error = %why, "mount: cannot force-unmount")
            }
            Err(_) => {
                tracing::error!(path = %path.display(), "mount: force-unmount timed out")
            }
        }
    }
}

/// Makes the mount folder ready: created when missing, and refused when it
/// holds files (a mount would hide them).
fn prepare(path: &Path) -> Result<(), String> {
    match std::fs::symlink_metadata(path) {
        Err(e) if e.kind() == ErrorKind::NotFound => {
            std::fs::create_dir_all(path).map_err(|e| format!("cannot create the folder: {e}"))
        }
        Err(e) => Err(format!("cannot read the folder: {e}")),
        Ok(meta) if !meta.is_dir() => Err("the mount folder is not a folder".to_string()),
        Ok(_) => {
            let mut entries =
                std::fs::read_dir(path).map_err(|e| format!("cannot read the folder: {e}"))?;
            if entries.next().is_some() {
                return Err(NOT_EMPTY.to_string());
            }
            Ok(())
        }
    }
}

/// Why a folder that holds files is refused.
const NOT_EMPTY: &str =
    "the folder holds files and is not a kownip mount; choose an empty or new folder";

/// The uid moss runs as.
fn our_uid() -> u32 {
    rustix::process::geteuid().as_raw()
}

/// Checks `dir` (canonical, see
/// [`crate::admin::settings::workdir::canonical_dir`]) as the mount folder:
/// outside the data folder and every library root (`roots`), and neither
/// holding one; when the backend needs it ([`Needs::own_folder`]), owned by
/// the user moss runs as, or creatable under a folder that user owns (so
/// the mount needs no `sudo`; `/Volumes` belongs to root); and empty, or
/// already a kownip mount of this user. The mount table is read through
/// `backend`.
pub async fn check_path(
    dir: &str,
    roots: &[String],
    data_dir: &str,
    backend: &dyn MountBackend,
) -> Result<(), String> {
    let dir = crate::export::strm::check_dir(dir, roots, data_dir)?;
    let path = Path::new(&dir);
    let found = tokio::time::timeout(CHECK_TIMEOUT, backend.probe(path))
        .await
        .unwrap_or_else(|_| Found::Unanswered("the mount table look-up timed out".to_string()));
    let uid = our_uid();
    match found {
        Found::Kownip { owner } if owner == uid => return Ok(()),
        Found::Kownip { owner } => {
            return Err(format!(
                "a kownip mount of another user (uid {owner}) is at this folder"
            ))
        }
        Found::Other(what) => return Err(format!("something else is mounted here: {what}")),
        Found::Unanswered(why) => {
            let advice = backend.unmount_advice();
            return Err(format!(
                "a mount at this folder does not answer ({why}); {advice}"
            ));
        }
        Found::Nothing => {}
    }
    let own = backend.needs().own_folder;
    let hint = if dir == "/Volumes" || dir.starts_with("/Volumes/") {
        " (/Volumes belongs to root; choose a folder in your home folder, such as ~/kownip)"
    } else {
        ""
    };
    match std::fs::metadata(path) {
        Ok(meta) => {
            if !meta.is_dir() {
                return Err("is not a folder".to_string());
            }
            if own && meta.uid() != uid {
                return Err(format!(
                    "the folder belongs to another user (uid {}); kownip mounts without sudo, so the folder must belong to the user kownip runs as (uid {uid}){hint}",
                    meta.uid()
                ));
            }
            let mut entries =
                std::fs::read_dir(path).map_err(|e| format!("cannot read the folder: {e}"))?;
            if entries.next().is_some() {
                return Err(NOT_EMPTY.to_string());
            }
            Ok(())
        }
        Err(e) if e.kind() == ErrorKind::NotFound => {
            let parent = existing_parent(path)?;
            let meta = std::fs::metadata(&parent)
                .map_err(|e| format!("cannot read {}: {e}", parent.display()))?;
            if !meta.is_dir() {
                return Err(format!("{} is not a folder", parent.display()));
            }
            if own && meta.uid() != uid {
                return Err(format!(
                    "kownip cannot create the folder: {} belongs to another user (uid {}), and kownip mounts without sudo{hint}",
                    parent.display(),
                    meta.uid()
                ));
            }
            Ok(())
        }
        Err(e) => Err(format!("cannot read the folder: {e}")),
    }
}

/// The nearest folder above `path` that exists.
fn existing_parent(path: &Path) -> Result<PathBuf, String> {
    let mut at = path.parent();
    while let Some(dir) = at {
        match std::fs::symlink_metadata(dir) {
            Ok(_) => return Ok(dir.to_path_buf()),
            Err(e) if e.kind() == ErrorKind::NotFound => at = dir.parent(),
            Err(e) => return Err(format!("cannot read {}: {e}", dir.display())),
        }
    }
    Err("no folder above it exists".to_string())
}

#[cfg(all(test, target_os = "linux", feature = "fuse"))]
mod linux_tests;
#[cfg(all(test, target_os = "macos"))]
mod real_tests;
#[cfg(test)]
pub(crate) mod tests;
