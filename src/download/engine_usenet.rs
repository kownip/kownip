//! The built-in Usenet engine, on InfiniDysk's crates (MIT).
//!
//! The `usenet` download client kind runs it against the provider set on the
//! client (host, port, TLS, user name, password). An NZB is imported with
//! InfiniDysk's planner: it reads the first articles, names obfuscated files
//! from the PAR2 index, maps stored RAR and 7z members to byte ranges and
//! checks that the articles exist. Then, per mode:
//! - **download**: every file is read through InfiniDysk's reader and
//!   written to `<folder>/<category>/<job>/`; the poller imports it;
//! - **on-demand**: nothing more is fetched; each file's layout is kept, the
//!   importer writes stream markers, and articles are fetched as vod reads.
//!
//! Compressed or password-protected archives, and posts with articles gone
//! from the provider, fail at import with InfiniDysk's reason; the poller
//! blocklists them.
//!
//! The `verify` setting picks how many articles the import checks: `full`
//! (every segment of every playable file) or `sample` (InfiniDysk's 5%).
//! The import also keeps the PAR2 set and the posted date
//! ([`UsenetRelease`]); the poller stores them for later checks and repair.
//!
//! Jobs are saved under `<folder>/.jobs/` (state, file layouts, the NZB):
//! after a restart an unfinished job starts again where it can (a known
//! layout skips the import). On-demand files survive anyway: their markers
//! hold the layout.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use base64::Engine as _;
use infinidysk_core::FileMeta;
use infinidysk_nntp::{
    Client, Credentials, Downloads, Endpoint, Pool, PoolConfig, Provider, TlsMode,
};
use infinidysk_queue::import::{self as planner, Imported, Progress, Rules};
use tokio::io::AsyncWriteExt;

use super::{
    ClientKind, ClientStatus, Connection, DownloadClient, DownloadItem, Error, Grab, GrabSource,
    ItemStatus, Verify,
};
use crate::storage::stream::Stream;

/// The output path prefix of an on-demand Usenet job.
pub const STREAM_PREFIX: &str = "kownip-stream:usenet:";

/// How many connections the engine opens to the provider.
pub const DEFAULT_CONNECTIONS: usize = 8;

/// Memory readers may hold for articles fetched ahead.
const BUDGET_BYTES: usize = 256 * 1024 * 1024;

/// How far a reader fetches ahead.
const READ_AHEAD: u64 = 32 * 1024 * 1024;

/// A provider.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Server {
    /// Host name.
    pub host: String,
    /// Port (563 for TLS, 119 plain).
    pub port: u16,
    /// Implicit TLS with certificate checks.
    pub tls: bool,
    /// User name; empty for none.
    pub username: String,
    /// Password.
    pub password: String,
    /// Connections to open.
    pub connections: usize,
}

impl Server {
    /// A stable key for the provider (never holds the password).
    pub fn key(&self) -> String {
        format!("{}:{}:{}", self.host, self.port, self.username)
    }

    /// The provider of a `usenet` client's connection.
    pub fn of(connection: &Connection) -> Server {
        Server {
            host: connection.host.trim().to_string(),
            port: if connection.port == 0 {
                if connection.tls {
                    563
                } else {
                    119
                }
            } else {
                connection.port
            },
            tls: connection.tls,
            username: connection.username.clone(),
            password: connection.secret.reveal().to_string(),
            connections: connection
                .connections
                .map_or(DEFAULT_CONNECTIONS, |n| n as usize),
        }
    }
}

/// The parts of an NZB kept after import: the PAR2 set, the data files
/// and the posted date.
#[derive(Debug, Clone, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
pub struct UsenetRelease {
    /// The earliest file date in the NZB, in Unix ms.
    pub posted_at: Option<i64>,
    /// The PAR2 volumes, in NZB order.
    pub par2: Vec<Par2Volume>,
    /// The other files (what the PAR2 set protects), in NZB order. Empty in
    /// a release kept before they were.
    #[serde(default)]
    pub files: Vec<DataFile>,
}

/// One file of a post that is not a PAR2 volume.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct DataFile {
    /// The file name from the NZB subject.
    pub name: String,
    /// The segments, in order (`size` is `None`).
    pub segments: Vec<Par2Segment>,
}

/// One PAR2 file of a post.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Par2Volume {
    /// The file name from the NZB subject.
    pub name: String,
    /// The decoded size of the whole file (from the first article); `None`
    /// when the article could not be read.
    pub size: Option<u64>,
    /// The segments, in order.
    pub segments: Vec<Par2Segment>,
}

/// One article of a PAR2 file.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Par2Segment {
    /// The message id, without angle brackets.
    pub id: String,
    /// The article size in the NZB (encoded bytes).
    pub bytes: u32,
    /// The decoded size; `None` when the file size is not known.
    #[serde(default)]
    pub size: Option<u32>,
}

/// The import rules for `verify`: `full` checks every segment.
pub fn rules(verify: Verify) -> Rules {
    Rules {
        check_percent: match verify {
            Verify::Full => 100,
            Verify::Sample => infinidysk_core::media::SAMPLE_PERCENT,
        },
        ..Rules::default()
    }
}

/// Reads the PAR2 set, the data files and the posted date of `nzb`. It
/// reads the first article of each PAR2 file for the file size. A read that
/// fails leaves the sizes `None`.
pub async fn release_of(client: &Client, nzb: &infinidysk_queue::nzb::Nzb) -> UsenetRelease {
    let posted_at = nzb
        .files
        .iter()
        .filter_map(|f| f.date)
        .min()
        .map(|s| s.saturating_mul(1000));
    // The pool limits the connections; a post has few PAR2 files.
    let par2 = futures_util::future::join_all(
        nzb.files
            .iter()
            .filter(|f| f.name().to_ascii_lowercase().ends_with(".par2") && !f.segments.is_empty())
            .map(|f| par2_volume(client, f.name().to_string(), f.segments.clone())),
    )
    .await;
    let files = nzb
        .files
        .iter()
        .filter(|f| !f.name().to_ascii_lowercase().ends_with(".par2") && !f.segments.is_empty())
        .map(|f| DataFile {
            name: f.name().to_string(),
            segments: f
                .segments
                .iter()
                .map(|s| Par2Segment {
                    id: s.id.clone(),
                    bytes: s.bytes,
                    size: None,
                })
                .collect(),
        })
        .collect();
    UsenetRelease {
        posted_at,
        par2,
        files,
    }
}

/// One PAR2 file: its segments, and the sizes from its first article.
async fn par2_volume(
    client: &Client,
    name: String,
    segments: Vec<infinidysk_queue::nzb::Segment>,
) -> Par2Volume {
    let first = client
        .body_with(
            &segments[0].id,
            infinidysk_nntp::Workload::Queue,
            None,
            None,
            None,
        )
        .await;
    let (size, part) = match first {
        Ok(b) => (Some(b.file_size), Some(b.data.len() as u64)),
        Err(e) => {
            tracing::warn!(error = %e, "usenet engine: cannot read a PAR2 article");
            (None, None)
        }
    };
    let n = segments.len() as u64;
    let segments = segments
        .into_iter()
        .enumerate()
        .map(|(i, seg)| {
            let decoded = match (size, part) {
                (Some(_), Some(part)) if (i as u64) + 1 < n => Some(part),
                (Some(total), Some(part)) => Some(total.saturating_sub(part * (n - 1))),
                _ => None,
            };
            Par2Segment {
                id: seg.id,
                bytes: seg.bytes,
                size: decoded.and_then(|d| u32::try_from(d).ok()),
            }
        })
        .collect();
    Par2Volume {
        name,
        size,
        segments,
    }
}

/// What a job is doing.
#[derive(Debug, Clone, PartialEq)]
enum State {
    Importing,
    Downloading { done: u64 },
    Completed,
    Failed(String),
}

/// One NZB.
#[derive(Debug, Clone)]
struct Job {
    name: String,
    category: String,
    on_demand: bool,
    verify: Verify,
    state: State,
    /// The PAR2 set and posted date, once the import ran.
    release: Option<UsenetRelease>,
    /// Each file: its path in the job and its layout.
    files: Vec<(String, FileMeta)>,
    total: u64,
    dir: PathBuf,
    /// The NZB, kept so an unfinished job can start again after a restart.
    nzb: Vec<u8>,
}

/// A job as saved in `<folder>/.jobs/<id>.json`.
#[derive(serde::Serialize, serde::Deserialize)]
struct Saved {
    name: String,
    category: String,
    on_demand: bool,
    /// Missing in a job saved before the setting: `full`.
    #[serde(default)]
    verify: Verify,
    #[serde(default)]
    release: Option<UsenetRelease>,
    /// `importing`, `downloading`, `completed` or `failed`.
    state: String,
    message: Option<String>,
    /// Each file: its path and its layout (InfiniDysk's blob, base64).
    files: Vec<(String, String)>,
    total: u64,
    dir: PathBuf,
    /// The NZB, base64.
    nzb: String,
}

/// The running engine for one provider.
pub struct UsenetEngine {
    key: String,
    client: Arc<Client>,
    vfs: infinidysk_vfs::Vfs,
    folder: PathBuf,
    jobs: Mutex<BTreeMap<String, Job>>,
    /// The provider settings in use (same key; password, TLS and connections may change).
    applied: Mutex<Server>,
}

/// Usenet readers open for playback, plus downloads running. The health
/// check does not start a file while it is above 0.
static OPEN: AtomicUsize = AtomicUsize::new(0);

/// Layout keys ([`crate::storage::stream::layout_key`]) of files a reader
/// zero-filled an article for, since the health check last took them.
static MISSES: Mutex<Option<HashSet<String>>> = Mutex::new(None);

/// Counts one open stream or running download while it lives.
pub struct Activity(());

impl Activity {
    /// Counts one more.
    pub fn start() -> Activity {
        OPEN.fetch_add(1, Ordering::SeqCst);
        Activity(())
    }
}

impl Drop for Activity {
    fn drop(&mut self) {
        OPEN.fetch_sub(1, Ordering::SeqCst);
    }
}

/// Whether a Usenet stream is open or a download runs.
pub fn busy() -> bool {
    OPEN.load(Ordering::SeqCst) > 0
}

/// Notes that a read zero-filled an article of the file with layout key
/// `key`. A key already noted is a no-op, so a burst of misses costs one
/// set lookup each.
pub fn note_miss(key: &str) {
    let mut misses = MISSES.lock().expect("misses");
    let set = misses.get_or_insert_with(HashSet::new);
    if !set.contains(key) {
        set.insert(key.to_string());
    }
}

/// Takes the layout keys noted by [`note_miss`].
pub fn take_misses() -> Vec<String> {
    MISSES
        .lock()
        .expect("misses")
        .take()
        .map(|s| s.into_iter().collect())
        .unwrap_or_default()
}

/// One rebuilt article, written by the PAR2 repair
/// (`acquisition::usenet_repair`). A read of `message_id` gets these bytes.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Patch {
    /// The message id, without angle brackets.
    pub message_id: String,
    /// The file with the decoded bytes, relative to [`patches_dir`].
    pub path: String,
    /// Where the article starts in its posted file.
    pub offset: u64,
    /// The decoded length.
    pub length: u64,
    /// The size of the posted file.
    pub file_size: u64,
}

/// The name of a job's patch list in its patch folder.
pub const PATCH_LIST: &str = "patches.json";

/// Patches by message id, with their job; every engine's client reads them.
static PATCHES: Mutex<Option<HashMap<String, (String, Patch)>>> = Mutex::new(None);
/// Jobs whose patch list was read.
static PATCHED_JOBS: Mutex<Option<HashSet<String>>> = Mutex::new(None);

/// Where the repair writes patches: `<folder>/patches`.
pub fn patches_dir() -> Option<PathBuf> {
    FOLDER.get().map(|f| f.join("patches"))
}

/// Serves `patches` of `job` from now on.
pub fn add_patches(job: &str, patches: Vec<Patch>) {
    let mut map = PATCHES.lock().expect("patches");
    let map = map.get_or_insert_with(HashMap::new);
    for p in patches {
        map.insert(p.message_id.clone(), (job.to_string(), p));
    }
    PATCHED_JOBS
        .lock()
        .expect("patched jobs")
        .get_or_insert_with(HashSet::new)
        .insert(job.to_string());
}

/// Stops serving the patches of `job`.
pub fn forget_patches(job: &str) {
    if let Some(map) = PATCHES.lock().expect("patches").as_mut() {
        map.retain(|_, (j, _)| j != job);
    }
    if let Some(set) = PATCHED_JOBS.lock().expect("patched jobs").as_mut() {
        set.remove(job);
    }
}

/// Whether a patch serves `message_id`.
pub fn patched(message_id: &str) -> bool {
    PATCHES
        .lock()
        .expect("patches")
        .as_ref()
        .is_some_and(|m| m.contains_key(message_id))
}

/// Reads the patch list of `job` from disk, once. A job without one is a
/// no-op.
pub fn load_patches(job: &str) {
    let seen = PATCHED_JOBS
        .lock()
        .expect("patched jobs")
        .as_ref()
        .is_some_and(|s| s.contains(job));
    if seen {
        return;
    }
    let Some(dir) = patches_dir() else {
        return;
    };
    let list = dir.join(safe(job)).join(PATCH_LIST);
    let patches = match std::fs::read(&list) {
        Ok(raw) => match serde_json::from_slice::<Vec<Patch>>(&raw) {
            Ok(p) => p,
            Err(e) => {
                tracing::warn!(job, error = %e, "usenet engine: a patch list is not valid");
                return;
            }
        },
        Err(_) => return,
    };
    add_patches(job, patches);
}

/// Reads every job's patch list under [`patches_dir`].
fn load_all_patches() {
    let Some(dir) = patches_dir() else {
        return;
    };
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        if let Some(job) = entry.file_name().to_str() {
            load_patches(job);
        }
    }
}

/// The client's repair source: the bytes of a patched article, read from
/// disk. A patch file that cannot be read falls back to the provider.
fn repair_lookup() -> infinidysk_nntp::RepairLookup {
    Box::new(|key| {
        let infinidysk_nntp::RepairKey::Article(id) = key else {
            return None;
        };
        let (_, patch) = PATCHES.lock().expect("patches").as_ref()?.get(id)?.clone();
        let dir = patches_dir()?;
        Some(Box::pin(async move {
            match tokio::fs::read(dir.join(&patch.path)).await {
                Ok(data) if data.len() as u64 == patch.length => Ok(Some(infinidysk_nntp::Body {
                    data: data.into(),
                    offset: patch.offset,
                    file_size: patch.file_size,
                    part: None,
                    total: None,
                })),
                _ => {
                    tracing::warn!("usenet engine: a patch file cannot be read");
                    Ok(None)
                }
            }
        }))
    })
}

/// A stream that counts as [`Activity`] while open.
struct Counted {
    inner: Pin<Box<dyn Stream>>,
    _activity: Activity,
}

impl tokio::io::AsyncRead for Counted {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
        buf: &mut tokio::io::ReadBuf<'_>,
    ) -> std::task::Poll<std::io::Result<()>> {
        self.inner.as_mut().poll_read(cx, buf)
    }
}

impl tokio::io::AsyncSeek for Counted {
    fn start_seek(mut self: Pin<&mut Self>, position: std::io::SeekFrom) -> std::io::Result<()> {
        self.inner.as_mut().start_seek(position)
    }

    fn poll_complete(
        mut self: Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<std::io::Result<u64>> {
        self.inner.as_mut().poll_complete(cx)
    }
}

static ENGINES: tokio::sync::Mutex<Option<HashMap<String, Arc<UsenetEngine>>>> =
    tokio::sync::Mutex::const_new(None);
static FOLDER: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();

/// Sets where the engines write; the app calls it at start.
pub fn configure(folder: PathBuf) {
    let _ = FOLDER.set(folder);
}

/// The engine for `server`, started on first use.
pub async fn engine(server: &Server) -> Result<Arc<UsenetEngine>, Error> {
    let folder = FOLDER
        .get()
        .cloned()
        .ok_or_else(|| Error::Refused("the built-in Usenet engine is not configured".into()))?;
    let mut engines = ENGINES.lock().await;
    let map = engines.get_or_insert_with(HashMap::new);
    if let Some(e) = map.get(&server.key()) {
        e.apply(server)?;
        return Ok(Arc::clone(e));
    }
    let e = UsenetEngine::start(server, folder).await?;
    map.insert(server.key(), Arc::clone(&e));
    Ok(e)
}

/// The running engine that has job `id`, if any.
pub async fn with_job(id: &str) -> Option<Arc<UsenetEngine>> {
    let engines = ENGINES.lock().await;
    engines
        .as_ref()?
        .values()
        .find(|e| e.jobs.lock().expect("jobs").contains_key(id))
        .cloned()
}

/// The provider key of an engine.
pub fn key_of(engine: &UsenetEngine) -> &str {
    &engine.key
}

/// The engine for the provider `key`, if it runs.
pub async fn running(key: &str) -> Option<Arc<UsenetEngine>> {
    ENGINES.lock().await.as_ref()?.get(key).cloned()
}

fn err(e: impl std::fmt::Display) -> Error {
    Error::Refused(format!("usenet engine: {e}"))
}

/// A file name safe as one path part.
pub(crate) fn safe(part: &str) -> String {
    let clean: String = part
        .chars()
        .map(|c| {
            if c.is_control() || matches!(c, '/' | '\\' | ':') {
                '_'
            } else {
                c
            }
        })
        .collect();
    match clean.trim() {
        "" | "." | ".." => "_".into(),
        s => s.into(),
    }
}

/// A new NNTP client for `server`, apart from the engines (the
/// `usenet-check` command uses it). It opens at most `server.connections`.
pub fn client_for(server: &Server) -> Result<Client, Error> {
    Ok(Client::new([provider(server)?]))
}

/// The provider `server` describes: its endpoint and a connection pool.
fn provider(server: &Server) -> Result<Provider, Error> {
    let credentials = (!server.username.is_empty()).then(|| Credentials {
        username: server.username.clone(),
        password: server.password.clone(),
    });
    let tls = if server.tls {
        TlsMode::Verified
    } else {
        TlsMode::Plain
    };
    let endpoint = Endpoint::new(
        server.host.clone(),
        server.port,
        tls,
        credentials,
        Duration::from_secs(30),
    )
    .map_err(err)?;
    let connections = server.connections.max(1);
    let pool = Pool::new(
        endpoint,
        PoolConfig {
            max_connections: connections,
            pipeline_depth: 4,
            idle_timeout: Duration::from_secs(60),
            min_connections: 0,
        },
        Downloads::new(connections * 4),
    )
    .map_err(err)?;
    Ok(Provider {
        pool,
        key: server.key(),
        name: server.host.clone(),
        priority: 0,
        backbone: None,
    })
}

impl UsenetEngine {
    /// Starts an engine for `server`, writing under `folder`.
    pub async fn start(server: &Server, folder: PathBuf) -> Result<Arc<UsenetEngine>, Error> {
        let client = Arc::new(Client::new([provider(server)?]));
        client.set_repairs(repair_lookup());
        load_all_patches();
        // The reader needs InfiniDysk's database handle; nothing is stored
        // in it, so an in-memory one does.
        let db = infinidysk_db::Db::connect("sqlite::memory:")
            .await
            .map_err(err)?;
        let vfs = infinidysk_vfs::Vfs::new(
            db,
            Arc::clone(&client),
            infinidysk_stream::Budget::new(BUDGET_BYTES),
            READ_AHEAD,
            "/",
        );
        let engine = Arc::new(UsenetEngine {
            key: server.key(),
            client,
            vfs,
            folder,
            jobs: Mutex::new(BTreeMap::new()),
            applied: Mutex::new(server.clone()),
        });
        engine.resume();
        Ok(engine)
    }

    /// Switches new requests to `server`'s settings when they changed. The
    /// key (host, port, user name) is the same; reads in flight finish on
    /// the old pool.
    pub fn apply(&self, server: &Server) -> Result<(), Error> {
        let mut applied = self.applied.lock().expect("applied");
        if *applied == *server {
            return Ok(());
        }
        self.client.replace([provider(server)?]);
        *applied = server.clone();
        Ok(())
    }

    /// The provider settings in use.
    pub fn applied(&self) -> Server {
        self.applied.lock().expect("applied").clone()
    }

    /// Takes an NZB and returns the job id. The import and, in download
    /// mode, the download run in the background.
    pub fn add(
        self: &Arc<Self>,
        nzb: &[u8],
        name: &str,
        category: &str,
        on_demand: bool,
        verify: Verify,
    ) -> Result<String, Error> {
        let xml = infinidysk_queue::nzb::decompress(nzb).map_err(err)?;
        infinidysk_queue::nzb::parse(&xml).map_err(err)?;
        let id = crate::catalog::new_id();
        let dir = self.folder.join(safe(category)).join(safe(name));
        self.jobs.lock().expect("jobs").insert(
            id.clone(),
            Job {
                name: name.to_string(),
                category: category.to_string(),
                on_demand,
                verify,
                state: State::Importing,
                release: None,
                files: Vec::new(),
                total: 0,
                dir,
                nzb: nzb.to_vec(),
            },
        );
        self.save(&id);
        self.spawn_run(&id);
        Ok(id)
    }

    /// Runs a job from where it is: the import when its files are not
    /// known, then the download (download mode).
    fn spawn_run(self: &Arc<Self>, id: &str) {
        let engine = Arc::clone(self);
        let job_id = id.to_string();
        tokio::spawn(async move {
            let Some(job) = engine.jobs.lock().expect("jobs").get(&job_id).cloned() else {
                return;
            };
            let files = if job.files.is_empty() {
                let parsed = match infinidysk_queue::nzb::decompress(&job.nzb)
                    .map_err(err)
                    .and_then(|xml| infinidysk_queue::nzb::parse(&xml).map_err(err))
                {
                    Ok(p) => p,
                    Err(e) => {
                        engine.set(&job_id, State::Failed(e.to_string()));
                        return;
                    }
                };
                let result = planner::import(
                    &engine.client,
                    &parsed,
                    &job.name,
                    &job.category,
                    &rules(job.verify),
                    None,
                    Arc::new(Progress::default()),
                    None,
                    None,
                    false,
                )
                .await;
                let files = match result {
                    Ok(Imported::Files { outputs, .. }) => outputs
                        .into_iter()
                        .map(|o| (o.path.join("/"), o.meta))
                        .collect::<Vec<_>>(),
                    Ok(Imported::Nzb(_)) => {
                        engine.set(
                            &job_id,
                            State::Failed("the post holds only another NZB".into()),
                        );
                        return;
                    }
                    Err(e) => {
                        engine.set(&job_id, State::Failed(e.to_string()));
                        return;
                    }
                };
                let total = files.iter().map(|(_, m)| m.size()).sum();
                let release = release_of(&engine.client, &parsed).await;
                if let Some(j) = engine.jobs.lock().expect("jobs").get_mut(&job_id) {
                    j.files = files.clone();
                    j.total = total;
                    j.release = Some(release);
                }
                engine.save(&job_id);
                files
            } else {
                job.files.clone()
            };
            if job.on_demand {
                engine.set(&job_id, State::Completed);
                return;
            }
            engine.set(&job_id, State::Downloading { done: 0 });
            match engine.download(&job_id, &files).await {
                Ok(()) => engine.set(&job_id, State::Completed),
                Err(e) => engine.set(&job_id, State::Failed(e.to_string())),
            }
        });
    }

    fn jobs_dir(&self) -> PathBuf {
        self.folder.join(".jobs")
    }

    /// Writes job `id` to its file (a failure is logged; the job runs on).
    fn save(&self, id: &str) {
        let saved = {
            let jobs = self.jobs.lock().expect("jobs");
            let Some(j) = jobs.get(id) else { return };
            let (state, message) = match &j.state {
                State::Importing => ("importing", None),
                State::Downloading { .. } => ("downloading", None),
                State::Completed => ("completed", None),
                State::Failed(m) => ("failed", Some(m.clone())),
            };
            let files = j
                .files
                .iter()
                .filter_map(|(path, meta)| {
                    let blob = infinidysk_core::blob::encode_meta(meta).ok()?;
                    Some((
                        path.clone(),
                        base64::engine::general_purpose::STANDARD.encode(blob),
                    ))
                })
                .collect();
            Saved {
                name: j.name.clone(),
                category: j.category.clone(),
                on_demand: j.on_demand,
                verify: j.verify,
                release: j.release.clone(),
                state: state.into(),
                message,
                files,
                total: j.total,
                dir: j.dir.clone(),
                nzb: base64::engine::general_purpose::STANDARD.encode(&j.nzb),
            }
        };
        let dir = self.jobs_dir();
        let write = std::fs::create_dir_all(&dir).and_then(|()| {
            let path = dir.join(format!("{id}.json"));
            let tmp = dir.join(format!("{id}.json.tmp"));
            std::fs::write(&tmp, serde_json::to_vec(&saved).expect("a job is JSON"))?;
            std::fs::rename(&tmp, &path)
        });
        if let Err(e) = write {
            tracing::warn!(job = id, error = %e, "usenet engine: cannot save the job");
        }
    }

    /// Loads the saved jobs and starts the unfinished ones again.
    fn resume(self: &Arc<Self>) {
        let Ok(entries) = std::fs::read_dir(self.jobs_dir()) else {
            return;
        };
        let mut unfinished = Vec::new();
        for entry in entries.flatten() {
            let path = entry.path();
            if path.extension().and_then(|e| e.to_str()) != Some("json") {
                continue;
            }
            let Some(id) = path
                .file_stem()
                .and_then(|s| s.to_str())
                .map(str::to_string)
            else {
                continue;
            };
            let Ok(saved) = std::fs::read(&path)
                .map_err(|e| e.to_string())
                .and_then(|b| serde_json::from_slice::<Saved>(&b).map_err(|e| e.to_string()))
            else {
                continue;
            };
            let b64 = base64::engine::general_purpose::STANDARD;
            let files: Vec<(String, FileMeta)> = saved
                .files
                .iter()
                .filter_map(|(p, blob)| {
                    let raw = b64.decode(blob).ok()?;
                    Some((p.clone(), infinidysk_core::blob::decode_meta(&raw).ok()?))
                })
                .collect();
            let state = match saved.state.as_str() {
                "completed" => State::Completed,
                "failed" => State::Failed(saved.message.clone().unwrap_or_default()),
                "downloading" => State::Downloading { done: 0 },
                _ => State::Importing,
            };
            if matches!(state, State::Importing | State::Downloading { .. }) {
                unfinished.push(id.clone());
            }
            self.jobs.lock().expect("jobs").insert(
                id,
                Job {
                    name: saved.name,
                    category: saved.category,
                    on_demand: saved.on_demand,
                    verify: saved.verify,
                    release: saved.release,
                    state,
                    files,
                    total: saved.total,
                    dir: saved.dir,
                    nzb: b64.decode(&saved.nzb).unwrap_or_default(),
                },
            );
        }
        for id in unfinished {
            self.spawn_run(&id);
        }
    }

    fn set(&self, id: &str, state: State) {
        let changed = {
            let mut jobs = self.jobs.lock().expect("jobs");
            let Some(job) = jobs.get_mut(id) else { return };
            let changed = std::mem::discriminant(&job.state) != std::mem::discriminant(&state);
            job.state = state;
            changed
        };
        // Progress ticks are not saved; a new state is.
        if changed {
            self.save(id);
        }
    }

    /// Reads every file of a job to disk.
    async fn download(&self, id: &str, files: &[(String, FileMeta)]) -> Result<(), Error> {
        let dir = self
            .jobs
            .lock()
            .expect("jobs")
            .get(id)
            .map(|j| j.dir.clone())
            .ok_or_else(|| err("the job is gone"))?;
        let mut done = 0u64;
        for (path, meta) in files {
            let mut target = dir.clone();
            for part in path.split('/') {
                target.push(safe(part));
            }
            if let Some(parent) = target.parent() {
                tokio::fs::create_dir_all(parent).await.map_err(err)?;
            }
            // The strict reader: a missing article fails the job instead of
            // writing filler into the file.
            let _activity = Activity::start();
            let mut reader = self.vfs.open_meta(meta).map_err(err)?;
            let tmp = target.with_extension("kownip-partial");
            let mut out = tokio::fs::File::create(&tmp).await.map_err(err)?;
            let mut buf = vec![0u8; 1024 * 1024];
            loop {
                let n = tokio::io::AsyncReadExt::read(&mut reader, &mut buf)
                    .await
                    .map_err(err)?;
                if n == 0 {
                    break;
                }
                out.write_all(&buf[..n]).await.map_err(err)?;
                done += n as u64;
                self.set(id, State::Downloading { done });
            }
            out.flush().await.map_err(err)?;
            drop(out);
            tokio::fs::rename(&tmp, &target).await.map_err(err)?;
        }
        Ok(())
    }

    /// The jobs of `category`, as client items.
    pub fn items(&self, category: &str) -> Vec<DownloadItem> {
        let jobs = self.jobs.lock().expect("jobs");
        jobs.iter()
            .filter(|(_, j)| j.category == category)
            .map(|(id, j)| {
                let (status, remaining, message) = match &j.state {
                    State::Importing => (ItemStatus::Queued, None, None),
                    State::Downloading { done } => (
                        ItemStatus::Downloading,
                        Some(j.total.saturating_sub(*done)),
                        None,
                    ),
                    State::Completed => (ItemStatus::Completed, Some(0), None),
                    State::Failed(m) => (ItemStatus::Failed, None, Some(m.clone())),
                };
                let output_path = (status == ItemStatus::Completed).then(|| {
                    if j.on_demand {
                        format!("{STREAM_PREFIX}{id}")
                    } else {
                        j.dir.display().to_string()
                    }
                });
                DownloadItem {
                    id: id.clone(),
                    title: j.name.clone(),
                    category: j.category.clone(),
                    status,
                    total_bytes: (j.total > 0).then_some(j.total),
                    remaining_bytes: remaining,
                    eta: None,
                    output_path,
                    message,
                    seeding: false,
                }
            })
            .collect()
    }

    /// The files of an on-demand job: path, size and the layout as a blob.
    pub fn files(&self, id: &str) -> Option<Vec<(String, u64, String)>> {
        let jobs = self.jobs.lock().expect("jobs");
        let job = jobs.get(id)?;
        job.files
            .iter()
            .map(|(path, meta)| {
                let blob = infinidysk_core::blob::encode_meta(meta).ok()?;
                Some((
                    path.clone(),
                    meta.size(),
                    base64::engine::general_purpose::STANDARD.encode(blob),
                ))
            })
            .collect()
    }

    /// The PAR2 set and posted date of job `id`, once its import ran.
    pub fn release(&self, id: &str) -> Option<UsenetRelease> {
        self.jobs.lock().expect("jobs").get(id)?.release.clone()
    }

    /// The article check job `id` was imported with.
    pub fn verify(&self, id: &str) -> Option<Verify> {
        Some(self.jobs.lock().expect("jobs").get(id)?.verify)
    }

    /// The NNTP client, for checks of stored layouts (see
    /// [`crate::download::usenet_check`]).
    pub fn client(&self) -> &Arc<Client> {
        &self.client
    }

    /// A seekable playback reader over the file `name` whose layout is
    /// `blob` (from [`UsenetEngine::files`]): stream priority, [`READ_AHEAD`]
    /// in flight within the shared budget, prewarm and hedging. `name`
    /// picks the filler for a missing article (TS null packets for `.ts`).
    ///
    /// The reader counts as activity ([`busy`]) while open. A zero-filled
    /// article notes the file for the health check ([`note_miss`]); only a
    /// plain layout reports it (InfiniDysk keeps the reader of an archive
    /// member private).
    pub fn open_blob(&self, blob: &str, name: &str) -> Result<Pin<Box<dyn Stream>>, Error> {
        let raw = base64::engine::general_purpose::STANDARD
            .decode(blob)
            .map_err(err)?;
        let meta = infinidysk_core::blob::decode_meta(&raw).map_err(err)?;
        let reader = match self.vfs.open_meta_stream(&meta, name).map_err(err)? {
            infinidysk_vfs::Reader::Segments(r) => {
                let key = crate::storage::stream::layout_key(blob);
                let report: infinidysk_stream::Report = Arc::new(move |_, _| note_miss(&key));
                infinidysk_vfs::Reader::Segments(r.with_report(report))
            }
            other => other,
        };
        Ok(Box::pin(Counted {
            inner: Box::pin(reader),
            _activity: Activity::start(),
        }))
    }

    /// [`open_blob`](Self::open_blob) for a stream marker of job `job`:
    /// loads the job's patches first.
    pub fn open_marker(
        &self,
        blob: &str,
        name: &str,
        job: Option<&str>,
    ) -> Result<Pin<Box<dyn Stream>>, Error> {
        if let Some(job) = job {
            load_patches(job);
        }
        self.open_blob(blob, name)
    }

    /// Forgets a job, and deletes its folder when `delete_files`.
    pub async fn remove(&self, id: &str, delete_files: bool) -> Result<(), Error> {
        let job = self.jobs.lock().expect("jobs").remove(id);
        let _ = tokio::fs::remove_file(self.jobs_dir().join(format!("{id}.json"))).await;
        if let (Some(job), true) = (job, delete_files) {
            if !job.on_demand && job.dir.starts_with(&self.folder) {
                let _ = tokio::fs::remove_dir_all(&job.dir).await;
            }
        }
        Ok(())
    }

    /// Where the engine writes.
    pub fn folder(&self) -> &Path {
        &self.folder
    }
}

/// The `usenet` download client: the built-in engine.
pub struct BuiltinUsenet {
    connection: Connection,
}

impl BuiltinUsenet {
    /// An adapter for the provider in `connection`.
    pub fn new(connection: Connection) -> BuiltinUsenet {
        BuiltinUsenet { connection }
    }
}

#[async_trait]
impl DownloadClient for BuiltinUsenet {
    fn kind(&self) -> ClientKind {
        ClientKind::BuiltinUsenet
    }

    async fn test(&self) -> Result<ClientStatus, Error> {
        let engine = engine(&Server::of(&self.connection)).await?;
        // A connection and a login prove the provider works.
        engine.client.warm().await;
        Ok(ClientStatus {
            version: "infinidysk".into(),
            output_dirs: vec![engine
                .folder()
                .join(safe(self.connection.category()))
                .display()
                .to_string()],
        })
    }

    async fn add(&self, grab: &Grab) -> Result<String, Error> {
        let GrabSource::File { bytes, .. } = &grab.source else {
            return Err(Error::Refused(
                "the Usenet engine needs the NZB file".into(),
            ));
        };
        let engine = engine(&Server::of(&self.connection)).await?;
        engine.add(
            bytes,
            &grab.name,
            self.connection.category(),
            self.connection.on_demand,
            self.connection.verify,
        )
    }

    async fn items(&self) -> Result<Vec<DownloadItem>, Error> {
        Ok(engine(&Server::of(&self.connection))
            .await?
            .items(self.connection.category()))
    }

    async fn remove(&self, id: &str, delete_data: bool) -> Result<(), Error> {
        engine(&Server::of(&self.connection))
            .await?
            .remove(id, delete_data)
            .await
    }
}
