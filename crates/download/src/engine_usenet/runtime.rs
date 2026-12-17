use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, RwLock};
use std::time::Duration;

use tokio_util::sync::CancellationToken;

use moss_usenet::nntp::{Body, Client, ClientOptions, RepairLookup, Workload};
use moss_usenet::plan::SourceReader;
use moss_usenet::reader::{Budget, Cache, Filler, ReaderOpts, Report};
use moss_vodengine::storage::stream::Stream;

use super::client::{to_provider, Server, UsenetClient, IDLE_TIMEOUT};
use super::control::{Gate, Limiter, Pause};
use super::layouts::{LayoutHeader, LayoutStore, StoredLayout};
use super::observe::{Collector, Throughput};
use super::snapshot::FreeSpace;
use super::{err, safe, UsenetEngine};
use crate::Error;

/// Memory readers may hold for articles fetched ahead.
pub(super) const BUDGET_BYTES: usize = 256 * 1024 * 1024;

/// Memory for decoded articles shared by every reader on a runtime.
const SEGMENT_CACHE_BYTES: u64 = 256 * 1024 * 1024;

/// The name of a job's patch list in its patch folder.
pub const PATCH_LIST: &str = "patches.json";

/// One rebuilt article, written by the PAR2 repair
/// (`acquisition::usenet_repair`). A read of `message_id` gets these bytes.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Patch {
    /// The message id, without angle brackets.
    pub message_id: String,
    /// The file with the decoded bytes, relative to the runtime's patches folder.
    pub path: String,
    /// Where the article starts in its posted file.
    pub offset: u64,
    /// The decoded length.
    pub length: u64,
    /// The size of the posted file.
    pub file_size: u64,
}

/// Called when a job completes or fails (see [`UsenetRuntime::on_settled`]).
pub(super) type Settled = Arc<dyn Fn() + Send + Sync>;

/// What the readers and downloads of a runtime tell background work
/// on Usenet (health checks, repairs, fast start), which gives way to them.
#[derive(Default)]
pub(super) struct Signals {
    /// Readers open for playback, plus downloads running.
    open: AtomicUsize,
    /// Of `open`, the downloads running.
    downloads: AtomicUsize,
    /// Notified when `open` drops to 0.
    idle: tokio::sync::Notify,
    /// Layout keys ([`super::layouts::layout_key`]) of files a
    /// reader zero-filled an article for, since the health check last took
    /// them.
    misses: Mutex<HashSet<String>>,
}

impl Signals {
    pub(super) fn is_open(&self) -> bool {
        self.open.load(Ordering::SeqCst) > 0
    }

    /// Downloads running now.
    pub(super) fn downloads(&self) -> usize {
        self.downloads.load(Ordering::SeqCst)
    }

    /// Streams open now (everything that counts as activity but a download).
    pub(super) fn streams(&self) -> usize {
        self.open
            .load(Ordering::SeqCst)
            .saturating_sub(self.downloads())
    }

    /// Notes that a read zero-filled an article of the file with layout key
    /// `key`.
    pub(super) fn note_miss(&self, key: &str) {
        let mut misses = self.misses.lock().expect("misses");
        if !misses.contains(key) {
            misses.insert(key.to_string());
        }
    }
}

/// Counts one open stream or running download while it lives.
pub struct Activity(Arc<Signals>, bool);

impl Activity {
    pub(super) fn start(signals: &Arc<Signals>) -> Activity {
        signals.open.fetch_add(1, Ordering::SeqCst);
        Activity(Arc::clone(signals), false)
    }

    /// A running download, which [`Signals::downloads`] counts too.
    pub(super) fn download(signals: &Arc<Signals>) -> Activity {
        signals.downloads.fetch_add(1, Ordering::SeqCst);
        signals.open.fetch_add(1, Ordering::SeqCst);
        Activity(Arc::clone(signals), true)
    }
}

impl Drop for Activity {
    fn drop(&mut self) {
        if self.1 {
            self.0.downloads.fetch_sub(1, Ordering::SeqCst);
        }
        if self.0.open.fetch_sub(1, Ordering::SeqCst) == 1 {
            self.0.idle.notify_waiters();
        }
    }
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

/// A [`moss_usenet::plan::SourceReader`] adapted to [`Stream`].
pub(super) struct ReadAhead(pub(super) SourceReader);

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

type PatchMap = Arc<Mutex<HashMap<String, (String, Patch)>>>;

fn repair_lookup(patches: PatchMap, dir: PathBuf) -> RepairLookup {
    Box::new(move |id| {
        let (_, patch) = patches.lock().expect("patches").get(id)?.clone();
        let dir = dir.clone();
        Some(Box::pin(async move {
            match tokio::fs::read(dir.join(&patch.path)).await {
                Ok(data) if data.len() as u64 == patch.length => Ok(Some(Body {
                    data: data.into(),
                    offset: patch.offset,
                    file_size: patch.file_size,
                    part: None,
                    total: None,
                    name: None,
                })),
                _ => {
                    tracing::warn!("usenet engine: a patch file cannot be read");
                    Ok(None)
                }
            }
        }))
    })
}

/// What paces and measures the downloads of a runtime, shared with its engines: the
/// pause, the speed limit, the rate across every download, and the counts and warnings
/// of the NNTP client.
pub(super) struct Flow {
    pub(super) gate: Gate,
    pub(super) limiter: Limiter,
    pub(super) throughput: Throughput,
    pub(super) collector: Arc<Collector>,
}

#[derive(Default)]
pub(super) struct ProviderSync {
    /// Present once `sync_providers` has been called (authoritative provider list).
    synced: Option<Vec<Server>>,
    /// Last providers installed into `client`, to avoid no-op `Client::replace`.
    pub(super) installed: Vec<Server>,
}

/// Process-local runtime owning the Usenet NNTP client, segment cache, reader
/// budget, repair patches, job folder, and per-client engines.
pub struct UsenetRuntime {
    pub(super) folder: PathBuf,
    pub(super) client: Arc<Client>,
    pub(super) cache: Arc<Cache>,
    pub(super) budget: Budget,
    idle_timeout: Duration,
    pub(super) providers: Mutex<ProviderSync>,
    engines: tokio::sync::Mutex<HashMap<String, Arc<UsenetEngine>>>,
    pub(super) signals: Arc<Signals>,
    pub(super) flow: Arc<Flow>,
    /// Held while the stored pause and limit are read and applied, so that the last
    /// to apply is the last to have read.
    controls: tokio::sync::Mutex<()>,
    patches: PatchMap,
    patched_jobs: Mutex<HashSet<String>>,
    on_settled: Arc<RwLock<Option<Settled>>>,
    rewarm: Arc<tokio::sync::Notify>,
    stopped: CancellationToken,
    fill_gate: crate::fast_start::Gate,
    layouts: LayoutStore,
    pub(super) free_space: Arc<FreeSpace>,
}

impl Drop for UsenetRuntime {
    fn drop(&mut self) {
        self.stopped.cancel();
        let _ = self.client.replace(std::iter::empty());
    }
}

impl UsenetRuntime {
    /// Starts a Usenet runtime rooted at `folder` (`.jobs`, `patches`, `fast-start`,
    /// `layouts`).
    pub fn new(folder: PathBuf) -> Self {
        Self::with_idle_timeout(folder, IDLE_TIMEOUT)
    }

    /// [`new`](Self::new) with idle connections closing after `idle_timeout` (for tests).
    pub fn with_idle_timeout(folder: PathBuf, idle_timeout: Duration) -> Self {
        let options = ClientOptions {
            pipeline_depth: 4,
            timeout: Duration::from_secs(30),
            idle_timeout,
        };
        let flow = Arc::new(Flow {
            gate: Gate::default(),
            limiter: Limiter::default(),
            throughput: Throughput::new(),
            collector: Arc::new(Collector::new()),
        });
        let client = Arc::new(
            Client::new(
                std::iter::empty(),
                options,
                Arc::clone(&flow.collector) as Arc<dyn moss_usenet::nntp::Metrics>,
            )
            .expect("empty provider pool is valid"),
        );
        let cache = Arc::new(Cache::new(SEGMENT_CACHE_BYTES));
        let sink_cache = Arc::clone(&cache);
        client.set_sink(Box::new(move |id, workload, body, drained| {
            if drained && workload == Workload::Stream {
                sink_cache.insert(id, body.data.clone());
            }
        }));
        let patches: PatchMap = Arc::new(Mutex::new(HashMap::new()));
        let patches_dir = folder.join("patches");
        let layouts = LayoutStore::new(folder.join("layouts"));
        client.set_repairs(repair_lookup(Arc::clone(&patches), patches_dir));

        let free_space = FreeSpace::new(folder.clone(), Box::new(crate::fast_start::free_bytes));
        let runtime = Self {
            folder,
            client,
            cache,
            budget: Budget::new(BUDGET_BYTES),
            idle_timeout,
            providers: Mutex::new(ProviderSync::default()),
            engines: tokio::sync::Mutex::new(HashMap::new()),
            signals: Arc::default(),
            flow,
            controls: tokio::sync::Mutex::new(()),
            patches,
            patched_jobs: Mutex::new(HashSet::new()),
            on_settled: Arc::new(RwLock::new(None)),
            rewarm: Arc::new(tokio::sync::Notify::new()),
            stopped: CancellationToken::new(),
            fill_gate: crate::fast_start::Gate::default(),
            layouts,
            free_space,
        };
        runtime.load_all_patches();
        runtime.spawn_warm();
        runtime
    }

    fn spawn_warm(&self) {
        let Ok(handle) = tokio::runtime::Handle::try_current() else {
            return;
        };
        let client = Arc::clone(&self.client);
        let rewarm = Arc::clone(&self.rewarm);
        let period = (self.idle_timeout / 2).max(Duration::from_millis(10));
        let stopped = self.stopped.clone();
        handle.spawn(async move {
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

    /// Root folder for jobs, patches, and fast-start stores.
    pub fn folder(&self) -> &Path {
        &self.folder
    }

    /// Where PAR2 repair writes patches: `<folder>/patches`.
    pub fn patches_dir(&self) -> PathBuf {
        self.folder.join("patches")
    }

    /// The shared NNTP client.
    pub fn client(&self) -> UsenetClient {
        UsenetClient(Arc::clone(&self.client))
    }

    /// Whether any NNTP provider is currently configured in the runtime client.
    pub fn has_providers(&self) -> bool {
        !self.client.providers().is_empty()
    }

    /// Keys (`host:port:username`) of the NNTP providers currently installed in
    /// the runtime client.
    pub fn provider_keys(&self) -> Vec<String> {
        self.providers
            .lock()
            .expect("providers")
            .installed
            .iter()
            .map(Server::key)
            .collect()
    }

    #[cfg(test)]
    pub(crate) fn synced_provider_keys(&self) -> Option<Vec<String>> {
        self.providers
            .lock()
            .expect("providers")
            .synced
            .as_ref()
            .map(|list| list.iter().map(Server::key).collect())
    }

    #[cfg(test)]
    pub(crate) fn client_provider_keys(&self) -> Vec<String> {
        self.client.providers().into_iter().map(|p| p.key).collect()
    }

    /// Calls `f` each time a job on any engine in this runtime completes or fails.
    pub fn on_settled(&self, f: impl Fn() + Send + Sync + 'static) {
        *self.on_settled.write().expect("settled hook") = Some(Arc::new(f));
    }

    /// Serves `patches` of `job` from now on.
    pub fn add_patches(&self, job: &str, patches: Vec<Patch>) {
        let mut map = self.patches.lock().expect("patches");
        for p in patches {
            map.insert(p.message_id.clone(), (job.to_string(), p));
        }
        self.patched_jobs
            .lock()
            .expect("patched jobs")
            .insert(job.to_string());
    }

    /// Stops serving the patches of `job`.
    pub fn forget_patches(&self, job: &str) {
        self.patches
            .lock()
            .expect("patches")
            .retain(|_, (j, _)| j != job);
        self.patched_jobs.lock().expect("patched jobs").remove(job);
    }

    /// Whether a patch serves `message_id`.
    pub fn patched(&self, message_id: &str) -> bool {
        self.patches
            .lock()
            .expect("patches")
            .contains_key(message_id)
    }

    /// Reads the patch list of `job` from disk, once. A job without one is a no-op.
    pub fn load_patches(&self, job: &str) {
        if self
            .patched_jobs
            .lock()
            .expect("patched jobs")
            .contains(job)
        {
            return;
        }
        let list = self.patches_dir().join(safe(job)).join(PATCH_LIST);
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
        self.add_patches(job, patches);
    }

    fn load_all_patches(&self) {
        let dir = self.patches_dir();
        let Ok(entries) = std::fs::read_dir(dir) else {
            return;
        };
        for entry in entries.flatten() {
            if let Some(job) = entry.file_name().to_str() {
                self.load_patches(job);
            }
        }
    }

    /// Counts one more open stream or running download on this runtime while held.
    pub fn activity(&self) -> Activity {
        Activity::start(&self.signals)
    }

    /// Whether any stream is open or any download runs on this runtime.
    pub fn busy(&self) -> bool {
        self.signals.open.load(Ordering::SeqCst) > 0
    }

    /// Returns once no stream is open and no download runs on this runtime.
    pub async fn wait_idle(&self) {
        loop {
            let notified = self.signals.idle.notified();
            tokio::pin!(notified);
            notified.as_mut().enable();
            if !self.busy() {
                return;
            }
            notified.await;
        }
    }

    /// Holds the downloads of this runtime: a download takes no new article and a check
    /// does not start until the pause ends. `None` lets them go on. Playback, probes and
    /// health checks are never held.
    pub fn set_pause(&self, pause: Option<Pause>) {
        self.flow.gate.set(pause);
    }

    /// The pause in force now: a timed one is gone once its time has come.
    pub fn pause(&self) -> Option<Pause> {
        self.flow.gate.current(std::time::SystemTime::now())
    }

    /// Limits every download of this runtime together to `bytes_per_second`; `None` is no
    /// limit. Applies at once, to downloads under way too. Playback, probes and health
    /// checks are never limited.
    pub fn set_speed_limit(&self, bytes_per_second: Option<u64>) {
        self.flow.limiter.set(bytes_per_second);
    }

    /// Returns once `n` downloads or checks wait for a pause to end (tests).
    #[cfg(any(test, feature = "testing"))]
    pub async fn wait_parked(&self, n: usize) {
        self.flow.gate.wait_parked(n).await;
    }

    /// Applies the pause and the speed limit that `read` finds where they are kept.
    ///
    /// Callers that apply what is stored race: one reads, another stores and applies,
    /// and the first then applies what it read, which is old. `read` therefore runs
    /// inside a lock that is held until both are applied, so whoever applies last has
    /// read last. An error from `read` changes nothing.
    pub async fn apply_controls<E>(
        &self,
        read: impl std::future::Future<Output = Result<(Option<Pause>, Option<u64>), E>>,
    ) -> Result<(), E> {
        let _one_at_a_time = self.controls.lock().await;
        let (pause, speed_limit) = read.await?;
        self.set_pause(pause);
        self.set_speed_limit(speed_limit);
        Ok(())
    }

    /// The speed limit in force, in bytes per second.
    pub fn speed_limit(&self) -> Option<u64> {
        self.flow.limiter.rate()
    }

    /// Takes the layout keys of files whose playback read zero-filled an article
    /// since the last call.
    pub fn take_misses(&self) -> Vec<String> {
        std::mem::take(&mut *self.signals.misses.lock().expect("misses"))
            .into_iter()
            .collect()
    }

    fn dedup_servers(servers: Vec<Server>) -> Vec<Server> {
        let mut deduped = Vec::with_capacity(servers.len());
        let mut seen = HashSet::new();
        for s in servers {
            if seen.insert(s.key()) {
                deduped.push(s);
            }
        }
        deduped
    }

    fn install_locked(
        client: &Client,
        rewarm: &tokio::sync::Notify,
        installed: &mut Vec<Server>,
        servers: Vec<Server>,
    ) -> Result<(), Error> {
        let deduped = Self::dedup_servers(servers);
        if installed.len() == deduped.len()
            && installed
                .iter()
                .zip(deduped.iter())
                .all(|(a, b)| a.same_provider(b))
        {
            return Ok(());
        }
        let providers: Vec<_> = deduped
            .iter()
            .enumerate()
            .map(|(i, s)| to_provider(s, i as u32))
            .collect();
        client.replace(providers).map_err(err)?;
        *installed = deduped;
        rewarm.notify_one();
        Ok(())
    }

    /// Replaces the runtime NNTP client's providers with `servers` (all enabled
    /// `usenet` download clients, deduped by provider key). Also updates any
    /// matching running engine's settings.
    pub async fn sync_providers(&self, servers: Vec<Server>) -> Result<(), Error> {
        let deduped = Self::dedup_servers(servers);
        {
            let mut state = self.providers.lock().expect("providers");
            Self::install_locked(
                &self.client,
                &self.rewarm,
                &mut state.installed,
                deduped.clone(),
            )?;
            state.synced = Some(deduped.clone());
        }
        let engines = self.engines.lock().await;
        for server in &deduped {
            if let Some(engine) = engines.get(&server.key()) {
                engine.apply(server)?;
            }
        }
        Ok(())
    }

    fn sync_from_engines(&self, engines: &HashMap<String, Arc<UsenetEngine>>) -> Result<(), Error> {
        let mut state = self.providers.lock().expect("providers");
        if state.synced.is_some() {
            return Ok(());
        }
        let servers: Vec<Server> = engines.values().map(|e| e.applied()).collect();
        Self::install_locked(&self.client, &self.rewarm, &mut state.installed, servers)
    }

    /// Starts or updates the engine for `server` on this runtime.
    pub async fn engine(&self, server: &Server) -> Result<Arc<UsenetEngine>, Error> {
        let mut engines = self.engines.lock().await;
        self.engine_locked(&mut engines, server).await
    }

    /// [`UsenetRuntime::engine`] with the engines lock held.
    async fn engine_locked(
        &self,
        engines: &mut HashMap<String, Arc<UsenetEngine>>,
        server: &Server,
    ) -> Result<Arc<UsenetEngine>, Error> {
        if let Some(e) = engines.get(&server.key()) {
            e.apply(server)?;
            self.sync_from_engines(engines)?;
            return Ok(Arc::clone(e));
        }
        let e = UsenetEngine::start_on(
            server,
            self.folder.clone(),
            Arc::clone(&self.client),
            Arc::clone(&self.cache),
            self.budget.clone(),
            Arc::clone(&self.signals),
            Arc::clone(&self.flow),
            Arc::clone(&self.on_settled),
        )
        .await?;
        engines.insert(server.key(), Arc::clone(&e));
        self.sync_from_engines(engines)?;
        Ok(e)
    }

    /// Every engine currently running on this runtime.
    pub async fn all_running(&self) -> Vec<Arc<UsenetEngine>> {
        self.engines.lock().await.values().cloned().collect()
    }

    /// The running engine that owns job `id`, if any.
    pub async fn with_job(&self, id: &str) -> Option<Arc<UsenetEngine>> {
        let engines = self.engines.lock().await;
        engines
            .values()
            .find(|e| e.jobs.lock().expect("jobs").contains_key(id))
            .cloned()
    }

    /// The running engine for provider `key`, if any.
    pub async fn running(&self, key: &str) -> Option<Arc<UsenetEngine>> {
        self.engines.lock().await.get(key).cloned()
    }

    /// Stops the engine for provider `key` (when no download client uses it any
    /// more), deletes its fast-start store, and updates providers if standalone.
    pub async fn stop(&self, key: &str) -> bool {
        let mut engines = self.engines.lock().await;
        let engine = engines.remove(key);
        let Some(engine) = engine else {
            let dir = crate::fast_start::store_dir(&self.folder, key);
            super::remove_store_dir(dir).await;
            return false;
        };
        engine.halt();
        match engine.fast_start() {
            Some(store) => {
                let _ = store.remove().await;
            }
            None => {
                super::remove_store_dir(crate::fast_start::store_dir(&self.folder, key)).await;
            }
        }
        let _ = self.sync_from_engines(&engines);
        drop(engines);
        tracing::info!("usenet engine: stopped, no download client uses the provider any more");
        true
    }

    /// Moves the jobs of provider `old` to provider `new`: the download
    /// client that used `old` now uses `new` (its host, port or user
    /// changed), and no other client uses `old`. Stops the old engine and
    /// waits for its job tasks, moves its saved jobs to `new`'s folder,
    /// deletes the old fast-start store (it holds the old provider's
    /// articles), and starts or reuses `new`'s engine, which resumes the
    /// moved jobs. Without this the jobs stayed in the old folder, which no
    /// engine reads, and their grabs were lost.
    pub async fn rekey(&self, old: &str, new: &Server) -> std::io::Result<()> {
        if old == new.key() {
            return Ok(());
        }
        // The lock is held to the end: an `engine(old)` call meanwhile (a
        // poll that read the old settings) would start an engine that loads
        // the jobs being moved, and two engines would run them. The job
        // tasks do not take this lock, so the wait cannot deadlock.
        let mut engines = self.engines.lock().await;
        let from = self.folder.join(".jobs").join(super::safe(old));
        let to = self.folder.join(".jobs").join(super::safe(&new.key()));
        let moved = match engines.remove(old) {
            Some(engine) => {
                engine.halt_and_wait().await;
                if let Some(store) = engine.fast_start() {
                    let _ = store.remove().await;
                }
                // Only the jobs the engine still holds: a job that a
                // `remove` meanwhile let go of stays removed.
                engine.retire(&to)?
            }
            // No engine: nothing adds or removes a job meanwhile.
            None => move_jobs(&from, &to, None)?,
        };
        super::remove_store_dir(crate::fast_start::store_dir(&self.folder, old)).await;
        let engine = self
            .engine_locked(&mut engines, new)
            .await
            .map_err(std::io::Error::other)?;
        engine.adopt(&moved);
        drop(engines);
        tracing::info!(
            jobs = moved.len(),
            "usenet engine: the provider account changed; its jobs moved"
        );
        Ok(())
    }

    /// The fast-start store stats of provider `key`.
    pub async fn fast_start_stats(
        &self,
        key: &str,
        settings: crate::fast_start::Settings,
    ) -> (crate::fast_start::Stats, bool) {
        let engines = self.engines.lock().await;
        if let Some(engine) = engines.get(key) {
            let stats = engine.fast_start().map(|s| s.stats()).unwrap_or_default();
            return (stats, true);
        }
        let dir = crate::fast_start::store_dir(&self.folder, key);
        let stats =
            tokio::task::spawn_blocking(move || crate::fast_start::disk_stats(&dir, &settings))
                .await
                .unwrap_or_default();
        drop(engines);
        (stats, false)
    }

    /// Empties the fast-start store of provider `key`.
    pub async fn clear_fast_start(&self, key: &str) -> Result<(), Error> {
        let engines = self.engines.lock().await;
        if let Some(engine) = engines.get(key) {
            if let Some(store) = engine.fast_start() {
                store.clear();
            }
            return Ok(());
        }
        let dir = crate::fast_start::store_dir(&self.folder, key);
        let done = tokio::task::spawn_blocking(move || crate::fast_start::clear_dir(&dir))
            .await
            .map_err(err)?;
        drop(engines);
        done.map_err(err)
    }

    async fn primary_fast_start(&self) -> Option<Arc<crate::fast_start::Store>> {
        let primary = self
            .providers
            .lock()
            .expect("providers")
            .synced
            .as_ref()
            .and_then(|list| list.first().cloned());
        if let Some(server) = primary {
            if !server.fast_start.fast_start {
                return None;
            }
            if let Ok(engine) = self.engine(&server).await {
                return engine.fast_start().filter(|s| s.enabled()).cloned();
            }
        }
        let engines = self.engines.lock().await;
        engines
            .values()
            .find_map(|e| e.fast_start().filter(|s| s.enabled()).cloned())
    }

    /// The store of on-demand files' post lists (`<folder>/layouts` unless set with
    /// [`with_layouts_dir`](Self::with_layouts_dir)).
    pub fn layout_store(&self) -> &LayoutStore {
        &self.layouts
    }

    /// Keeps post lists in `dir` (`KOWNIP_SERVER_USENET_LAYOUTS_DIR`).
    #[must_use]
    pub fn with_layouts_dir(mut self, dir: PathBuf) -> Self {
        self.layouts = LayoutStore::new(dir);
        self
    }

    /// The post list of on-demand file `file_id`, whose `stream_sources` row names it
    /// by `key`. Read from its blob once per process ([`super::layouts::shared_cache`]);
    /// every reader of the file shares it. A blob whose key differs (replaced since the
    /// row was read) is refused.
    pub async fn load_layout(&self, file_id: &str, key: &str) -> Result<StoredLayout, Error> {
        let cache = super::layouts::shared_cache();
        if let Some(source) = cache.get(key) {
            return Ok(StoredLayout::cached(key.to_string(), source));
        }
        let (store, id, want) = (self.layouts.clone(), file_id.to_string(), key.to_string());
        let source = tokio::task::spawn_blocking(move || {
            cache.get_or_load(&want, || {
                let (header, source) = store.read(&id).map_err(err)?;
                if header.layout_key != want {
                    return Err(err(format!(
                        "the post list of {id} is {}, not {want}",
                        header.layout_key
                    )));
                }
                Ok(source)
            })
        })
        .await
        .map_err(err)??;
        Ok(StoredLayout::cached(key.to_string(), source))
    }

    /// Writes the post list of on-demand file `header.file_id` (blocking: call it from
    /// a blocking thread). Returns the header as stored, with its key and size.
    pub fn store_layout(
        &self,
        header: &LayoutHeader,
        layout: &StoredLayout,
    ) -> Result<LayoutHeader, Error> {
        self.layouts.write(header, layout.source()).map_err(err)
    }

    /// Opens an on-demand playback stream for file `file_id` (its post list `key`),
    /// loading `job`'s PAR2 repair patches first if provided.
    pub async fn open_stream(
        &self,
        file_id: &str,
        key: &str,
        name: &str,
        job: Option<&str>,
    ) -> Result<Pin<Box<dyn Stream>>, Error> {
        let layout = self.load_layout(file_id, key).await?;
        self.open_stored(&layout, name, job).await
    }

    /// Opens an on-demand playback stream over `layout` with the primary provider's
    /// fast-start store, loading `job`'s PAR2 repair patches first if provided.
    pub async fn open_stored(
        &self,
        layout: &StoredLayout,
        name: &str,
        job: Option<&str>,
    ) -> Result<Pin<Box<dyn Stream>>, Error> {
        let store = self.primary_fast_start().await;
        self.open_layout_with(layout, name, job, store)
    }

    /// Opens a playback stream over `layout` using this runtime's shared NNTP client,
    /// cache, budget, and miss/activity tracking.
    pub fn open_layout_with(
        &self,
        layout: &StoredLayout,
        name: &str,
        job: Option<&str>,
        store: Option<Arc<crate::fast_start::Store>>,
    ) -> Result<Pin<Box<dyn Stream>>, Error> {
        if let Some(job) = job {
            self.load_patches(job);
        }
        open_source_reader(
            &self.client,
            &self.cache,
            &self.budget,
            &self.signals,
            layout,
            name,
            store,
        )
    }

    /// Default `(initial_ahead, max_ahead)` segment window for the playback preset.
    pub fn playback_window_defaults() -> (usize, usize) {
        let opts = ReaderOpts::playback();
        (opts.initial_ahead, opts.max_ahead)
    }

    /// Opens a playback stream over `layout` using this runtime's shared NNTP client,
    /// cache, budget, and miss/activity tracking, with optional
    /// read-ahead window overrides (defaulting to [`ReaderOpts::playback`]).
    pub fn open_playback_with_window(
        &self,
        layout: &StoredLayout,
        name: &str,
        initial_ahead: Option<usize>,
        max_ahead: Option<usize>,
    ) -> Result<Pin<Box<dyn Stream>>, Error> {
        open_source_reader_with_window(
            &self.client,
            &self.cache,
            &self.budget,
            &self.signals,
            layout,
            name,
            None,
            initial_ahead,
            max_ahead,
        )
    }

    /// Opens a playback stream over `layout` with a fresh, cold segment cache while
    /// sharing this runtime's NNTP client pool and budget.
    pub fn open_cold_playback_with_window(
        &self,
        layout: &StoredLayout,
        name: &str,
        initial_ahead: Option<usize>,
        max_ahead: Option<usize>,
    ) -> Result<Pin<Box<dyn Stream>>, Error> {
        let cold_cache = Arc::new(Cache::new(SEGMENT_CACHE_BYTES));
        open_source_reader_with_window(
            &self.client,
            &cold_cache,
            &self.budget,
            &self.signals,
            layout,
            name,
            None,
            initial_ahead,
            max_ahead,
        )
    }

    /// Opens a strict bounded-window reader over `layout` for fast-start prefetching.
    pub fn open_window(
        &self,
        layout: &StoredLayout,
        connections: usize,
    ) -> Result<Pin<Box<dyn Stream>>, Error> {
        open_window_with(&self.client, &self.cache, &self.budget, layout, connections)
    }

    /// Download ahead: fills `server`'s fast-start store with the head and tail of
    /// `layout`, `connections` articles at a time.
    pub async fn prefetch(
        &self,
        server: &Server,
        layout: &StoredLayout,
        connections: usize,
        cancel: &CancellationToken,
    ) -> Result<crate::fast_start::Filled, Error> {
        let engine = self.engine(server).await?;
        let Some(store) = engine.fast_start().cloned() else {
            return Ok(crate::fast_start::Filled::Off);
        };
        self.fill_gate
            .fill(&store, self, layout, connections, cancel)
            .await
    }
}

pub(super) fn open_source_reader(
    client: &Arc<Client>,
    cache: &Arc<Cache>,
    budget: &Budget,
    signals: &Arc<Signals>,
    layout: &StoredLayout,
    name: &str,
    store: Option<Arc<crate::fast_start::Store>>,
) -> Result<Pin<Box<dyn Stream>>, Error> {
    open_source_reader_with_window(
        client, cache, budget, signals, layout, name, store, None, None,
    )
}

#[allow(clippy::too_many_arguments)]
fn open_source_reader_with_window(
    client: &Arc<Client>,
    cache: &Arc<Cache>,
    budget: &Budget,
    signals: &Arc<Signals>,
    layout: &StoredLayout,
    name: &str,
    store: Option<Arc<crate::fast_start::Store>>,
    initial_ahead: Option<usize>,
    max_ahead: Option<usize>,
) -> Result<Pin<Box<dyn Stream>>, Error> {
    let (key, source) = (layout.key().to_string(), layout.source());
    let store = store.filter(|s| s.enabled());
    let report_key = key.clone();
    let report_store = store.clone();
    let miss_signals = Arc::clone(signals);
    let report: Report = Arc::new(move |_, _| {
        miss_signals.note_miss(&report_key);
        if let Some(store) = &report_store {
            store.poison(&report_key);
        }
    });
    let filler = Filler::for_name(name);
    let mut opts = ReaderOpts::playback().with_filler(filler);
    if let Some(max) = max_ahead {
        opts.max_ahead = max.max(1);
    }
    if let Some(initial) = initial_ahead {
        opts.initial_ahead = initial.max(1);
    }
    opts.initial_ahead = opts.initial_ahead.min(opts.max_ahead);
    let reader = source
        .open(Arc::clone(client), opts, budget.clone())
        .map_err(err)?
        .with_cache(Arc::clone(cache))
        .with_report(report);
    let reader = ReadAhead(reader);
    let Some(store) = store else {
        return Ok(Box::pin(Counted {
            inner: Box::pin(reader),
            _activity: Activity::start(signals),
        }));
    };
    Ok(Box::pin(crate::fast_start::FastStart::new(
        store,
        key,
        source.len(),
        Box::pin(reader),
        {
            let signals = Arc::clone(signals);
            Box::new(move || Box::new(Activity::start(&signals)))
        },
    )))
}

pub(super) fn open_window_with(
    client: &Arc<Client>,
    cache: &Arc<Cache>,
    budget: &Budget,
    layout: &StoredLayout,
    connections: usize,
) -> Result<Pin<Box<dyn Stream>>, Error> {
    let source = layout.source();
    let opts = ReaderOpts::probe().with_window(connections);
    let reader = source
        .open(Arc::clone(client), opts, budget.clone())
        .map_err(err)?
        .with_cache(Arc::clone(cache));
    Ok(Box::pin(ReadAhead(reader)))
}

/// Moves the saved jobs in `from` (`<id>.json`) to `to`, and deletes the
/// rest of `from`: the `.json.tmp` of a write that never finished, and the
/// jobs not in `keep` (when set). Returns the ids moved.
pub(super) fn move_jobs(
    from: &Path,
    to: &Path,
    keep: Option<&HashSet<String>>,
) -> std::io::Result<HashSet<String>> {
    let mut moved = HashSet::new();
    let entries = match std::fs::read_dir(from) {
        Ok(entries) => entries,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(moved),
        Err(e) => return Err(e),
    };
    std::fs::create_dir_all(to)?;
    for entry in entries {
        let path = entry?.path();
        let id = match path.extension().and_then(|e| e.to_str()) {
            Some("json") => path.file_stem().and_then(|s| s.to_str()),
            _ => None,
        };
        match id {
            Some(id) if keep.is_none_or(|k| k.contains(id)) => {
                std::fs::rename(&path, to.join(format!("{id}.json")))?;
                moved.insert(id.to_string());
            }
            _ => {
                let _ = std::fs::remove_file(&path);
            }
        }
    }
    let _ = std::fs::remove_dir(from);
    Ok(moved)
}
