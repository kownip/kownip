//! The built-in torrent engine, on `librqbit` (Apache-2.0).
//!
//! One engine per process, started by the app with its folder under the
//! data directory. The `torrent` download client kind talks to it. Two modes
//! per torrent:
//! - **download**: every file is fetched into `<folder>/<category>`; the
//!   poller imports it like any client's download;
//! - **on-demand**: nothing is fetched up front; the importer writes stream
//!   markers into the library and pieces are fetched as vod reads them
//!   ([`TorrentEngine::open_file`]).

use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};

use std::time::Duration;

use async_trait::async_trait;
use librqbit::{
    AddTorrent, AddTorrentOptions, AddTorrentResponse, ManagedTorrent, Session, SessionOptions,
    SessionPersistenceConfig, TorrentStatsState,
};

use crate::engine_usenet::Pause;

use super::{
    info_hash_of_magnet, ClientKind, ClientStatus, Connection, DownloadClient, DownloadItem, Error,
    Grab, GrabSource, ItemStatus,
};

/// How the engine runs.
#[derive(Debug, Clone, Default)]
pub struct EngineOptions {
    /// Where torrents are written and the session is remembered.
    pub folder: PathBuf,
    /// The TCP port peers connect to; `None` picks one.
    pub listen_port: Option<u16>,
    /// Use the DHT to find peers.
    pub dht: bool,
    /// Ask trackers for peers.
    pub trackers: bool,
    /// Remember torrents across restarts.
    pub persistence: bool,
    /// Peers to connect to at once (tests use this to join two engines).
    pub initial_peers: Vec<SocketAddr>,
}

/// One file of a torrent.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TorrentFile {
    /// The index in the torrent.
    pub index: usize,
    /// The path inside the torrent, `/`-separated.
    pub path: String,
    /// The size in bytes.
    pub size: u64,
}

/// When a finished torrent stops seeding: at a ratio, after a time, or
/// whichever comes first; neither seeds on.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct SeedRules {
    /// Uploaded bytes over the torrent's size.
    pub ratio: Option<f64>,
    /// Minutes since the download finished.
    pub minutes: Option<u32>,
}

/// What a torrent is doing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TorrentState {
    /// Starting up or checking the files it already has.
    Checking,
    Downloading,
    /// Done and sharing.
    Seeding,
    Paused,
    /// Done and not sharing (or an on-demand torrent, which fetches as it is read).
    Completed,
    Failed,
}

/// One torrent, as the Downloader page shows it.
#[derive(Debug, Clone, PartialEq)]
pub struct TorrentJob {
    /// The info hash.
    pub id: String,
    pub name: String,
    pub state: TorrentState,
    pub progress_percent: u32,
    /// `None` until the torrent's files are known.
    pub total_bytes: Option<u64>,
    pub done_bytes: Option<u64>,
    pub rate_bytes_per_second: u64,
    pub upload_bytes_per_second: u64,
    /// Peers connected now.
    pub peers: u32,
    /// Uploaded bytes over the torrent's size.
    pub ratio: Option<f64>,
    pub eta_seconds: Option<u64>,
    pub message: Option<String>,
}

/// Every torrent of the engine, and the speeds across them.
#[derive(Debug, Clone, PartialEq)]
pub struct TorrentSnapshot {
    /// The downloader's pause in force now.
    pub pause: Option<Pause>,
    /// The session's download limit, in bytes per second.
    pub speed_limit_bytes_per_second: Option<u64>,
    pub rate_bytes_per_second: u64,
    pub upload_bytes_per_second: u64,
    pub torrents: Vec<TorrentJob>,
}

/// The running engine.
pub struct TorrentEngine {
    session: Arc<Session>,
    options: EngineOptions,
    finished_at: FinishedAt,
    controls: tokio::sync::Mutex<Controls>,
}

/// The pause of the built-in torrent downloader. librqbit runs one session per
/// process, so the one built-in torrent client is the whole engine.
#[derive(Default)]
struct Controls {
    pause: Option<Pause>,
    /// The torrents the pause stopped, which its end starts again (a torrent
    /// paused on its own stays paused).
    held: std::collections::HashSet<String>,
    /// Ends a pause for a set time.
    timer: Option<tokio::task::JoinHandle<()>>,
}

/// When each torrent was first seen seeding, by info hash. An entry lasts
/// while the torrent seeds without a break.
#[derive(Default)]
struct FinishedAt(std::sync::Mutex<std::collections::HashMap<String, std::time::Instant>>);

impl FinishedAt {
    fn mark(&self, hash: &str, now: std::time::Instant) -> std::time::Instant {
        *self
            .0
            .lock()
            .expect("finished_at")
            .entry(hash.to_string())
            .or_insert(now)
    }

    fn forget(&self, hash: &str) {
        self.0.lock().expect("finished_at").remove(hash);
    }

    #[cfg(test)]
    fn len(&self) -> usize {
        self.0.lock().expect("finished_at").len()
    }
}

static OPTIONS: OnceLock<EngineOptions> = OnceLock::new();
static ENGINE: tokio::sync::OnceCell<Arc<TorrentEngine>> = tokio::sync::OnceCell::const_new();

/// Sets how the process's engine runs; the app calls it at start. The
/// engine itself starts the first time it is used.
pub fn configure(options: EngineOptions) {
    let _ = OPTIONS.set(options);
}

/// The process's engine, started on first use; `None` when the app did not
/// configure one.
pub async fn engine() -> Result<Arc<TorrentEngine>, Error> {
    let options = OPTIONS
        .get()
        .cloned()
        .ok_or_else(|| Error::Refused("the built-in torrent engine is not configured".into()))?;
    ENGINE
        .get_or_try_init(|| TorrentEngine::start(options))
        .await
        .cloned()
}

/// Whether the app set the engine up ([`configure`]); without it no torrent
/// file can be read.
pub fn configured() -> bool {
    OPTIONS.get().is_some()
}

/// The engine if it already runs (it is not started).
pub fn running() -> Option<Arc<TorrentEngine>> {
    ENGINE.get().cloned()
}

fn err(e: impl std::fmt::Display) -> Error {
    Error::Refused(format!("torrent engine: {e}"))
}

/// The files of a torrent, once its metadata is known.
fn files_of(handle: &ManagedTorrent) -> Option<Vec<TorrentFile>> {
    handle
        .with_metadata(|m| {
            m.file_infos
                .iter()
                .enumerate()
                .map(|(index, f)| TorrentFile {
                    index,
                    path: f
                        .relative_filename
                        .components()
                        .map(|c| c.as_os_str().to_string_lossy().into_owned())
                        .collect::<Vec<_>>()
                        .join("/"),
                    size: f.len,
                })
                .collect()
        })
        .ok()
}

fn hex(handle: &ManagedTorrent) -> String {
    handle.info_hash().as_string()
}

/// One torrent of the session as a [`TorrentJob`].
fn job_of(handle: &Arc<ManagedTorrent>) -> TorrentJob {
    let stats = handle.stats();
    let on_demand = handle.only_files().is_some_and(|f| f.is_empty());
    let total = stats.total_bytes;
    let (rate, upload, peers) = stats.live.as_ref().map_or((0, 0, 0), |live| {
        (
            live.download_speed.as_bytes(),
            live.upload_speed.as_bytes(),
            live.snapshot.peer_stats.live,
        )
    });
    let remaining = total.saturating_sub(stats.progress_bytes);
    let state = match &stats.state {
        TorrentStatsState::Error => TorrentState::Failed,
        TorrentStatsState::Initializing { .. } => TorrentState::Checking,
        _ if on_demand && files_of(handle).is_some() => TorrentState::Completed,
        TorrentStatsState::Paused if stats.finished => TorrentState::Completed,
        TorrentStatsState::Paused => TorrentState::Paused,
        TorrentStatsState::Live if stats.finished => TorrentState::Seeding,
        TorrentStatsState::Live => TorrentState::Downloading,
    };
    TorrentJob {
        id: hex(handle),
        name: handle.name().unwrap_or_default(),
        state,
        progress_percent: (stats.progress_bytes.min(total) * 100)
            .checked_div(total)
            .map_or(0, |p| u32::try_from(p).unwrap_or(100)),
        total_bytes: (total > 0).then_some(total),
        done_bytes: (total > 0).then_some(stats.progress_bytes),
        rate_bytes_per_second: rate,
        upload_bytes_per_second: upload,
        peers,
        ratio: (total > 0).then(|| stats.uploaded_bytes as f64 / total as f64),
        eta_seconds: (rate > 0 && remaining > 0).then(|| remaining.div_ceil(rate)),
        message: match stats.state {
            TorrentStatsState::Error => stats.error.or(Some("the torrent failed".into())),
            _ => None,
        },
    }
}

impl TorrentEngine {
    /// Starts an engine.
    pub async fn start(options: EngineOptions) -> Result<Arc<TorrentEngine>, Error> {
        std::fs::create_dir_all(&options.folder).map_err(err)?;
        let mut opts = SessionOptions {
            disable_trackers: !options.trackers,
            fastresume: options.persistence,
            ..SessionOptions::default()
        };
        if !options.dht {
            opts.dht = None;
        }
        opts.disable_local_service_discovery = true;
        if options.persistence {
            opts.persistence = Some(SessionPersistenceConfig::Json {
                folder: Some(options.folder.join(".session")),
            });
        }
        if let Some(port) = options.listen_port {
            opts.listen = Some(librqbit::ListenerOptions {
                listen_addr: SocketAddr::from(([0, 0, 0, 0], port)),
                ..Default::default()
            });
        }
        let session = Session::new_with_opts(options.folder.clone(), opts)
            .await
            .map_err(err)?;
        Ok(Arc::new(TorrentEngine {
            session,
            options,
            finished_at: FinishedAt::default(),
            controls: tokio::sync::Mutex::default(),
        }))
    }

    /// The folder torrents of `category` are written to.
    pub fn category_folder(&self, category: &str) -> PathBuf {
        self.options.folder.join(category)
    }

    /// The port the engine listens on, if any.
    pub fn listen_addr(&self) -> Option<SocketAddr> {
        self.session.listen_addr()
    }

    fn handle(&self, hash: &str) -> Option<Arc<ManagedTorrent>> {
        let id = librqbit::api::TorrentIdOrHash::parse(hash).ok()?;
        self.session.get(id)
    }

    /// Adds a torrent and returns its info hash. In on-demand mode nothing
    /// is fetched until a file is read.
    ///
    /// librqbit resolves a magnet link's metadata from peers before it adds
    /// the torrent, so [`Self::files`] knows the files once this returns.
    pub async fn add(
        &self,
        source: &GrabSource,
        category: &str,
        on_demand: bool,
    ) -> Result<String, Error> {
        let add = match source {
            GrabSource::Magnet(m) | GrabSource::Url(m) => AddTorrent::from_url(m.clone()),
            GrabSource::File { bytes, .. } => AddTorrent::from_bytes(bytes.clone()),
        };
        let mut controls = self.controls.lock().await;
        let held = controls.pause.is_some() && !on_demand;
        let options = AddTorrentOptions {
            output_folder: Some(self.category_folder(category).display().to_string()),
            only_files: on_demand.then(Vec::new),
            paused: held,
            overwrite: true,
            initial_peers: (!self.options.initial_peers.is_empty())
                .then(|| self.options.initial_peers.clone()),
            disable_trackers: !self.options.trackers,
            ..AddTorrentOptions::default()
        };
        let response = self
            .session
            .add_torrent(add, Some(options))
            .await
            .map_err(err)?;
        let handle = match response {
            AddTorrentResponse::Added(_, h) | AddTorrentResponse::AlreadyManaged(_, h) => h,
            AddTorrentResponse::ListOnly(_) => return Err(err("the torrent was only listed")),
        };
        let hash = hex(&handle);
        if held {
            controls.held.insert(hash.clone());
        }
        Ok(hash)
    }

    /// Pauses the downloader's torrents (`Some`) or starts again the ones its pause
    /// stopped (`None`). On-demand torrents fetch for playback and are never held.
    /// A pause until a time ends by itself then.
    pub async fn set_pause(self: &Arc<Self>, pause: Option<Pause>) {
        let pause = pause.filter(|p| match p {
            Pause::Until(at) => *at > std::time::SystemTime::now(),
            Pause::Indefinite => true,
        });
        let mut controls = self.controls.lock().await;
        if let Some(timer) = controls.timer.take() {
            timer.abort();
        }
        controls.pause = pause;
        match pause {
            Some(pause) => {
                let live = std::cell::RefCell::new(Vec::new());
                self.session.with_torrents(|all| {
                    for (_, handle) in all {
                        let on_demand = handle.only_files().is_some_and(|f| f.is_empty());
                        if !on_demand && matches!(handle.stats().state, TorrentStatsState::Live) {
                            live.borrow_mut().push(Arc::clone(handle));
                        }
                    }
                });
                for handle in live.into_inner() {
                    match self.session.pause(&handle).await {
                        Ok(()) => {
                            controls.held.insert(hex(&handle));
                        }
                        Err(e) => {
                            tracing::warn!(error = %e, "torrent engine: a torrent did not pause")
                        }
                    }
                }
                if let Pause::Until(at) = pause {
                    let wait = at
                        .duration_since(std::time::SystemTime::now())
                        .unwrap_or_default();
                    let engine = Arc::downgrade(self);
                    controls.timer = Some(tokio::spawn(async move {
                        tokio::time::sleep(wait).await;
                        if let Some(engine) = engine.upgrade() {
                            engine.end_timed_pause(at).await;
                        }
                    }));
                }
            }
            None => {
                for hash in std::mem::take(&mut controls.held) {
                    if let Some(handle) = self.handle(&hash) {
                        if let Err(e) = self.session.unpause(&handle).await {
                            tracing::warn!(error = %e, "torrent engine: a torrent did not start again");
                        }
                    }
                }
            }
        }
    }

    /// Ends the pause until `at`, unless another pause replaced it meanwhile.
    /// Boxed: it calls [`Self::set_pause`], which spawns it.
    fn end_timed_pause(
        self: Arc<Self>,
        at: std::time::SystemTime,
    ) -> futures_util::future::BoxFuture<'static, ()> {
        Box::pin(async move {
            let current = self.controls.lock().await.pause;
            if current == Some(Pause::Until(at)) {
                self.set_pause(None).await;
            }
        })
    }

    /// The pause in force now.
    pub async fn pause_state(&self) -> Option<Pause> {
        self.controls.lock().await.pause.filter(|p| match p {
            Pause::Until(at) => *at > std::time::SystemTime::now(),
            Pause::Indefinite => true,
        })
    }

    /// Limits the session's downloads to `bytes_per_second`; `None` is no limit.
    pub fn set_speed_limit(&self, bytes_per_second: Option<u64>) {
        let bps = bytes_per_second
            .map(|b| u32::try_from(b).unwrap_or(u32::MAX))
            .and_then(std::num::NonZeroU32::new);
        self.session.ratelimits.set_download_bps(bps);
    }

    /// The session's download limit, in bytes per second.
    pub fn speed_limit(&self) -> Option<u64> {
        self.session
            .ratelimits
            .get_download_bps()
            .map(|b| u64::from(b.get()))
    }

    /// The files of a torrent whose metadata is known.
    pub fn files(&self, hash: &str) -> Option<Vec<TorrentFile>> {
        files_of(&*self.handle(hash)?)
    }

    /// Every torrent, as client items (seeding on).
    pub fn items(&self, category: &str) -> Vec<DownloadItem> {
        self.items_with(category, SeedRules::default()).0
    }

    /// Every torrent, as client items, and the torrents that met `rules`
    /// and should stop seeding.
    pub fn items_with(&self, category: &str, rules: SeedRules) -> (Vec<DownloadItem>, Vec<String>) {
        let done = std::cell::RefCell::new(Vec::new());
        let out = std::cell::RefCell::new(Vec::new());
        self.session.with_torrents(|torrents| {
            for (_, handle) in torrents {
                let stats = handle.stats();
                let output = handle.output_folder().to_path_buf();
                let in_category = output.file_name().and_then(|n| n.to_str()) == Some(category);
                if !in_category {
                    continue;
                }
                let name = handle.name().unwrap_or_default();
                let on_demand = handle.only_files().is_some_and(|f| f.is_empty());
                let (status, message) = match &stats.state {
                    TorrentStatsState::Error => (
                        ItemStatus::Warning,
                        stats.error.clone().or(Some("the torrent failed".into())),
                    ),
                    // An on-demand torrent is ready as soon as its files are
                    // known: the importer writes stream markers for it.
                    _ if on_demand && files_of(handle).is_some() => (ItemStatus::Completed, None),
                    TorrentStatsState::Initializing { .. } => (ItemStatus::Queued, None),
                    _ if stats.finished => (ItemStatus::Completed, None),
                    TorrentStatsState::Paused => (ItemStatus::Paused, None),
                    TorrentStatsState::Live => (ItemStatus::Downloading, None),
                };
                let output_path = if on_demand {
                    Some(format!("{}{}", super::STREAM_PREFIX, hex(handle)))
                } else {
                    (!name.is_empty()).then(|| output.join(&name).display().to_string())
                };
                let live_seed =
                    !on_demand && stats.finished && matches!(stats.state, TorrentStatsState::Live);
                let mut seeding = live_seed;
                if !live_seed {
                    self.finished_at.forget(&hex(handle));
                }
                if live_seed {
                    let since = self
                        .finished_at
                        .mark(&hex(handle), std::time::Instant::now());
                    let ratio = stats.uploaded_bytes as f64 / stats.total_bytes.max(1) as f64;
                    let ratio_met = rules.ratio.is_some_and(|r| ratio >= r);
                    let time_met = rules
                        .minutes
                        .is_some_and(|m| since.elapsed() >= Duration::from_secs(u64::from(m) * 60));
                    if ratio_met || time_met {
                        seeding = false;
                        done.borrow_mut().push(hex(handle));
                    }
                }
                out.borrow_mut().push(DownloadItem {
                    id: hex(handle),
                    title: name,
                    category: category.to_string(),
                    status,
                    total_bytes: Some(stats.total_bytes),
                    remaining_bytes: Some(stats.total_bytes.saturating_sub(stats.progress_bytes)),
                    eta: None,
                    output_path,
                    message,
                    seeding,
                    step: None,
                    step_percent: None,
                    finished_at: None,
                    retryable: false,
                });
            }
        });
        (out.into_inner(), done.into_inner())
    }

    /// Every torrent in the engine with what librqbit reports of it now: its state,
    /// progress, speeds, peers and time left, and the speeds added up; and the
    /// downloader's pause and limit.
    pub async fn snapshot(&self) -> TorrentSnapshot {
        let torrents = std::cell::RefCell::new(Vec::new());
        self.session.with_torrents(|all| {
            for (_, handle) in all {
                torrents.borrow_mut().push(job_of(handle));
            }
        });
        let torrents = torrents.into_inner();
        TorrentSnapshot {
            pause: self.pause_state().await,
            speed_limit_bytes_per_second: self.speed_limit(),
            rate_bytes_per_second: torrents.iter().map(|t| t.rate_bytes_per_second).sum(),
            upload_bytes_per_second: torrents.iter().map(|t| t.upload_bytes_per_second).sum(),
            torrents,
        }
    }

    /// Stops a torrent (it keeps its files and stays listed).
    pub async fn pause(&self, hash: &str) -> Result<(), Error> {
        let Some(handle) = self.handle(hash) else {
            return Ok(());
        };
        if matches!(handle.stats().state, TorrentStatsState::Paused) {
            return Ok(());
        }
        self.session.pause(&handle).await.map_err(err)
    }

    /// Starts a paused torrent again. A torrent that runs is left as it is.
    pub async fn resume(&self, hash: &str) -> Result<(), Error> {
        let Some(handle) = self.handle(hash) else {
            return Ok(());
        };
        if matches!(handle.stats().state, TorrentStatsState::Live) {
            return Ok(());
        }
        self.session.unpause(&handle).await.map_err(err)
    }

    /// Whether the engine has the torrent `hash`.
    pub fn has(&self, hash: &str) -> bool {
        self.handle(hash).is_some()
    }

    /// Removes a torrent, and its files when `delete_files`.
    pub async fn remove(&self, hash: &str, delete_files: bool) -> Result<(), Error> {
        let Some(handle) = self.handle(hash) else {
            return Ok(());
        };
        let hash = hex(&handle);
        self.session
            .delete(handle.id().into(), delete_files)
            .await
            .map_err(err)?;
        self.finished_at.forget(&hash);
        Ok(())
    }

    /// A seekable reader over one file, fetching pieces as it is read.
    pub async fn open_file(
        &self,
        hash: &str,
        index: usize,
    ) -> Result<std::pin::Pin<Box<dyn moss_vodengine::storage::stream::Stream>>, Error> {
        let handle = self
            .handle(hash)
            .ok_or_else(|| err(format!("no torrent {hash}")))?;
        let stream = handle.stream(index).await.map_err(err)?;
        Ok(Box::pin(moss_vodengine::storage::stream::Unbounded(stream)))
    }

    /// The engine's folder.
    pub fn folder(&self) -> &Path {
        &self.options.folder
    }
}

/// The `torrent` download client: the built-in engine. With
/// [`Connection::on_demand`] it streams instead of downloading.
pub struct BuiltinTorrent {
    connection: Connection,
}

impl BuiltinTorrent {
    /// An adapter over the process's engine.
    pub fn new(connection: Connection) -> BuiltinTorrent {
        BuiltinTorrent { connection }
    }

    async fn engine(&self) -> Result<Arc<TorrentEngine>, Error> {
        engine().await
    }

    fn on_demand(&self) -> bool {
        self.connection.on_demand
    }
}

#[async_trait]
impl DownloadClient for BuiltinTorrent {
    fn kind(&self) -> ClientKind {
        ClientKind::BuiltinTorrent
    }

    async fn test(&self) -> Result<ClientStatus, Error> {
        let engine = self.engine().await?;
        // On demand writes nothing to disk, so there is no folder to
        // report. Otherwise the engine owns the folder and creates it, so
        // the check shows a real disk or permission problem, not a folder
        // no download has written to yet.
        let output_dirs = if self.on_demand() {
            Vec::new()
        } else {
            let folder = engine.category_folder(self.connection.category());
            let _ = tokio::fs::create_dir_all(&folder).await;
            vec![folder.display().to_string()]
        };
        Ok(ClientStatus {
            version: "librqbit 9".into(),
            output_dirs,
        })
    }

    async fn add(&self, grab: &Grab) -> Result<String, Error> {
        let engine = self.engine().await?;
        let hash = engine
            .add(&grab.source, self.connection.category(), self.on_demand())
            .await?;
        // A magnet link names its hash; trust the engine's otherwise.
        Ok(match &grab.source {
            GrabSource::Magnet(m) => info_hash_of_magnet(m).unwrap_or(hash),
            _ => hash,
        })
    }

    async fn items(&self) -> Result<Vec<DownloadItem>, Error> {
        let engine = self.engine().await?;
        let rules = SeedRules {
            ratio: self.connection.seed_ratio,
            minutes: self.connection.seed_minutes,
        };
        let (items, done) = engine.items_with(self.connection.category(), rules);
        for hash in done {
            if let Err(e) = engine.pause(&hash).await {
                tracing::warn!(torrent = %hash, error = %e, "torrent engine: cannot stop seeding");
            }
        }
        Ok(items)
    }

    async fn remove(&self, id: &str, delete_data: bool) -> Result<(), Error> {
        // An on-demand torrent backs library files: it stays.
        if self.on_demand() {
            return Ok(());
        }
        self.engine().await?.remove(id, delete_data).await
    }

    async fn pause(&self, id: &str) -> Result<(), Error> {
        // An on-demand torrent backs library files: it must keep running.
        if self.on_demand() {
            return Err(Error::Unsupported("pausing an on-demand torrent"));
        }
        let engine = self.engine().await?;
        if !engine.has(id) {
            return Err(Error::Refused(format!(
                "the torrent engine has no torrent {id}"
            )));
        }
        engine.pause(id).await
    }

    async fn resume(&self, id: &str) -> Result<(), Error> {
        let engine = self.engine().await?;
        if !engine.has(id) {
            return Err(Error::Refused(format!(
                "the torrent engine has no torrent {id}"
            )));
        }
        engine.resume(id).await
    }
}

#[cfg(test)]
mod finished_at_tests {
    use std::time::{Duration, Instant};

    use super::FinishedAt;

    #[test]
    fn a_torrent_keeps_its_first_seen_time_while_it_seeds() {
        let map = FinishedAt::default();
        let start = Instant::now();
        assert_eq!(map.mark("aa", start), start);
        assert_eq!(map.mark("aa", start + Duration::from_secs(60)), start);
    }

    #[test]
    fn a_forgotten_torrent_starts_its_count_again() {
        let map = FinishedAt::default();
        let start = Instant::now();
        map.mark("aa", start);
        map.mark("bb", start);
        map.forget("aa");
        assert_eq!(map.len(), 1);
        let later = start + Duration::from_secs(3600);
        assert_eq!(map.mark("aa", later), later);
        assert_eq!(map.mark("bb", later), start);
    }
}
