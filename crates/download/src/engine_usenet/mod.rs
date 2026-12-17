//! The built-in Usenet engine, backed by `moss-usenet`.
//!
//! Each `usenet` download client is a downloader of its own: a
//! [`UsenetRuntime`] in the [`UsenetRuntimes`] registry, with its own NNTP
//! client over its enabled accounts, pause, speed limit and jobs. An NZB is planned with `moss_usenet::plan`:
//! it reads the first articles, names obfuscated files from the PAR2 index,
//! maps stored RAR and 7z members to byte ranges, verifies container headers,
//! and checks that the articles exist. Then, per mode:
//! - **download**: every file is read through a strict `SourceReader` and
//!   written to `<folder>/<category>/<job>/`; the poller imports it;
//! - **on-demand**: nothing more is fetched; each file's `Source` JSON is
//!   kept, the importer writes stream markers, and articles are fetched
//!   on demand through [`UsenetRuntime`].
//!
//! Compressed or password-protected archives, and posts with articles gone
//! from every provider, fail at import with the planner's reason; the poller
//! blocklists them.
//!
//! The `verify` setting picks how many articles the import checks: `header`
//! (the default: first articles and the head and tail probes, then the health
//! check sweeps the rest) or `full` (every segment of every playable file
//! before the file is imported).
//! The import also keeps the PAR2 set and the posted date
//! ([`UsenetRelease`]); the poller stores them for later checks and repair.
//!
//! Jobs are saved under `<folder>/.jobs/<client id>/` (state, `Source` JSON layouts, the NZB):
//! after a restart an unfinished job starts again where it can (a known
//! layout skips the import). On-demand files survive anyway: their markers
//! hold the `Source` JSON.

mod client;
mod control;
#[cfg(test)]
mod control_tests;
pub mod layouts;
#[cfg(test)]
mod layouts_tests;
mod observe;
#[cfg(test)]
mod observe_tests;
mod open_streams;
mod rate;
#[cfg(test)]
mod rate_tests;
mod runtime;
mod snapshot;

use std::collections::{BTreeMap, HashSet};
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, RwLock};
use std::time::{Duration, Instant};

use async_trait::async_trait;
use base64::Engine as _;
use futures_util::future::{BoxFuture, Shared};
use futures_util::FutureExt as _;
use tokio::io::AsyncWriteExt;

use moss_usenet::nntp::Client;
use moss_usenet::nzb;
use moss_usenet::plan::{is_checkable, plan, PlanError, Progress, Rules, Source, Step};
use moss_usenet::reader::{Budget, Cache, Fault, ReaderOpts, Report};
use moss_vodengine::storage::stream::Stream;

pub use client::{
    client_for_servers, ArticleBody, ArticleError, DataFile, DownloaderConfig, Par2Segment,
    Par2Volume, Server, UsenetClient, UsenetRelease, Workload, DEFAULT_CONNECTIONS, IDLE_TIMEOUT,
};
pub use control::Pause;
pub use layouts::{LayoutHeader, LayoutStore, StoredLayout};
pub use observe::{Level, Warning};
pub use open_streams::StreamSnapshot;
pub use runtime::{move_legacy_jobs, Activity, Patch, UsenetRuntime, UsenetRuntimes, PATCH_LIST};
pub use snapshot::{
    ArticleCounts, CacheSnapshot, JobSnapshot, JobState, ServerConnections, ServerSnapshot,
    ServerState, UsenetSnapshot,
};

use client::release_from_plan;
use rate::RateMeter;
use runtime::{open_source_reader, Flow, Settled, Signals};

use super::{
    ClientKind, ClientStatus, Connection, DownloadClient, DownloadItem, Error, Grab, GrabSource,
    ItemStatus, Verify,
};

/// The output path prefix of an on-demand Usenet job.
pub const STREAM_PREFIX: &str = "kownip-stream:usenet:";

/// How long the check waits before each new try when the providers are
/// unavailable: 30 s, 1, 2, 5, 10, 20 min. After the last wait the job fails
/// as [`DownloadItem::retryable`].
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

/// The import rules for `verify`: `full` checks every segment; `header`
/// checks none beyond the head and tail probes every plan makes.
fn rules(verify: Verify) -> Rules {
    Rules {
        check_percent: match verify {
            Verify::Full => 100,
            Verify::Header => 0,
        },
        ..Rules::default()
    }
}

/// The distinct segment ids of the checkable files in an NZB (video, audio,
/// books, archives and their volumes; not PAR2, NFO or other sidecars), in
/// NZB order.
pub fn nzb_segments(nzb_bytes: &[u8]) -> Result<Vec<String>, String> {
    let xml = nzb::decompress(nzb_bytes).map_err(|e| e.to_string())?;
    let parsed = nzb::parse(&xml).map_err(|e| e.to_string())?;
    let mut seen = HashSet::new();
    Ok(parsed
        .files
        .iter()
        .filter(|f| is_checkable(f.name()))
        .flat_map(|f| f.segments.iter().map(|s| s.id.clone()))
        .filter(|id| seen.insert(id.clone()))
        .collect())
}

/// Now, in Unix ms (the clock of [`Job::retry_at`]).
fn unix_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| i64::try_from(d.as_millis()).unwrap_or(i64::MAX))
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
#[derive(Clone)]
struct Job {
    name: String,
    category: String,
    on_demand: bool,
    verify: Verify,
    state: State,
    /// The PAR2 set and posted date, once the import ran.
    release: Option<UsenetRelease>,
    /// Each file: its path in the job and its planned [`Source`].
    files: Vec<(String, Source)>,
    total: u64,
    dir: PathBuf,
    /// The NZB, kept so an unfinished job can start again after a restart.
    nzb: Vec<u8>,
    /// How far the running check got, while the job is `Importing`. In
    /// memory only: a job that starts again after a restart gets a new one.
    progress: Option<Arc<Progress>>,
    /// The bytes written over the last seconds, while the job is
    /// `Downloading`: the time left comes from it. In memory only, like
    /// `progress`; cleared each time the job starts to download.
    rate: RateMeter,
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
    /// When the job was added (Unix ms).
    added_ms: i64,
    /// When the job completed or failed (Unix ms).
    finished_ms: Option<i64>,
    /// The job waits for a pause to end: its check does not start, or its
    /// download takes no new article.
    held: bool,
    /// Articles the download has read, over every file so far. In memory only.
    articles: u64,
    /// Articles the download found no provider has. In memory only.
    missing: Arc<AtomicU64>,
    /// Cancels this job's background `run()` task on removal or engine halt.
    cancel: tokio_util::sync::CancellationToken,
    /// Resolves once the spawned `run()` task (if any) has exited.
    task: Option<Shared<BoxFuture<'static, ()>>>,
}

/// A job as saved in `<folder>/.jobs/<client id>/<id>.json`.
#[derive(serde::Serialize, serde::Deserialize)]
struct Saved {
    name: String,
    category: String,
    on_demand: bool,
    #[serde(default)]
    verify: Verify,
    #[serde(default)]
    release: Option<UsenetRelease>,
    /// `importing`, `downloading`, `completed` or `failed`.
    state: String,
    message: Option<String>,
    /// Each file: its path and its `Source` JSON.
    files: Vec<(String, String)>,
    total: u64,
    dir: PathBuf,
    /// The NZB, base64.
    nzb: String,
    #[serde(default)]
    retry_attempt: u32,
    #[serde(default)]
    retry_at: Option<i64>,
    #[serde(default)]
    retryable: bool,
    /// Unix ms. A job saved before they were kept has them from its file's time.
    #[serde(default)]
    added_ms: Option<i64>,
    #[serde(default)]
    finished_ms: Option<i64>,
}

/// The work in flight on an engine that can write its saved jobs: adds, removes
/// and job tasks. Closing it refuses new work; [`InFlight::close_and_wait`]
/// returns once what was in flight has ended.
#[derive(Default)]
struct InFlight {
    /// Closed, and how many are in flight.
    state: Mutex<(bool, usize)>,
    idle: tokio::sync::Notify,
}

impl InFlight {
    /// Counts a new piece of work; `None` once closed.
    fn enter(self: &Arc<Self>) -> Option<Working> {
        let mut state = self.state.lock().expect("in flight");
        if state.0 {
            return None;
        }
        state.1 += 1;
        Some(Working(Arc::clone(self)))
    }

    /// Refuses new work and waits until none is in flight.
    async fn close_and_wait(&self) {
        loop {
            let idle = self.idle.notified();
            tokio::pin!(idle);
            idle.as_mut().enable();
            {
                let mut state = self.state.lock().expect("in flight");
                state.0 = true;
                if state.1 == 0 {
                    return;
                }
            }
            idle.await;
        }
    }
}

/// One piece of work counted in an [`InFlight`], until dropped.
struct Working(Arc<InFlight>);

impl Working {
    /// Work this one starts (a job task an add spawns): counted even once
    /// closed, as the close is still waiting for this one.
    fn also(&self) -> Working {
        self.0.state.lock().expect("in flight").1 += 1;
        Working(Arc::clone(&self.0))
    }
}

impl Drop for Working {
    fn drop(&mut self) {
        let idle = {
            let mut state = self.0.state.lock().expect("in flight");
            state.1 -= 1;
            state.1 == 0
        };
        if idle {
            self.0.idle.notify_waiters();
        }
    }
}

/// The jobs of one downloader, on its [`UsenetRuntime`]'s NNTP client, with the
/// segment cache and reader budget every downloader shares.
pub struct UsenetEngine {
    /// The download client's id.
    id: String,
    client: Arc<Client>,
    cache: Arc<Cache>,
    budget: Budget,
    folder: PathBuf,
    jobs: Mutex<BTreeMap<String, Job>>,
    /// Serializes `<id>.json` writes and deletes (`disk_lock` -> `jobs`, never
    /// reverse). Holds `true` once [`UsenetEngine::retire`] deleted the saved
    /// jobs (the downloader was deleted): the engine then saves and adds nothing.
    disk_lock: Mutex<bool>,
    retry_delays: Mutex<Vec<Duration>>,
    stopped: tokio_util::sync::CancellationToken,
    /// Adds, removes and job tasks in flight; closed when the engine halts.
    in_flight: Arc<InFlight>,
    /// Tests: the next add waits here once its NZB is read ([`Self::hold_next_add`]).
    #[cfg(test)]
    add_hold: Mutex<Option<(std::sync::mpsc::Sender<()>, std::sync::mpsc::Receiver<()>)>>,
    fast_start: Option<Arc<super::fast_start::Store>>,
    signals: Arc<Signals>,
    flow: Arc<Flow>,
    on_settled: Arc<RwLock<Option<Settled>>>,
}

/// What an add or a remove on a halted engine answers.
fn stopping() -> Error {
    Error::Refused("the downloader is stopping".into())
}

pub(super) async fn remove_store_dir(dir: PathBuf) {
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

pub(super) fn err(e: impl std::fmt::Display) -> Error {
    Error::Refused(format!("usenet engine: {e}"))
}

/// A file name safe as one path part.
pub fn safe(part: &str) -> String {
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

/// Watches a check's step every [`STEP_SAMPLE`] and keeps when each step
/// was first seen, for the log line at its end.
struct StepClock {
    seen: Arc<Mutex<Vec<(Step, Instant)>>>,
    task: tokio::task::JoinHandle<()>,
}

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

impl Drop for StepClock {
    fn drop(&mut self) {
        self.task.abort();
    }
}

impl Drop for UsenetEngine {
    fn drop(&mut self) {
        self.stopped.cancel();
    }
}

impl UsenetEngine {
    #[allow(clippy::too_many_arguments)]
    async fn start_on(
        id: &str,
        fast_start: Option<super::fast_start::Settings>,
        folder: PathBuf,
        client: Arc<Client>,
        cache: Arc<Cache>,
        budget: Budget,
        signals: Arc<Signals>,
        flow: Arc<Flow>,
        on_settled: Arc<RwLock<Option<Settled>>>,
    ) -> Result<Arc<UsenetEngine>, Error> {
        let fast_start = match fast_start {
            None => None,
            Some(settings) => {
                let dir = super::fast_start::store_dir(&folder, id);
                match tokio::task::spawn_blocking(move || {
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
                }
            }
        };
        let engine = Arc::new(UsenetEngine {
            id: id.to_string(),
            client,
            cache,
            budget,
            folder,
            jobs: Mutex::new(BTreeMap::new()),
            disk_lock: Mutex::new(false),
            retry_delays: Mutex::new(PROVIDER_RETRY_DELAYS.to_vec()),
            stopped: tokio_util::sync::CancellationToken::new(),
            in_flight: Arc::default(),
            #[cfg(test)]
            add_hold: Mutex::new(None),
            fast_start,
            signals,
            flow,
            on_settled,
        });
        engine.resume();
        Ok(engine)
    }

    pub(super) fn halt(&self) {
        self.stopped.cancel();
    }

    /// Halts the engine and waits until every add, remove and job task in flight
    /// has ended; from then on it takes no new add or remove, so nothing writes
    /// the engine's saved jobs any more (see [`UsenetRuntimes::stop`]).
    pub(super) async fn halt_and_wait(&self) {
        self.stopped.cancel();
        self.in_flight.close_and_wait().await;
    }

    /// Tests: holds the next [`Self::add`] once it has read its NZB, before it
    /// saves the job. Answers when it got there, and the sender that lets it go on.
    #[cfg(test)]
    pub(super) fn hold_next_add(
        &self,
    ) -> (std::sync::mpsc::Receiver<()>, std::sync::mpsc::Sender<()>) {
        let (arrived, got_there) = std::sync::mpsc::channel();
        let (go_on, release) = std::sync::mpsc::channel();
        *self.add_hold.lock().expect("add hold") = Some((arrived, release));
        (got_there, go_on)
    }

    /// Tests: whether a halt is waiting for work in flight.
    #[cfg(test)]
    pub(super) fn halt_waits(&self) -> bool {
        let state = self.in_flight.state.lock().expect("in flight");
        state.0 && state.1 > 0
    }

    /// Gives the fast start store new settings.
    pub(super) fn set_fast_start(&self, settings: Option<super::fast_start::Settings>) {
        if let (Some(store), Some(settings)) = (&self.fast_start, settings) {
            store.set_settings(settings);
        }
    }

    /// The download client's id.
    pub fn id(&self) -> &str {
        &self.id
    }

    /// The fast start store, when it opened.
    pub fn fast_start(&self) -> Option<&Arc<super::fast_start::Store>> {
        self.fast_start.as_ref()
    }

    /// Sets the waits between tries when the providers are unavailable (tests).
    pub fn set_retry_delays(&self, delays: Vec<Duration>) {
        *self.retry_delays.lock().expect("retry delays") = delays;
    }

    fn retry_wait(&self, id: &str) -> Option<Duration> {
        let jobs = self.jobs.lock().expect("jobs");
        let job = jobs.get(id)?;
        let left = job.retry_at.map_or(0, |at| at - unix_ms()).max(0);
        Some(Duration::from_millis(left.unsigned_abs()))
    }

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

    /// Takes an NZB and returns the job id. The import and, in download
    /// mode, the download run in the background.
    pub fn add(
        self: &Arc<Self>,
        nzb_bytes: &[u8],
        name: &str,
        category: &str,
        on_demand: bool,
        verify: Verify,
    ) -> Result<String, Error> {
        let work = self.in_flight.enter().ok_or_else(stopping)?;
        let xml = nzb::decompress(nzb_bytes).map_err(err)?;
        nzb::parse(&xml).map_err(err)?;
        #[cfg(test)]
        if let Some((arrived, release)) = self.add_hold.lock().expect("add hold").take() {
            let _ = arrived.send(());
            let _ = release.recv();
        }
        let id = moss_platform::random::uuid_v4();
        let dir = self.folder.join(safe(category)).join(safe(name));
        // The insert and the first save are one step under `disk_lock`, so a
        // rekey moves the job with its saved file, or the add is refused.
        let disk = self.disk_lock.lock().expect("disk lock");
        if *disk {
            return Err(Error::Refused("the downloader was deleted".into()));
        }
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
                nzb: nzb_bytes.to_vec(),
                progress: None,
                rate: RateMeter::default(),
                nzb_bytes: None,
                finished_at: None,
                retry_attempt: 0,
                retry_at: None,
                retryable: false,
                added_ms: unix_ms(),
                finished_ms: None,
                held: false,
                articles: 0,
                missing: Arc::default(),
                cancel: self.stopped.child_token(),
                task: None,
            },
        );
        self.write(&id);
        drop(disk);
        self.spawn_run(&id, work.also());
        Ok(id)
    }

    /// Runs job `id` in a task of its own, counted in flight by `work`.
    fn spawn_run(self: &Arc<Self>, id: &str, work: Working) {
        let mut jobs = self.jobs.lock().expect("jobs");
        let Some(job) = jobs.get_mut(id) else {
            return;
        };
        let cancel = job.cancel.clone();
        let engine = Arc::clone(self);
        let job_id = id.to_string();
        let handle = tokio::spawn(async move {
            engine.run(job_id, cancel).await;
            drop(work);
        });
        job.task = Some(
            async move {
                let _ = handle.await;
            }
            .boxed()
            .shared(),
        );
    }

    async fn run(self: Arc<Self>, job_id: String, cancel: tokio_util::sync::CancellationToken) {
        let engine = self;
        let Some(job) = engine.jobs.lock().expect("jobs").get(&job_id).cloned() else {
            return;
        };
        let files = if job.files.is_empty() {
            let parsed = match nzb::decompress(&job.nzb)
                .map_err(err)
                .and_then(|xml| nzb::parse(&xml).map_err(err))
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
            let (result, steps, started, checked) = loop {
                let Some(wait) = engine.retry_wait(&job_id) else {
                    return;
                };
                if !wait.is_zero()
                    && cancel
                        .run_until_cancelled(tokio::time::sleep(wait))
                        .await
                        .is_none()
                {
                    return;
                }
                if cancel.is_cancelled() || !engine.jobs.lock().expect("jobs").contains_key(&job_id)
                {
                    return;
                }
                if !engine.clear_to_go(&job_id, &cancel).await {
                    return;
                }
                let progress = Arc::new(Progress::new());
                if let Some(j) = engine.jobs.lock().expect("jobs").get_mut(&job_id) {
                    j.progress = Some(Arc::clone(&progress));
                    j.retry_at = None;
                }
                let started = Instant::now();
                let clock = StepClock::start(Arc::clone(&progress));
                let Some(result) = cancel
                    .run_until_cancelled(plan(
                        &engine.client,
                        &parsed,
                        &job.name,
                        &rules(job.verify),
                        &progress,
                    ))
                    .await
                else {
                    return;
                };
                let checked = Instant::now();
                let steps = clock.finish(checked);
                if let Err(PlanError::Unavailable(e)) = &result {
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
            let import_plan = match result {
                Ok(p) => p,
                Err(e) => {
                    tracing::info!(job = %job.name, steps = %steps, total_ms = check_ms,
                        outcome = "failed", reason = %e, "usenet engine: check finished");
                    // The job's message is the reason alone: the queue, the history and
                    // the blocklist show it. The log above names the file.
                    let message = match e {
                        PlanError::Refused(refusal) => refusal.reason,
                        PlanError::Unavailable(e) => e,
                    };
                    engine.set(&job_id, State::Failed(message));
                    return;
                }
            };
            let files: Vec<(String, Source)> = import_plan
                .files
                .into_iter()
                .map(|f| (f.path, f.source))
                .collect();
            let total = files.iter().map(|(_, s)| s.len()).sum();
            let release = release_from_plan(import_plan.release);
            tracing::info!(
                job = %job.name,
                steps = %steps,
                check_ms,
                total_ms = check_ms,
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
        if cancel.is_cancelled() {
            return;
        }
        if job.on_demand {
            engine.set(&job_id, State::Completed);
            return;
        }
        engine.set(&job_id, State::Downloading { done: 0 });
        match engine.download(&job_id, &files, &cancel).await {
            Ok(()) => engine.set(&job_id, State::Completed),
            Err(_) if cancel.is_cancelled() => {}
            Err(e) => engine.set(&job_id, State::Failed(e.to_string())),
        }
    }

    fn jobs_dir(&self) -> PathBuf {
        self.folder.join(".jobs").join(safe(&self.id))
    }

    fn save(&self, id: &str) {
        let disk = self.disk_lock.lock().expect("disk lock");
        if *disk {
            return;
        }
        self.write(id);
        drop(disk);
    }

    /// Writes `<id>.json`. The caller holds `disk_lock`.
    fn write(&self, id: &str) {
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
                .filter_map(|(path, source)| {
                    let json = source.to_json().ok()?;
                    Some((path.clone(), json))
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
                added_ms: Some(j.added_ms),
                finished_ms: j.finished_ms,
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

    /// Retires the engine of a deleted downloader: from now on it saves and
    /// adds nothing, and its saved jobs are deleted. Call after
    /// [`UsenetEngine::halt_and_wait`].
    pub(super) fn retire(&self) {
        let mut retired = self.disk_lock.lock().expect("disk lock");
        *retired = true;
        if let Err(e) = std::fs::remove_dir_all(self.jobs_dir()) {
            if e.kind() != std::io::ErrorKind::NotFound {
                tracing::warn!(error = %e, "usenet engine: the saved jobs of a deleted downloader could not be deleted");
            }
        }
    }

    /// Loads the saved jobs and starts the unfinished ones.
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
            if self.jobs.lock().expect("jobs").contains_key(&id) {
                continue;
            }
            let Ok(saved) = std::fs::read(&path)
                .map_err(|e| e.to_string())
                .and_then(|b| serde_json::from_slice::<Saved>(&b).map_err(|e| e.to_string()))
            else {
                continue;
            };
            let b64 = base64::engine::general_purpose::STANDARD;
            let files: Vec<(String, Source)> = saved
                .files
                .iter()
                .filter_map(|(p, json)| Some((p.clone(), Source::from_json(json).ok()?)))
                .collect();
            let saved_at = entry
                .metadata()
                .and_then(|m| m.modified())
                .ok()
                .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                .map_or(0, |d| i64::try_from(d.as_millis()).unwrap_or(i64::MAX));
            let state = match saved.state.as_str() {
                "completed" => State::Completed,
                "failed" => State::Failed(saved.message.clone().unwrap_or_default()),
                "downloading" => State::Downloading { done: 0 },
                _ => State::Importing,
            };
            let settled = matches!(state, State::Completed | State::Failed(_));
            if !settled {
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
                    rate: RateMeter::default(),
                    nzb_bytes: None,
                    finished_at: None,
                    retry_attempt: saved.retry_attempt,
                    retry_at: saved.retry_at,
                    retryable: saved.retryable,
                    added_ms: saved.added_ms.unwrap_or(saved_at),
                    finished_ms: saved.finished_ms.or(settled.then_some(saved_at)),
                    held: false,
                    articles: 0,
                    missing: Arc::default(),
                    cancel: self.stopped.child_token(),
                    task: None,
                },
            );
        }
        for id in unfinished {
            let Some(work) = self.in_flight.enter() else {
                return;
            };
            self.spawn_run(&id, work);
        }
    }

    fn set(&self, id: &str, state: State) {
        self.set_at(id, state, Instant::now());
    }

    /// [`set`](Self::set) at `now`.
    fn set_at(&self, id: &str, state: State, now: Instant) {
        let (changed, settled_now, failure) = {
            let mut jobs = self.jobs.lock().expect("jobs");
            let Some(job) = jobs.get_mut(id) else { return };
            let changed = std::mem::discriminant(&job.state) != std::mem::discriminant(&state);
            let settled_now = changed && matches!(state, State::Completed | State::Failed(_));
            if changed && !matches!(state, State::Importing) {
                job.progress = None;
            }
            // The download (re)starts: also a resumed job, which is already
            // `Downloading` when it starts again. Its progress goes through
            // `advance`.
            if changed || matches!(state, State::Downloading { .. }) {
                job.rate.reset();
                if let State::Downloading { done } = state {
                    job.rate.record(now, done);
                }
            }
            if settled_now {
                job.finished_at = Some(now);
                job.finished_ms = Some(unix_ms());
            }
            let failure = match (&state, settled_now) {
                (State::Failed(message), true) => Some(format!("{}: {message}", job.name)),
                _ => None,
            };
            job.state = state;
            (changed, settled_now, failure)
        };
        if let Some(text) = failure {
            self.flow
                .collector
                .warn(observe::Level::Error, None, Some(id), &text);
        }
        if changed {
            self.save(id);
        }
        if settled_now {
            if let Some(hook) = self.on_settled.read().expect("settled hook").clone() {
                hook();
            }
        }
    }

    /// Records that a downloading job has written `done` bytes by `at`: its
    /// state and its rate change under one lock. A job that is no longer
    /// `Downloading` (removed, or failed by another path) is left as it is.
    fn advance(&self, id: &str, done: u64, articles: u64, at: Instant) {
        let mut jobs = self.jobs.lock().expect("jobs");
        let Some(job) = jobs.get_mut(id) else { return };
        if let State::Downloading { done: now_done } = &mut job.state {
            self.flow.throughput.add(done.saturating_sub(*now_done), at);
            *now_done = done;
            job.articles = articles;
            job.rate.record(at, done);
        }
    }

    /// Marks the job as waiting for a pause, or not.
    fn set_held(&self, id: &str, held: bool) {
        if let Some(job) = self.jobs.lock().expect("jobs").get_mut(id) {
            job.held = held;
        }
    }

    /// Returns `true` once downloads may go on: at once when they are not paused,
    /// else when the pause ends. `false` when `cancel` fired first. The job reports
    /// itself waiting meanwhile.
    async fn clear_to_go(&self, id: &str, cancel: &tokio_util::sync::CancellationToken) -> bool {
        if !self.flow.gate.is_paused() {
            return true;
        }
        self.set_held(id, true);
        let open = cancel
            .run_until_cancelled(self.flow.gate.wait_open())
            .await
            .is_some();
        self.set_held(id, false);
        open
    }

    async fn download(
        &self,
        id: &str,
        files: &[(String, Source)],
        cancel: &tokio_util::sync::CancellationToken,
    ) -> Result<(), Error> {
        struct PartialGuard {
            path: Option<PathBuf>,
        }

        impl PartialGuard {
            fn disarm(&mut self) {
                self.path = None;
            }
        }

        impl Drop for PartialGuard {
            fn drop(&mut self) {
                if let Some(path) = self.path.take() {
                    let _ = std::fs::remove_file(path);
                }
            }
        }

        let (dir, missing) = self
            .jobs
            .lock()
            .expect("jobs")
            .get(id)
            .map(|j| (j.dir.clone(), Arc::clone(&j.missing)))
            .ok_or_else(|| err("the job is gone"))?;
        let report: Report = Arc::new(move |_, fault| {
            if fault == Fault::Missing {
                missing.fetch_add(1, Ordering::Relaxed);
            }
        });
        let mut done = 0u64;
        let mut articles = 0u64;
        for (path, source) in files {
            if cancel.is_cancelled() {
                return Err(err("cancelled"));
            }
            let mut target = dir.clone();
            for part in path.split('/') {
                target.push(safe(part));
            }
            if let Some(parent) = target.parent() {
                tokio::fs::create_dir_all(parent).await.map_err(err)?;
            }
            if cancel.is_cancelled() {
                return Err(err("cancelled"));
            }
            let mut activity = Some(Activity::download(&self.signals));
            let mut reader = source
                .open(
                    Arc::clone(&self.client),
                    ReaderOpts::download(),
                    self.budget.clone(),
                )
                .map_err(err)?
                .with_report(Arc::clone(&report));
            let tmp = target.with_extension("kownip-partial");
            let mut partial = PartialGuard {
                path: Some(tmp.clone()),
            };
            let mut out = tokio::fs::File::create(&tmp).await.map_err(err)?;
            let mut buf = vec![0u8; 1024 * 1024];
            loop {
                // Between two reads the download holds no request slot and no
                // connection: a pause or the speed limit waits here. A paused
                // download also lets go of its read-ahead and of its activity, so
                // playback and the background checks have the room.
                if self.flow.gate.is_paused() {
                    reader.release_ahead();
                    drop(activity.take());
                    if !self.clear_to_go(id, cancel).await {
                        drop(out);
                        return Err(err("cancelled"));
                    }
                    activity = Some(Activity::download(&self.signals));
                }
                let Some(read) = cancel
                    .run_until_cancelled(tokio::io::AsyncReadExt::read(&mut reader, &mut buf))
                    .await
                else {
                    drop(out);
                    return Err(err("cancelled"));
                };
                let n = read.map_err(err)?;
                if n == 0 {
                    break;
                }
                if cancel.is_cancelled() {
                    drop(out);
                    return Err(err("cancelled"));
                }
                if cancel
                    .run_until_cancelled(self.flow.limiter.charge(n as u64))
                    .await
                    .is_none()
                {
                    drop(out);
                    return Err(err("cancelled"));
                }
                out.write_all(&buf[..n]).await.map_err(err)?;
                done += n as u64;
                self.advance(id, done, articles + reader.segments_read(), Instant::now());
            }
            articles += reader.segments_read();
            drop(activity);
            if cancel.is_cancelled() {
                drop(out);
                return Err(err("cancelled"));
            }
            out.flush().await.map_err(err)?;
            drop(out);
            if cancel.is_cancelled() {
                return Err(err("cancelled"));
            }
            tokio::fs::rename(&tmp, &target).await.map_err(err)?;
            partial.disarm();
        }
        Ok(())
    }

    /// The jobs of `category`, as client items.
    pub fn items(&self, category: &str) -> Vec<DownloadItem> {
        self.items_at(category, Instant::now())
    }

    /// [`items`](Self::items), with the time left measured at `now`.
    fn items_at(&self, category: &str, now: Instant) -> Vec<DownloadItem> {
        let jobs = self.jobs.lock().expect("jobs");
        jobs.iter()
            .filter(|(_, j)| j.category == category)
            .map(|(id, j)| item_of(id, j, now))
            .collect()
    }

    /// The files of an on-demand job: path and post list.
    pub fn files(&self, id: &str) -> Option<Vec<(String, StoredLayout)>> {
        let jobs = self.jobs.lock().expect("jobs");
        let job = jobs.get(id)?;
        Some(
            job.files
                .iter()
                .map(|(path, source)| (path.clone(), StoredLayout::of(source.clone())))
                .collect(),
        )
    }

    /// The PAR2 set and posted date of job `id`, once its import ran.
    pub fn release(&self, id: &str) -> Option<UsenetRelease> {
        self.jobs.lock().expect("jobs").get(id)?.release.clone()
    }

    /// The article check job `id` was imported with.
    pub fn verify(&self, id: &str) -> Option<Verify> {
        Some(self.jobs.lock().expect("jobs").get(id)?.verify)
    }

    /// Counts one more open stream or running download on its downloader while held.
    pub fn activity(&self) -> Activity {
        Activity::start(&self.signals)
    }

    /// Whether a stream is open or a download runs on its downloader.
    pub fn busy(&self) -> bool {
        self.signals.is_open()
    }

    /// Opens a seekable playback reader over `layout` using this engine's fast-start
    /// store and its runtime's shared client, cache, budget, and miss/activity
    /// tracking.
    pub fn open_layout(
        &self,
        layout: &StoredLayout,
        name: &str,
    ) -> Result<Pin<Box<dyn Stream>>, Error> {
        open_source_reader(
            &self.client,
            &self.cache,
            &self.budget,
            &self.signals,
            layout,
            name,
            self.fast_start.clone(),
        )
    }

    /// Forgets a job, cancels any active work, and deletes its folder when `delete_files`.
    pub async fn remove(&self, id: &str, delete_files: bool) -> Result<(), Error> {
        let _work = self.in_flight.enter().ok_or_else(stopping)?;
        let job = self.jobs.lock().expect("jobs").remove(id);
        if let Some(job) = &job {
            job.cancel.cancel();
            if let Some(task) = job.task.clone() {
                task.await;
            }
        }
        {
            let _disk = self.disk_lock.lock().expect("disk lock");
            let dir = self.jobs_dir();
            let _ = std::fs::remove_file(dir.join(format!("{id}.json")));
            let _ = std::fs::remove_file(dir.join(format!("{id}.json.tmp")));
        }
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

/// Job `id` as a client item, with the time left measured at `now`.
fn item_of(id: &str, j: &Job, now: Instant) -> DownloadItem {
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
    let total_bytes = match &j.state {
        State::Importing => j.nzb_bytes,
        _ => (j.total > 0).then_some(j.total),
    };
    let checking = status == ItemStatus::Checking;
    let waiting = match (&j.state, j.retry_at) {
        (State::Importing, Some(at)) => Some(Duration::from_millis(
            (at - unix_ms()).max(0).unsigned_abs(),
        )),
        _ => None,
    };
    // Time left at the current rate; none before the rate is
    // known and while nothing arrives.
    let download_eta = match (&j.state, remaining) {
        (State::Downloading { .. }, Some(left)) => j
            .rate
            .rate(now)
            .filter(|&r| r > 0)
            .map(|r| Duration::from_secs(left.div_ceil(r))),
        _ => None,
    };
    DownloadItem {
        id: id.to_string(),
        title: j.name.clone(),
        category: j.category.clone(),
        status,
        total_bytes,
        remaining_bytes: remaining,
        eta: waiting
            .or_else(|| snapshot.and_then(|s| s.eta))
            .or(download_eta),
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
}

/// The `usenet` download client: its own downloader in the registry.
pub struct BuiltinUsenet {
    connection: Connection,
    runtimes: Option<Arc<UsenetRuntimes>>,
}

impl BuiltinUsenet {
    /// An adapter for the downloader of `connection.client_id` in `runtimes`.
    pub fn new(connection: Connection, runtimes: Option<Arc<UsenetRuntimes>>) -> BuiltinUsenet {
        BuiltinUsenet {
            connection,
            runtimes,
        }
    }

    fn runtimes(&self) -> Result<&Arc<UsenetRuntimes>, Error> {
        self.runtimes
            .as_ref()
            .ok_or_else(|| Error::Refused("the built-in Usenet engine is not configured".into()))
    }

    /// The client's downloader, started when it does not run. A switched-off
    /// client's downloader does not run, also when it was switched off after
    /// this adapter read it ([`UsenetRuntimes::start`]).
    async fn engine(&self) -> Result<Arc<UsenetEngine>, Error> {
        let off = || Error::Refused("the downloader is switched off".into());
        if !self.connection.enabled {
            return Err(off());
        }
        let runtime = self
            .runtimes()?
            .start(&DownloaderConfig::of(&self.connection))
            .await?
            .ok_or_else(off)?;
        Ok(Arc::clone(runtime.engine()))
    }
}

#[async_trait]
impl DownloadClient for BuiltinUsenet {
    fn kind(&self) -> ClientKind {
        ClientKind::BuiltinUsenet
    }

    /// Tests the accounts of the connection (the test route sends one).
    async fn test(&self) -> Result<ClientStatus, Error> {
        if self.connection.servers.is_empty() {
            return Err(Error::Refused("no account to test".into()));
        }
        let client = client_for_servers(&self.connection.servers)?;
        client.verify_connection().await?;
        let output_dirs = if self.connection.on_demand {
            Vec::new()
        } else {
            let folder = self
                .runtimes()?
                .folder()
                .join(safe(self.connection.category()));
            let _ = tokio::fs::create_dir_all(&folder).await;
            vec![folder.display().to_string()]
        };
        Ok(ClientStatus {
            version: "moss-usenet".into(),
            output_dirs,
        })
    }

    async fn add(&self, grab: &Grab) -> Result<String, Error> {
        let GrabSource::File { bytes, .. } = &grab.source else {
            return Err(Error::Refused(
                "the Usenet engine needs the NZB file".into(),
            ));
        };
        self.engine().await?.add(
            bytes,
            &grab.name,
            self.connection.category(),
            self.connection.on_demand,
            self.connection.verify,
        )
    }

    async fn items(&self) -> Result<Vec<DownloadItem>, Error> {
        Ok(self.engine().await?.items(self.connection.category()))
    }

    async fn remove(&self, id: &str, delete_data: bool) -> Result<(), Error> {
        self.engine().await?.remove(id, delete_data).await
    }
}
