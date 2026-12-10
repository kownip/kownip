//! The scan package's tests. Ports of `internal/catalog/scan/*_test.go`.
//!
//! The harness mirrors Go's `fixture`: a real scheduler over the test
//! database, a fake clock that moves only on `advance`, a fake engine over the
//! catalog, and an after-directory hook that holds a walk so a pause or a
//! restart can be driven from the test. Calling `run_scheduler` again after
//! `shutdown` is a restart.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration as StdDuration, Instant};

use async_trait::async_trait;
use tokio_util::sync::CancellationToken;

use moss_catalog::Store;
use moss_platform::db::dbtest;
use moss_platform::tasks::clock::FakeClock;
use moss_platform::tasks::{self, Clock, JobState, Priority, Scheduler, TaskState};
use moss_platform::timestamp::{Duration, Timestamp, HOUR, MILLISECOND, MINUTE, SECOND};
use moss_vodengine::MediaInfo;

use super::timer::{due, LibraryLister, TimedStarter};
use super::*;

/// Stops a test that hangs. Every wait below ends on the event it waits for
/// (a probe, a walked directory, a flight change, a job going idle), so this
/// is never a time the work is expected to take: on a loaded machine it can
/// take seconds.
const HANG_GUARD: StdDuration = StdDuration::from_secs(120);

/// The instant the fake scheduler clock starts at.
fn t0() -> Timestamp {
    Timestamp(1_700_000_000_000)
}

fn expect(what: &str, got: &Result, want: Result) {
    assert_eq!(
        got.failed.len(),
        want.failed.len(),
        "{what}: failed = {got:?}"
    );
    let mut got = got.clone();
    let mut want = want;
    got.failed.clear();
    want.failed.clear();
    assert_eq!(got, want, "{what}");
}

/// Awaits `work`, failing the test if it hangs.
async fn guard<T>(what: &str, work: impl std::future::Future<Output = T>) -> T {
    tokio::time::timeout(HANG_GUARD, work)
        .await
        .unwrap_or_else(|_| panic!("hung waiting for {what}"))
}

/// Returns once `cond` holds, checking it again each time `event` fires.
async fn until<F, Fut>(what: &str, event: &tokio::sync::Notify, mut cond: F)
where
    F: FnMut() -> Fut,
    Fut: std::future::Future<Output = bool>,
{
    guard(what, async {
        loop {
            let fired = event.notified();
            tokio::pin!(fired);
            fired.as_mut().enable();
            if cond().await {
                return;
            }
            fired.await;
        }
    })
    .await;
}

#[test]
fn classify_outcome() {
    for (succeeded, failed, want) in [
        (3, 0, OUTCOME_OK),
        (0, 0, OUTCOME_OK),
        (2, 1, OUTCOME_PARTIAL),
        (0, 3, OUTCOME_ALL_FAILED),
    ] {
        assert_eq!(
            super::classify_outcome(succeeded, failed),
            want,
            "classify_outcome({succeeded}, {failed})"
        );
    }
}

#[test]
fn dir_compare() {
    let order = ["", "A", "A/a", "A/b", "B", "B/x/y", "C"];
    for (i, a) in order.iter().enumerate() {
        for (j, b) in order.iter().enumerate() {
            let want = i.cmp(&j) as i32;
            assert_eq!(
                super::walk::dir_compare_for_test(a, b),
                want,
                "dir_compare({a:?}, {b:?})"
            );
        }
    }
    assert!(super::walk::is_ancestor_dir_for_test("", "A"));
    assert!(super::walk::is_ancestor_dir_for_test("A", "A/b"));
    assert!(!super::walk::is_ancestor_dir_for_test("A", "A"));
    assert!(!super::walk::is_ancestor_dir_for_test("A", "AB"));
    assert!(!super::walk::is_ancestor_dir_for_test("", ""));
}

#[test]
fn result_json_lists_are_never_null() {
    let empty = Result::default();
    let text = serde_json::to_string(&empty).expect("json");
    assert!(text.contains(r#""failed":[]"#), "{text}");
    assert!(text.contains(r#""failed_total":0"#), "{text}");
    let with = Result {
        found: 1,
        failed: vec![FileError {
            rel_path: "a.mkv".to_string(),
            message: "bad".to_string(),
        }],
        ..Result::default()
    };
    let text = serde_json::to_string(&with).expect("json");
    assert!(
        text.contains(r#""failed":[{"path":"a.mkv","message":"bad"}]"#),
        "{text}"
    );
}

#[test]
fn tracks_from_carries_stream_details() {
    let info = MediaInfo {
        id: "x".into(),
        container: "matroska".to_string(),
        duration_ms: 7_200_000,
        tracks: vec![
            moss_vodengine::Track {
                number: 1,
                track_type: moss_vodengine::TRACK_VIDEO.to_string(),
                codec_name: "hevc".to_string(),
                default: true,
                video: Some(moss_vodengine::VideoInfo {
                    width: 3840,
                    height: 2160,
                    hdr: "hdr10".to_string(),
                    ..moss_vodengine::VideoInfo::default()
                }),
                ..moss_vodengine::Track::default()
            },
            moss_vodengine::Track {
                number: 1,
                track_type: moss_vodengine::TRACK_VIDEO.to_string(),
                codec_name: "hevc".to_string(),
                video: Some(moss_vodengine::VideoInfo {
                    width: 3840,
                    height: 2160,
                    hdr: "dolby_vision".to_string(),
                    ..moss_vodengine::VideoInfo::default()
                }),
                ..moss_vodengine::Track::default()
            },
            moss_vodengine::Track {
                number: 1,
                track_type: moss_vodengine::TRACK_AUDIO.to_string(),
                codec_name: "truehd".to_string(),
                default: true,
                audio: Some(moss_vodengine::AudioInfo {
                    channels: 8,
                    layout: "7.1".to_string(),
                    sample_rate: 48000,
                }),
                ..moss_vodengine::Track::default()
            },
            moss_vodengine::Track {
                number: 1,
                track_type: moss_vodengine::TRACK_AUDIO.to_string(),
                codec_name: "aac".to_string(),
                audio: Some(moss_vodengine::AudioInfo {
                    channels: 2,
                    layout: "stereo".to_string(),
                    sample_rate: 48000,
                }),
                ..moss_vodengine::Track::default()
            },
            moss_vodengine::Track {
                number: 1,
                track_type: moss_vodengine::TRACK_VIDEO.to_string(),
                codec_name: "h264".to_string(),
                video: Some(moss_vodengine::VideoInfo {
                    width: 1920,
                    height: 1080,
                    ..moss_vodengine::VideoInfo::default()
                }),
                ..moss_vodengine::Track::default()
            },
        ],
        ..MediaInfo::default()
    };
    let tracks = tracks_from(&info);
    assert_eq!(tracks.len(), 5);
    let cases = [
        ("hdr10", "hdr10", ""),
        ("dolby vision", "dolby_vision", ""),
        ("truehd atmos", "", "truehd"),
        ("sdr aac", "", ""),
        ("sdr h264", "", ""),
    ];
    for (i, (name, hdr, profile)) in cases.iter().enumerate() {
        assert_eq!(tracks[i].hdr_format, *hdr, "{name}: hdr");
        assert_eq!(tracks[i].profile, *profile, "{name}: profile");
    }
    assert_eq!(tracks[2].channels, 8);
    assert_eq!(tracks[2].codec, "truehd");
}

// --- the scan harness ----------------------------------------------------

/// An engine that answers from the catalog, like vod: it can only probe an id
/// the file table resolves. Paths can be made to fail, to panic, or to block
/// on a gate.
struct FakeEngine {
    store: Arc<Store>,
    probes: AtomicUsize,
    invalidated: Mutex<Vec<String>>,
    fail_paths: Mutex<Vec<String>>,
    /// Paths whose probe fails because the file's source is unreachable.
    unavailable_paths: Mutex<Vec<String>>,
    panic_paths: Mutex<Vec<String>>,
    gate: Mutex<Option<CancellationToken>>,
    /// Fires when a probe is counted.
    probed: tokio::sync::Notify,
}

impl FakeEngine {
    fn new(store: Arc<Store>) -> FakeEngine {
        FakeEngine {
            store,
            probes: AtomicUsize::new(0),
            invalidated: Mutex::new(Vec::new()),
            fail_paths: Mutex::new(Vec::new()),
            unavailable_paths: Mutex::new(Vec::new()),
            panic_paths: Mutex::new(Vec::new()),
            gate: Mutex::new(None),
            probed: tokio::sync::Notify::new(),
        }
    }

    /// Makes the probe of `rel` fail as an unreachable source (`None` ends it).
    fn unavailable(&self, rel: &str, on: bool) {
        if let Ok(mut paths) = self.unavailable_paths.lock() {
            paths.retain(|path| path != rel);
            if on {
                paths.push(rel.to_string());
            }
        }
    }

    fn fail(&self, rel: &str) {
        if let Ok(mut paths) = self.fail_paths.lock() {
            paths.push(rel.to_string());
        }
    }

    fn unfail(&self, rel: &str) {
        if let Ok(mut paths) = self.fail_paths.lock() {
            paths.retain(|path| path != rel);
        }
    }

    fn panic_on(&self, rel: &str) {
        if let Ok(mut paths) = self.panic_paths.lock() {
            paths.push(rel.to_string());
        }
    }

    /// Makes every probe block until the returned token is cancelled or the
    /// attempt is cancelled.
    fn gate_probes(&self) -> CancellationToken {
        let token = CancellationToken::new();
        if let Ok(mut gate) = self.gate.lock() {
            *gate = Some(token.clone());
        }
        token
    }

    fn probes(&self) -> usize {
        self.probes.load(Ordering::SeqCst)
    }

    fn invalidations(&self) -> usize {
        self.invalidated.lock().map(|v| v.len()).unwrap_or(0)
    }

    fn invalidated_since(&self, n: usize) -> Vec<String> {
        self.invalidated
            .lock()
            .map(|v| v.iter().skip(n).cloned().collect())
            .unwrap_or_default()
    }

    fn clear_invalidated(&self) {
        if let Ok(mut invalidated) = self.invalidated.lock() {
            invalidated.clear();
        }
    }
}

#[async_trait]
impl moss_vodengine::Engine for FakeEngine {
    async fn serve(&self, _request: moss_vodengine::VodRequest) -> moss_vodengine::VodResponse {
        moss_vodengine::VodResponse::default()
    }

    async fn probe(
        &self,
        id: &str,
        cancel: &CancellationToken,
    ) -> moss_vodengine::Result<MediaInfo> {
        self.store
            .locate(id)
            .await
            .map_err(|_| moss_vodengine::ERR_NOT_FOUND.clone())?;
        let file = self
            .store
            .get_video_file(id)
            .await
            .map_err(|e| moss_vodengine::Error::new(e.to_string()))?;
        self.probes.fetch_add(1, Ordering::SeqCst);
        self.probed.notify_waiters();
        let panics = self
            .panic_paths
            .lock()
            .map(|paths| paths.contains(&file.rel_path))
            .unwrap_or(false);
        if panics {
            panic!("parser bug");
        }
        let failing = self
            .fail_paths
            .lock()
            .map(|paths| paths.contains(&file.rel_path))
            .unwrap_or(false);
        if failing {
            return Err(moss_vodengine::ERR_UNSUPPORTED_FORMAT.clone());
        }
        let unavailable = self
            .unavailable_paths
            .lock()
            .map(|paths| paths.contains(&file.rel_path))
            .unwrap_or(false);
        if unavailable {
            let why = moss_vodengine::storage::stream::Unavailable::ProviderUnreachable;
            return Err(moss_vodengine::Error::value(why.message(), why));
        }
        let gate = self.gate.lock().ok().and_then(|gate| gate.clone());
        if let Some(gate) = gate {
            tokio::select! {
                _ = gate.cancelled() => {}
                _ = cancel.cancelled() => {
                    return Err(moss_vodengine::Error::new("context canceled"));
                }
            }
        }
        Ok(MediaInfo {
            id: id.into(),
            container: "matroska".to_string(),
            duration_ms: 7_200_000,
            tracks: vec![
                moss_vodengine::Track {
                    number: 1,
                    track_type: moss_vodengine::TRACK_VIDEO.to_string(),
                    codec_name: "h264".to_string(),
                    default: true,
                    video: Some(moss_vodengine::VideoInfo {
                        width: 1920,
                        height: 1080,
                        ..moss_vodengine::VideoInfo::default()
                    }),
                    ..moss_vodengine::Track::default()
                },
                moss_vodengine::Track {
                    number: 1,
                    track_type: moss_vodengine::TRACK_AUDIO.to_string(),
                    codec_name: "aac".to_string(),
                    language: "eng".to_string(),
                    default: true,
                    audio: Some(moss_vodengine::AudioInfo {
                        channels: 6,
                        ..moss_vodengine::AudioInfo::default()
                    }),
                    ..moss_vodengine::Track::default()
                },
                moss_vodengine::Track {
                    number: 2,
                    track_type: moss_vodengine::TRACK_AUDIO.to_string(),
                    codec_name: "aac".to_string(),
                    language: "fra".to_string(),
                    audio: Some(moss_vodengine::AudioInfo {
                        channels: 2,
                        ..moss_vodengine::AudioInfo::default()
                    }),
                    ..moss_vodengine::Track::default()
                },
            ],
            ..MediaInfo::default()
        })
    }

    async fn capabilities(&self) -> moss_vodengine::Capabilities {
        moss_vodengine::SyncEngine::capabilities(self)
    }

    async fn can_serve(
        &self,
        info: &MediaInfo,
        target: &moss_vodengine::Target,
    ) -> moss_vodengine::Result<moss_vodengine::Verdict> {
        moss_vodengine::SyncEngine::can_serve(self, info, target)
    }

    async fn location(
        &self,
        id: &str,
        target: &moss_vodengine::Target,
    ) -> moss_vodengine::Result<String> {
        moss_vodengine::SyncEngine::location(self, id, target)
    }

    async fn with_engine(
        &self,
        task: moss_vodengine::EngineTask,
    ) -> moss_vodengine::Result<moss_vodengine::TaskOutput> {
        // The fake's answers are plain data, so its one hop is the calling
        // thread's.
        Ok(task(self))
    }

    async fn invalidate(&self, id: &str) {
        if let Ok(mut invalidated) = self.invalidated.lock() {
            invalidated.push(id.to_string());
        }
    }

    async fn set_hardware(
        &self,
        _settings: &moss_vodengine::HWSettings,
    ) -> moss_vodengine::Result<()> {
        Ok(())
    }

    async fn close(&self) -> moss_vodengine::Result<()> {
        Ok(())
    }
}

impl moss_vodengine::SyncEngine for FakeEngine {
    fn capabilities(&self) -> moss_vodengine::Capabilities {
        moss_vodengine::Capabilities::default()
    }

    fn can_serve(
        &self,
        _info: &MediaInfo,
        _target: &moss_vodengine::Target,
    ) -> moss_vodengine::Result<moss_vodengine::Verdict> {
        Ok(moss_vodengine::Verdict::default())
    }

    fn location(
        &self,
        _id: &str,
        _target: &moss_vodengine::Target,
    ) -> moss_vodengine::Result<String> {
        Ok(String::new())
    }
}

/// The after-directory hook: records every finished directory and can hold the
/// walk at one of them until the walk is cancelled (a pause or a shutdown).
#[derive(Default)]
struct WalkHook {
    visited: Mutex<Vec<String>>,
    hold: Mutex<Option<String>>,
    /// Fires after each finished directory is recorded.
    walked: tokio::sync::Notify,
}

impl WalkHook {
    fn hold_at(&self, dir: &str) {
        // A previous scan's visits must not satisfy a wait for this one.
        if let Ok(mut visited) = self.visited.lock() {
            visited.clear();
        }
        if let Ok(mut hold) = self.hold.lock() {
            *hold = Some(dir.to_string());
        }
    }

    fn visited(&self) -> Vec<String> {
        self.visited.lock().map(|v| v.clone()).unwrap_or_default()
    }
}

#[async_trait]
impl AfterDir for WalkHook {
    async fn after_dir(&self, rel: &str, cancel: &CancellationToken) {
        let hold = {
            let mut visited = match self.visited.lock() {
                Ok(visited) => visited,
                Err(_) => return,
            };
            visited.push(rel.to_string());
            let mut hold = match self.hold.lock() {
                Ok(hold) => hold,
                Err(_) => return,
            };
            if hold.as_deref() == Some(rel) {
                *hold = None;
                true
            } else {
                false
            }
        };
        self.walked.notify_waiters();
        if hold {
            cancel.cancelled().await;
        }
    }
}

struct Fixture {
    db: dbtest::TestDb,
    store: Arc<Store>,
    engine: Arc<FakeEngine>,
    scanner: Arc<Scanner>,
    scheduler: Arc<Scheduler>,
    starter: Starter,
    /// The scheduler's clock: moves only in `advance`.
    tclock: Arc<FakeClock>,
    /// The scanner's clock (removal and probe times).
    clock: Arc<Mutex<Timestamp>>,
    hook: Arc<WalkHook>,
    lib: moss_catalog::Library,
    root: std::path::PathBuf,
    runs: Mutex<Vec<(CancellationToken, tokio::task::JoinHandle<()>)>>,
    schedulers: Mutex<Vec<Arc<Scheduler>>>,
}

impl Fixture {
    async fn new(kind: &str, name: &str) -> Fixture {
        Fixture::with_grace(kind, name, None).await
    }

    async fn with_grace(kind: &str, name: &str, grace: Option<Duration>) -> Fixture {
        let db = dbtest::open_test_db().await;
        let store = Arc::new(Store::new(db.db().clone()));
        let root = tempfile::tempdir().expect("temp dir").keep();
        let mut lib = moss_catalog::Library {
            name: name.to_string(),
            kind: kind.to_string(),
            storage_type: "local".to_string(),
            root_path: root.to_string_lossy().into_owned(),
            ..moss_catalog::Library::default()
        };
        store.create_library(&mut lib).await.expect("library");
        let engine = Arc::new(FakeEngine::new(Arc::clone(&store)));
        let clock = Arc::new(Mutex::new(t0()));
        let clock_read = Arc::clone(&clock);
        let hook = Arc::new(WalkHook::default());
        let mut scanner = Scanner::new(
            Arc::clone(&store),
            Arc::clone(&engine) as Arc<dyn moss_vodengine::Engine>,
            moss_platform::background::Background::new(),
        );
        scanner.set_clock(Some(Arc::new(move || {
            clock_read.lock().map(|c| *c).unwrap_or_default()
        })));
        if let Some(grace) = grace {
            scanner.purge_grace = grace;
        }
        scanner.set_after_dir(Some(Arc::clone(&hook) as Arc<dyn AfterDir>));
        let scanner = Arc::new(scanner);
        let tclock = Arc::new(FakeClock::at_time(t0()));
        let scheduler = Arc::new(Scheduler::new(
            Arc::new(tasks::Store::new(db.db().clone())),
            tasks::Options {
                clock: Some(tclock.clone()),
                flush_interval: Duration(5 * MILLISECOND.0),
                ..tasks::Options::default()
            },
        ));
        register(&scheduler, &scanner).expect("register");
        let starter = Starter::new(Arc::clone(&scheduler), Arc::clone(&store));
        let mut fixture = Fixture {
            db,
            store,
            engine,
            scanner,
            scheduler,
            starter,
            tclock,
            clock,
            hook,
            lib,
            root,
            runs: Mutex::new(Vec::new()),
            schedulers: Mutex::new(Vec::new()),
        };
        fixture.run_scheduler();
        fixture
    }

    async fn movies() -> Fixture {
        Fixture::new(moss_catalog::KIND_MOVIES, "Films").await
    }

    async fn shows() -> Fixture {
        Fixture::new(moss_catalog::KIND_SHOWS, "Shows").await
    }

    /// (Re)starts the scheduler over the fixture's database. Calling it after
    /// `shutdown` is a restart.
    fn run_scheduler(&mut self) {
        let scheduler = Arc::new(Scheduler::new(
            Arc::new(tasks::Store::new(self.db.db().clone())),
            tasks::Options {
                clock: Some(self.tclock.clone()),
                flush_interval: Duration(5 * MILLISECOND.0),
                ..tasks::Options::default()
            },
        ));
        register(&scheduler, &self.scanner).expect("register");
        self.starter = Starter::new(Arc::clone(&scheduler), Arc::clone(&self.store));
        let cancel = CancellationToken::new();
        let running = Arc::clone(&scheduler);
        let token = cancel.clone();
        let handle = tokio::spawn(async move {
            let _ = running.run(token).await;
        });
        self.scheduler = Arc::clone(&scheduler);
        if let Ok(mut runs) = self.runs.lock() {
            runs.push((cancel, handle));
        }
        if let Ok(mut schedulers) = self.schedulers.lock() {
            schedulers.push(scheduler);
        }
    }

    /// Closes every scheduler this fixture started, as Go's cleanup does.
    async fn shutdown(&self) {
        let schedulers: Vec<Arc<Scheduler>> = self
            .schedulers
            .lock()
            .map(|mut list| std::mem::take(&mut *list))
            .unwrap_or_default();
        for scheduler in schedulers {
            scheduler.close().await;
        }
        let runs: Vec<(CancellationToken, tokio::task::JoinHandle<()>)> = self
            .runs
            .lock()
            .map(|mut list| std::mem::take(&mut *list))
            .unwrap_or_default();
        for (cancel, handle) in runs {
            cancel.cancel();
            handle.abort();
        }
    }

    async fn stop(&self) {
        self.shutdown().await;
    }

    fn write(&self, rel: &str, content: &str) {
        let path = self.root.join(rel);
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).expect("mkdir");
        }
        std::fs::write(path, content).expect("write");
    }

    fn advance(&self, d: Duration) {
        self.tclock.advance(d);
    }

    fn add_clock(&self, d: Duration) {
        if let Ok(mut clock) = self.clock.lock() {
            *clock = Timestamp(clock.0 + d.0 / 1_000_000);
        }
    }

    fn now(&self) -> Timestamp {
        self.tclock.now()
    }

    async fn scan(&self) -> (Result, tasks::Job) {
        let (result, job) = self.scan_job(&self.lib.id).await;
        assert_eq!(
            job.state,
            JobState::Completed,
            "scan job {}: {:?} ({})",
            job.id,
            job.state,
            job.error
        );
        (result, job)
    }

    async fn scan_job(&self, library_id: &str) -> (Result, tasks::Job) {
        let (job, _) = self
            .starter
            .start(library_id, "")
            .await
            .expect("start scan");
        let finished = self.finish(&job.id).await;
        let result = job_result(self.scheduler.store(), &finished)
            .await
            .expect("job result");
        (result, finished)
    }

    /// Whether the job has pending tasks and every one waits for a future
    /// `run_after`: nothing is running or due.
    async fn backing_off(&self, job_id: &str) -> bool {
        let store = self.scheduler.store();
        let running = store
            .job_tasks(job_id, TaskState::Running, 1)
            .await
            .unwrap_or_default();
        if !running.is_empty() {
            return false;
        }
        let pending = store
            .job_tasks(job_id, TaskState::Pending, 0)
            .await
            .unwrap_or_default();
        let now = self.now();
        pending.iter().all(|task| task.run_after.0 > now.0) && !pending.is_empty()
    }

    /// Waits for the job to leave the active states, moving the scheduler's
    /// clock past a retry backoff when nothing is running.
    ///
    /// The deadline is generous on purpose: this job walks a library and
    /// retries probes, and on Postgres it takes 16-18 s on this machine while a
    /// full suite runs, which is no sign of a hang.
    async fn finish(&self, job_id: &str) -> tasks::Job {
        let deadline = Instant::now() + StdDuration::from_secs(90);
        loop {
            let job = self
                .scheduler
                .store()
                .get_job(job_id)
                .await
                .expect("get job");
            if !job.state.active() {
                return job;
            }
            assert!(
                Instant::now() < deadline,
                "job {job_id} still {:?}",
                job.state
            );
            if self.backing_off(job_id).await {
                self.advance(Duration(10 * MINUTE.0));
            }
            tokio::time::sleep(StdDuration::from_millis(2)).await;
        }
    }

    async fn file(&self, rel: &str) -> moss_catalog::VideoFile {
        let files = self
            .store
            .list_video_files(&self.lib.id)
            .await
            .expect("files");
        files
            .into_iter()
            .find(|file| file.rel_path == rel)
            .unwrap_or_else(|| panic!("no video file {rel:?} in the catalog"))
    }

    async fn episode_files(&self) -> Vec<moss_catalog::VideoFile> {
        self.store
            .list_video_files(&self.lib.id)
            .await
            .expect("files")
    }

    fn hold_walk_at(&self, dir: &str) {
        self.hook.hold_at(dir);
    }

    /// Returns once the engine has counted `n` probes.
    async fn until_probes(&self, n: usize) {
        until(
            &format!("probe {n} to start"),
            &self.engine.probed,
            || async { self.engine.probes() == n },
        )
        .await;
    }

    /// Returns once `cond` holds, checking it after each walked directory.
    async fn until_walked<F, Fut>(&self, what: &str, cond: F)
    where
        F: FnMut() -> Fut,
        Fut: std::future::Future<Output = bool>,
    {
        until(what, &self.hook.walked, cond).await;
    }

    /// Returns once the walk has finished `dir`.
    async fn until_walked_to(&self, dir: &str) {
        self.until_walked(&format!("the walk to reach {dir:?}"), || async {
            self.visited().iter().any(|d| d == dir)
        })
        .await;
    }

    /// Returns once no probe runs: every flight has ended and saved its row.
    async fn until_no_probe_runs(&self) {
        guard(
            "the running probes to end",
            self.scanner.flights.until(|flights| flights.len() == 0),
        )
        .await;
    }

    /// Returns once no task of the job runs and their outcomes are stored.
    async fn until_job_idle(&self, job_id: &str) {
        guard(
            "the job's running tasks to end",
            self.scheduler.until_job_idle(job_id),
        )
        .await;
    }

    fn visited(&self) -> Vec<String> {
        self.hook.visited()
    }

    async fn pending_walk_tasks(&self, job_id: &str) -> Vec<tasks::Task> {
        self.scheduler
            .store()
            .job_tasks(job_id, TaskState::Pending, 0)
            .await
            .expect("pending tasks")
            .into_iter()
            .filter(|task| task.kind == KIND_WALK)
            .collect()
    }

    async fn checkpoint_of(&self, job_id: &str) -> serde_json::Value {
        for task in self.pending_walk_tasks(job_id).await {
            if let Some(checkpoint) = task.checkpoint {
                return checkpoint;
            }
        }
        panic!("no pending walk task");
    }

    async fn last_job_id(&self) -> String {
        let jobs = self.scheduler.store().list_jobs(&[]).await.expect("jobs");
        jobs.last().expect("a job").id.clone()
    }

    async fn probe_task_of(&self, rel: &str) -> tasks::Task {
        let file = self.file(rel).await;
        tasks::Task {
            kind: KIND_PROBE.to_string(),
            key: format!("{}@{}", file.id, file.version),
            payload: Some(serde_json::json!({
                "file_id": file.id,
                "version": file.version,
                "path": file.rel_path,
            })),
            priority: Priority::Normal,
            ..tasks::Task::default()
        }
    }

    fn walk_tree(&self) {
        self.write("A/Alpha (2001).mkv", "1");
        self.write("B/Bravo (2002).mkv", "2");
        self.write("B/Bravo (2002) - 4K.mkv", "22");
        self.write("C/Charlie (2003).mkv", "3");
        self.write("D/Delta (2004).mkv", "4");
    }
}

// --- scan lifecycle ------------------------------------------------------

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn scan_lifecycle() {
    let f = Fixture::movies().await;
    f.write("Dune (2021)/Dune (2021).mkv", "aaaa");
    f.write("Dune (2021)/Dune (2021) - 4K.mkv", "bbbbbbbb");
    f.write("Arrival (2016).mp4", "cc");
    f.write("notes.txt", "not a video");
    f.write(".hidden/Secret (2000).mkv", "hidden");

    // First scan: three videos, two movies (the Dune files are versions of one).
    let (result, _) = f.scan().await;
    expect(
        "first",
        &result,
        Result {
            outcome: OUTCOME_OK.to_string(),
            found: 3,
            added: 3,
            ..Result::default()
        },
    );
    assert_eq!(f.engine.probes(), 3, "probes");
    let dune = f
        .store
        .find_movie(&f.lib.id, "Dune", 2021)
        .await
        .expect("dune");
    f.store
        .find_movie(&f.lib.id, "Arrival", 2016)
        .await
        .expect("arrival");
    let plain = f.file("Dune (2021)/Dune (2021).mkv").await;
    let four_k = f.file("Dune (2021)/Dune (2021) - 4K.mkv").await;
    assert_eq!(plain.owner_id, dune.id);
    assert_eq!(four_k.owner_id, dune.id);
    assert_eq!(four_k.edition, "4K");
    assert_eq!(plain.edition, "");
    assert!(!plain.probed_at.is_zero());
    assert_eq!(plain.container, "matroska");
    assert_eq!(plain.duration_ms, 7_200_000);
    assert!(!plain.media_info.is_empty());
    let tracks = f.store.list_tracks(&plain.id).await.expect("tracks");
    assert_eq!(tracks.len(), 3);
    assert_eq!(tracks[2].width, 1920);
    assert_eq!(tracks[0].channels, 6);
    assert_eq!(tracks[0].language, "eng");
    let library = f.store.get_library(&f.lib.id).await.expect("library");
    assert!(!library.last_scan_at.is_zero(), "last_scan_at not recorded");

    // Nothing changed: no probes, no invalidations.
    let invalidated_before = f.engine.invalidations();
    let (result, _) = f.scan().await;
    expect(
        "unchanged",
        &result,
        Result {
            outcome: OUTCOME_OK.to_string(),
            found: 3,
            unchanged: 3,
            ..Result::default()
        },
    );
    assert!(
        f.engine.invalidated_since(invalidated_before).is_empty(),
        "unchanged scan invalidated"
    );
    assert_eq!(f.engine.probes(), 3);

    // A file is replaced by different content: invalidate, re-probe, same id.
    let invalidated_before = f.engine.invalidations();
    f.write("Arrival (2016).mp4", "a longer replacement");
    let old_version = f.file("Arrival (2016).mp4").await.version;
    let arrival = f.file("Arrival (2016).mp4").await;
    let (result, _) = f.scan().await;
    expect(
        "changed",
        &result,
        Result {
            outcome: OUTCOME_OK.to_string(),
            found: 3,
            updated: 1,
            unchanged: 2,
            ..Result::default()
        },
    );
    let after = f.file("Arrival (2016).mp4").await;
    assert_eq!(after.id, arrival.id);
    assert_ne!(after.version, old_version);
    assert!(!after.probed_at.is_zero());
    let invalidated = f.engine.invalidated_since(invalidated_before);
    assert_eq!(f.engine.probes(), 4);
    assert_eq!(invalidated, vec![arrival.id.clone()]);

    // A file disappears: flagged, not deleted; its movie stays.
    let away = f.root.join("Arrival (2016).mp4");
    let moved = f.root.join("Arrival (2016).mp4.away");
    std::fs::rename(&away, &moved).expect("move away");
    let invalidated_before = f.engine.invalidations();
    let (result, _) = f.scan().await;
    expect(
        "removed",
        &result,
        Result {
            outcome: OUTCOME_OK.to_string(),
            found: 2,
            unchanged: 2,
            removed: 1,
            ..Result::default()
        },
    );
    assert!(f.file("Arrival (2016).mp4").await.removed());
    assert_eq!(
        f.engine.invalidated_since(invalidated_before),
        vec![arrival.id.clone()]
    );
    assert!(f.store.locate(&arrival.id).await.is_err());
    f.store
        .find_movie(&f.lib.id, "Arrival", 2016)
        .await
        .expect("movie lost when its file was removed");

    // The same file comes back untouched: restored without a probe.
    std::fs::rename(&moved, &away).expect("move back");
    let probes_before = f.engine.probes();
    let (result, _) = f.scan().await;
    expect(
        "restored",
        &result,
        Result {
            outcome: OUTCOME_OK.to_string(),
            found: 3,
            unchanged: 2,
            restored: 1,
            ..Result::default()
        },
    );
    assert_eq!(f.engine.probes(), probes_before);
    assert!(!f.file("Arrival (2016).mp4").await.removed());
    let tracks = f.store.list_tracks(&arrival.id).await.expect("tracks");
    assert_eq!(tracks.len(), 3, "tracks lost across remove/restore");
    f.stop().await;
}

/// A failed probe completes its scan immediately, remains scheduled for an
/// idle retry, and does not make a later scan wait when that retry is running.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn scan_probe_failure_is_not_rescanned_but_idle_retried() {
    let f = Fixture::movies().await;
    f.write("Broken (2000).mkv", "xx");
    f.write("Fine (2001).mkv", "yy");
    f.engine.fail("Broken (2000).mkv");

    let (result, first_job) = f.scan().await;
    expect(
        "first",
        &result,
        Result {
            outcome: OUTCOME_PARTIAL.to_string(),
            found: 2,
            added: 2,
            failed: vec![FileError::default()],
            failed_total: 1,
            ..Result::default()
        },
    );
    assert_eq!(result.failed[0].rel_path, "Broken (2000).mkv");
    assert!(!result.failed[0].message.is_empty());
    assert_eq!(result.outcome, OUTCOME_PARTIAL);
    assert_eq!(first_job.state, JobState::Completed);
    let failed_probe = f
        .scheduler
        .store()
        .job_tasks(&first_job.id, TaskState::Failed, 10)
        .await
        .expect("failed probe task")
        .into_iter()
        .find(|task| task.kind == KIND_PROBE)
        .expect("probe failed");
    assert_eq!(failed_probe.attempts, 1, "probe gets one attempt per scan");
    assert!(
        !failed_probe.retry_at.is_zero(),
        "probe keeps its idle retry scheduled"
    );
    assert!(f.file("Broken (2000).mkv").await.probed_at.is_zero());
    assert!(!f.file("Fine (2001).mkv").await.probed_at.is_zero());
    let probes = f.engine.probes();

    // A rescan asks again, but the failed task of this version blocks the new
    // one: no probe runs, and the good file is untouched.
    let result = f.scan().await.0;
    expect(
        "rescan",
        &result,
        Result {
            outcome: OUTCOME_OK.to_string(),
            found: 2,
            updated: 1,
            unchanged: 1,
            ..Result::default()
        },
    );
    assert_eq!(f.engine.probes(), probes);

    // Fixed, and once the idle retry starts, a same-library scan completes
    // without taking ownership of that delayed recovery task.
    f.engine.unfail("Broken (2000).mkv");
    let gate = f.engine.gate_probes();
    f.advance(Duration(25 * HOUR.0));
    f.until_probes(probes + 1).await;
    let (_, retry_scan) = f.scan().await;
    assert_eq!(retry_scan.state, JobState::Completed);
    gate.cancel();
    f.until_no_probe_runs().await;
    assert!(
        !f.file("Broken (2000).mkv").await.probed_at.is_zero(),
        "the idle retry did not probe the file"
    );
    let result = f.scan().await.0;
    expect(
        "settled",
        &result,
        Result {
            outcome: OUTCOME_OK.to_string(),
            found: 2,
            unchanged: 2,
            ..Result::default()
        },
    );
    f.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn scan_unreadable_directory_keeps_its_files() {
    use std::os::unix::fs::PermissionsExt as _;
    if rustix::process::getuid().as_raw() == 0 {
        // Go skips this check when permissions do not apply to root.
        return;
    }
    let f = Fixture::movies().await;
    f.write("Locked/Vault (1999).mkv", "zz");
    f.write("Open (2000).mkv", "oo");
    let (result, _) = f.scan().await;
    expect(
        "first",
        &result,
        Result {
            outcome: OUTCOME_OK.to_string(),
            found: 2,
            added: 2,
            ..Result::default()
        },
    );

    let locked = f.root.join("Locked");
    std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o000)).expect("chmod");
    let result = f.scan().await.0;
    expect(
        "locked",
        &result,
        Result {
            outcome: OUTCOME_PARTIAL.to_string(),
            found: 1,
            unchanged: 1,
            failed: vec![FileError::default()],
            failed_total: 1,
            ..Result::default()
        },
    );
    assert!(
        !f.file("Locked/Vault (1999).mkv").await.removed(),
        "files in an unreadable directory were flagged as removed"
    );
    std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o755)).expect("chmod back");
    f.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn scan_unavailable_root_removes_nothing() {
    let f = Fixture::movies().await;
    f.write("Dune (2021).mkv", "aa");
    f.scan().await;

    let gone = f.root.with_extension("unmounted");
    std::fs::rename(&f.root, &gone).expect("move root");
    let (_, job) = f.scan_job(&f.lib.id).await;
    assert_eq!(job.state, JobState::Failed, "scan of a missing root");
    assert!(!job.error.is_empty(), "failed job carries a message");
    std::fs::rename(&gone, &f.root).expect("restore root");
    assert!(
        !f.file("Dune (2021).mkv").await.removed(),
        "an unavailable root flagged files as removed"
    );
    f.stop().await;
}

/// A root that is there but empty (a mount point with nothing mounted) fails
/// the scan, and every file stays live. Hidden entries do not count.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn scan_empty_root_removes_nothing() {
    let f = Fixture::movies().await;
    f.write("Dune (2021).mkv", "aa");
    f.write("Arrival (2016)/Arrival (2016).mkv", "bb");
    f.scan().await;

    let away = f.root.with_extension("unmounted");
    std::fs::rename(&f.root, &away).expect("move root");
    std::fs::create_dir(&f.root).expect("empty mount point");
    std::fs::write(f.root.join(".DS_Store"), b"").expect("hidden file");
    let (_, job) = f.scan_job(&f.lib.id).await;
    assert_eq!(job.state, JobState::Failed, "scan of an empty root");
    assert!(job.error.contains("is the drive mounted"), "{}", job.error);
    for rel in ["Dune (2021).mkv", "Arrival (2016)/Arrival (2016).mkv"] {
        assert!(!f.file(rel).await.removed(), "{rel} was flagged removed");
    }

    // With the drive back, the next scan finds everything in place.
    std::fs::remove_dir_all(&f.root).expect("drop mount point");
    std::fs::rename(&away, &f.root).expect("restore root");
    let (result, _) = f.scan().await;
    expect(
        "remounted",
        &result,
        Result {
            outcome: OUTCOME_OK.to_string(),
            found: 2,
            unchanged: 2,
            ..Result::default()
        },
    );
    f.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn scan_purges_after_grace_period() {
    let f = Fixture::with_grace(
        moss_catalog::KIND_MOVIES,
        "Films",
        Some(Duration(24 * HOUR.0)),
    )
    .await;
    f.write("Dune (2021).mkv", "aa");
    f.write("Arrival (2016).mkv", "bb");
    f.scan().await;

    std::fs::remove_file(f.root.join("Dune (2021).mkv")).expect("remove");
    let (result, _) = f.scan().await;
    expect(
        "removed",
        &result,
        Result {
            outcome: OUTCOME_OK.to_string(),
            found: 1,
            unchanged: 1,
            removed: 1,
            ..Result::default()
        },
    );

    f.add_clock(Duration(23 * HOUR.0));
    let (result, _) = f.scan().await;
    expect(
        "within grace",
        &result,
        Result {
            outcome: OUTCOME_OK.to_string(),
            found: 1,
            unchanged: 1,
            ..Result::default()
        },
    );
    f.store
        .find_movie(&f.lib.id, "Dune", 2021)
        .await
        .expect("movie purged inside the grace period");

    f.add_clock(Duration(2 * HOUR.0));
    let (result, _) = f.scan().await;
    expect(
        "after grace",
        &result,
        Result {
            outcome: OUTCOME_OK.to_string(),
            found: 1,
            unchanged: 1,
            purged: 1,
            ..Result::default()
        },
    );
    assert!(matches!(
        f.store.find_movie(&f.lib.id, "Dune", 2021).await,
        Err(moss_catalog::Error::NotFound)
    ));
    f.store
        .find_movie(&f.lib.id, "Arrival", 2016)
        .await
        .expect("unrelated movie lost");
    f.stop().await;
}

/// A rename moves the file and its row together (`Store::rename_video_file`),
/// so the next scan finds the file in place: nothing added, nothing removed,
/// no probe, and the file keeps its id.
#[tokio::test]
async fn scan_after_a_rename_finds_the_file_in_place() {
    let f = Fixture::movies().await;
    f.write("Dune (2021)/Dune.2021.1080p.BluRay.x264-GRP.mkv", "aaaa");
    f.write("Arrival (2016).mp4", "cc");
    let (result, _) = f.scan().await;
    assert_eq!(result.added, 2, "first scan");
    let before = f
        .file("Dune (2021)/Dune.2021.1080p.BluRay.x264-GRP.mkv")
        .await;
    let probes = f.engine.probes();

    let new = "Dune (2021)/Dune (2021) Bluray-1080p.mkv";
    std::fs::rename(
        f.root
            .join("Dune (2021)/Dune.2021.1080p.BluRay.x264-GRP.mkv"),
        f.root.join(new),
    )
    .expect("rename on disk");
    let saved = f
        .store
        .rename_video_file(&before.id, &before.rel_path, new)
        .await
        .expect("rename row");
    assert!(saved);

    let (result, _) = f.scan().await;
    expect(
        "after rename",
        &result,
        Result {
            outcome: OUTCOME_OK.to_string(),
            found: 2,
            unchanged: 2,
            ..Result::default()
        },
    );
    assert_eq!(f.engine.probes(), probes, "no re-probe");
    let after = f.file(new).await;
    assert_eq!(after.id, before.id);
    assert!(after.removed_at.is_zero());
}

/// A row stamped with the old version form (`{size}-{mtime}-{dev}-{ino}`) is
/// the same file when size and mtime match: the scan rewrites the version and
/// does not invalidate or probe again. Device and inode numbers change on a
/// FUSE remount, so they are no longer part of the version.
#[tokio::test]
async fn scan_rewrites_an_old_version_without_a_probe() {
    let f = Fixture::movies().await;
    f.write("Dune (2021).mkv", "aaaa");
    let (result, _) = f.scan().await;
    assert_eq!(result.added, 1, "first scan");
    let before = f.file("Dune (2021).mkv").await;
    assert_eq!(before.version.split('-').count(), 2, "{}", before.version);
    let legacy = format!("{}-66306-4242", before.version);
    f.db.db()
        .query("UPDATE video_files SET version = ? WHERE id = ?")
        .bind(legacy)
        .bind(before.id.clone())
        .execute(f.db.db())
        .await
        .expect("set legacy version");
    let probes = f.engine.probes();
    let invalidated_before = f.engine.invalidations();

    let (result, _) = f.scan().await;
    expect(
        "legacy version",
        &result,
        Result {
            outcome: OUTCOME_OK.to_string(),
            found: 1,
            unchanged: 1,
            ..Result::default()
        },
    );
    assert_eq!(f.engine.probes(), probes, "no re-probe");
    assert!(f.engine.invalidated_since(invalidated_before).is_empty());
    let after = f.file("Dune (2021).mkv").await;
    assert_eq!(after.version, before.version, "rewritten to the new form");
    assert!(!after.probed_at.is_zero());

    // A legacy row whose size differs is a changed file.
    f.db.db()
        .query("UPDATE video_files SET version = ? WHERE id = ?")
        .bind("3-1-2-3".to_string())
        .bind(before.id.clone())
        .execute(f.db.db())
        .await
        .expect("set legacy version");
    let (result, _) = f.scan().await;
    assert_eq!(result.updated, 1, "probed again");
}

/// A panic in the engine fails that file's task (after its attempts), not the
/// process, and the other file is probed.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn scan_survives_probe_panic() {
    let f = Fixture::movies().await;
    f.write("Evil (2000).mkv", "xx");
    f.write("Fine (2001).mkv", "yy");
    f.engine.panic_on("Evil (2000).mkv");

    let result = f.scan().await.0;
    if result.added != 2 || result.failed.len() != 1 {
        panic!("Result = {result:?}");
    }
    assert_eq!(result.failed[0].rel_path, "Evil (2000).mkv");
    assert!(f.file("Evil (2000).mkv").await.probed_at.is_zero());
    assert!(!f.file("Fine (2001).mkv").await.probed_at.is_zero());
    f.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn scan_reports_walk_progress() {
    let f = Fixture::movies().await;
    f.write("Dune (2021).mkv", "aa");
    f.write("Sub/Arrival (2016).mkv", "bb");
    let (_, job) = f.scan_job(&f.lib.id).await;

    let progress: Progress = serde_json::from_str(job.progress.as_ref().expect("progress").get())
        .expect("progress json");
    assert_eq!(progress.phase, "walked");
    assert_eq!(progress.found, 2);
    // The walk and two probes.
    assert_eq!(job.tasks_failed, 0);
    assert_eq!(job.tasks_done, 3);
    f.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn scan_failed_list_is_capped() {
    let f = Fixture::movies().await;
    let files = MAX_FAILED + 5;
    for i in 0..files {
        let rel = format!("Broken ({i:04}).mkv");
        f.write(&rel, "xx");
        f.engine.fail(&rel);
    }

    let result = f.scan().await.0;
    assert_eq!(result.failed.len(), MAX_FAILED);
    assert_eq!(result.failed_total, files as i64);
    assert_eq!(result.outcome, OUTCOME_ALL_FAILED);
    let text = serde_json::to_string(&result).expect("json");
    assert!(
        text.contains(&format!(r#""failed_total":{files}"#)),
        "{text}"
    );
    f.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn scan_accepts_shows_libraries() {
    let f = Fixture::shows().await;
    f.write("Show (2020)/Season 1/Show - S01E01.mkv", "aa");
    let (result, _) = f.scan().await;
    expect(
        "shows",
        &result,
        Result {
            outcome: OUTCOME_OK.to_string(),
            found: 1,
            added: 1,
            ..Result::default()
        },
    );
    assert!(matches!(
        f.starter.start("nope", "").await,
        Err(moss_catalog::Error::NotFound)
    ));
    f.stop().await;
}

// --- scan tasks ----------------------------------------------------------

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn start_scan_promotes_active_job() {
    let f = Fixture::movies().await;
    f.write("Dune (2021).mkv", "aa");
    f.hold_walk_at("");

    assert!(f.starter.start_timed(&f.lib.id).await.expect("start timed"));
    f.until_walked("the walk to start", || async { !f.visited().is_empty() })
        .await;
    let active = f
        .scheduler
        .store()
        .list_jobs(&[JobState::Queued, JobState::Running])
        .await
        .expect("jobs");
    assert_eq!(active.len(), 1, "want one normal job made by the system");
    assert_eq!(active[0].priority, Priority::Normal);
    assert_eq!(active[0].created_by, "");

    assert!(
        !f.starter
            .start_timed(&f.lib.id)
            .await
            .expect("timed on active"),
        "StartTimed on an active scan must not start one"
    );
    let (job, promoted) = f.starter.start(&f.lib.id, "user-1").await.expect("start");
    assert!(promoted);
    assert_eq!(job.id, active[0].id);
    assert_eq!(job.priority, Priority::Requested);
    let (again, promoted) = f.starter.start(&f.lib.id, "user-2").await.expect("start");
    assert!(promoted);
    assert_eq!(again.id, job.id);
    assert_eq!(again.priority, Priority::Requested);
    assert!(!f
        .starter
        .start_timed(&f.lib.id)
        .await
        .expect("timed after promotion"));
    let stored = f.scheduler.store().get_job(&job.id).await.expect("job");
    assert_eq!(
        stored.priority,
        Priority::Requested,
        "a timed start lowered it"
    );
    let active = f
        .scheduler
        .store()
        .list_jobs(&[JobState::Queued, JobState::Running])
        .await
        .expect("jobs");
    assert_eq!(active.len(), 1, "active scan jobs");

    // Releasing the hold lets the scan finish; the library can be scanned again.
    // Releasing the hold lets the scan finish; the library can be scanned again.
    f.scheduler.cancel_job(&job.id).await.expect("cancel");
    f.finish(&job.id).await;
    let (fresh, promoted) = f.starter.start(&f.lib.id, "").await.expect("start after");
    assert!(!promoted);
    assert_ne!(fresh.id, job.id);
    f.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn scans_of_different_libraries_are_independent() {
    let f = Fixture::movies().await;
    f.write("Dune (2021).mkv", "aa");
    let mut other = moss_catalog::Library {
        name: "Other".to_string(),
        kind: moss_catalog::KIND_MOVIES.to_string(),
        storage_type: "local".to_string(),
        root_path: tempfile::tempdir()
            .expect("dir")
            .keep()
            .to_string_lossy()
            .into_owned(),
        ..moss_catalog::Library::default()
    };
    f.store.create_library(&mut other).await.expect("library");
    let (a, _) = f.starter.start(&f.lib.id, "").await.expect("start a");
    let (b, promoted) = f.starter.start(&other.id, "").await.expect("start b");
    assert!(!promoted);
    assert_ne!(a.id, b.id);
    f.finish(&a.id).await;
    f.finish(&b.id).await;
    f.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn cancel_scan_job() {
    let f = Fixture::movies().await;
    f.write("Dune (2021).mkv", "aa");
    let gate = f.engine.gate_probes(); // never released
    let (job, _) = f.starter.start(&f.lib.id, "").await.expect("start");
    f.until_probes(1).await;
    f.scheduler.cancel_job(&job.id).await.expect("cancel");
    let done = f.finish(&job.id).await;
    assert_eq!(done.state, JobState::Canceled);
    let (_, promoted) = f.starter.start(&f.lib.id, "").await.expect("start after");
    assert!(!promoted);
    gate.cancel();
    f.stop().await;
}

/// The probe handler checks that its work is still needed when it runs (the
/// task may have waited in the queue for a long time) and does nothing when it
/// is not.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn probe_rechecks_before_running() {
    let f = Fixture::movies().await;
    f.write("Broken (2000).mkv", "xx");
    f.engine.fail("Broken (2000).mkv"); // the scan leaves it unprobed
    f.write("Fine (2001).mkv", "yy");
    f.scan().await;
    f.engine.unfail("Broken (2000).mkv");
    let token = CancellationToken::new();

    async fn run(
        f: &Fixture,
        name: &str,
        task: tasks::Task,
        want: usize,
        token: &CancellationToken,
    ) {
        let before = f.engine.probes();
        super::probe::probe(&f.scanner, task, token)
            .await
            .unwrap_or_else(|e| panic!("{name}: {e}"));
        assert_eq!(f.engine.probes() - before, want, "{name}");
    }

    run(
        &f,
        "already probed at this version",
        f.probe_task_of("Fine (2001).mkv").await,
        0,
        &token,
    )
    .await;

    let mut gone = f.probe_task_of("Fine (2001).mkv").await;
    gone.payload = Some(serde_json::json!({
        "file_id": "no-such-file",
        "version": "v",
        "path": "x",
    }));
    run(&f, "file row gone", gone, 0, &token).await;

    let broken = f.file("Broken (2000).mkv").await;
    let mut stale = f.probe_task_of("Broken (2000).mkv").await;
    stale.payload = Some(serde_json::json!({
        "file_id": broken.id,
        "version": "an-older-version",
        "path": "x",
    }));
    run(&f, "version superseded", stale, 0, &token).await;
    assert!(f.file("Broken (2000).mkv").await.probed_at.is_zero());

    f.store
        .mark_file_removed(&broken.id, Timestamp::now())
        .await
        .expect("mark removed");
    run(
        &f,
        "file removed",
        f.probe_task_of("Broken (2000).mkv").await,
        0,
        &token,
    )
    .await;
    f.store
        .mark_file_restored(&broken.id)
        .await
        .expect("restore");

    run(
        &f,
        "still needed",
        f.probe_task_of("Broken (2000).mkv").await,
        1,
        &token,
    )
    .await;
    let got = f.file("Broken (2000).mkv").await;
    assert!(!got.probed_at.is_zero());
    assert_eq!(got.container, "matroska");
    let tracks = f.store.list_tracks(&broken.id).await.expect("tracks");
    assert_eq!(tracks.len(), 3);
    f.stop().await;
}

/// `probe_now` probes a file the scan left unprobed and saves the result; a
/// file that already has one is returned without asking the engine; a failure
/// leaves the row unprobed and is remembered for a while, after which the next
/// play tries again.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn probe_now() {
    let f = Fixture::movies().await;
    f.write("Broken (2000).mkv", "xx");
    f.engine.fail("Broken (2000).mkv");
    f.write("Fine (2001).mkv", "yy");
    f.scan().await;
    let broken = f.file("Broken (2000).mkv").await;
    let fine = f.file("Fine (2001).mkv").await;

    let before = f.engine.probes();
    assert!(
        super::probe::probe_now(&f.scanner, &broken.id)
            .await
            .is_err(),
        "ProbeNow of a file the engine refuses returned no error"
    );
    assert!(f.file("Broken (2000).mkv").await.probed_at.is_zero());
    assert!(
        super::probe::probe_now(&f.scanner, &broken.id)
            .await
            .is_err(),
        "the remembered failure was not returned"
    );
    assert_eq!(
        f.engine.probes() - before,
        1,
        "the failure was probed again"
    );

    f.engine.unfail("Broken (2000).mkv");
    f.scanner.flights.forget_failures();
    let got = super::probe::probe_now(&f.scanner, &broken.id)
        .await
        .expect("probe now");
    assert!(!got.probed_at.is_zero());
    assert!(!got.media_info.is_empty());
    assert_eq!(got.container, "matroska");
    assert!(!f.file("Broken (2000).mkv").await.probed_at.is_zero());
    let tracks = f.store.list_tracks(&broken.id).await.expect("tracks");
    assert_eq!(tracks.len(), 3);
    let after_broken = f.engine.probes();
    assert_eq!(after_broken - before, 2);

    super::probe::probe_now(&f.scanner, &fine.id)
        .await
        .expect("probe now fine");
    assert_eq!(f.engine.probes(), after_broken);
    f.stop().await;
}

/// A probe error the parser says is final is permanent: one attempt, no
/// backoff.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn probe_unsupported_format_is_permanent() {
    let f = Fixture::movies().await;
    f.write("Broken (2000).mkv", "xx");
    f.engine.fail("Broken (2000).mkv");
    f.scan().await;

    let job_id = f.last_job_id().await;
    let failed = f
        .scheduler
        .store()
        .job_tasks(&job_id, TaskState::Failed, 0)
        .await
        .expect("failed tasks");
    assert_eq!(failed.len(), 1, "one failed task");
    assert_eq!(failed[0].attempts, 1, "permanent: no retry");
    assert!(!failed[0].retry_at.is_zero(), "an idle retry is due");
    assert_eq!(f.engine.probes(), 1);
    f.stop().await;
}

/// A file that changes between its probe task being queued and the probe
/// finishing is probed again at its new version, and the old result is dropped.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn version_supersession_during_probe() {
    let f = Fixture::movies().await;
    f.write("Dune (2021).mkv", "aa");
    let gate = f.engine.gate_probes();

    let (job, _) = f.starter.start(&f.lib.id, "").await.expect("start");
    f.until_probes(1).await;
    // The walk queued the probe and may still run; while it runs, a new
    // start is covered by it and walks nothing again.
    guard(
        "the first walk to end",
        f.scheduler.until_kind_idle(&job.id, KIND_WALK),
    )
    .await;
    let v1 = f.file("Dune (2021).mkv").await;

    f.write("Dune (2021).mkv", "a much longer replacement");
    let (again, promoted) = f.starter.start(&f.lib.id, "").await.expect("start");
    assert!(promoted);
    assert_eq!(again.id, job.id);
    // The walk saves a directory's files before it reports the directory.
    f.until_walked("the walk to see the new version", || async {
        f.file("Dune (2021).mkv").await.version != v1.version
    })
    .await;
    gate.cancel();
    f.finish(&job.id).await;

    let got = f.file("Dune (2021).mkv").await;
    assert_eq!(got.id, v1.id);
    assert_ne!(got.version, v1.version);
    assert!(!got.probed_at.is_zero());
    assert_eq!(f.engine.probes(), 2, "old version discarded, new probed");
    assert_eq!(f.engine.invalidated_since(0), vec![v1.id]);
    f.stop().await;
}

// --- walk resume ---------------------------------------------------------

/// Pausing a scan mid-walk saves a checkpoint; resuming continues after the
/// last finished directory with the same scan id and counters, and the files
/// of the finished directories are not indexed again.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn walk_resumes_from_checkpoint() {
    let f = Fixture::movies().await;
    f.walk_tree();
    f.hold_walk_at("B");

    let (job, _) = f.starter.start(&f.lib.id, "").await.expect("start");
    f.until_walked_to("B").await;
    f.scheduler.pause_job(&job.id).await.expect("pause");
    f.until_job_idle(&job.id).await;
    assert!(
        !f.pending_walk_tasks(&job.id).await.is_empty(),
        "the walk was not requeued"
    );
    let cp = f.checkpoint_of(&job.id).await;
    assert_eq!(cp["last"], "B");
    assert!(cp["scan_id"].as_str().is_some_and(|id| !id.is_empty()));
    assert_eq!(cp["result"]["found"], 3);
    assert_eq!(cp["result"]["added"], 3);
    assert_eq!(f.visited(), vec!["", "A", "B"]);

    f.scheduler.resume_job(&job.id).await.expect("resume");
    let done = f.finish(&job.id).await;
    assert_eq!(done.state, JobState::Completed, "{}", done.error);
    assert_eq!(f.visited(), vec!["", "A", "B", "C", "D"]);
    let result = job_result(f.scheduler.store(), &done)
        .await
        .expect("result");
    expect(
        "resumed",
        &result,
        Result {
            outcome: OUTCOME_OK.to_string(),
            found: 5,
            added: 5,
            ..Result::default()
        },
    );
    for rel in ["A/Alpha (2001).mkv", "D/Delta (2004).mkv"] {
        let got = f.file(rel).await;
        assert!(!got.removed(), "{rel} removed");
        assert!(!got.probed_at.is_zero(), "{rel} unprobed");
    }
    assert_eq!(f.engine.probes(), 5, "one probe per file");
    f.stop().await;
}

/// The removed-files pass uses the scan id kept across the resume: a file the
/// walk saw before the interruption is not flagged, one that vanished from the
/// part still to walk is.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn removed_files_pass_after_resume() {
    let f = Fixture::movies().await;
    f.walk_tree();
    f.scan().await;
    f.engine.clear_invalidated();

    f.hold_walk_at("B");
    let (job, _) = f.starter.start(&f.lib.id, "").await.expect("start");
    f.until_walked_to("B").await;
    f.scheduler.pause_job(&job.id).await.expect("pause");
    f.until_job_idle(&job.id).await;
    assert_eq!(
        f.pending_walk_tasks(&job.id).await.len(),
        1,
        "the walk did not stop"
    );

    // While paused: one file vanishes from the part not yet walked, one from
    // the part already walked.
    let gone = "D/Delta (2004).mkv";
    let walked = "A/Alpha (2001).mkv";
    for rel in [gone, walked] {
        std::fs::remove_file(f.root.join(rel)).expect("remove");
    }
    f.scheduler.resume_job(&job.id).await.expect("resume");
    let done = f.finish(&job.id).await;
    let result = job_result(f.scheduler.store(), &done)
        .await
        .expect("result");
    // Found counts the three files seen before the pause and C after it; D is
    // gone, and A, stamped before the pause, is left for the next scan.
    expect(
        "resumed",
        &result,
        Result {
            outcome: OUTCOME_OK.to_string(),
            found: 4,
            unchanged: 4,
            removed: 1,
            ..Result::default()
        },
    );
    assert!(
        f.file(gone).await.removed(),
        "{gone} was not flagged removed"
    );
    assert!(
        !f.file(walked).await.removed(),
        "{walked} was flagged although the interrupted scan had seen it"
    );
    assert_eq!(
        f.engine.invalidated_since(0),
        vec![f.file(gone).await.id],
        "invalidated"
    );

    // The next scan, with a new id, catches the other one.
    let (result, _) = f.scan().await;
    expect(
        "next scan",
        &result,
        Result {
            outcome: OUTCOME_OK.to_string(),
            found: 3,
            unchanged: 3,
            removed: 1,
            ..Result::default()
        },
    );
    assert!(f.file(walked).await.removed());
    f.stop().await;
}

/// A restart (the scheduler closed and a new one run on the same database)
/// resumes the walk from its checkpoint like a pause does.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn walk_resumes_after_restart() {
    let mut f = Fixture::movies().await;
    f.walk_tree();
    f.hold_walk_at("C");

    let (job, _) = f.starter.start(&f.lib.id, "").await.expect("start");
    f.until_walked_to("C").await;
    // Closing the scheduler returns the walk to pending with its checkpoint
    // before it returns; the next scheduler may pick the walk up at once.
    f.shutdown().await;
    assert!(
        f.pending_walk_tasks(&job.id)
            .await
            .iter()
            .any(|task| task.checkpoint.is_some()),
        "the walk was not requeued with a checkpoint"
    );
    f.run_scheduler();

    let done = f.finish(&job.id).await;
    assert_eq!(done.state, JobState::Completed, "{}", done.error);
    assert_eq!(f.visited(), vec!["", "A", "B", "C", "D"]);
    let result = job_result(f.scheduler.store(), &done)
        .await
        .expect("result");
    expect(
        "restarted",
        &result,
        Result {
            outcome: OUTCOME_OK.to_string(),
            found: 5,
            added: 5,
            ..Result::default()
        },
    );
    f.stop().await;
}

// --- shows ---------------------------------------------------------------

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn scan_show_lifecycle() {
    let f = Fixture::shows().await;
    const WIRE_E1: &str = "The Wire (2002)/Season 1/The Wire - S01E01 - The Target.mkv";
    const WIRE_E2: &str = "The Wire (2002)/Season 1/The Wire - S01E02 - The Detail.mkv";
    const WIRE_S2: &str = "The Wire (2002)/Season 2/The Wire - S02E01 - Ebb Tide.mkv";
    const OTHER: &str = "Other Show/Season 1/other.show.1x01.mkv";
    f.write(WIRE_E1, "aaaa");
    f.write(WIRE_E2, "bbbbbbbb");
    f.write(WIRE_S2, "cc");
    f.write(OTHER, "dd");
    f.write("notes.txt", "not a video");
    f.write(".hidden/Secret - S01E01.mkv", "hidden");

    // First scan: one series with two seasons plus another series.
    let (result, _) = f.scan().await;
    expect(
        "first",
        &result,
        Result {
            outcome: OUTCOME_OK.to_string(),
            found: 4,
            added: 4,
            ..Result::default()
        },
    );
    assert_eq!(f.engine.probes(), 4);
    let wire = f
        .store
        .find_series(&f.lib.id, "The Wire", 2002)
        .await
        .expect("the wire");
    assert_eq!(wire.sort_title, "wire");
    assert_eq!(wire.match_status, moss_catalog::MATCH_UNMATCHED);
    f.store
        .find_series(&f.lib.id, "Other Show", 0)
        .await
        .expect("other show");
    let seasons = f.store.list_seasons(&wire.id).await.expect("seasons");
    assert_eq!(seasons.len(), 2);
    assert_eq!(seasons[0].number, 1);
    assert_eq!(seasons[1].number, 2);
    let episodes = f
        .store
        .list_episodes(&seasons[0].id)
        .await
        .expect("episodes");
    assert_eq!(episodes.len(), 2);
    assert_eq!(episodes[0].number, 1);
    assert_eq!(episodes[1].number, 2);
    assert_eq!(episodes[0].series_id, wire.id);
    assert_eq!(episodes[0].season_id, seasons[0].id);

    let e1 = f.file(WIRE_E1).await;
    assert_eq!(e1.owner_kind, moss_catalog::OWNER_EPISODE);
    assert_eq!(e1.owner_id, episodes[0].id);
    assert_eq!(e1.edition, "");
    assert!(!e1.probed_at.is_zero());
    assert_eq!(e1.container, "matroska");
    assert_eq!(e1.duration_ms, 7_200_000);
    assert!(!e1.media_info.is_empty());
    let files = f
        .store
        .list_episode_files(&episodes[0].id)
        .await
        .expect("episode files");
    assert_eq!(files.len(), 1);
    assert_eq!(files[0].id, e1.id);
    let tracks = f.store.list_tracks(&e1.id).await.expect("tracks");
    assert_eq!(tracks.len(), 3);
    let library = f.store.get_library(&f.lib.id).await.expect("library");
    assert!(!library.last_scan_at.is_zero());

    // Nothing changed: no probes, no new records, no invalidations.
    let invalidated_before = f.engine.invalidations();
    let (result, _) = f.scan().await;
    expect(
        "unchanged",
        &result,
        Result {
            outcome: OUTCOME_OK.to_string(),
            found: 4,
            unchanged: 4,
            ..Result::default()
        },
    );
    assert!(f.engine.invalidated_since(invalidated_before).is_empty());
    assert_eq!(f.engine.probes(), 4);
    let series = f.store.list_series(&f.lib.id).await.expect("series");
    assert_eq!(series.len(), 2);

    // A file is replaced by different content: invalidate, re-probe, same ids.
    let invalidated_before = f.engine.invalidations();
    let old_version = f.file(WIRE_E2).await.version;
    let before = f.file(WIRE_E2).await;
    f.write(WIRE_E2, "a longer replacement");
    let (result, _) = f.scan().await;
    expect(
        "changed",
        &result,
        Result {
            outcome: OUTCOME_OK.to_string(),
            found: 4,
            updated: 1,
            unchanged: 3,
            ..Result::default()
        },
    );
    let after = f.file(WIRE_E2).await;
    assert_eq!(after.id, before.id);
    assert_eq!(after.owner_id, before.owner_id);
    assert_ne!(after.version, old_version);
    assert!(!after.probed_at.is_zero());
    assert_eq!(f.engine.probes(), 5);
    assert_eq!(
        f.engine.invalidated_since(invalidated_before),
        vec![before.id.clone()]
    );

    // A file disappears: flagged, not deleted; the series and episodes stay.
    let s2 = f.file(WIRE_S2).await;
    let away = f.root.join(WIRE_S2);
    let moved = f.root.join(format!("{WIRE_S2}.away"));
    std::fs::rename(&away, &moved).expect("move away");
    let invalidated_before = f.engine.invalidations();
    let (result, _) = f.scan().await;
    expect(
        "removed",
        &result,
        Result {
            outcome: OUTCOME_OK.to_string(),
            found: 3,
            unchanged: 3,
            removed: 1,
            ..Result::default()
        },
    );
    assert!(f.file(WIRE_S2).await.removed());
    assert_eq!(
        f.engine.invalidated_since(invalidated_before),
        vec![s2.id.clone()]
    );
    assert!(f.store.locate(&s2.id).await.is_err());
    f.store.get_series(&wire.id).await.expect("series kept");
    f.store
        .get_episode(&s2.owner_id)
        .await
        .expect("episode kept");

    // The same file comes back untouched: restored without a probe.
    std::fs::rename(&moved, &away).expect("move back");
    let probes_before = f.engine.probes();
    let (result, _) = f.scan().await;
    expect(
        "restored",
        &result,
        Result {
            outcome: OUTCOME_OK.to_string(),
            found: 4,
            unchanged: 3,
            restored: 1,
            ..Result::default()
        },
    );
    assert_eq!(f.engine.probes(), probes_before);
    assert!(!f.file(WIRE_S2).await.removed());
    let tracks = f.store.list_tracks(&s2.id).await.expect("tracks");
    assert_eq!(tracks.len(), 3, "tracks lost across remove/restore");
    f.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn scan_show_multi_episode_and_skipped_files() {
    let f = Fixture::shows().await;
    const FIRST: &str = "Show (2020)/Season 1/Show - S01E01E02 - Pilot.mkv";
    const SECOND: &str = "Show (2020)/Season 1/Show - S01E03-E04 - Two Parter.mkv";
    const EXTRAS: &str = "Show (2020)/Season 1/behind the scenes.mkv";
    const NO_TITLE: &str = "S01E01.mkv";
    f.write(FIRST, "aa");
    f.write(SECOND, "bb");
    f.write(EXTRAS, "cc");
    f.write(NO_TITLE, "dd");

    // The two multi-episode files are indexed; the extra without an episode
    // marker and the episode without a discernible series title are skipped.
    let (result, _) = f.scan().await;
    expect(
        "first",
        &result,
        Result {
            outcome: OUTCOME_OK.to_string(),
            found: 4,
            added: 2,
            ..Result::default()
        },
    );
    assert_eq!(f.engine.probes(), 2);
    let files = f.episode_files().await;
    assert_eq!(files.len(), 2, "video files");
    for file in &files {
        assert_ne!(file.rel_path, EXTRAS);
        assert_ne!(file.rel_path, NO_TITLE);
    }

    let show = f
        .store
        .find_series(&f.lib.id, "Show", 2020)
        .await
        .expect("show");
    let seasons = f.store.list_seasons(&show.id).await.expect("seasons");
    assert_eq!(seasons.len(), 1);
    let episodes = f
        .store
        .list_episodes(&seasons[0].id)
        .await
        .expect("episodes");
    assert_eq!(episodes.len(), 4);

    // One video file row per multi-episode file, owned by its first episode.
    assert_eq!(f.file(FIRST).await.owner_id, episodes[0].id);
    assert_eq!(f.file(SECOND).await.owner_id, episodes[2].id);
    assert_eq!(
        f.store
            .list_episode_files(&episodes[0].id)
            .await
            .expect("files")
            .len(),
        1
    );
    assert_eq!(
        f.store
            .list_episode_files(&episodes[1].id)
            .await
            .expect("files")
            .len(),
        0,
        "episode 2 has no file (the file belongs to episode 1)"
    );

    // Skipped files are still on disk and are still seen, but nothing is
    // created for them on later scans either.
    let (result, _) = f.scan().await;
    expect(
        "settled",
        &result,
        Result {
            outcome: OUTCOME_OK.to_string(),
            found: 4,
            unchanged: 2,
            ..Result::default()
        },
    );
    let series = f.store.list_series(&f.lib.id).await.expect("series");
    assert_eq!(series.len(), 1);
    f.stop().await;
}

/// A file named in the episode order the series does not use links to the
/// row whose other-order place it names, in both directions, and makes no
/// stray season.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn scan_show_links_a_file_named_in_the_other_order() {
    let f = Fixture::shows().await;
    // Two shows: "Aired" in seasons order (2 + 1), "Flat" in absolute order
    // (one season of 3). Both air 2 + 1 elsewhere.
    let aired = moss_catalog::testing::series(&f.store, &f.lib, "Aired", 2020).await;
    let flat = moss_catalog::testing::series(&f.store, &f.lib, "Flat", 2020).await;
    let set_alt = |id: String, s: i64, n: i64| {
        let db = f.db.db().clone();
        async move {
            db.query("UPDATE episodes SET alt_season = ?, alt_number = ? WHERE id = ?")
                .bind(s)
                .bind(n)
                .bind(id)
                .execute(&db)
                .await
                .expect("alt");
        }
    };
    let a1 = moss_catalog::testing::season(&f.store, &aired, 1).await;
    let a2 = moss_catalog::testing::season(&f.store, &aired, 2).await;
    for n in 1..=2 {
        let e = moss_catalog::testing::episode(&f.store, &a1, n, "").await;
        set_alt(e.id, 1, n).await;
    }
    let aired_third = moss_catalog::testing::episode(&f.store, &a2, 1, "").await;
    set_alt(aired_third.id.clone(), 1, 3).await;
    let f1 = moss_catalog::testing::season(&f.store, &flat, 1).await;
    let mut flat_third = String::new();
    for n in 1..=3 {
        let e = moss_catalog::testing::episode(&f.store, &f1, n, "").await;
        let (s, m) = if n <= 2 { (1, n) } else { (2, 1) };
        set_alt(e.id.clone(), s, m).await;
        flat_third = e.id;
    }
    const AIRED: &str = "Aired (2020)/Season 1/Aired - S01E03.mkv";
    const FLAT: &str = "Flat (2020)/Season 2/Flat - S02E01.mkv";
    f.write(AIRED, "aa");
    f.write(FLAT, "bb");
    f.scan().await;
    assert_eq!(f.file(AIRED).await.owner_id, aired_third.id);
    assert_eq!(f.file(FLAT).await.owner_id, flat_third);
    let numbers =
        |seasons: Vec<moss_catalog::Season>| seasons.iter().map(|s| s.number).collect::<Vec<_>>();
    assert_eq!(
        numbers(f.store.list_seasons(&aired.id).await.unwrap()),
        vec![1, 2]
    );
    assert_eq!(
        numbers(f.store.list_seasons(&flat.id).await.unwrap()),
        vec![1],
        "no stray season 2"
    );
    assert_eq!(
        f.store.list_episodes(&a1.id).await.unwrap().len(),
        2,
        "no stray S01E03"
    );
    f.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn scan_show_purges_after_grace_period() {
    let f = Fixture::with_grace(
        moss_catalog::KIND_SHOWS,
        "Shows",
        Some(Duration(24 * HOUR.0)),
    )
    .await;
    const REL: &str = "Show (2020)/Season 1/Show - S01E01.mkv";
    f.write(REL, "aa");
    f.scan().await;
    let file = f.file(REL).await;
    let series = f
        .store
        .find_series(&f.lib.id, "Show", 2020)
        .await
        .expect("series");

    std::fs::remove_file(f.root.join(REL)).expect("remove");
    let (result, _) = f.scan().await;
    expect(
        "removed",
        &result,
        Result {
            outcome: OUTCOME_OK.to_string(),
            found: 0,
            removed: 1,
            ..Result::default()
        },
    );

    f.add_clock(Duration(23 * HOUR.0));
    let (result, _) = f.scan().await;
    expect(
        "within grace",
        &result,
        Result {
            outcome: OUTCOME_OK.to_string(),
            ..Result::default()
        },
    );
    f.store
        .get_video_file(&file.id)
        .await
        .expect("file purged inside the grace period");

    f.add_clock(Duration(2 * HOUR.0));
    let (result, _) = f.scan().await;
    expect(
        "after grace",
        &result,
        Result {
            outcome: OUTCOME_OK.to_string(),
            purged: 1,
            ..Result::default()
        },
    );
    assert!(matches!(
        f.store.get_video_file(&file.id).await,
        Err(moss_catalog::Error::NotFound)
    ));
    // The emptied owner chain goes with the file: no episode, no season, no
    // series.
    assert!(matches!(
        f.store.get_episode(&file.owner_id).await,
        Err(moss_catalog::Error::NotFound)
    ));
    let seasons = f.store.list_seasons(&series.id).await.expect("seasons");
    assert_eq!(seasons.len(), 0);
    assert!(matches!(
        f.store.get_series(&series.id).await,
        Err(moss_catalog::Error::NotFound)
    ));
    f.stop().await;
}

// --- result readers ------------------------------------------------------

/// `job_result` merges the walk's counters with the failed probe tasks.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn job_result_reads_failed_tasks() {
    let f = Fixture::movies().await;
    f.write("A (2001).mkv", "1");
    f.write("B (2002).mkv", "2");
    f.engine.fail("B (2002).mkv");
    let (result, job) = f.scan_job(&f.lib.id).await;
    assert_eq!(job.tasks_failed, 1);
    expect(
        "result",
        &result,
        Result {
            outcome: OUTCOME_PARTIAL.to_string(),
            found: 2,
            added: 2,
            failed: vec![FileError::default()],
            failed_total: 1,
            ..Result::default()
        },
    );
    assert_eq!(result.failed[0].rel_path, "B (2002).mkv");
    f.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn failed_probes_lists_failures_by_file() {
    let f = Fixture::movies().await;
    f.write("A (2001).mkv", "1");
    f.write("B (2002).mkv", "2");
    f.engine.fail("B (2002).mkv");
    f.scan().await;

    let got = failed_probes(f.scheduler.store())
        .await
        .expect("failed probes");
    assert_eq!(got.len(), 1, "want one");
    let bad = f.file("B (2002).mkv").await;
    let probe = got.get(&bad.id).expect("the file's failure");
    assert_eq!(probe.version, bad.version);
    assert!(!probe.error.is_empty());
    assert_eq!(probe.attempts, 1);
    assert!(!probe.task_id.is_empty());
    assert!(!probe.at.is_zero());
    f.stop().await;
}

// --- the timer -----------------------------------------------------------

struct FakeLister {
    libs: Vec<moss_catalog::Library>,
}

#[async_trait]
impl LibraryLister for FakeLister {
    async fn list_libraries(&self) -> moss_catalog::Result<Vec<moss_catalog::Library>> {
        Ok(self.libs.clone())
    }
}

#[derive(Default)]
struct FakeStarter {
    ids: Mutex<Vec<String>>,
    error_for: Mutex<Vec<String>>,
    busy: std::sync::atomic::AtomicBool,
    start: Mutex<Option<tokio::sync::mpsc::UnboundedSender<String>>>,
}

impl FakeStarter {
    fn ids(&self) -> Vec<String> {
        self.ids.lock().map(|v| v.clone()).unwrap_or_default()
    }

    fn fail_for(&self, id: &str) {
        if let Ok(mut ids) = self.error_for.lock() {
            ids.push(id.to_string());
        }
    }

    fn busy(&self) {
        self.busy.store(true, Ordering::SeqCst);
    }

    fn on_start(&self) -> tokio::sync::mpsc::UnboundedReceiver<String> {
        let (sender, receiver) = tokio::sync::mpsc::unbounded_channel();
        if let Ok(mut start) = self.start.lock() {
            *start = Some(sender);
        }
        receiver
    }
}

#[async_trait]
impl TimedStarter for FakeStarter {
    async fn start_timed(&self, library_id: &str) -> moss_catalog::Result<bool> {
        if let Ok(mut ids) = self.ids.lock() {
            ids.push(library_id.to_string());
        }
        if let Ok(start) = self.start.lock() {
            if let Some(sender) = start.as_ref() {
                let _ = sender.send(library_id.to_string());
            }
        }
        let failed = self
            .error_for
            .lock()
            .map(|ids| ids.iter().any(|id| id == library_id))
            .unwrap_or(false);
        if failed {
            return Err(moss_catalog::Error::Message("boom".to_string()));
        }
        Ok(!self.busy.load(Ordering::SeqCst))
    }
}

/// The timer's starter over the fixture's real [`Starter`].
struct FixtureStarter(Starter);

#[async_trait]
impl TimedStarter for FixtureStarter {
    async fn start_timed(&self, library_id: &str) -> moss_catalog::Result<bool> {
        self.0.start_timed(library_id).await
    }
}

#[tokio::test]
async fn timer_starts_due_libraries() {
    let now = Timestamp(1_000_000_000_000);
    let libs = vec![
        moss_catalog::Library {
            id: "due".to_string(),
            scan_interval_s: 3600,
            last_scan_at: Timestamp(now.0 - 2 * HOUR.0 / 1_000_000),
            ..moss_catalog::Library::default()
        },
        moss_catalog::Library {
            id: "never".to_string(),
            scan_interval_s: 60,
            ..moss_catalog::Library::default()
        },
        moss_catalog::Library {
            id: "fresh".to_string(),
            scan_interval_s: 3600,
            last_scan_at: Timestamp(now.0 - 30 * SECOND.0 / 1_000_000),
            ..moss_catalog::Library::default()
        },
        moss_catalog::Library {
            id: "manual".to_string(),
            ..moss_catalog::Library::default()
        },
    ];
    let starter = Arc::new(FakeStarter::default());
    let mut timer = Timer::new(Arc::new(FakeLister { libs }), starter.clone());
    timer.now = Arc::new(move || now);

    timer.scan_due(&CancellationToken::new()).await;

    assert_eq!(starter.ids(), vec!["due".to_string(), "never".to_string()]);
}

#[tokio::test]
async fn timer_skips_active_scan_without_warning() {
    let now = Timestamp(1_000_000_000_000);
    let starter = Arc::new(FakeStarter::default());
    starter.busy();
    let warned = Arc::new(Mutex::new(Vec::<String>::new()));
    let warned_ref = Arc::clone(&warned);
    let mut timer = Timer::new(
        Arc::new(FakeLister {
            libs: vec![moss_catalog::Library {
                id: "lib".to_string(),
                scan_interval_s: 60,
                ..moss_catalog::Library::default()
            }],
        }),
        starter.clone(),
    );
    timer.now = Arc::new(move || now);
    timer.warn = Arc::new(move |message| {
        if let Ok(mut warned) = warned_ref.lock() {
            warned.push(message.to_string());
        }
    });

    timer.scan_due(&CancellationToken::new()).await;

    assert_eq!(starter.ids().len(), 1, "one attempt");
    assert!(
        warned.lock().map(|w| w.is_empty()).unwrap_or(false),
        "an active scan was logged as a warning"
    );
}

#[tokio::test]
async fn timer_logs_errors_and_continues() {
    let now = Timestamp(1_000_000_000_000);
    let starter = Arc::new(FakeStarter::default());
    starter.fail_for("bad");
    let warned = Arc::new(Mutex::new(Vec::<String>::new()));
    let warned_ref = Arc::clone(&warned);
    let mut timer = Timer::new(
        Arc::new(FakeLister {
            libs: vec![
                moss_catalog::Library {
                    id: "bad".to_string(),
                    scan_interval_s: 60,
                    ..moss_catalog::Library::default()
                },
                moss_catalog::Library {
                    id: "good".to_string(),
                    scan_interval_s: 60,
                    ..moss_catalog::Library::default()
                },
            ],
        }),
        starter.clone(),
    );
    timer.now = Arc::new(move || now);
    timer.warn = Arc::new(move |message| {
        if let Ok(mut warned) = warned_ref.lock() {
            warned.push(message.to_string());
        }
    });

    timer.scan_due(&CancellationToken::new()).await;

    assert_eq!(starter.ids(), vec!["bad".to_string(), "good".to_string()]);
    let warned = warned.lock().map(|w| w.clone()).unwrap_or_default();
    assert!(
        warned.iter().any(|message| message.contains("boom")),
        "error not logged: {warned:?}"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn timer_start_stops() {
    let now = Timestamp(1_000_000_000_000);
    let starter = Arc::new(FakeStarter::default());
    let mut receiver = starter.on_start();
    let mut timer = Timer::new(
        Arc::new(FakeLister {
            libs: vec![moss_catalog::Library {
                id: "lib".to_string(),
                scan_interval_s: 60,
                ..moss_catalog::Library::default()
            }],
        }),
        starter.clone(),
    );
    timer.now = Arc::new(move || now);
    timer.tick = Duration(MILLISECOND.0);

    let background = moss_platform::background::Background::new();
    let task = Arc::new(timer).start(&background);
    guard("the timer to start a scan", receiver.recv())
        .await
        .expect("started id");
    background.cancel();
    task.await.expect("the timer ends");

    let before = starter.ids().len();
    tokio::time::sleep(StdDuration::from_millis(20)).await;
    assert_eq!(starter.ids().len(), before, "timer kept running after stop");
}

/// A scan that fails never records `last_scan_at`, so the scheduler must
/// remember its own attempts or it would retry a broken library on every tick.
#[tokio::test]
async fn timer_throttles_retries_of_unrecorded_scans() {
    let now = Timestamp(1_000_000_000_000);
    let starter = Arc::new(FakeStarter::default());
    starter.fail_for("broken");
    let current = Arc::new(Mutex::new(now));
    let read = Arc::clone(&current);
    let mut timer = Timer::new(
        Arc::new(FakeLister {
            libs: vec![moss_catalog::Library {
                id: "broken".to_string(),
                scan_interval_s: 600,
                ..moss_catalog::Library::default()
            }],
        }),
        starter.clone(),
    );
    timer.now = Arc::new(move || read.lock().map(|c| *c).unwrap_or_default());

    for offset in [0, 30 * SECOND.0 / 1_000_000, 5 * MINUTE.0 / 1_000_000] {
        if let Ok(mut current) = current.lock() {
            *current = Timestamp(now.0 + offset);
        }
        timer.scan_due(&CancellationToken::new()).await;
    }
    assert_eq!(starter.ids().len(), 1, "started within one interval");

    if let Ok(mut current) = current.lock() {
        *current = Timestamp(now.0 + 11 * MINUTE.0 / 1_000_000);
    }
    timer.scan_due(&CancellationToken::new()).await;
    assert_eq!(starter.ids().len(), 2, "started after the interval");
}

/// The timer starts a scan, at the normal level and made by the system, for a
/// library that is due, and not again while that scan is active or the
/// interval has not elapsed.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn timer_starts_normal_scans() {
    let f = Fixture::movies().await;
    f.write("Dune (2021).mkv", "aa");
    let mut lib = f.lib.clone();
    lib.scan_interval_s = 3600;
    let current = Arc::new(Mutex::new(t0()));
    let read = Arc::clone(&current);
    let mut timer = Timer::new(
        Arc::new(FakeLister {
            libs: vec![lib.clone()],
        }),
        Arc::new(FixtureStarter(f.starter.clone())),
    );
    timer.now = Arc::new(move || read.lock().map(|c| *c).unwrap_or_default());
    f.hold_walk_at("");

    timer.scan_due(&CancellationToken::new()).await;
    f.until_walked("the walk to start", || async { !f.visited().is_empty() })
        .await;
    let jobs = f
        .scheduler
        .store()
        .list_jobs(&[JobState::Queued, JobState::Running])
        .await
        .expect("jobs");
    assert_eq!(jobs.len(), 1, "want one scan");
    assert_eq!(jobs[0].kind, JOB_KIND);
    assert_eq!(jobs[0].key, lib.id);
    assert_eq!(jobs[0].priority, Priority::Normal);
    assert_eq!(jobs[0].created_by, "");

    // Still active: the next tick starts nothing and promotes nothing.
    if let Ok(mut current) = current.lock() {
        *current = Timestamp(current.0 + 2 * HOUR.0 / 1_000_000);
    }
    timer.scan_due(&CancellationToken::new()).await;
    let active = f
        .scheduler
        .store()
        .list_jobs(&[JobState::Queued, JobState::Running])
        .await
        .expect("jobs");
    assert_eq!(active.len(), 1);
    assert_eq!(active[0].priority, Priority::Normal);
    f.scheduler.cancel_job(&jobs[0].id).await.expect("cancel");
    f.finish(&jobs[0].id).await;
    f.stop().await;
}

/// The free `due` function's rules, as the timer uses them.
#[test]
fn due_rules() {
    let now = Timestamp(1_700_000_000_000);
    assert!(!due(
        &moss_catalog::Library {
            scan_interval_s: 0,
            ..moss_catalog::Library::default()
        },
        now,
        chrono_tz::Tz::UTC
    ));
    assert!(due(
        &moss_catalog::Library {
            scan_interval_s: 60,
            ..moss_catalog::Library::default()
        },
        now,
        chrono_tz::Tz::UTC
    ));
    assert!(due(
        &moss_catalog::Library {
            scan_interval_s: 60,
            last_scan_at: Timestamp(now.0 - 120_000),
            ..moss_catalog::Library::default()
        },
        now,
        chrono_tz::Tz::UTC
    ));
    assert!(!due(
        &moss_catalog::Library {
            scan_interval_s: 60,
            last_scan_at: Timestamp(now.0 - 1_000),
            ..moss_catalog::Library::default()
        },
        now,
        chrono_tz::Tz::UTC
    ));
}

/// Files are looked up and stamped in batches: a directory bigger than one
/// batch is indexed whole, and every file ends up stamped by the one scan id.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn walk_batches_large_directories() {
    let f = Fixture::movies().await;
    let old = super::walk::enqueue_batch_for_test();
    super::walk::set_enqueue_batch(7);
    let n = 7 * 2 + 3;
    for i in 0..n {
        f.write(&format!("Big/Film {i} (2000).mkv"), "x");
    }
    let (result, _) = f.scan().await;
    expect(
        "first",
        &result,
        Result {
            outcome: OUTCOME_OK.to_string(),
            found: n as i64,
            added: n as i64,
            ..Result::default()
        },
    );
    let (result, _) = f.scan().await;
    expect(
        "second",
        &result,
        Result {
            outcome: OUTCOME_OK.to_string(),
            found: n as i64,
            unchanged: n as i64,
            ..Result::default()
        },
    );
    let left = f
        .store
        .unstamped_files(&f.lib.id, "no-such-scan")
        .await
        .expect("unstamped");
    assert_eq!(left.len(), n, "all files are stamped");
    super::walk::set_enqueue_batch(old);
    f.stop().await;
}

/// The quality fields one file has, as stored.
async fn quality_of(f: &Fixture, rel: &str) -> (Option<String>, Option<String>, Option<String>) {
    let id = f.file(rel).await.id;
    let row =
        f.db.query("SELECT quality, release_group, quality_source FROM video_files WHERE id = ?")
            .bind(id.as_str())
            .fetch_one(f.db.db())
            .await
            .expect("file row");
    (
        row.get("quality").expect("quality"),
        row.get("release_group").expect("group"),
        row.get("quality_source").expect("source"),
    )
}

/// The scan fills a file's quality fields from its name, and refreshes them
/// when it saves the file again, but never overwrites values from a release
/// or an administrator.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn scan_refreshes_name_quality_but_keeps_release_and_manual() {
    let f = Fixture::movies().await;
    let by_name = "Dune (2021)/Dune.2021.1080p.BluRay.x264-GRP.mkv";
    let imported = "Arrival (2016)/Arrival (2016).mkv";
    let manual = "Heat (1995)/Heat.1995.720p.WEB-DL-AAA.mkv";
    // An import mark gives the imported file its release's values.
    moss_catalog::file_quality::put_import_mark(
        f.db.db(),
        &f.lib.id,
        imported,
        "Arrival.2016.2160p.WEB-DL.DDP5.1-REL",
        None,
        None,
    )
    .await
    .expect("mark");
    f.write(by_name, "aaaa");
    f.write(imported, "bb");
    f.write(manual, "cc");
    let (result, _) = f.scan().await;
    assert_eq!(result.added, 3, "first scan");
    assert_eq!(
        quality_of(&f, by_name).await,
        (
            Some("bluray-1080p".into()),
            Some("GRP".into()),
            Some("name".into())
        )
    );
    assert_eq!(
        quality_of(&f, imported).await,
        (
            Some("webdl-2160p".into()),
            Some("REL".into()),
            Some("release".into())
        )
    );
    let heat = f.file(manual).await;
    f.store
        .set_file_quality(&heat.id, Some("remux-1080p"), None, Some(None))
        .await
        .expect("manual");
    // A stale name value is refreshed when the scan saves the file again.
    f.db.query("UPDATE video_files SET quality = 'sdtv' WHERE rel_path = ?")
        .bind(by_name)
        .execute(f.db.db())
        .await
        .expect("stale");

    // Every file changes on disk, so the scan saves each again.
    f.write(by_name, "aaaaaa");
    f.write(imported, "bbbbbb");
    f.write(manual, "cccccc");
    let (result, _) = f.scan().await;
    assert_eq!(result.found, 3, "second scan");
    assert_eq!(
        quality_of(&f, by_name).await,
        (
            Some("bluray-1080p".into()),
            Some("GRP".into()),
            Some("name".into())
        ),
        "name values are refreshed"
    );
    assert_eq!(
        quality_of(&f, imported).await,
        (
            Some("webdl-2160p".into()),
            Some("REL".into()),
            Some("release".into())
        ),
        "release values are kept"
    );
    assert_eq!(
        quality_of(&f, manual).await,
        (Some("remux-1080p".into()), None, Some("manual".into())),
        "manual values are kept"
    );
}

/// The `imported` history rows of the file at `rel`, oldest first, as
/// `(source_title, grab_id)`.
async fn imported_rows(f: &Fixture, rel: &str) -> Vec<(Option<String>, Option<String>)> {
    let id = f.file(rel).await.id;
    f.db.query(
        "SELECT source_title, grab_id FROM title_history WHERE event = 'imported' \
         AND data LIKE ? ORDER BY created_at, id",
    )
    .bind(format!("%\"file_id\":\"{id}\"%"))
    .fetch_all(f.db.db())
    .await
    .expect("history")
    .iter()
    .map(|r| (r.get("source_title").unwrap(), r.get("grab_id").unwrap()))
    .collect()
}

/// A second import of the same file (the same stream marker or bytes at
/// the same path) leaves the file unchanged on disk, so the scan does not
/// save it; the end of the scan still takes the import mark, writes the
/// `imported` row and keeps the release name on the file.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_reimport_of_an_unchanged_file_writes_the_imported_row() {
    let f = Fixture::movies().await;
    let rel = "Arrival (2016)/Arrival (2016) WEBDL-2160p.mkv";
    let release = "Arrival.2016.2160p.WEB-DL.DDP5.1-REL";
    let mark = |grab: &'static str| {
        let db = f.db.db().clone();
        let lib = f.lib.id.clone();
        async move {
            moss_catalog::file_quality::put_import_mark(&db, &lib, rel, release, Some(grab), None)
                .await
                .expect("mark");
        }
    };
    mark("g1").await;
    f.write(rel, "bb");
    let (result, _) = f.scan().await;
    assert_eq!(result.added, 1, "first scan");
    assert_eq!(
        imported_rows(&f, rel).await,
        vec![(Some(release.to_string()), Some("g1".to_string()))]
    );

    // The same file is imported again: nothing changes on disk.
    mark("g2").await;
    let (result, _) = f.scan().await;
    assert_eq!(result.unchanged, 1, "second scan");
    assert_eq!(
        imported_rows(&f, rel).await,
        vec![
            (Some(release.to_string()), Some("g1".to_string())),
            (Some(release.to_string()), Some("g2".to_string())),
        ]
    );
    let left: i64 =
        f.db.query("SELECT COUNT(*) AS n FROM import_marks")
            .fetch_one(f.db.db())
            .await
            .expect("marks")
            .get("n")
            .expect("n");
    assert_eq!(left, 0, "the mark is taken");
    let row = f
        .db
        .query("SELECT release_title, quality, quality_source FROM video_files WHERE rel_path = ?")
        .bind(rel)
        .fetch_one(f.db.db())
        .await
        .expect("file");
    assert_eq!(
        (
            row.get::<Option<String>>("release_title").unwrap(),
            row.get::<Option<String>>("quality").unwrap(),
            row.get::<Option<String>>("quality_source").unwrap(),
        ),
        (
            Some(release.to_string()),
            Some("webdl-2160p".to_string()),
            Some("release".to_string())
        )
    );
    // A later scan with no new import writes nothing more.
    f.scan().await;
    assert_eq!(imported_rows(&f, rel).await.len(), 2);
    f.stop().await;
}

// --- scan exclusions (title delete) ---------------------------------------

async fn remove(f: &Fixture, kind: moss_catalog::title_remove::TitleKind, id: &str, exclude: bool) {
    moss_catalog::title_remove::remove_title(
        &f.store,
        kind,
        id,
        moss_catalog::title_remove::RemoveOptions {
            delete_files: false,
            exclude,
        },
    )
    .await
    .expect("remove title");
}

#[tokio::test]
async fn rescan_skips_a_title_deleted_with_exclusion() {
    use moss_catalog::title_remove::TitleKind;
    let f = Fixture::movies().await;
    f.write("Dune (2021)/Dune (2021).mkv", "aaaa");
    f.write("Dune (2021)/Extras/Dune (2021) - Trailer.mkv", "bb");
    f.write("Dune (2021) Remastered/Dune (2021).mkv", "dd");
    f.write("Arrival (2016).mp4", "cc");
    let (result, _) = f.scan().await;
    assert_eq!(result.found, 4);
    let dune = f
        .store
        .find_movie(&f.lib.id, "Dune", 2021)
        .await
        .expect("dune");
    // The remastered copy is the same movie in another folder; take it out so
    // the title folder of Dune is `Dune (2021)`.
    let remastered = f.file("Dune (2021) Remastered/Dune (2021).mkv").await;
    assert_eq!(remastered.owner_id, dune.id);
    std::fs::remove_dir_all(f.root.join("Dune (2021) Remastered")).expect("rm");
    f.scan().await;
    let arrival = f
        .store
        .find_movie(&f.lib.id, "Arrival", 2016)
        .await
        .expect("arrival");

    remove(&f, TitleKind::Movie, &dune.id, true).await;
    remove(&f, TitleKind::Movie, &arrival.id, true).await;
    assert_eq!(
        f.store
            .scan_exclusions(&f.lib.id)
            .await
            .expect("exclusions"),
        vec!["Arrival (2016).mp4".to_string(), "Dune (2021)".to_string()]
    );
    // A new folder whose name starts the same is not excluded.
    f.write("Dune (2021) Part Two/Dune Part Two (2024).mkv", "ee");

    let (result, _) = f.scan().await;
    assert_eq!(result.found, 1, "{result:?}");
    assert_eq!(result.added, 1, "{result:?}");
    assert!(f.store.find_movie(&f.lib.id, "Dune", 2021).await.is_err());
    assert!(f
        .store
        .find_movie(&f.lib.id, "Arrival", 2016)
        .await
        .is_err());
    assert!(f.root.join("Dune (2021)/Dune (2021).mkv").exists());
    assert!(f.root.join("Arrival (2016).mp4").exists());
    // A later scan still skips them.
    let (result, _) = f.scan().await;
    assert_eq!((result.found, result.added), (1, 0), "{result:?}");
}

#[tokio::test]
async fn rescan_re_adds_a_title_deleted_without_exclusion() {
    use moss_catalog::title_remove::TitleKind;
    let f = Fixture::movies().await;
    f.write("Dune (2021)/Dune (2021).mkv", "aaaa");
    f.scan().await;
    let dune = f
        .store
        .find_movie(&f.lib.id, "Dune", 2021)
        .await
        .expect("dune");
    remove(&f, TitleKind::Movie, &dune.id, false).await;
    assert!(f
        .store
        .scan_exclusions(&f.lib.id)
        .await
        .expect("ex")
        .is_empty());
    assert!(f.store.find_movie(&f.lib.id, "Dune", 2021).await.is_err());
    let (result, _) = f.scan().await;
    assert_eq!(result.added, 1, "{result:?}");
    let again = f
        .store
        .find_movie(&f.lib.id, "Dune", 2021)
        .await
        .expect("re-added");
    assert_ne!(again.id, dune.id);
}

#[tokio::test]
async fn rescan_skips_a_series_deleted_with_exclusion() {
    use moss_catalog::title_remove::TitleKind;
    let f = Fixture::shows().await;
    const WIRE: &str = "The Wire (2002)/Season 1/The Wire - S01E01 - The Target.mkv";
    const OTHER: &str = "Other Show/Season 1/other.show.1x01.mkv";
    f.write(WIRE, "aaaa");
    f.write(OTHER, "dd");
    f.scan().await;
    let wire = f
        .store
        .find_series(&f.lib.id, "The Wire", 2002)
        .await
        .expect("the wire");
    remove(&f, TitleKind::Series, &wire.id, true).await;
    assert_eq!(
        f.store.scan_exclusions(&f.lib.id).await.expect("ex"),
        vec!["The Wire (2002)".to_string()]
    );
    // A new episode in the excluded folder is skipped too.
    f.write(
        "The Wire (2002)/Season 2/The Wire - S02E01 - Ebb Tide.mkv",
        "cc",
    );
    let (result, _) = f.scan().await;
    assert_eq!((result.found, result.added), (1, 0), "{result:?}");
    assert!(f
        .store
        .find_series(&f.lib.id, "The Wire", 2002)
        .await
        .is_err());
    f.store
        .find_series(&f.lib.id, "Other Show", 0)
        .await
        .expect("other show");

    // Without exclusion a series comes back.
    let other = f
        .store
        .find_series(&f.lib.id, "Other Show", 0)
        .await
        .expect("other");
    remove(&f, TitleKind::Series, &other.id, false).await;
    let (result, _) = f.scan().await;
    assert_eq!(result.added, 1, "{result:?}");
    f.store
        .find_series(&f.lib.id, "Other Show", 0)
        .await
        .expect("other show back");
}

#[tokio::test]
async fn a_year_less_folder_scans_into_the_series_of_any_year() {
    let f = Fixture::shows().await;
    f.write("Show (2020)/Season 1/Show - S01E01.mkv", "aaaa");
    f.scan().await;
    let dated = f
        .store
        .find_series(&f.lib.id, "Show", 2020)
        .await
        .expect("the dated series");
    f.write("Show/Season 1/Show - S01E02.mkv", "bbbb");
    f.scan().await;
    assert_eq!(f.store.list_series(&f.lib.id).await.unwrap().len(), 1);
    let found = f
        .store
        .find_series(&f.lib.id, "Show", 0)
        .await
        .expect("found without a year");
    assert_eq!(found.id, dated.id);
    let seasons = f.store.list_seasons(&dated.id).await.unwrap();
    let episodes = f.store.list_episodes(&seasons[0].id).await.unwrap();
    assert_eq!(episodes.len(), 2, "{episodes:?}");
}

// --- probe cancellation and single flight (D16) ---------------------------

/// A download that delivers 1 KiB every 5 ms and counts what it delivered.
struct SlowStream {
    pos: u64,
    read: Arc<AtomicUsize>,
    sleep: Option<std::pin::Pin<Box<tokio::time::Sleep>>>,
}

impl tokio::io::AsyncRead for SlowStream {
    fn poll_read(
        mut self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
        buf: &mut tokio::io::ReadBuf<'_>,
    ) -> std::task::Poll<std::io::Result<()>> {
        let this = &mut *self;
        let sleep = this
            .sleep
            .get_or_insert_with(|| Box::pin(tokio::time::sleep(StdDuration::from_millis(5))));
        std::task::ready!(std::future::Future::poll(sleep.as_mut(), cx));
        this.sleep = None;
        let n = buf.remaining().min(1024);
        buf.put_slice(&vec![0u8; n]);
        this.pos += n as u64;
        this.read.fetch_add(n, Ordering::SeqCst);
        std::task::Poll::Ready(Ok(()))
    }
}

impl tokio::io::AsyncSeek for SlowStream {
    fn start_seek(
        mut self: std::pin::Pin<&mut Self>,
        to: std::io::SeekFrom,
    ) -> std::io::Result<()> {
        if let std::io::SeekFrom::Start(at) = to {
            self.pos = at;
        }
        Ok(())
    }

    fn poll_complete(
        self: std::pin::Pin<&mut Self>,
        _cx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<std::io::Result<u64>> {
        std::task::Poll::Ready(Ok(self.pos))
    }
}

impl moss_vodengine::storage::stream::Stream for SlowStream {}

struct SlowOpener {
    read: Arc<AtomicUsize>,
    runtime: tokio::runtime::Handle,
}

#[async_trait::async_trait]
impl moss_vodengine::storage::stream::Opener for SlowOpener {
    async fn check(
        &self,
        _marker: &moss_vodengine::storage::stream::Marker,
    ) -> std::result::Result<(), moss_vodengine::storage::stream::Unavailable> {
        Ok(())
    }

    fn open(
        &self,
        _marker: &moss_vodengine::storage::stream::Marker,
    ) -> std::result::Result<
        (
            std::pin::Pin<Box<dyn moss_vodengine::storage::stream::Stream>>,
            tokio::runtime::Handle,
        ),
        moss_vodengine::storage::stream::OpenError,
    > {
        let stream = SlowStream {
            pos: 0,
            read: Arc::clone(&self.read),
            sleep: None,
        };
        Ok((Box::pin(stream), self.runtime.clone()))
    }
}

/// An unprobed on-demand file of 1 GiB behind a slow download, and a scanner
/// over the real vod engine that reads it. Returns the read counter.
async fn slow_marker(f: &Fixture) -> (Arc<Scanner>, moss_catalog::VideoFile, Arc<AtomicUsize>) {
    let rel = "Slow (2020).kownip-stream";
    let marker = moss_vodengine::storage::stream::Marker::Torrent {
        hash: "abc".into(),
        file: 0,
        size: 1 << 30,
        name: "Slow (2020).mkv".into(),
    };
    f.write(rel, &serde_json::to_string(&marker).expect("marker"));
    f.engine.fail(rel); // the scan leaves it unprobed
    f.scan().await;
    let file = f.file(rel).await;
    assert!(file.probed_at.is_zero());
    let read = Arc::new(AtomicUsize::new(0));
    let locator = moss_vodengine::storage::local::Fixed::new([(
        file.id.clone(),
        f.root.to_string_lossy().into_owned(),
        rel.to_string(),
    )]);
    let source =
        moss_vodengine::storage::local::new(Arc::new(locator)).with_opener(Arc::new(SlowOpener {
            read: Arc::clone(&read),
            runtime: tokio::runtime::Handle::current(),
        }));
    let engine = moss_vodengine::adapter::open_engine(moss_vodengine::adapter::EngineOptions {
        source: Arc::new(source),
        ..moss_vodengine::adapter::EngineOptions::default()
    })
    .expect("engine");
    let scanner = Arc::new(Scanner::new(
        Arc::clone(&f.store),
        Arc::new(engine),
        moss_platform::background::Background::new(),
    ));
    (scanner, file, read)
}

/// Fails if the download is still being read: the head read alone (64 KiB)
/// takes over 300 ms, so a probe that was not stopped keeps the count rising.
async fn assert_reads_stopped(read: &AtomicUsize) {
    tokio::time::sleep(StdDuration::from_millis(50)).await;
    let at = read.load(Ordering::SeqCst);
    assert!(at > 0, "the probe never read");
    tokio::time::sleep(StdDuration::from_millis(500)).await;
    assert_eq!(
        read.load(Ordering::SeqCst),
        at,
        "the download kept being read after the probe gave up"
    );
}

/// The playback start's timeout drops the probe; the download stops being
/// read and no probe is left running.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn probe_timeout_stops_reading() {
    let f = Fixture::movies().await;
    let (scanner, file, read) = slow_marker(&f).await;
    let prober: Arc<dyn crate::playback::start::Prober> = scanner.clone();
    let got = tokio::time::timeout(StdDuration::from_millis(100), prober.probe_now(&file.id)).await;
    assert!(got.is_err(), "the probe finished: {got:?}");
    assert_reads_stopped(&read).await;
    assert_eq!(scanner.flights.len(), 0, "a probe is still running");
    f.stop().await;
}

/// The scheduler cancels a probe task at its timeout; the download stops
/// being read.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn probe_task_cancel_stops_reading() {
    let f = Fixture::movies().await;
    let (scanner, file, read) = slow_marker(&f).await;
    let task = tasks::Task {
        payload: Some(serde_json::json!({
            "file_id": file.id,
            "version": file.version,
            "path": file.rel_path,
        })),
        ..tasks::Task::default()
    };
    let token = CancellationToken::new();
    let running = {
        let scanner = Arc::clone(&scanner);
        let token = token.clone();
        tokio::spawn(async move { super::probe::probe(&scanner, task, &token).await })
    };
    tokio::time::sleep(StdDuration::from_millis(100)).await;
    token.cancel();
    let got = guard("the handler to return", running).await.expect("join");
    assert!(got.is_err(), "a cancelled probe succeeded");
    assert_reads_stopped(&read).await;
    assert_eq!(scanner.flights.len(), 0, "a probe is still running");
    f.stop().await;
}

/// Two callers probing the same file version share one engine probe.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn concurrent_probes_of_a_file_run_once() {
    let f = Fixture::movies().await;
    f.write("Dune (2021).mkv", "aa");
    f.engine.fail("Dune (2021).mkv");
    f.scan().await;
    f.engine.unfail("Dune (2021).mkv");
    let file = f.file("Dune (2021).mkv").await;
    let before = f.engine.probes();
    let gate = f.engine.gate_probes();

    let spawn = |scanner: Arc<Scanner>, id: String| {
        tokio::spawn(async move { super::probe::probe_now(&scanner, &id).await })
    };
    let key = format!("{}@{}", file.id, file.version);
    let first = spawn(Arc::clone(&f.scanner), file.id.clone());
    f.until_probes(before + 1).await;
    let second = spawn(Arc::clone(&f.scanner), file.id.clone());
    guard(
        "the second caller to join",
        f.scanner
            .flights
            .until(|flights| flights.waiters(&key) == 2),
    )
    .await;
    assert_eq!(f.scanner.flights.len(), 1);
    gate.cancel();
    let a = first.await.expect("join").expect("first probe");
    let b = second.await.expect("join").expect("second probe");
    assert!(!a.probed_at.is_zero() && !b.probed_at.is_zero());
    assert_eq!(
        f.engine.probes() - before,
        1,
        "one engine probe for two callers"
    );
    assert_eq!(f.scanner.flights.len(), 0);
    f.stop().await;
}

/// The caller that started a probe gives up; the probe goes on for the caller
/// still waiting, which gets the result.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_follower_outlives_the_caller_that_started_the_probe() {
    let f = Fixture::movies().await;
    f.write("Dune (2021).mkv", "aa");
    f.engine.fail("Dune (2021).mkv");
    f.scan().await;
    f.engine.unfail("Dune (2021).mkv");
    let file = f.file("Dune (2021).mkv").await;
    let before = f.engine.probes();
    let gate = f.engine.gate_probes();
    let key = format!("{}@{}", file.id, file.version);
    let waiters = |n: usize| {
        let key = key.clone();
        let flights = Arc::clone(&f.scanner.flights);
        async move {
            guard(
                &format!("{n} callers to wait for the probe"),
                flights.until(|flights| flights.waiters(&key) == n),
            )
            .await;
        }
    };

    // The leader gives up as a timed-out playback start does: its probe
    // future is dropped. It gives up once the follower has joined.
    let give_up = CancellationToken::new();
    let leader = {
        let scanner = Arc::clone(&f.scanner);
        let id = file.id.clone();
        let give_up = give_up.clone();
        tokio::spawn(async move {
            tokio::select! {
                got = super::probe::probe_now(&scanner, &id) => Some(got),
                _ = give_up.cancelled() => None,
            }
        })
    };
    f.until_probes(before + 1).await;
    waiters(1).await;
    let follower = {
        let scanner = Arc::clone(&f.scanner);
        let id = file.id.clone();
        tokio::spawn(async move { super::probe::probe_now(&scanner, &id).await })
    };
    waiters(2).await;
    give_up.cancel();
    assert!(leader.await.expect("join").is_none(), "the leader gave up");
    assert_eq!(f.scanner.flights.len(), 1, "the probe still runs");
    assert_eq!(f.scanner.flights.waiters(&key), 1, "the follower waits");
    gate.cancel();
    let got = guard("the follower to be answered", follower)
        .await
        .expect("join")
        .expect("follower probe");
    assert!(!got.probed_at.is_zero());
    assert_eq!(f.engine.probes() - before, 1);
    f.stop().await;
}

// --- the playback start's hand-off -------------------------------------

/// A playback start over `file` that probes through `f`'s scanner: it waits
/// `timeout` for a probe and then hands it off for at most `hand_off`.
fn start_over(
    f: &Fixture,
    file: &moss_catalog::VideoFile,
    timeout: StdDuration,
    hand_off: StdDuration,
) -> crate::playback::start::tests::Harness {
    start_with(
        Arc::clone(&f.scanner) as Arc<dyn crate::playback::start::Prober>,
        file,
        timeout,
        hand_off,
    )
}

/// [`start_over`] with any prober.
fn start_with(
    prober: Arc<dyn crate::playback::start::Prober>,
    file: &moss_catalog::VideoFile,
    timeout: StdDuration,
    hand_off: StdDuration,
) -> crate::playback::start::tests::Harness {
    use crate::playback::start::tests as st;
    let items = st::FakeItems {
        files: std::collections::BTreeMap::from([("m1".to_string(), vec![file.clone()])]),
        ..st::FakeItems::default()
    };
    let handler = st::handler(items, st::FakeEngine::default())
        .with_prober(prober, Duration(timeout.as_nanos() as i64))
        .with_probe_hand_off(Duration(hand_off.as_nanos() as i64));
    st::Harness::new(Arc::new(handler))
}

/// The scanner as the start's prober, except that `probe_now` waits at
/// `joining` before it reaches the scanner: a start's wait for the probe
/// then always ends before its probe has joined a flight, as when reading
/// the file's row is slow.
struct LateProber {
    scanner: Arc<Scanner>,
    joining: CancellationToken,
}

#[async_trait]
impl crate::playback::start::Prober for LateProber {
    async fn probe_now(&self, file_id: &str) -> moss_catalog::Result<moss_catalog::VideoFile> {
        self.joining.cancelled().await;
        super::probe::probe_now(&self.scanner, file_id).await
    }

    async fn probe_in_background(&self, file_id: &str, max: Duration) {
        super::probe::probe_in_background(&self.scanner, file_id, max.std()).await
    }
}

/// A start after the probe was saved. The handler still holds `file` as it
/// was before the probe, so the start asks the prober, which answers from the
/// saved row. Reading that row is real work, so this start's wait for the
/// prober is the hang guard: the short wait of the start that handed the probe
/// off would race the database.
fn later_start(
    f: &Fixture,
    file: &moss_catalog::VideoFile,
) -> crate::playback::start::tests::Harness {
    start_over(f, file, HANG_GUARD, StdDuration::from_secs(60))
}

/// A file the scan left unprobed, with the engine's probes held at a gate.
async fn gated_file(f: &Fixture) -> (moss_catalog::VideoFile, CancellationToken) {
    f.write("Dune (2021).mkv", "aa");
    f.engine.fail("Dune (2021).mkv");
    f.scan().await;
    f.engine.unfail("Dune (2021).mkv");
    let file = f.file("Dune (2021).mkv").await;
    assert!(file.probed_at.is_zero());
    (file, f.engine.gate_probes())
}

/// Asserts a start answered 503 `preparing` with `Retry-After: 5`.
fn assert_preparing(status: u16, headers: &http::HeaderMap, raw: &[u8]) {
    assert_eq!(status, 503, "body = {}", String::from_utf8_lossy(raw));
    assert_eq!(crate::playback::start::tests::error_code(raw), "preparing");
    assert_eq!(
        headers
            .get(http::header::RETRY_AFTER)
            .and_then(|v| v.to_str().ok()),
        Some("5")
    );
}

/// A start whose probe outlives its wait answers `preparing`; the probe goes
/// on in the background, and a later start gets the probed file without a
/// second probe.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn slow_first_play_hands_the_probe_off() {
    let f = Fixture::movies().await;
    let (file, gate) = gated_file(&f).await;
    let before = f.engine.probes();
    let harness = start_over(
        &f,
        &file,
        StdDuration::from_millis(50),
        StdDuration::from_secs(60),
    );
    let body = crate::playback::start::tests::VALID_BODY;

    let (status, headers, raw) = harness.post("m1", body).await;
    assert_preparing(status, &headers, &raw);
    tokio::time::sleep(StdDuration::from_millis(100)).await;
    assert_eq!(f.scanner.flights.len(), 1, "the probe stopped");

    gate.cancel();
    f.until_no_probe_runs().await;
    assert!(!f.file("Dune (2021).mkv").await.probed_at.is_zero());
    let (status, _, raw) = later_start(&f, &file).post("m1", body).await;
    assert_eq!(status, 200, "body = {}", String::from_utf8_lossy(&raw));
    let got: crate::playback::start::tests::DecodedResponse =
        serde_json::from_slice(&raw).expect("decode");
    assert_eq!(got.file_id, file.id);
    assert_eq!(f.engine.probes() - before, 1, "the probe ran once");
    f.stop().await;
}

/// The background waiter gives up at its limit and the probe is cancelled.
/// The cancelled probe is not remembered as a failure.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn hand_off_stops_at_its_limit() {
    let f = Fixture::movies().await;
    let (file, gate) = gated_file(&f).await;
    let before = f.engine.probes();
    let harness = start_over(
        &f,
        &file,
        StdDuration::from_millis(50),
        StdDuration::from_millis(300),
    );
    let (status, headers, raw) = harness
        .post("m1", crate::playback::start::tests::VALID_BODY)
        .await;
    assert_preparing(status, &headers, &raw);
    // The gate is still closed, so only the hand-off's limit ends the probe.
    // (That the probe outlives the start is `slow_first_play_hands_the_probe_off`:
    // here the limit is short, and asserting a probe still runs right after the
    // answer would race it.)
    f.until_no_probe_runs().await;
    assert!(
        f.file("Dune (2021).mkv").await.probed_at.is_zero(),
        "the cancelled probe saved a result"
    );

    gate.cancel();
    let cancelled = f.engine.probes();
    let got = super::probe::probe_now(&f.scanner, &file.id)
        .await
        .expect("a fresh probe after the cancelled one");
    assert!(!got.probed_at.is_zero());
    assert_eq!(
        f.engine.probes() - cancelled,
        1,
        "the cancelled probe was remembered as a failure"
    );
    assert!(
        cancelled - before <= 1,
        "the hand-off probed more than once"
    );
    f.stop().await;
}

/// A start whose wait ends before its own probe has joined one still leaves
/// a probe running when it answers `preparing`: the hand-off starts it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_start_that_gives_up_before_its_probe_joins_leaves_one_running() {
    let f = Fixture::movies().await;
    let (file, gate) = gated_file(&f).await;
    let before = f.engine.probes();
    let prober = Arc::new(LateProber {
        scanner: Arc::clone(&f.scanner),
        joining: CancellationToken::new(),
    });
    let harness = start_with(
        prober,
        &file,
        StdDuration::from_millis(50),
        StdDuration::from_secs(60),
    );
    let body = crate::playback::start::tests::VALID_BODY;

    let (status, headers, raw) = harness.post("m1", body).await;
    assert_preparing(status, &headers, &raw);
    assert_eq!(
        f.scanner.flights.len(),
        1,
        "the start answered preparing with no probe running"
    );

    gate.cancel();
    f.until_no_probe_runs().await;
    assert!(!f.file("Dune (2021).mkv").await.probed_at.is_zero());
    let (status, _, raw) = later_start(&f, &file).post("m1", body).await;
    assert_eq!(status, 200, "body = {}", String::from_utf8_lossy(&raw));
    assert_eq!(f.engine.probes() - before, 1, "the probe ran once");
    f.stop().await;
}

/// Two starts during one preparation share one probe.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn concurrent_starts_share_one_preparation() {
    let f = Fixture::movies().await;
    let (file, gate) = gated_file(&f).await;
    let before = f.engine.probes();
    let harness = Arc::new(start_over(
        &f,
        &file,
        StdDuration::from_millis(100),
        StdDuration::from_secs(60),
    ));
    let body = crate::playback::start::tests::VALID_BODY;
    let spawn = |harness: Arc<crate::playback::start::tests::Harness>| {
        tokio::spawn(async move { harness.post("m1", body).await })
    };
    let first = spawn(Arc::clone(&harness));
    let second = spawn(Arc::clone(&harness));
    for answer in [first, second] {
        let (status, headers, raw) = answer.await.expect("join");
        assert_preparing(status, &headers, &raw);
    }
    assert_eq!(f.scanner.flights.len(), 1);
    gate.cancel();
    f.until_no_probe_runs().await;
    let (status, _, raw) = later_start(&f, &file).post("m1", body).await;
    assert_eq!(status, 200, "body = {}", String::from_utf8_lossy(&raw));
    assert_eq!(f.engine.probes() - before, 1, "one probe for every start");
    f.stop().await;
}

/// A failed probe answers the next start with `probe_failed` without a new
/// probe; the scan's probe task still tries.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn failed_probe_is_remembered_for_playback() {
    let f = Fixture::movies().await;
    f.write("Broken (2000).mkv", "xx");
    f.engine.fail("Broken (2000).mkv");
    f.scan().await;
    let file = f.file("Broken (2000).mkv").await;
    let before = f.engine.probes();
    let harness = start_over(
        &f,
        &file,
        StdDuration::from_secs(5),
        StdDuration::from_secs(60),
    );
    let body = crate::playback::start::tests::VALID_BODY;
    for attempt in 0..2 {
        let (status, _, raw) = harness.post("m1", body).await;
        assert_eq!(
            status,
            422,
            "attempt {attempt}: {}",
            String::from_utf8_lossy(&raw)
        );
        assert_eq!(
            crate::playback::start::tests::error_code(&raw),
            "probe_failed"
        );
    }
    assert_eq!(
        f.engine.probes() - before,
        1,
        "the failure was probed again"
    );

    let task = f.probe_task_of("Broken (2000).mkv").await;
    let got = super::probe::probe(&f.scanner, task, &CancellationToken::new()).await;
    assert!(got.is_err());
    assert_eq!(f.engine.probes() - before, 2, "the task did not probe");
    f.stop().await;
}

/// A probe that cannot reach the file's source answers `source_unavailable`
/// and is not remembered: once the source is back, the next start probes and
/// plays.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn unavailable_probe_is_not_remembered() {
    let f = Fixture::movies().await;
    f.write("Far (2000).mkv", "xx");
    f.engine.fail("Far (2000).mkv");
    f.scan().await;
    f.engine.unfail("Far (2000).mkv");
    f.engine.unavailable("Far (2000).mkv", true);
    let file = f.file("Far (2000).mkv").await;
    let before = f.engine.probes();
    let harness = start_over(
        &f,
        &file,
        StdDuration::from_secs(5),
        StdDuration::from_secs(60),
    );
    let body = crate::playback::start::tests::VALID_BODY;
    for attempt in 0..2 {
        let (status, headers, raw) = harness.post("m1", body).await;
        assert_eq!(
            status,
            503,
            "attempt {attempt}: {}",
            String::from_utf8_lossy(&raw)
        );
        assert_eq!(
            crate::playback::start::tests::error_code(&raw),
            "source_unavailable"
        );
        assert!(headers.get(http::header::RETRY_AFTER).is_none());
    }
    assert_eq!(
        f.engine.probes() - before,
        2,
        "the unavailable source was remembered"
    );

    f.engine.unavailable("Far (2000).mkv", false);
    let (status, _, raw) = harness.post("m1", body).await;
    assert_eq!(status, 200, "{}", String::from_utf8_lossy(&raw));
    f.stop().await;
}

/// `Scanner::forget_probe_failures` (a download client added or changed)
/// clears the failures the start remembers: the next start probes again.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn forgetting_probe_failures_probes_again() {
    let f = Fixture::movies().await;
    f.write("Broken (2000).mkv", "xx");
    f.engine.fail("Broken (2000).mkv");
    f.scan().await;
    let file = f.file("Broken (2000).mkv").await;
    let before = f.engine.probes();
    assert!(super::probe::probe_now(&f.scanner, &file.id).await.is_err());
    assert!(super::probe::probe_now(&f.scanner, &file.id).await.is_err());
    assert_eq!(
        f.engine.probes() - before,
        1,
        "the failure was not remembered"
    );

    f.engine.unfail("Broken (2000).mkv");
    f.scanner.forget_probe_failures();
    let got = super::probe::probe_now(&f.scanner, &file.id)
        .await
        .expect("probe after the clear");
    assert!(!got.probed_at.is_zero());
    assert_eq!(f.engine.probes() - before, 2);
    f.stop().await;
}

/// A torrent marker for a 58.9 GB stream, as JSON.
fn big_marker() -> (String, u64) {
    let size: u64 = 58_900_000_000;
    let marker = moss_vodengine::storage::stream::Marker::Torrent {
        hash: "abc".into(),
        file: 0,
        size,
        name: "Night (1968).mkv".into(),
    };
    (serde_json::to_string(&marker).expect("marker"), size)
}

/// GET `uri` on the admin titles routes over `f`'s database, as an admin.
async fn admin_get(f: &Fixture, uri: &str) -> serde_json::Value {
    use http_body_util::BodyExt as _;
    use tower::ServiceExt as _;
    let mut mux = moss_platform::api::Mux::new();
    crate::admin::titles::Handler::new(crate::admin::titles::store::Store::new(f.db.db().clone()))
        .with_catalog(Arc::clone(&f.store))
        .routes(&mut mux);
    let mut request = http::Request::builder()
        .uri(uri)
        .body(axum::body::Body::empty())
        .expect("request");
    moss_platform::identity::with_user(
        request.extensions_mut(),
        moss_platform::identity::User {
            id: "u1".into(),
            username: "u".into(),
            display_name: "U".into(),
            is_admin: true,
        },
    );
    let response = mux.router().oneshot(request).await.expect("response");
    assert_eq!(response.status(), http::StatusCode::OK);
    let bytes = response
        .into_body()
        .collect()
        .await
        .expect("body")
        .to_bytes();
    serde_json::from_slice(&bytes).expect("json")
}

/// A marker is recorded with its stream size, not its size on disk; the
/// admin title files route reports that size; and the next scan does not
/// see the marker as changed.
#[tokio::test]
async fn a_marker_records_its_stream_size() {
    let f = Fixture::movies().await;
    let rel = "Night (1968).kownip-stream";
    let (json, size) = big_marker();
    f.write(rel, &json);
    f.scan().await;
    let file = f.file(rel).await;
    assert_eq!(file.size, size as i64);
    assert!(!file.probed_at.is_zero());

    let body = admin_get(&f, &format!("/api/v1/admin/movies/{}/files", file.owner_id)).await;
    assert_eq!(body["items"][0]["size"], size, "{body}");

    let probes = f.engine.probes();
    let invalidated_before = f.engine.invalidations();
    let (result, _) = f.scan().await;
    expect(
        "unchanged",
        &result,
        Result {
            outcome: OUTCOME_OK.to_string(),
            found: 1,
            unchanged: 1,
            ..Result::default()
        },
    );
    assert_eq!(f.engine.probes(), probes, "the marker was re-probed");
    assert!(f.engine.invalidated_since(invalidated_before).is_empty());
    let again = f.file(rel).await;
    assert_eq!(again.size, size as i64);
    assert_eq!(again.version, file.version);
    f.stop().await;
}

/// The scan records a marker's source and release name in
/// `stream_sources` when it adds the file and again when the marker
/// changes, so listings of the export tree never read the marker.
#[tokio::test]
async fn the_scan_records_a_markers_source_and_name() {
    use moss_vodengine::storage::stream::Marker;

    let f = Fixture::movies().await;
    let rel = "Night (1968).kownip-stream";
    let row = |f: &Fixture, id: String| {
        let db = f.db.db().clone();
        async move {
            let row = db
                .query("SELECT kind, source_key, name FROM stream_sources WHERE file_id = ?")
                .bind(id)
                .fetch_one(&db)
                .await
                .expect("row");
            (
                row.get::<String>("kind").expect("kind"),
                row.get::<String>("source_key").expect("key"),
                row.get::<Option<String>>("name").expect("name"),
            )
        }
    };
    let (json, _) = big_marker();
    f.write(rel, &json);
    f.scan().await;
    let file = f.file(rel).await;
    assert_eq!(
        row(&f, file.id.clone()).await,
        (
            "torrent".into(),
            "abc".into(),
            Some("Night (1968).mkv".into())
        )
    );

    // A rewritten marker (another release) updates the row.
    let marker = Marker::Usenet {
        server: "news.example:563:me".into(),
        layout: String::new(),
        size: 123_456_789,
        name: "night.1968.remux.mp4".into(),
        job: None,
    };
    f.write(rel, &serde_json::to_string(&marker).expect("marker"));
    f.scan().await;
    assert_eq!(f.file(rel).await.id, file.id);
    assert_eq!(
        row(&f, file.id).await,
        (
            "usenet".into(),
            "news.example:563:me".into(),
            Some("night.1968.remux.mp4".into())
        )
    );
    f.stop().await;
}

/// A marker row recorded with its size on disk (before markers recorded
/// their stream size) gets the stream size on the next scan, without a
/// re-probe.
#[tokio::test]
async fn a_scan_fixes_a_marker_row_with_its_disk_size() {
    let f = Fixture::movies().await;
    let rel = "Night (1968).kownip-stream";
    let (json, size) = big_marker();
    f.write(rel, &json);
    f.scan().await;
    let file = f.file(rel).await;
    f.store
        .set_file_size(&file.id, json.len() as i64)
        .await
        .expect("set size");

    let probes = f.engine.probes();
    let (result, _) = f.scan().await;
    assert_eq!(result.unchanged, 1, "{result:?}");
    assert_eq!(f.engine.probes(), probes, "the marker was re-probed");
    let fixed = f.file(rel).await;
    assert_eq!(fixed.size, size as i64);
    assert_eq!(fixed.probed_at, file.probed_at);
    f.stop().await;
}

// --- title identity ------------------------------------------------------

/// A series row `title` in the fixture's library with TMDB id `tmdb`.
async fn series_with_tmdb(f: &Fixture, title: &str, original: Option<&str>, tmdb: &str) -> String {
    let mut series = moss_catalog::Series {
        library_id: f.lib.id.clone(),
        title: title.to_string(),
        sort_title: title.to_string(),
        original_title: original.unwrap_or_default().to_string(),
        ..moss_catalog::Series::default()
    };
    f.store.create_series(&mut series).await.expect("series");
    f.db.db()
        .query(
            "INSERT INTO external_ids (owner_kind, owner_id, provider, external_id) VALUES (?, ?, 'tmdb', ?)",
        )
        .bind(moss_catalog::OWNER_SERIES)
        .bind(series.id.as_str())
        .bind(tmdb)
        .execute(f.db.db())
        .await
        .expect("external id");
    series.id
}

/// The series the episode file at `rel` belongs to, and whether that
/// episode has a file (what keeps the wanted search off it).
async fn series_of(f: &Fixture, rel: &str) -> (String, bool) {
    let file = f.file(rel).await;
    assert_eq!(file.owner_kind, moss_catalog::OWNER_EPISODE);
    let row =
        f.db.db()
            .query("SELECT series_id, has_file FROM episodes WHERE id = ?")
            .bind(file.owner_id.as_str())
            .fetch_one(f.db.db())
            .await
            .expect("episode");
    (
        row.get::<String>("series_id").expect("series_id"),
        row.get::<bool>("has_file").expect("has_file"),
    )
}

const REPO_TITLE: &str = "Magic Repo Man: Dumped by My Party";
const REPO_E1: &str = "Magic Repo Man - Dumped by My Party/Season 1/Magic Repo Man - Dumped by My Party - S01E01 - WEBDL-1080p.mkv";
const REPO_E2: &str = "Magic Repo Man - Dumped by My Party/Season 1/Magic Repo Man - Dumped by My Party - S01E02 - WEBDL-1080p.mkv";

/// The naming engine writes `Title: Part` as `Title - Part`: the scan finds
/// the series by its title with the punctuation ignored, scan after scan,
/// and makes no second series (the loop that re-grabbed the episode).
#[tokio::test]
async fn scan_show_finds_a_series_whose_title_the_folder_name_changed() {
    let f = Fixture::shows().await;
    let id = series_with_tmdb(&f, REPO_TITLE, None, "250001").await;
    f.write(REPO_E1, "aa");
    f.scan().await;
    f.write(REPO_E2, "bb");
    let (result, _) = f.scan().await;
    assert_eq!(result.added, 1, "second scan");
    let series = f.store.list_series(&f.lib.id).await.expect("series");
    assert_eq!(series.len(), 1, "{series:?}");
    assert_eq!(series_of(&f, REPO_E1).await, (id.clone(), true));
    assert_eq!(series_of(&f, REPO_E2).await, (id, true));
    f.stop().await;
}

/// A folder named after the series' original title finds it too.
#[tokio::test]
async fn scan_show_finds_a_series_by_its_original_title() {
    let f = Fixture::shows().await;
    let id = series_with_tmdb(&f, "Spirited Show", Some("Sen: to Chihiro"), "250002").await;
    let rel = "Sen to Chihiro/Season 1/Sen to Chihiro - S01E01.mkv";
    f.write(rel, "aa");
    f.scan().await;
    assert_eq!(
        f.store.list_series(&f.lib.id).await.expect("series").len(),
        1
    );
    assert_eq!(series_of(&f, rel).await, (id, true));
    f.stop().await;
}

/// A file an import wrote goes to the series its target named, even in a
/// folder whose name matches no title (a folder a request picked); the rest
/// of that folder follows it.
#[tokio::test]
async fn scan_show_puts_an_imported_file_on_the_series_it_was_imported_for() {
    let f = Fixture::shows().await;
    let id = series_with_tmdb(&f, REPO_TITLE, None, "250001").await;
    // An older series of another title: the mark must not fall back to it.
    series_with_tmdb(&f, "Something Else", None, "999").await;
    let e1 = "Picked Folder/Season 1/Picked Folder - S01E01.mkv";
    let e2 = "Picked Folder/Season 1/Picked Folder - S01E02.mkv";
    let target = serde_json::json!({
        "kind": "episode",
        "library_id": f.lib.id,
        "title": REPO_TITLE,
        "tmdb_id": 250001,
        "season": 1,
        "episodes": [{"number": 1}, {"number": 2}],
    })
    .to_string();
    for rel in [e1, e2] {
        moss_catalog::file_quality::put_import_mark(
            f.db.db(),
            &f.lib.id,
            rel,
            "Magic.Repo.Man.S01E01.1080p.WEB-DL-GRP",
            Some("g1"),
            Some(&target),
        )
        .await
        .expect("mark");
        f.write(rel, "aa");
    }
    f.scan().await;
    let series = f.store.list_series(&f.lib.id).await.expect("series");
    assert_eq!(series.len(), 2, "no series made for the folder: {series:?}");
    assert_eq!(series_of(&f, e1).await, (id.clone(), true));
    assert_eq!(series_of(&f, e2).await, (id, true));
    f.stop().await;
}

/// Marks the episode files `rels` as imported for `target`, and writes them.
async fn import_marked(f: &Fixture, rels: &[&str], target: &serde_json::Value) {
    let target = target.to_string();
    for rel in rels {
        moss_catalog::file_quality::put_import_mark(
            f.db.db(),
            &f.lib.id,
            rel,
            "Magic.Repo.Man.S01E01.1080p.WEB-DL-GRP",
            Some("g1"),
            Some(&target),
        )
        .await
        .expect("mark");
        f.write(rel, "aa");
    }
}

/// Two series rows of one show: an imported file goes to the row its
/// target's `title_id` names, not the oldest one.
#[tokio::test]
async fn scan_show_puts_an_imported_file_on_the_series_row_the_grab_named() {
    let f = Fixture::shows().await;
    let older = series_with_tmdb(&f, REPO_TITLE, None, "250001").await;
    let newer = series_with_tmdb(&f, REPO_TITLE, None, "250001").await;
    f.db.db()
        .query("UPDATE series SET added_at = added_at + 1000 WHERE id = ?")
        .bind(newer.as_str())
        .execute(f.db.db())
        .await
        .expect("newer");
    let e1 = "Picked Folder/Season 1/Picked Folder - S01E01.mkv";
    let e2 = "Picked Folder/Season 1/Picked Folder - S01E02.mkv";
    let target = serde_json::json!({
        "kind": "episode",
        "library_id": f.lib.id,
        "title": REPO_TITLE,
        "tmdb_id": 250001,
        "season": 1,
        "episodes": [{"number": 1}, {"number": 2}],
        "title_id": newer,
    });
    import_marked(&f, &[e1, e2], &target).await;
    f.scan().await;
    assert_eq!(series_of(&f, e1).await, (newer.clone(), true));
    assert_eq!(series_of(&f, e2).await, (newer, true));
    let files: i64 =
        f.db.db()
            .query(
                "SELECT COUNT(*) AS n FROM video_files v JOIN episodes e ON e.id = v.owner_id \
             WHERE e.series_id = ?",
            )
            .bind(older.as_str())
            .fetch_one(f.db.db())
            .await
            .expect("count")
            .get("n")
            .expect("n");
    assert_eq!(files, 0);
    f.stop().await;
}

/// A target whose `title_id` names no row (the series was removed) finds
/// the series by its ids.
#[tokio::test]
async fn scan_show_finds_the_series_by_its_ids_when_the_named_row_is_gone() {
    let f = Fixture::shows().await;
    let id = series_with_tmdb(&f, REPO_TITLE, None, "250001").await;
    let e1 = "Picked Folder/Season 1/Picked Folder - S01E01.mkv";
    let target = serde_json::json!({
        "kind": "episode",
        "library_id": f.lib.id,
        "title": REPO_TITLE,
        "tmdb_id": 250001,
        "season": 1,
        "episodes": [{"number": 1}],
        "title_id": "gone",
    });
    import_marked(&f, &[e1], &target).await;
    f.scan().await;
    assert_eq!(series_of(&f, e1).await, (id, true));
    f.stop().await;
}

/// A film whose title the folder name changed (`Title: Part`) is found, not
/// made again.
#[tokio::test]
async fn scan_movie_finds_a_film_whose_title_the_folder_name_changed() {
    let f = Fixture::movies().await;
    let mut movie = moss_catalog::Movie {
        library_id: f.lib.id.clone(),
        title: "Star Wars: Episode IV".to_string(),
        sort_title: "Star Wars: Episode IV".to_string(),
        year: 1977,
        ..moss_catalog::Movie::default()
    };
    f.store.create_movie(&mut movie).await.expect("movie");
    let rel = "Star Wars - Episode IV (1977)/Star Wars - Episode IV (1977).mkv";
    f.write(rel, "aa");
    f.scan().await;
    assert_eq!(
        f.store.list_movies(&f.lib.id).await.expect("movies").len(),
        1
    );
    let file = f.file(rel).await;
    assert_eq!(file.owner_kind, moss_catalog::OWNER_MOVIE);
    assert_eq!(file.owner_id, movie.id);
    f.stop().await;
}

/// An imported film goes to the movie its target named, whatever its
/// folder is called.
#[tokio::test]
async fn scan_movie_puts_an_imported_file_on_the_film_it_was_imported_for() {
    let f = Fixture::movies().await;
    let mut movie = moss_catalog::Movie {
        library_id: f.lib.id.clone(),
        title: "The Movie".to_string(),
        sort_title: "The Movie".to_string(),
        year: 2021,
        ..moss_catalog::Movie::default()
    };
    f.store.create_movie(&mut movie).await.expect("movie");
    f.db.db()
        .query(
            "INSERT INTO external_ids (owner_kind, owner_id, provider, external_id) VALUES (?, ?, 'tmdb', '603')",
        )
        .bind(moss_catalog::OWNER_MOVIE)
        .bind(movie.id.as_str())
        .execute(f.db.db())
        .await
        .expect("external id");
    let rel = "My Pick (2021)/My Pick (2021).mkv";
    let target = serde_json::json!({
        "kind": "movie",
        "library_id": f.lib.id,
        "title": "The Movie",
        "tmdb_id": 603,
    })
    .to_string();
    moss_catalog::file_quality::put_import_mark(
        f.db.db(),
        &f.lib.id,
        rel,
        "The.Movie.2021.1080p.WEB-DL-GRP",
        None,
        Some(&target),
    )
    .await
    .expect("mark");
    f.write(rel, "aa");
    f.scan().await;
    assert_eq!(
        f.store.list_movies(&f.lib.id).await.expect("movies").len(),
        1
    );
    assert_eq!(f.file(rel).await.owner_id, movie.id);
    f.stop().await;
}
