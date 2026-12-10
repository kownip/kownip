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
use std::sync::{Arc, Mutex, RwLock};
use std::time::{Duration, Instant};

use async_trait::async_trait;
use base64::Engine as _;
use infinidysk_core::FileMeta;
use infinidysk_nntp::{
    Client, Credentials, Downloads, Endpoint, Pool, PoolConfig, Provider, TlsMode,
};
use infinidysk_queue::import::{self as planner, Imported, Progress, Rules, Step};
use tokio::io::AsyncWriteExt;

use super::{
    ClientKind, ClientStatus, Connection, DownloadClient, DownloadItem, Error, Grab, GrabSource,
    ItemStatus, Verify,
};
use moss_vodengine::storage::stream::Stream;

/// The output path prefix of an on-demand Usenet job.
pub const STREAM_PREFIX: &str = "kownip-stream:usenet:";

/// How many connections the engine opens to the provider.
pub const DEFAULT_CONNECTIONS: usize = 8;

/// Memory readers may hold for articles fetched ahead.
const BUDGET_BYTES: usize = 256 * 1024 * 1024;

/// How far a reader fetches ahead.
const READ_AHEAD: u64 = 32 * 1024 * 1024;

/// Memory for decoded articles shared by every reader of the engine. vod reads a file
/// through many readers that re-read the same clusters (one per rendition and
/// segment build); with the cache each article is fetched from the provider once,
/// and readers that want an article already in flight join that fetch.
const SEGMENT_CACHE_BYTES: u64 = 256 * 1024 * 1024;

/// How long a provider connection may idle before it closes, down to the
/// kept-open ones (`fast_start.idle_connections`), which get a keepalive instead.
pub const IDLE_TIMEOUT: Duration = Duration::from_secs(60);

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
    /// Fast start and download ahead.
    pub fast_start: super::fast_start::Settings,
}

/// The key of the provider at `host`, `port` for `username` (never holds
/// the password).
pub fn provider_key(host: &str, port: u16, username: &str) -> String {
    format!("{host}:{port}:{username}")
}

impl Server {
    /// A stable key for the provider (never holds the password).
    pub fn key(&self) -> String {
        provider_key(&self.host, self.port, &self.username)
    }

    /// Whether `other` is the same provider account with the same
    /// connections, kept-open ones included (other settings may differ).
    fn same_provider(&self, other: &Server) -> bool {
        self.host == other.host
            && self.port == other.port
            && self.tls == other.tls
            && self.username == other.username
            && self.password == other.password
            && self.connections == other.connections
            && self.fast_start.idle_connections == other.fast_start.idle_connections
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
            fast_start: connection.fast_start,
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
    /// How far the running check got, while the job is `Importing`. In
    /// memory only: a job that starts again after a restart gets a new one.
    progress: Option<Arc<Progress>>,
    /// The encoded size of the post (the NZB's article sizes), known once
    /// the check starts; shown as the size while the job is checked.
    nzb_bytes: Option<u64>,
    /// When the job completed or failed in this process; the poller logs
    /// how long it waited from here to its import.
    finished_at: Option<Instant>,
    /// How many times the check found the providers unavailable in a row.
    retry_attempt: u32,
    /// When the check runs again after the providers were unavailable
    /// (Unix ms, so a restart keeps the wait); `None` when no retry waits.
    retry_at: Option<i64>,
    /// A failed job that failed because the providers stayed unavailable
    /// through every retry, not for a fault of the post.
    retryable: bool,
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
    /// See [`Job::retry_attempt`].
    #[serde(default)]
    retry_attempt: u32,
    /// See [`Job::retry_at`].
    #[serde(default)]
    retry_at: Option<i64>,
    /// See [`Job::retryable`].
    #[serde(default)]
    retryable: bool,
}

/// How long the check waits before each new try when the providers are
/// unavailable (InfiniDysk's `Error::Retry`): 30 s, 1, 2, 5, 10, 20 min.
/// After the last wait the job fails as [`DownloadItem::retryable`].
pub const PROVIDER_RETRY_DELAYS: [Duration; 6] = [
    Duration::from_secs(30),
    Duration::from_secs(60),
    Duration::from_secs(120),
    Duration::from_secs(300),
    Duration::from_secs(600),
    Duration::from_secs(1200),
];

/// The step a job shows while it waits to try the providers again.
pub const WAITING_STEP: &str = "Waiting for the Usenet provider";

/// Now, in Unix ms (the clock of [`Job::retry_at`]).
fn unix_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| i64::try_from(d.as_millis()).unwrap_or(i64::MAX))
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
    /// The waits between tries when the providers are unavailable
    /// ([`PROVIDER_RETRY_DELAYS`]; tests shorten them).
    retry_delays: Mutex<Vec<Duration>>,
    /// Cancelled by [`stop`] and on drop: the job tasks end where they are
    /// (nothing is saved, so the jobs stay as they were on disk), and so
    /// does the warm loop.
    stopped: tokio_util::sync::CancellationToken,
    /// [`IDLE_TIMEOUT`]; tests shorten it.
    idle_timeout: Duration,
    /// Wakes the warm loop after [`apply`](Self::apply) replaced the pool.
    rewarm: Arc<tokio::sync::Notify>,
    /// The fast start store; `None` when its folder could not be opened.
    fast_start: Option<Arc<super::fast_start::Store>>,
    /// One download ahead fill at a time, whatever lane started it.
    fill_gate: super::fast_start::Gate,
    /// What this engine's readers and downloads tell the background work.
    signals: Arc<Signals>,
}

/// What the readers and downloads of one engine tell the background work
/// on Usenet (health checks, repairs, fast start), which gives way to them.
/// Each engine has its own, so the signals of one server's providers are
/// not mixed with another's.
#[derive(Default)]
struct Signals {
    /// Readers open for playback, plus downloads running.
    open: AtomicUsize,
    /// Notified when `open` drops to 0.
    idle: tokio::sync::Notify,
    /// Layout keys ([`moss_vodengine::storage::stream::layout_key`]) of files a
    /// reader zero-filled an article for, since the health check last took
    /// them.
    misses: Mutex<HashSet<String>>,
}

impl Signals {
    /// Notes that a read zero-filled an article of the file with layout key
    /// `key`. A key already noted is a no-op, so a burst of misses costs one
    /// set lookup each.
    fn note_miss(&self, key: &str) {
        let mut misses = self.misses.lock().expect("misses");
        if !misses.contains(key) {
            misses.insert(key.to_string());
        }
    }
}

/// Counts one open stream or running download of an engine while it lives.
pub struct Activity(Arc<Signals>);

impl Activity {
    fn start(signals: &Arc<Signals>) -> Activity {
        signals.open.fetch_add(1, Ordering::SeqCst);
        Activity(Arc::clone(signals))
    }
}

impl Drop for Activity {
    fn drop(&mut self) {
        if self.0.open.fetch_sub(1, Ordering::SeqCst) == 1 {
            self.0.idle.notify_waiters();
        }
    }
}

/// Whether a stream is open or a download runs on any of `engines`.
pub fn busy(engines: &[Arc<UsenetEngine>]) -> bool {
    engines.iter().any(|e| e.busy())
}

/// Returns once no stream is open and no download runs on any of the
/// engines `engines` returns. It asks again after each wake, so an engine
/// that started meanwhile counts too.
pub async fn wait_idle<F>(engines: impl Fn() -> F)
where
    F: std::future::Future<Output = Vec<Arc<UsenetEngine>>>,
{
    loop {
        let engines = engines().await;
        let mut idle: Vec<_> = engines
            .iter()
            .map(|e| Box::pin(e.signals.idle.notified()))
            .collect();
        // Registered before the check, so a drop to 0 in between wakes it.
        for wait in &mut idle {
            wait.as_mut().enable();
        }
        if !busy(&engines) {
            return;
        }
        futures_util::future::select_all(idle).await;
    }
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

impl Stream for Counted {
    fn set_end(mut self: Pin<&mut Self>, end: u64) {
        self.inner.as_mut().set_end(end);
    }
}

/// InfiniDysk's reader as a [`Stream`]: it stops its read-ahead at `end`.
/// (`Stream` is moss_vodengine's trait and the reader InfiniDysk's type, so
/// the impl needs a local type.)
struct ReadAhead(infinidysk_vfs::Reader);

impl tokio::io::AsyncRead for ReadAhead {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
        buf: &mut tokio::io::ReadBuf<'_>,
    ) -> std::task::Poll<std::io::Result<()>> {
        Pin::new(&mut self.0).poll_read(cx, buf)
    }
}

impl tokio::io::AsyncSeek for ReadAhead {
    fn start_seek(mut self: Pin<&mut Self>, position: std::io::SeekFrom) -> std::io::Result<()> {
        Pin::new(&mut self.0).start_seek(position)
    }

    fn poll_complete(
        mut self: Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<std::io::Result<u64>> {
        Pin::new(&mut self.0).poll_complete(cx)
    }
}

impl Stream for ReadAhead {
    fn set_end(self: Pin<&mut Self>, end: u64) {
        self.get_mut().0.set_end(end);
    }
}

static ENGINES: tokio::sync::Mutex<Option<HashMap<String, Arc<UsenetEngine>>>> =
    tokio::sync::Mutex::const_new(None);
static FOLDER: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();

/// Called when a job completes or fails (see [`on_settled`]).
type Settled = Arc<dyn Fn() + Send + Sync>;

static ON_SETTLED: RwLock<Option<Settled>> = RwLock::new(None);

/// Calls `f` each time a job completes or fails. The app wakes the download
/// poller with it, so a finished job is imported at once instead of on the
/// poller's next tick. A later call replaces the earlier `f`.
pub fn on_settled(f: impl Fn() + Send + Sync + 'static) {
    *ON_SETTLED.write().expect("settled hook") = Some(Arc::new(f));
}

fn settled() {
    let hook = ON_SETTLED.read().expect("settled hook").clone();
    if let Some(hook) = hook {
        hook();
    }
}

/// Watches a check's step every [`STEP_SAMPLE`] and keeps when each step
/// was first seen, for the log line at its end. InfiniDysk's progress only
/// says which step runs now, so the times are as close as the sampling.
struct StepClock {
    seen: Arc<Mutex<Vec<(Step, Instant)>>>,
    task: tokio::task::JoinHandle<()>,
}

/// How often [`StepClock`] looks at the step.
const STEP_SAMPLE: Duration = Duration::from_millis(100);

impl StepClock {
    fn start(progress: Arc<Progress>) -> StepClock {
        let seen: Arc<Mutex<Vec<(Step, Instant)>>> = Arc::new(Mutex::new(Vec::new()));
        let into = Arc::clone(&seen);
        let task = tokio::spawn(async move {
            loop {
                let step = progress.snapshot().step;
                {
                    let mut seen = into.lock().expect("steps");
                    if seen.last().map(|(s, _)| *s) != Some(step) {
                        seen.push((step, Instant::now()));
                    }
                }
                tokio::time::sleep(STEP_SAMPLE).await;
            }
        });
        StepClock { seen, task }
    }

    /// Stops the sampling and returns each step with its time in ms, as
    /// "Reading file headers 120ms, Checking articles 4031ms".
    fn finish(self, end: Instant) -> String {
        self.task.abort();
        let seen = self.seen.lock().expect("steps").clone();
        let mut parts = Vec::with_capacity(seen.len());
        for (i, (step, at)) in seen.iter().enumerate() {
            let until = seen.get(i + 1).map_or(end, |(_, next)| *next);
            parts.push(format!(
                "{} {}ms",
                step.label(),
                until.saturating_duration_since(*at).as_millis()
            ));
        }
        parts.join(", ")
    }
}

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

/// The engines that run now.
pub async fn all_running() -> Vec<Arc<UsenetEngine>> {
    ENGINES
        .lock()
        .await
        .as_ref()
        .map(|map| map.values().cloned().collect())
        .unwrap_or_default()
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

/// Where the engines write, once the app set it ([`configure`]).
pub fn folder() -> Option<&'static Path> {
    FOLDER.get().map(PathBuf::as_path)
}

/// Whether the app set the engines up ([`configure`]); without it no
/// Usenet file can be read.
pub fn configured() -> bool {
    FOLDER.get().is_some()
}

/// Stops the engine for the provider `key`, when it runs: it leaves the
/// engine list, its job tasks end where they are, and its connections
/// close once the reads in flight finish. Its saved jobs stay on disk; its
/// fast start store is deleted. The app calls it when no download client
/// uses the provider any more. True when an engine was running.
pub async fn stop(key: &str) -> bool {
    // Held until the store is gone, so no new engine opens it meanwhile.
    let mut engines = ENGINES.lock().await;
    let engine = engines.as_mut().and_then(|map| map.remove(key));
    let Some(engine) = engine else {
        if let Some(folder) = FOLDER.get() {
            let dir = super::fast_start::store_dir(folder, key);
            remove_store_dir(dir).await;
        }
        return false;
    };
    engine.halt();
    match engine.fast_start() {
        // The writer deletes it; it ends with the store.
        Some(store) => {
            let _ = store.remove().await;
        }
        None => remove_store_dir(super::fast_start::store_dir(&engine.folder, key)).await,
    }
    drop(engines);
    tracing::info!("usenet engine: stopped, no download client uses the provider any more");
    true
}

async fn remove_store_dir(dir: PathBuf) {
    let done = tokio::task::spawn_blocking(move || match std::fs::remove_dir_all(&dir) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e),
        _ => Ok(()),
    })
    .await;
    match done {
        Ok(Ok(())) => {}
        Ok(Err(e)) => {
            tracing::warn!(error = %e, "fast start: the store folder could not be deleted")
        }
        Err(e) => {
            tracing::warn!(error = %e, "fast start: deleting the store folder did not finish")
        }
    }
}

/// The fast start store of the provider `key` (`settings` are its client's):
/// what it holds, and whether its engine runs. Without a running engine the
/// store is read from disk, without opening it; the read counters are then
/// 0. `None` when the engines are not configured.
pub async fn fast_start_stats(
    key: &str,
    settings: super::fast_start::Settings,
) -> Option<(super::fast_start::Stats, bool)> {
    let engines = ENGINES.lock().await;
    if let Some(engine) = engines.as_ref().and_then(|map| map.get(key)) {
        let stats = engine.fast_start().map(|s| s.stats()).unwrap_or_default();
        return Some((stats, true));
    }
    let dir = super::fast_start::store_dir(FOLDER.get()?, key);
    // Under the lock: no engine opens the store during the read.
    let stats = tokio::task::spawn_blocking(move || super::fast_start::disk_stats(&dir, &settings))
        .await
        .unwrap_or_default();
    drop(engines);
    Some((stats, false))
}

/// Empties the fast start store of the provider `key`. A running engine's
/// store drops its entries at once (streams reading one read from the
/// provider instead); otherwise the folder's files are deleted.
pub async fn clear_fast_start(key: &str) -> Result<(), Error> {
    let engines = ENGINES.lock().await;
    if let Some(engine) = engines.as_ref().and_then(|map| map.get(key)) {
        if let Some(store) = engine.fast_start() {
            store.clear();
        }
        return Ok(());
    }
    let Some(folder) = FOLDER.get() else {
        return Ok(());
    };
    let dir = super::fast_start::store_dir(folder, key);
    let done = tokio::task::spawn_blocking(move || super::fast_start::clear_dir(&dir))
        .await
        .map_err(err)?;
    drop(engines);
    done.map_err(err)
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
    Ok(Client::new([provider(server, IDLE_TIMEOUT)?]))
}

/// The provider `server` describes: its endpoint and a connection pool
/// whose idle connections close after `idle_timeout`.
fn provider(server: &Server, idle_timeout: Duration) -> Result<Provider, Error> {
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
            idle_timeout,
            // Kept-open connections are part of `max_connections`, never
            // added on top.
            min_connections: (server.fast_start.idle_connections as usize).min(connections),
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

impl Drop for UsenetEngine {
    /// Ends the warm loop, so it does not keep the client and its
    /// connections alive.
    fn drop(&mut self) {
        self.stopped.cancel();
    }
}

impl UsenetEngine {
    /// Starts an engine for `server`, writing under `folder`.
    pub async fn start(server: &Server, folder: PathBuf) -> Result<Arc<UsenetEngine>, Error> {
        Self::start_with(server, folder, IDLE_TIMEOUT).await
    }

    /// [`start`](Self::start) with idle connections closing after
    /// `idle_timeout` (tests shorten it).
    pub(crate) async fn start_with(
        server: &Server,
        folder: PathBuf,
        idle_timeout: Duration,
    ) -> Result<Arc<UsenetEngine>, Error> {
        let client = Arc::new(Client::new([provider(server, idle_timeout)?]));
        client.set_repairs(repair_lookup());
        let cache = Arc::new(infinidysk_stream::Cache::new(true, SEGMENT_CACHE_BYTES));
        // A reader dropped mid-window leaves replies the connection drains anyway; keep
        // them, since seeks and the next segment build often come back to those bytes.
        let sink_cache = Arc::clone(&cache);
        client.set_sink(Box::new(move |id, workload, body, drained| {
            if drained && workload == infinidysk_nntp::Workload::Stream {
                sink_cache.insert(id, body.data.clone());
            }
        }));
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
        )
        .with_cache(Arc::clone(&cache));
        let dir = super::fast_start::store_dir(&folder, &server.key());
        let settings = server.fast_start;
        let fast_start = match tokio::task::spawn_blocking(move || {
            super::fast_start::Store::open(dir, settings)
        })
        .await
        {
            Ok(Ok(store)) => Some(store),
            Ok(Err(e)) => {
                tracing::warn!(error = %e, "fast start: the store could not be opened; streams read from the provider only");
                None
            }
            Err(e) => {
                tracing::warn!(error = %e, "fast start: opening the store did not finish; streams read from the provider only");
                None
            }
        };
        let engine = Arc::new(UsenetEngine {
            key: server.key(),
            client,
            vfs,
            folder,
            jobs: Mutex::new(BTreeMap::new()),
            applied: Mutex::new(server.clone()),
            retry_delays: Mutex::new(PROVIDER_RETRY_DELAYS.to_vec()),
            stopped: tokio_util::sync::CancellationToken::new(),
            idle_timeout,
            rewarm: Arc::new(tokio::sync::Notify::new()),
            fast_start,
            fill_gate: super::fast_start::Gate::default(),
            signals: Arc::default(),
        });
        engine.spawn_warm();
        engine.resume();
        Ok(engine)
    }

    /// Ends the job tasks and the warm loop, and drops the pool, so its
    /// connections close once the reads in flight finish.
    pub(crate) fn halt(&self) {
        self.stopped.cancel();
        self.client.replace([]);
    }

    /// Keeps the pool's kept-open connections open: tops it up at once,
    /// every half idle timeout, and after [`apply`](Self::apply) replaced
    /// it. Holds no engine reference, so dropping the engine (which
    /// cancels `stopped`) ends it; so does [`stop`]. With no kept-open
    /// connections `warm` opens nothing.
    fn spawn_warm(&self) {
        let client = Arc::clone(&self.client);
        let rewarm = Arc::clone(&self.rewarm);
        let period = self.idle_timeout / 2;
        let stopped = self.stopped.clone();
        tokio::spawn(async move {
            stopped
                .run_until_cancelled(async move {
                    let mut ticks = tokio::time::interval(period);
                    ticks.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
                    loop {
                        tokio::select! {
                            _ = ticks.tick() => {}
                            () = rewarm.notified() => {}
                        }
                        client.warm().await;
                    }
                })
                .await;
        });
    }

    /// Switches new requests to `server`'s settings when they changed. The
    /// key (host, port, user name) is the same; reads in flight finish on
    /// the old pool. The provider pool is replaced only when a provider
    /// setting changed; fast start settings apply at once.
    pub fn apply(&self, server: &Server) -> Result<(), Error> {
        let mut applied = self.applied.lock().expect("applied");
        if *applied == *server {
            return Ok(());
        }
        if !applied.same_provider(server) {
            self.client.replace([provider(server, self.idle_timeout)?]);
            self.rewarm.notify_one();
        }
        if let Some(store) = &self.fast_start {
            store.set_settings(server.fast_start);
        }
        *applied = server.clone();
        Ok(())
    }

    /// The fast start store, when it opened.
    pub fn fast_start(&self) -> Option<&Arc<super::fast_start::Store>> {
        self.fast_start.as_ref()
    }

    /// Download ahead: fills the fast start store with the head and tail of
    /// the file in `blob` (a stream blob), `connections` articles at a time.
    /// Not counted as streaming ([`busy`]): it is background work. One fill
    /// runs at a time ([`Gate`](super::fast_start::Gate)).
    pub async fn prefetch(
        &self,
        blob: &str,
        connections: usize,
        cancel: &tokio_util::sync::CancellationToken,
    ) -> Result<super::fast_start::Filled, Error> {
        let Some(store) = &self.fast_start else {
            return Ok(super::fast_start::Filled::Off);
        };
        self.fill_gate
            .fill(store, &self.vfs, blob, connections, cancel)
            .await
    }

    /// Sets the waits between tries when the providers are unavailable
    /// (tests; the default is [`PROVIDER_RETRY_DELAYS`]).
    pub fn set_retry_delays(&self, delays: Vec<Duration>) {
        *self.retry_delays.lock().expect("retry delays") = delays;
    }

    /// How long job `id` still waits before its next try (zero when no
    /// retry waits); `None` when the job is gone.
    fn retry_wait(&self, id: &str) -> Option<Duration> {
        let jobs = self.jobs.lock().expect("jobs");
        let job = jobs.get(id)?;
        let left = job.retry_at.map_or(0, |at| at - unix_ms()).max(0);
        Some(Duration::from_millis(left.unsigned_abs()))
    }

    /// Schedules the next try of job `id` after the providers were
    /// unavailable. False when every try is used up (or the job is gone).
    fn schedule_retry(&self, id: &str) -> bool {
        let delays = self.retry_delays.lock().expect("retry delays").clone();
        {
            let mut jobs = self.jobs.lock().expect("jobs");
            let Some(job) = jobs.get_mut(id) else {
                return false;
            };
            let Some(delay) = delays.get(job.retry_attempt as usize) else {
                return false;
            };
            job.retry_attempt += 1;
            job.retry_at =
                Some(unix_ms() + i64::try_from(delay.as_millis()).unwrap_or(i64::MAX / 2));
            job.progress = None;
        }
        self.save(id);
        true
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
                progress: None,
                nzb_bytes: None,
                finished_at: None,
                retry_attempt: 0,
                retry_at: None,
                retryable: false,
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
        let stopped = self.stopped.clone();
        tokio::spawn(async move {
            stopped.run_until_cancelled(engine.run(job_id)).await;
        });
    }

    /// The body of [`spawn_run`](Self::spawn_run).
    async fn run(self: Arc<Self>, job_id: String) {
        let engine = self;
        {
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
                let nzb_bytes: u64 = parsed
                    .files
                    .iter()
                    .flat_map(|f| f.segments.iter())
                    .map(|s| u64::from(s.bytes))
                    .sum();
                if let Some(j) = engine.jobs.lock().expect("jobs").get_mut(&job_id) {
                    j.nzb_bytes = (nzb_bytes > 0).then_some(nzb_bytes);
                }
                // Providers that are unavailable are not the post's fault:
                // the check waits and tries again (PROVIDER_RETRY_DELAYS),
                // also across a restart (the wait is saved on the job).
                let (result, steps, started, checked) = loop {
                    let Some(wait) = engine.retry_wait(&job_id) else {
                        return;
                    };
                    if !wait.is_zero() {
                        tokio::time::sleep(wait).await;
                    }
                    if !engine.jobs.lock().expect("jobs").contains_key(&job_id) {
                        return;
                    }
                    // The check's progress stays on the job while it runs, so
                    // the client items can show the step.
                    let progress = Arc::new(Progress::default());
                    if let Some(j) = engine.jobs.lock().expect("jobs").get_mut(&job_id) {
                        j.progress = Some(Arc::clone(&progress));
                        j.retry_at = None;
                    }
                    let started = Instant::now();
                    let clock = StepClock::start(Arc::clone(&progress));
                    let result = planner::import(
                        &engine.client,
                        &parsed,
                        &job.name,
                        &job.category,
                        &rules(job.verify),
                        None,
                        progress,
                        None,
                        None,
                        false,
                    )
                    .await;
                    let checked = Instant::now();
                    let steps = clock.finish(checked);
                    if let Err(planner::Error::Retry(e)) = &result {
                        let attempt = engine
                            .jobs
                            .lock()
                            .expect("jobs")
                            .get(&job_id)
                            .map_or(0, |j| j.retry_attempt);
                        if engine.schedule_retry(&job_id) {
                            tracing::info!(job = %job.name, attempt = attempt + 1, reason = %e,
                            "usenet engine: the providers are unavailable; the check waits");
                            continue;
                        }
                        tracing::info!(job = %job.name, steps = %steps, tries = attempt + 1,
                        outcome = "providers unavailable", reason = %e,
                        "usenet engine: check finished");
                        if let Some(j) = engine.jobs.lock().expect("jobs").get_mut(&job_id) {
                            j.retryable = true;
                            j.retry_at = None;
                        }
                        engine.set(
                            &job_id,
                            State::Failed(format!(
                                "the Usenet providers stayed unavailable after {} tries: {e}",
                                attempt + 1
                            )),
                        );
                        return;
                    }
                    break (result, steps, started, checked);
                };
                let check_ms = checked.duration_since(started).as_millis() as u64;
                let files = match result {
                    Ok(Imported::Files { outputs, .. }) => outputs
                        .into_iter()
                        .map(|o| (o.path.join("/"), o.meta))
                        .collect::<Vec<_>>(),
                    Ok(Imported::Nzb(_)) => {
                        tracing::info!(job = %job.name, steps = %steps, total_ms = check_ms,
                            outcome = "nested NZB", "usenet engine: check finished");
                        engine.set(
                            &job_id,
                            State::Failed("the post holds only another NZB".into()),
                        );
                        return;
                    }
                    Err(e) => {
                        tracing::info!(job = %job.name, steps = %steps, total_ms = check_ms,
                            outcome = "failed", reason = %e, "usenet engine: check finished");
                        engine.set(&job_id, State::Failed(e.to_string()));
                        return;
                    }
                };
                let total = files.iter().map(|(_, m)| m.size()).sum();
                let release = release_of(&engine.client, &parsed).await;
                let release_ms = checked.elapsed().as_millis() as u64;
                tracing::info!(
                    job = %job.name,
                    steps = %steps,
                    check_ms,
                    release_ms,
                    total_ms = check_ms + release_ms,
                    files = files.len(),
                    outcome = "ok",
                    "usenet engine: check finished"
                );
                if let Some(j) = engine.jobs.lock().expect("jobs").get_mut(&job_id) {
                    j.files = files.clone();
                    j.total = total;
                    j.release = Some(release);
                    j.retry_attempt = 0;
                    j.retry_at = None;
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
        }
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
                retry_attempt: j.retry_attempt,
                retry_at: j.retry_at,
                retryable: j.retryable,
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
                    progress: None,
                    nzb_bytes: None,
                    finished_at: None,
                    retry_attempt: saved.retry_attempt,
                    retry_at: saved.retry_at,
                    retryable: saved.retryable,
                },
            );
        }
        for id in unfinished {
            self.spawn_run(&id);
        }
    }

    fn set(&self, id: &str, state: State) {
        let (changed, settled_now) = {
            let mut jobs = self.jobs.lock().expect("jobs");
            let Some(job) = jobs.get_mut(id) else { return };
            let changed = std::mem::discriminant(&job.state) != std::mem::discriminant(&state);
            let settled_now = changed && matches!(state, State::Completed | State::Failed(_));
            if changed && !matches!(state, State::Importing) {
                job.progress = None;
            }
            if settled_now {
                job.finished_at = Some(Instant::now());
            }
            job.state = state;
            (changed, settled_now)
        };
        // Progress ticks are not saved; a new state is.
        if changed {
            self.save(id);
        }
        if settled_now {
            settled();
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
            let _activity = self.activity();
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
                let snapshot = match &j.state {
                    State::Importing => j.progress.as_ref().map(|p| p.snapshot()),
                    _ => None,
                };
                let (status, remaining, message) = match &j.state {
                    State::Importing => (ItemStatus::Checking, None, None),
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
                // While checked, the post's size stands in for the files'
                // (not known yet).
                let total_bytes = match &j.state {
                    State::Importing => j.nzb_bytes,
                    _ => (j.total > 0).then_some(j.total),
                };
                let checking = status == ItemStatus::Checking;
                // Waiting to try the providers again: the wait is the eta.
                let waiting = match (&j.state, j.retry_at) {
                    (State::Importing, Some(at)) => Some(Duration::from_millis(
                        (at - unix_ms()).max(0).unsigned_abs(),
                    )),
                    _ => None,
                };
                DownloadItem {
                    id: id.clone(),
                    title: j.name.clone(),
                    category: j.category.clone(),
                    status,
                    total_bytes,
                    remaining_bytes: remaining,
                    eta: waiting.or_else(|| snapshot.and_then(|s| s.eta)),
                    output_path,
                    message,
                    seeding: false,
                    step: checking.then(|| match waiting {
                        Some(_) => WAITING_STEP.to_string(),
                        None => snapshot
                            .map_or(Step::Starting.label(), |s| s.step.label())
                            .to_string(),
                    }),
                    step_percent: checking.then(|| {
                        snapshot
                            .filter(|_| waiting.is_none())
                            .map_or(0, |s| s.percent)
                    }),
                    finished_at: j.finished_at,
                    retryable: matches!(j.state, State::Failed(_)) && j.retryable,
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
    /// [`crate::acquisition::usenet_check`]).
    pub fn client(&self) -> &Arc<Client> {
        &self.client
    }

    /// Counts one more open stream or running download of this engine while
    /// the value lives.
    pub fn activity(&self) -> Activity {
        Activity::start(&self.signals)
    }

    /// Whether a stream of this engine is open or one of its downloads runs.
    pub fn busy(&self) -> bool {
        self.signals.open.load(Ordering::SeqCst) > 0
    }

    /// Takes the layout keys of the files a reader of this engine
    /// zero-filled an article for since the last call.
    pub fn take_misses(&self) -> Vec<String> {
        std::mem::take(&mut *self.signals.misses.lock().expect("misses"))
            .into_iter()
            .collect()
    }

    /// A seekable playback reader over the file `name` whose layout is
    /// `blob` (from [`UsenetEngine::files`]): stream priority, [`READ_AHEAD`]
    /// in flight within the shared budget, prewarm and hedging. `name`
    /// picks the filler for a missing article (TS null packets for `.ts`).
    ///
    /// The reader counts as activity ([`busy`](Self::busy)) while open; with fast start
    /// on, from its first read the store cannot serve. Fast start serves
    /// the file's stored head and tail from disk and stores what the
    /// provider returns there ([`super::fast_start`]). A zero-filled article
    /// notes the file for the health check ([`take_misses`](Self::take_misses)) and drops it from
    /// the store, for plain, archive and encrypted layouts alike.
    pub fn open_blob(&self, blob: &str, name: &str) -> Result<Pin<Box<dyn Stream>>, Error> {
        let raw = base64::engine::general_purpose::STANDARD
            .decode(blob)
            .map_err(err)?;
        let meta = infinidysk_core::blob::decode_meta(&raw).map_err(err)?;
        let key = moss_vodengine::storage::stream::layout_key(blob);
        let store = self.fast_start.as_ref().filter(|s| s.enabled()).cloned();
        let report_key = key.clone();
        let report_store = store.clone();
        let signals = Arc::clone(&self.signals);
        // A zero-filled article must not stay in the store.
        let report: infinidysk_stream::Report = Arc::new(move |_, _| {
            signals.note_miss(&report_key);
            if let Some(store) = &report_store {
                store.poison(&report_key);
            }
        });
        let reader = self
            .vfs
            .open_meta_stream(&meta, name)
            .map_err(err)?
            .with_report(report);
        let reader = ReadAhead(reader);
        let Some(store) = store else {
            return Ok(Box::pin(Counted {
                inner: Box::pin(reader),
                _activity: self.activity(),
            }));
        };
        Ok(Box::pin(super::fast_start::FastStart::new(
            store,
            key,
            meta.size(),
            Box::pin(reader),
            {
                let signals = Arc::clone(&self.signals);
                Box::new(move || Box::new(Activity::start(&signals)))
            },
        )))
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
        // On demand writes nothing to disk, so there is no folder to
        // report. Otherwise the engine owns the folder and creates it, so
        // the check shows a real disk or permission problem, not a folder
        // no download has written to yet.
        let output_dirs = if self.connection.on_demand {
            Vec::new()
        } else {
            let folder = engine.folder().join(safe(self.connection.category()));
            let _ = tokio::fs::create_dir_all(&folder).await;
            vec![folder.display().to_string()]
        };
        Ok(ClientStatus {
            version: "infinidysk".into(),
            output_dirs,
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
