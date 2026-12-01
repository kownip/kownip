//! The scheduler's behaviour tests: the dispatcher started for real, handlers
//! that block until the test releases them, and time driven by the fake clock.
//! Port of `scheduler_test.go`, `priority_test.go` and the scheduler-driven
//! half of `observe_test.go`.
//!
//! Every wait is bounded: a channel receive has a five-second timeout that
//! fails the test, and a store poll has the same deadline. Nothing waits for a
//! duration and hopes.

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration as StdDuration, Instant};

use tokio::sync::{mpsc, Semaphore};
use tokio::task::JoinHandle;
use tokio_util::sync::CancellationToken;

use serde_json::json;

use crate::platform::db::{dbtest, Db};
use crate::platform::tasks::clock::FakeClock;
use crate::platform::tasks::*;
use crate::timestamp::{Duration, Timestamp, HOUR, MILLISECOND, MINUTE, SECOND};

/// How long a test waits for an event before failing.
const WAIT: StdDuration = StdDuration::from_secs(5);

/// The boxed future a [`Handler`] returns.
type BoxFut = std::pin::Pin<
    Box<dyn std::future::Future<Output = std::result::Result<(), TaskFailure>> + Send>,
>;

/// Boxes a handler body with the concrete return type `Kind::new` wants.
fn boxed(
    future: impl std::future::Future<Output = std::result::Result<(), TaskFailure>> + Send + 'static,
) -> BoxFut {
    Box::pin(future)
}

/// A kind whose handler is already built (a [`Gate`]'s, say).
fn owned_kind(name: &str, handle: Handler) -> Kind {
    Kind::new(name, move |task, runtime| handle(task, runtime))
}

// --- fixtures ---------------------------------------------------------

/// The keys a handler ran, in order.
#[derive(Default)]
pub(crate) struct Recorder {
    keys: Mutex<Vec<String>>,
}

impl Recorder {
    fn add(&self, key: &str) {
        if let Ok(mut keys) = self.keys.lock() {
            keys.push(key.to_string());
        }
    }

    fn list(&self) -> Vec<String> {
        self.keys.lock().map(|k| k.clone()).unwrap_or_default()
    }

    fn count(&self) -> usize {
        self.keys.lock().map(|k| k.len()).unwrap_or(0)
    }
}

/// Reports the scheduler's start and finish hooks, as Go's `observed` does.
#[derive(Default)]
struct Observed {
    starts: Mutex<Vec<Duration>>,
    finishes: Mutex<Vec<String>>,
}

impl Observed {
    fn start(&self, _kind: &str, wait: Duration) {
        if let Ok(mut starts) = self.starts.lock() {
            starts.push(wait);
        }
    }

    fn finish(&self, kind: &str, outcome: &str, _took: Duration) {
        if let Ok(mut finishes) = self.finishes.lock() {
            finishes.push(format!("{kind}:{outcome}"));
        }
    }

    fn snapshot(&self) -> (Vec<Duration>, Vec<String>) {
        let starts = self.starts.lock().map(|s| s.clone()).unwrap_or_default();
        let finishes = self.finishes.lock().map(|f| f.clone()).unwrap_or_default();
        (starts, finishes)
    }

    fn count(&self, want: &str) -> usize {
        self.snapshot()
            .1
            .iter()
            .filter(|got| got.as_str() == want)
            .count()
    }
}

/// A handler that reports it started, then blocks until the test releases it.
#[derive(Clone)]
struct Gate {
    started: mpsc::UnboundedSender<String>,
    received: Arc<tokio::sync::Mutex<mpsc::UnboundedReceiver<String>>>,
    release: Arc<Semaphore>,
}

impl Gate {
    fn new() -> Gate {
        let (tx, rx) = mpsc::unbounded_channel();
        Gate {
            started: tx,
            received: Arc::new(tokio::sync::Mutex::new(rx)),
            release: Arc::new(Semaphore::new(0)),
        }
    }

    /// Lets one blocked handler return.
    fn release(&self) {
        self.release.add_permits(1);
    }

    fn handler(&self) -> Handler {
        let gate = self.clone();
        Arc::new(move |task: Task, runtime: Runtime| {
            let gate = gate.clone();
            boxed(async move { gate.wait(&task.key, &runtime).await })
        })
    }

    /// Reports a start and blocks until released or the attempt is cancelled.
    /// A handler that must log or report before blocking calls this itself.
    async fn wait(&self, key: &str, runtime: &Runtime) -> std::result::Result<(), TaskFailure> {
        let _ = self.started.send(key.to_string());
        let token = runtime.cancel_token();
        tokio::select! {
            permit = self.release.acquire() => {
                // One release lets exactly one handler through: the permit must
                // not go back to the semaphore when this arm ends.
                if let Ok(permit) = permit {
                    permit.forget();
                }
                Ok(())
            }
            _ = token.cancelled() => Err(TaskFailure::plain("context canceled")),
        }
    }

    /// One start, or `None` after the deadline.
    async fn next_start(&self) -> Option<String> {
        let mut received = self.received.lock().await;
        tokio::time::timeout(WAIT, received.recv())
            .await
            .ok()
            .flatten()
    }

    async fn expect_start(&self, want: &[&str]) {
        let mut got = Vec::new();
        for _ in 0..want.len() {
            match self.next_start().await {
                Some(key) => got.push(key),
                None => panic!("timed out waiting for starts {want:?} (got {got:?})"),
            }
        }
        for key in want {
            assert!(
                got.iter().any(|g| g == key),
                "started {got:?}, want {want:?}"
            );
        }
    }

    /// One start of any task.
    async fn next(&self) -> String {
        self.next_start()
            .await
            .expect("timed out waiting for a start")
    }

    async fn expect_quiet(&self) {
        settle().await;
        let mut received = self.received.lock().await;
        if let Ok(key) = received.try_recv() {
            panic!("unexpected start of {key}");
        }
    }
}

/// Captures what the test's tracing subscriber writes, for the process log.
#[derive(Clone, Default)]
struct LogCapture(Arc<Mutex<Vec<u8>>>);

impl std::io::Write for LogCapture {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.0.lock().expect("log lock").extend_from_slice(buf);
        Ok(buf.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

impl<'a> tracing_subscriber::fmt::MakeWriter<'a> for LogCapture {
    type Writer = LogCapture;

    fn make_writer(&'a self) -> LogCapture {
        self.clone()
    }
}

/// A scheduler over a fresh database, its fake clock, and the kinds registered.
/// `run` starts the dispatcher; `stop` closes it and waits for the loop.
struct Harness {
    db: Db,
    store: Arc<Store>,
    clock: Arc<FakeClock>,
    sizes: Arc<Mutex<LaneSizes>>,
    age_after: Arc<Mutex<Duration>>,
    scheduler: Arc<Scheduler>,
    obs: Arc<Observed>,
    log: LogCapture,
    _log_guard: tracing::subscriber::DefaultGuard,
    runs: Mutex<Vec<(CancellationToken, JoinHandle<()>)>>,
    prunes: Mutex<Vec<CancellationToken>>,
    _guard: dbtest::TestDb,
}

impl Harness {
    async fn new(sizes: LaneSizes, kinds: Vec<Kind>) -> Harness {
        Harness::with_governor(sizes, kinds, None).await
    }

    async fn with_governor(
        sizes: LaneSizes,
        kinds: Vec<Kind>,
        governor: Option<Arc<dyn Governor>>,
    ) -> Harness {
        let guard = dbtest::open_test_db().await;
        let db = guard.db().clone();
        let store = Arc::new(Store::new(db.clone()));
        let clock = Arc::new(FakeClock::at_time(Timestamp(1_700_000_000_000)));
        let sizes = Arc::new(Mutex::new(sizes));
        let age_after = Arc::new(Mutex::new(Duration::ZERO));
        let obs = Arc::new(Observed::default());

        let log = LogCapture::default();
        let subscriber = tracing_subscriber::fmt()
            .with_writer(log.clone())
            .with_ansi(false)
            .with_max_level(tracing::Level::DEBUG)
            .finish();
        let log_guard = crate::platform::testlog::capture(subscriber);

        let sizes_source = Arc::clone(&sizes);
        let age_source = Arc::clone(&age_after);
        let start_obs = Arc::clone(&obs);
        let finish_obs = Arc::clone(&obs);
        let scheduler = Scheduler::new(
            Arc::clone(&store),
            Options {
                clock: Some(clock.clone()),
                governor,
                sizes: Some(Arc::new(move || *sizes_source.lock().expect("sizes"))),
                age_after: Some(Arc::new(move || *age_source.lock().expect("age"))),
                on_start: Some(Arc::new(move |kind, wait| start_obs.start(kind, wait))),
                on_finish: Some(Arc::new(move |kind, outcome, took| {
                    finish_obs.finish(kind, outcome, took)
                })),
                ..Options::default()
            },
        );
        for kind in kinds {
            scheduler.register(kind).expect("register kind");
        }
        Harness {
            db,
            store,
            clock,
            sizes,
            age_after,
            scheduler: Arc::new(scheduler),
            obs,
            log,
            _log_guard: log_guard,
            runs: Mutex::new(Vec::new()),
            prunes: Mutex::new(Vec::new()),
            _guard: guard,
        }
    }

    fn now(&self) -> Timestamp {
        self.clock.current()
    }

    fn advance(&self, d: Duration) {
        self.clock.advance(d);
    }

    fn set_sizes(&self, sizes: LaneSizes) {
        *self.sizes.lock().expect("sizes") = sizes;
    }

    fn set_age_after(&self, age: Duration) {
        *self.age_after.lock().expect("age") = age;
    }

    /// Starts the scheduler's run loop.
    fn run(&self) {
        self.run_with(Arc::clone(&self.scheduler));
    }

    fn run_with(&self, scheduler: Arc<Scheduler>) {
        let cancel = CancellationToken::new();
        let token = cancel.clone();
        let handle = tokio::spawn(async move {
            if let Err(error) = scheduler.run(token).await {
                panic!("Run: {error}");
            }
        });
        if let Ok(mut runs) = self.runs.lock() {
            runs.push((cancel, handle));
        }
    }

    fn run_prune(&self, policy: impl Fn() -> PrunePolicy + Send + Sync + 'static) {
        let schedule = crate::schedule::Live::new(
            crate::schedule::Schedule::Every(Scheduler::PRUNE_EVERY),
            Arc::new(crate::schedule::ServerZone::default()),
        );
        self.run_prune_on(schedule, |_| {}, policy);
    }

    fn run_prune_on(
        &self,
        schedule: Arc<crate::schedule::Live>,
        planned: impl Fn(Timestamp) + Send + Sync + 'static,
        policy: impl Fn() -> PrunePolicy + Send + Sync + 'static,
    ) {
        let cancel = CancellationToken::new();
        tokio::spawn(Arc::clone(&self.scheduler).run_prune(
            cancel.clone(),
            schedule,
            planned,
            policy,
        ));
        if let Ok(mut prunes) = self.prunes.lock() {
            prunes.push(cancel);
        }
    }

    /// A second scheduler over the same store and clock (a restart).
    fn new_scheduler(&self, kinds: Vec<Kind>) -> Arc<Scheduler> {
        let sizes = Arc::clone(&self.sizes);
        let age = Arc::clone(&self.age_after);
        let scheduler = Scheduler::new(
            Arc::clone(&self.store),
            Options {
                clock: Some(self.clock.clone()),
                sizes: Some(Arc::new(move || *sizes.lock().expect("sizes"))),
                age_after: Some(Arc::new(move || *age.lock().expect("age"))),
                ..Options::default()
            },
        );
        for kind in kinds {
            scheduler.register(kind).expect("register kind");
        }
        Arc::new(scheduler)
    }

    async fn stop(&self) {
        self.scheduler.close().await;
        if let Ok(mut prunes) = self.prunes.lock() {
            for token in prunes.drain(..) {
                token.cancel();
            }
        }
        let runs: Vec<(CancellationToken, JoinHandle<()>)> = match self.runs.lock() {
            Ok(mut runs) => runs.drain(..).collect(),
            Err(_) => Vec::new(),
        };
        for (token, handle) in runs {
            token.cancel();
            let _ = handle.await;
        }
    }

    fn process_log(&self) -> String {
        String::from_utf8_lossy(&self.log.0.lock().expect("log lock")).to_string()
    }

    // --- store reads ---------------------------------------------------

    async fn try_task_by_key(&self, kind: &str, key: &str) -> Option<Task> {
        let row = self
            .db
            .query("SELECT id FROM tasks WHERE kind = ? AND key = ? ORDER BY created_at DESC")
            .bind(kind)
            .bind(key)
            .fetch_optional(&self.db)
            .await
            .ok()
            .flatten()?;
        let id: String = row.get_index(0).ok()?;
        self.store.get_task(&id).await.ok()
    }

    async fn task(&self, kind: &str, key: &str) -> Task {
        self.try_task_by_key(kind, key)
            .await
            .unwrap_or_else(|| panic!("no task {kind}/{key}"))
    }

    async fn get_job(&self, id: &str) -> Job {
        self.store.get_job(id).await.expect("get job")
    }

    async fn pending(&self) -> BTreeMap<String, PendingTask> {
        self.store
            .list_pending()
            .await
            .expect("pending")
            .into_iter()
            .map(|p| (format!("{}/{}", p.kind, p.key), p))
            .collect()
    }

    async fn claim(&self, id: &str) -> Task {
        self.store
            .claim(id)
            .await
            .expect("claim")
            .expect("claim changed a task")
    }

    // --- actions -------------------------------------------------------

    async fn start_job(&self, kind: &str, key: &str, p: Priority, seed: Vec<NewTask>) -> Job {
        let (job, _) = self
            .scheduler
            .start_job(
                &NewJob {
                    kind: kind.to_string(),
                    key: key.to_string(),
                    priority: p,
                    ..NewJob::default()
                },
                seed,
            )
            .await
            .expect("start job");
        job
    }

    async fn enqueue(&self, p: Priority, tasks: Vec<NewTask>) {
        self.scheduler.enqueue(p, tasks).await.expect("enqueue");
    }

    // --- waits ---------------------------------------------------------

    async fn wait_for<F, Fut>(&self, what: &str, mut cond: F)
    where
        F: FnMut() -> Fut,
        Fut: std::future::Future<Output = bool>,
    {
        let deadline = Instant::now() + WAIT;
        loop {
            if cond().await {
                return;
            }
            assert!(Instant::now() < deadline, "timed out waiting for {what}");
            tokio::time::sleep(StdDuration::from_millis(1)).await;
        }
    }

    /// Waits until the fake clock has at least `n` timers armed.
    ///
    /// A loop arms its next timer only after its pass is fully done, so a test
    /// that advances the clock the moment the pass's writes become visible can
    /// move time past the not-yet-armed due time and then wait forever. On a
    /// slower driver (Postgres) that window is wide enough to lose the race.
    /// Waiting for the arm is what Go's fake clock tests get by the pass being
    /// fast; here it is an explicit event.
    async fn wait_armed(&self, what: &str, n: usize) {
        let clock = Arc::clone(&self.clock);
        self.wait_for(what, move || {
            let clock = Arc::clone(&clock);
            async move { clock.armed() >= n }
        })
        .await;
    }

    async fn wait_task<F>(&self, what: &str, kind: &str, key: &str, cond: F) -> Task
    where
        F: Fn(&Task) -> bool,
    {
        let deadline = Instant::now() + WAIT;
        loop {
            if let Some(task) = self.try_task_by_key(kind, key).await {
                if cond(&task) {
                    return task;
                }
            }
            assert!(Instant::now() < deadline, "timed out waiting for {what}");
            tokio::time::sleep(StdDuration::from_millis(1)).await;
        }
    }

    async fn wait_job<F>(&self, what: &str, id: &str, cond: F) -> Job
    where
        F: Fn(&Job) -> bool,
    {
        let deadline = Instant::now() + WAIT;
        loop {
            if let Ok(job) = self.store.get_job(id).await {
                if cond(&job) {
                    return job;
                }
            }
            assert!(Instant::now() < deadline, "timed out waiting for {what}");
            tokio::time::sleep(StdDuration::from_millis(1)).await;
        }
    }
}

/// Lets the scheduler act on something that should not happen, so a following
/// check of "nothing changed" is meaningful.
async fn settle() {
    tokio::time::sleep(StdDuration::from_millis(40)).await;
}

fn quick_kind(name: &str, rec: Arc<Recorder>, lanes: &[&str]) -> Kind {
    let mut kind = Kind::new(name, move |task, _runtime| {
        let rec = Arc::clone(&rec);
        boxed(async move {
            rec.add(&task.key);
            Ok(())
        })
    });
    kind.lanes = lanes.iter().map(|lane| lane.to_string()).collect();
    kind
}

fn nt(kind: &str, key: &str) -> NewTask {
    NewTask::new(kind, key)
}

// =====================================================================
// scheduler_test.go
// =====================================================================

#[tokio::test]
async fn ordering() {
    let rec = Arc::new(Recorder::default());
    let h = Harness::new(
        LaneSizes {
            workers: 1,
            ..LaneSizes::default()
        },
        vec![quick_kind("k", Arc::clone(&rec), &[])],
    )
    .await;
    // Created in this order, one second apart, before dispatch starts.
    for (key, priority) in [
        ("normal-a", Priority::Normal),
        ("requested-a", Priority::Requested),
        ("background-a", Priority::Background),
        ("idle-a", Priority::Idle),
        ("normal-b", Priority::Normal),
        ("requested-b", Priority::Requested),
    ] {
        h.start_job("j", key, priority, vec![nt("k", key)]).await;
        h.advance(SECOND);
    }
    h.run();
    let wait = Arc::clone(&rec);
    h.wait_for("six tasks", move || {
        let wait = Arc::clone(&wait);
        async move { wait.count() == 6 }
    })
    .await;
    assert_eq!(
        rec.list(),
        vec![
            "requested-a",
            "requested-b",
            "normal-a",
            "normal-b",
            "background-a",
            "idle-a"
        ],
        "order = {:?}",
        rec.list()
    );
    h.stop().await;
}

#[tokio::test]
async fn boost_sorts_first_at_its_level() {
    let rec = Arc::new(Recorder::default());
    let h = Harness::new(
        LaneSizes {
            workers: 1,
            ..LaneSizes::default()
        },
        vec![quick_kind("k", Arc::clone(&rec), &[])],
    )
    .await;
    h.start_job("j", "a", Priority::Normal, vec![nt("k", "a")])
        .await;
    h.advance(SECOND);
    h.start_job("j", "b", Priority::Normal, vec![nt("k", "b")])
        .await;
    // A preempted task is requeued boosted; the store sets that, the index must
    // honour it.
    let b = h.task("k", "b").await;
    h.db.query("UPDATE tasks SET boost = 1 WHERE id = ?")
        .bind(&b.id)
        .execute(&h.db)
        .await
        .expect("boost");
    h.run();
    let wait = Arc::clone(&rec);
    h.wait_for("two tasks", move || {
        let wait = Arc::clone(&wait);
        async move { wait.count() == 2 }
    })
    .await;
    assert_eq!(rec.list()[0], "b", "order = {:?}", rec.list());
    h.stop().await;
}

#[tokio::test]
async fn run_after_waits_for_the_clock() {
    let rec = Arc::new(Recorder::default());
    let h = Harness::new(
        LaneSizes::default(),
        vec![quick_kind("k", Arc::clone(&rec), &[])],
    )
    .await;
    h.run();
    h.enqueue(
        Priority::Normal,
        vec![
            NewTask {
                kind: "k".to_string(),
                key: "later".to_string(),
                run_after: h.now().add(HOUR),
                ..NewTask::default()
            },
            nt("k", "now"),
        ],
    )
    .await;
    let wait = Arc::clone(&rec);
    h.wait_for("the immediate task", move || {
        let wait = Arc::clone(&wait);
        async move { wait.count() == 1 }
    })
    .await;
    h.advance(Duration(59 * MINUTE.0));
    settle().await;
    assert_eq!(rec.count(), 1, "run_after task ran early: {:?}", rec.list());
    h.advance(MINUTE);
    let wait = Arc::clone(&rec);
    h.wait_for("the delayed task", move || {
        let wait = Arc::clone(&wait);
        async move { wait.count() == 2 }
    })
    .await;
    h.stop().await;
}

#[tokio::test]
async fn lanes_and_no_head_of_line_blocking() {
    let disk = Gate::new();
    let tmdb = Gate::new();
    let free = Gate::new();
    let mut d = owned_kind("d", disk.handler());
    d.lanes = vec![LANE_DISK.to_string()];
    let mut t = owned_kind("t", tmdb.handler());
    t.lanes = vec![LANE_TMDB.to_string()];
    let f = owned_kind("f", free.handler());
    let h = Harness::new(
        LaneSizes {
            workers: 4,
            disk: 2,
            tmdb: 1,
            ..LaneSizes::default()
        },
        vec![d, t, f],
    )
    .await;
    h.run();
    // Oldest first: the third disk task and the second tmdb task are blocked by
    // their lanes, and the free task behind them still runs.
    for task in [
        nt("d", "d1"),
        nt("d", "d2"),
        nt("d", "d3"),
        nt("t", "t1"),
        nt("t", "t2"),
        nt("f", "f1"),
    ] {
        h.enqueue(Priority::Normal, vec![task]).await;
        h.advance(MILLISECOND);
    }
    disk.expect_start(&["d1", "d2"]).await;
    tmdb.expect_start(&["t1"]).await;
    free.expect_start(&["f1"]).await;
    disk.expect_quiet().await;
    tmdb.expect_quiet().await;

    let used: BTreeMap<String, i64> = h
        .scheduler
        .lanes()
        .into_iter()
        .map(|lane| (lane.name, lane.used))
        .collect();
    assert_eq!(
        (
            used.get(LANE_WORKERS).copied(),
            used.get(LANE_DISK).copied(),
            used.get(LANE_TMDB).copied()
        ),
        (Some(4), Some(2), Some(1)),
        "lanes used = {used:?}, want workers 4, disk 2, tmdb 1"
    );

    disk.release();
    disk.expect_start(&["d3"]).await;
    tmdb.expect_quiet().await;
    tmdb.release();
    tmdb.expect_start(&["t2"]).await;
    for _ in 0..3 {
        disk.release();
    }
    tmdb.release();
    free.release();
    h.stop().await;
}

#[tokio::test]
async fn workers_lane_caps_everything() {
    let a = Gate::new();
    let b = Gate::new();
    let h = Harness::new(
        LaneSizes {
            workers: 2,
            ..LaneSizes::default()
        },
        vec![owned_kind("a", a.handler()), owned_kind("b", b.handler())],
    )
    .await;
    h.run();
    for task in [nt("a", "1"), nt("a", "2"), nt("b", "3")] {
        h.enqueue(Priority::Normal, vec![task]).await;
        h.advance(MILLISECOND);
    }
    a.expect_start(&["1", "2"]).await;
    b.expect_quiet().await;
    a.release();
    b.expect_start(&["3"]).await;
    a.release();
    b.release();
    h.stop().await;
}

#[tokio::test]
async fn lane_sizes_change_on_wake() {
    let g = Gate::new();
    let h = Harness::new(
        LaneSizes {
            workers: 1,
            ..LaneSizes::default()
        },
        vec![owned_kind("g", g.handler())],
    )
    .await;
    h.run();
    for key in ["1", "2"] {
        h.enqueue(Priority::Normal, vec![nt("g", key)]).await;
        h.advance(MILLISECOND);
    }
    g.expect_start(&["1"]).await;
    g.expect_quiet().await;
    h.set_sizes(LaneSizes {
        workers: 2,
        ..LaneSizes::default()
    }); // a settings change, then a wake
    h.scheduler.wake();
    g.expect_start(&["2"]).await;
    g.release();
    g.release();
    h.stop().await;
}

/// A governor whose disk capacity the test sets.
struct DiskGovernor {
    disk: Arc<AtomicI64>,
}

impl Governor for DiskGovernor {
    fn capacity(&self, lane: &str, configured: i64) -> i64 {
        if lane == LANE_DISK {
            self.disk.load(Ordering::SeqCst)
        } else {
            configured
        }
    }
}

#[tokio::test]
async fn governor_sets_capacity() {
    let g = Gate::new();
    let disk = Arc::new(AtomicI64::new(1));
    let mut kind = owned_kind("d", g.handler());
    kind.lanes = vec![LANE_DISK.to_string()];
    let h = Harness::with_governor(
        LaneSizes::default(),
        vec![kind],
        Some(Arc::new(DiskGovernor {
            disk: Arc::clone(&disk),
        })),
    )
    .await;
    h.run();
    for key in ["1", "2"] {
        h.enqueue(Priority::Normal, vec![nt("d", key)]).await;
        h.advance(MILLISECOND);
    }
    g.expect_start(&["1"]).await;
    g.expect_quiet().await;
    disk.store(2, Ordering::SeqCst);
    h.scheduler.wake();
    g.expect_start(&["2"]).await;
    g.release();
    g.release();
    h.stop().await;
}

/// A handler that always fails and records when it ran and at what priority.
struct Flaky {
    calls: Mutex<Vec<(Timestamp, Priority)>>,
    clock: Arc<FakeClock>,
}

impl Flaky {
    fn handler(flaky: &Arc<Flaky>) -> Handler {
        let flaky = Arc::clone(flaky);
        Arc::new(move |task: Task, _runtime: Runtime| {
            let flaky = Arc::clone(&flaky);
            boxed(async move {
                if let Ok(mut calls) = flaky.calls.lock() {
                    calls.push((flaky.clock.current(), task.priority));
                }
                Err(TaskFailure::plain("nope"))
            })
        })
    }

    fn count(&self) -> usize {
        self.calls.lock().map(|c| c.len()).unwrap_or(0)
    }

    fn priorities(&self) -> Vec<Priority> {
        self.calls
            .lock()
            .map(|c| c.iter().map(|(_, p)| *p).collect())
            .unwrap_or_default()
    }
}

#[tokio::test]
async fn retries_backoff_and_idle_chain() {
    let h = Harness::new(LaneSizes::default(), Vec::new()).await;
    let flaky = Arc::new(Flaky {
        calls: Mutex::new(Vec::new()),
        clock: Arc::clone(&h.clock),
    });
    let mut kind = owned_kind("flaky", Flaky::handler(&flaky));
    kind.max_attempts = 3;
    kind.backoff = Some(Arc::new(steps(&[MINUTE, Duration(10 * MINUTE.0)])));
    h.scheduler.register(kind).expect("register");
    h.run();

    let job = h
        .start_job("j", "x", Priority::Normal, vec![nt("flaky", "a")])
        .await;
    let start = h.now();

    // Attempt 1 fails: pending again, one minute out, attempts used 1.
    let flaky_wait = Arc::clone(&flaky);
    let tk = h
        .wait_task("attempt 1 failed", "flaky", "a", move |tk| {
            flaky_wait.count() == 1 && tk.state == TaskState::Pending && tk.attempts == 1
        })
        .await;
    assert_eq!(
        tk.run_after,
        start.add(MINUTE),
        "run_after = {}, want {}",
        tk.run_after.0,
        start.add(MINUTE).0
    );
    h.advance(Duration(59 * SECOND.0));
    settle().await;
    assert_eq!(flaky.count(), 1, "retried before the backoff elapsed");
    h.advance(SECOND);
    let t2 = h.now();
    let flaky_wait = Arc::clone(&flaky);
    let tk = h
        .wait_task("attempt 2 failed", "flaky", "a", move |tk| {
            flaky_wait.count() == 2 && tk.state == TaskState::Pending && tk.attempts == 2
        })
        .await;
    assert_eq!(
        tk.run_after,
        t2.add(Duration(10 * MINUTE.0)),
        "run_after = {}, want {}",
        tk.run_after.0,
        t2.add(Duration(10 * MINUTE.0)).0
    );

    // Attempt 3 fails for good: failed, idle retry in a day; the job completes.
    h.advance(Duration(10 * MINUTE.0));
    let t3 = h.now();
    let flaky_wait = Arc::clone(&flaky);
    let tk = h
        .wait_task("failed", "flaky", "a", move |tk| {
            flaky_wait.count() == 3 && tk.state == TaskState::Failed
        })
        .await;
    assert_eq!(
        (tk.attempts, tk.retry_at),
        (3, t3.add(Duration(24 * HOUR.0))),
        "after attempts: attempts {} retry_at {}, want 3 and {}",
        tk.attempts,
        tk.retry_at.0,
        t3.add(Duration(24 * HOUR.0)).0
    );
    let job = h
        .wait_job("job completed", &job.id, |job| {
            job.state == JobState::Completed
        })
        .await;
    assert_eq!(
        job.tasks_failed, 1,
        "job tasks_failed = {}",
        job.tasks_failed
    );

    // The idle chain: one attempt each after 1 day, 3 days, 1 week; then it
    // stops.
    let plan = [
        (Duration(24 * HOUR.0), Some(Duration(72 * HOUR.0))),
        (Duration(72 * HOUR.0), Some(Duration(168 * HOUR.0))),
        (Duration(168 * HOUR.0), None),
    ];
    for (i, (wait, next)) in plan.iter().enumerate() {
        h.advance(*wait);
        let now = h.now();
        let flaky_wait = Arc::clone(&flaky);
        let index = i as i64;
        let tk = h
            .wait_task("idle retry fails", "flaky", "a", move |tk| {
                flaky_wait.count() == 4 + index as usize
                    && tk.state == TaskState::Failed
                    && tk.idle_retries == index + 1
            })
            .await;
        match next {
            None => assert!(
                tk.retry_at.is_zero(),
                "last idle retry left retry_at {}",
                tk.retry_at.0
            ),
            Some(next) => assert_eq!(
                tk.retry_at,
                now.add(*next),
                "idle retry {}: retry_at {}, want {}",
                i + 1,
                tk.retry_at.0,
                now.add(*next).0
            ),
        }
        assert_eq!(
            flaky.priorities()[3 + i],
            Priority::Idle,
            "idle retry {} ran at {:?}, want idle",
            i + 1,
            flaky.priorities()[3 + i]
        );
    }
    h.advance(Duration(1000 * HOUR.0));
    settle().await;
    assert_eq!(
        flaky.count(),
        6,
        "calls = {}, want 6 (3 attempts, 3 idle retries) and then nothing",
        flaky.count()
    );
    h.stop().await;
}

#[tokio::test]
async fn permanent_fails_at_once_and_keeps_idle_retries() {
    let h = Harness::new(LaneSizes::default(), Vec::new()).await;
    let calls = Arc::new(AtomicI64::new(0));
    let mut kind = Kind::new("perm", {
        let calls = Arc::clone(&calls);
        move |_task, _runtime| {
            let calls = Arc::clone(&calls);
            boxed(async move {
                calls.fetch_add(1, Ordering::SeqCst);
                Err(TaskFailure::permanent("bad file"))
            })
        }
    });
    kind.max_attempts = 3;
    h.scheduler.register(kind).expect("register");
    h.run();
    h.start_job("j", "x", Priority::Normal, vec![nt("perm", "a")])
        .await;
    let now = h.now();
    let tk = h
        .wait_task("failed", "perm", "a", |tk| tk.state == TaskState::Failed)
        .await;
    assert_eq!(
        (tk.attempts, tk.last_error.as_str(), tk.retry_at),
        (1, "bad file", now.add(Duration(24 * HOUR.0))),
        "task = attempts {} error {:?} retry_at {}",
        tk.attempts,
        tk.last_error,
        tk.retry_at.0
    );
    assert_eq!(
        calls.load(Ordering::SeqCst),
        1,
        "calls = {}, want 1",
        calls.load(Ordering::SeqCst)
    );
    h.stop().await;
}

#[tokio::test]
async fn fatal_to_job_fails_the_job() {
    let rec = Arc::new(Recorder::default());
    let h = Harness::new(
        LaneSizes {
            workers: 1,
            ..LaneSizes::default()
        },
        vec![
            Kind::new("fatal", |_task, _runtime| {
                boxed(async { Err(TaskFailure::fatal("root is gone")) })
            }),
            quick_kind("k", Arc::clone(&rec), &[]),
        ],
    )
    .await;
    // The sibling waits an hour, so it is still pending when the other fails.
    let job = h
        .start_job(
            "j",
            "x",
            Priority::Normal,
            vec![
                nt("fatal", "a"),
                NewTask {
                    kind: "k".to_string(),
                    key: "b".to_string(),
                    run_after: h.now().add(HOUR),
                    ..NewTask::default()
                },
            ],
        )
        .await;
    h.run();
    let job = h
        .wait_job("job failed", &job.id, |job| job.state == JobState::Failed)
        .await;
    assert_eq!(job.error, "root is gone", "job error = {:?}", job.error);
    settle().await;
    assert_eq!(
        rec.count(),
        0,
        "a sibling ran after the job failed: {:?}",
        rec.list()
    );
    assert_eq!(
        h.task("k", "b").await.state,
        TaskState::Canceled,
        "sibling state = {:?}, want canceled",
        h.task("k", "b").await.state
    );
    h.stop().await;
}

#[tokio::test]
async fn unavailable_pauses_the_lane() {
    let rec = Arc::new(Recorder::default());
    let tmdb_calls: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
    let mut m = Kind::new("m", {
        let calls = Arc::clone(&tmdb_calls);
        move |task, _runtime| {
            let calls = Arc::clone(&calls);
            boxed(async move {
                let first = {
                    let mut calls = calls.lock().expect("calls");
                    calls.push(task.key.clone());
                    calls.len() == 1
                };
                if first {
                    return Err(TaskFailure::unavailable("tmdb 503"));
                }
                Ok(())
            })
        }
    });
    m.lanes = vec![LANE_TMDB.to_string()];
    let mut d = quick_kind("d", Arc::clone(&rec), &[LANE_DISK]);
    d.name = "d".to_string();
    let h = Harness::new(
        LaneSizes {
            tmdb: 1,
            ..LaneSizes::default()
        },
        vec![m, d],
    )
    .await;
    h.run();
    let start = h.now();
    for key in ["a", "b"] {
        h.enqueue(Priority::Normal, vec![nt("m", key)]).await;
        h.advance(MILLISECOND);
    }
    h.wait_task("a requeued", "m", "a", |tk| {
        tk.state == TaskState::Pending && tk.attempts == 0 && tk.last_error.is_empty()
    })
    .await;
    let paused = {
        let deadline = Instant::now() + WAIT;
        loop {
            let found = h
                .scheduler
                .lanes()
                .into_iter()
                .find(|lane| lane.name == LANE_TMDB)
                .map(|lane| lane.paused_until)
                .unwrap_or_default();
            if !found.is_zero() {
                break found;
            }
            assert!(
                Instant::now() < deadline,
                "timed out waiting for lane paused"
            );
            tokio::time::sleep(StdDuration::from_millis(1)).await;
        }
    };
    let want = start
        .add(MILLISECOND)
        .add(MILLISECOND)
        .add(DEFAULT_LANE_PAUSE);
    assert!(
        paused.0 >= start.add(DEFAULT_LANE_PAUSE).0 && paused.0 <= want.0,
        "paused until {}, want about {}",
        paused.0,
        start.add(DEFAULT_LANE_PAUSE).0
    );

    // Other lanes keep working; the paused lane stays quiet.
    h.enqueue(Priority::Normal, vec![nt("d", "x")]).await;
    let wait = Arc::clone(&rec);
    h.wait_for("disk task", move || {
        let wait = Arc::clone(&wait);
        async move { wait.count() == 1 }
    })
    .await;
    settle().await;
    assert_eq!(
        tmdb_calls.lock().expect("calls").len(),
        1,
        "tmdb tasks ran during the pause: {:?}",
        tmdb_calls.lock().expect("calls")
    );

    h.advance(DEFAULT_LANE_PAUSE);
    let calls = Arc::clone(&tmdb_calls);
    h.wait_for("tmdb tasks resume", move || {
        let calls = Arc::clone(&calls);
        async move { calls.lock().expect("calls").len() == 3 }
    })
    .await;
    assert_eq!(
        *tmdb_calls.lock().expect("calls"),
        vec!["a".to_string(), "a".to_string(), "b".to_string()],
        "tmdb calls = {:?}, want a (unavailable), a, b",
        tmdb_calls.lock().expect("calls")
    );
    h.stop().await;
}

#[tokio::test]
async fn pause_resume_job() {
    let g = Gate::new();
    let h = Harness::new(
        LaneSizes {
            workers: 1,
            ..LaneSizes::default()
        },
        vec![owned_kind("k", g.handler())],
    )
    .await;
    let job = h
        .start_job(
            "j",
            "x",
            Priority::Normal,
            vec![nt("k", "1"), nt("k", "2"), nt("k", "3")],
        )
        .await;
    h.run();
    g.next().await;
    h.scheduler.pause_job(&job.id).await.expect("pause");
    g.release(); // not preemptible: it finishes
    let job_now = {
        let deadline = Instant::now() + WAIT;
        loop {
            let job_now = h.get_job(&job.id).await;
            if job_now.tasks_done == 1 {
                break job_now;
            }
            assert!(
                Instant::now() < deadline,
                "timed out waiting for task 1 done"
            );
            tokio::time::sleep(StdDuration::from_millis(1)).await;
        }
    };
    g.expect_quiet().await;
    assert_eq!(
        job_now.state,
        JobState::Paused,
        "job state = {:?}, want paused",
        job_now.state
    );
    h.scheduler.resume_job(&job.id).await.expect("resume");
    g.next().await;
    g.release();
    g.next().await;
    g.release();
    h.wait_job("job completed", &job.id, |job| {
        job.state == JobState::Completed
    })
    .await;
    h.stop().await;
}

#[tokio::test]
async fn pause_interrupts_preemptible_and_resumes_from_checkpoint() {
    let seen: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
    let started = Arc::new(tokio::sync::Notify::new());
    let mut kind = Kind::new("walk", {
        let seen = Arc::clone(&seen);
        let started = Arc::clone(&started);
        move |_task, runtime: Runtime| {
            let seen = Arc::clone(&seen);
            let started = Arc::clone(&started);
            boxed(async move {
                let checkpoint = runtime.checkpoint();
                let text = checkpoint
                    .as_ref()
                    .map(|value| serde_json::to_string(value).unwrap_or_default())
                    .unwrap_or_default();
                let first = {
                    let mut seen = seen.lock().expect("seen");
                    seen.push(text);
                    seen.len() == 1
                };
                if !first {
                    return Ok(());
                }
                runtime.save_checkpoint(json!({"dir": "b"}));
                started.notify_one();
                runtime.cancel_token().cancelled().await;
                Err(TaskFailure::plain("context canceled"))
            })
        }
    });
    kind.preemptible = true;
    let h = Harness::new(LaneSizes::default(), vec![kind]).await;
    h.run();
    let job = h
        .start_job("j", "x", Priority::Normal, vec![nt("walk", "lib")])
        .await;
    tokio::time::timeout(WAIT, started.notified())
        .await
        .expect("timed out waiting for the walk to start");
    h.scheduler.pause_job(&job.id).await.expect("pause");
    let tk = h
        .wait_task("walk requeued", "walk", "lib", |tk| {
            tk.state == TaskState::Pending
        })
        .await;
    assert_eq!(
        (
            tk.attempts,
            tk.checkpoint.clone(),
            serde_json::to_string(&tk.checkpoint).unwrap_or_default()
        ),
        (0, Some(json!({"dir": "b"})), "{\"dir\":\"b\"}".to_string()),
        "requeued task = attempts {} checkpoint {:?}, want 0 and the saved one",
        tk.attempts,
        tk.checkpoint
    );
    settle().await;
    assert_eq!(
        seen.lock().expect("seen").len(),
        1,
        "paused job's task ran again: {:?}",
        seen.lock().expect("seen")
    );
    h.scheduler.resume_job(&job.id).await.expect("resume");
    h.wait_job("job completed", &job.id, |job| {
        job.state == JobState::Completed
    })
    .await;
    assert_eq!(
        *seen.lock().expect("seen"),
        vec![String::new(), "{\"dir\":\"b\"}".to_string()],
        "checkpoints seen = {:?}, want [\"\" {{\"dir\":\"b\"}}]",
        seen.lock().expect("seen")
    );
    h.stop().await;
}

#[tokio::test]
async fn cancel_job_interrupts_and_cancels_pending() {
    let g = Gate::new();
    let h = Harness::new(
        LaneSizes {
            workers: 1,
            ..LaneSizes::default()
        },
        vec![owned_kind("k", g.handler())],
    )
    .await;
    let job = h
        .start_job(
            "j",
            "x",
            Priority::Normal,
            vec![nt("k", "1"), nt("k", "2"), nt("k", "3")],
        )
        .await;
    h.run();
    let running = g.next().await;
    h.scheduler.cancel_job(&job.id).await.expect("cancel");
    h.wait_task("running task canceled", "k", &running, |tk| {
        tk.state == TaskState::Canceled
    })
    .await;
    g.expect_quiet().await;
    for key in ["1", "2", "3"] {
        assert_eq!(
            h.task("k", key).await.state,
            TaskState::Canceled,
            "task {key} state = {:?}, want canceled",
            h.task("k", key).await.state
        );
    }
    assert_eq!(
        h.get_job(&job.id).await.state,
        JobState::Canceled,
        "job state = {:?}, want canceled",
        h.get_job(&job.id).await.state
    );
    let deadline = Instant::now() + WAIT;
    loop {
        if h.scheduler.running_tasks().is_empty() {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "timed out waiting for lane freed"
        );
        tokio::time::sleep(StdDuration::from_millis(1)).await;
    }
    h.stop().await;
}

#[tokio::test]
async fn restart_recovery() {
    let rec = Arc::new(Recorder::default());
    let h = Harness::new(
        LaneSizes::default(),
        vec![quick_kind("k", Arc::clone(&rec), &[])],
    )
    .await;
    // State a crash leaves behind: a running task, and a paused job.
    let j1 = h
        .start_job(
            "j",
            "one",
            Priority::Normal,
            vec![nt("k", "a"), nt("k", "b")],
        )
        .await;
    let a = h.pending().await["k/a"].id.clone();
    h.claim(&a).await;
    let j2 = h
        .start_job("j", "two", Priority::Normal, vec![nt("k", "c")])
        .await;
    h.store.pause_job(&j2.id).await.expect("pause");

    h.run();
    let wait = Arc::clone(&rec);
    h.wait_for("all three tasks", move || {
        let wait = Arc::clone(&wait);
        async move { wait.count() == 3 }
    })
    .await;
    h.wait_job("job one completed", &j1.id, |job| {
        job.state == JobState::Completed
    })
    .await;
    let job = h
        .wait_job("job two completed", &j2.id, |job| {
            job.state == JobState::Completed
        })
        .await;
    assert_eq!(
        job.tasks_done, 1,
        "job two done = {}, want 1",
        job.tasks_done
    );
    h.stop().await;
}

#[tokio::test]
async fn shutdown_requeues_and_resumes() {
    let seen: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
    let started = Arc::new(tokio::sync::Notify::new());
    let handler = {
        let seen = Arc::clone(&seen);
        let started = Arc::clone(&started);
        move |_task, runtime: Runtime| {
            let seen = Arc::clone(&seen);
            let started = Arc::clone(&started);
            boxed(async move {
                let text = runtime
                    .checkpoint()
                    .as_ref()
                    .map(|value| serde_json::to_string(value).unwrap_or_default())
                    .unwrap_or_default();
                let first = {
                    let mut seen = seen.lock().expect("seen");
                    seen.push(text);
                    seen.len() == 1
                };
                if !first {
                    return Ok(());
                }
                runtime.save_checkpoint(json!({"n": 7}));
                started.notify_one();
                runtime.cancel_token().cancelled().await;
                Err(TaskFailure::plain("context canceled"))
            })
        }
    };
    let mut kind = Kind::new("k", handler);
    kind.preemptible = true;
    let h = Harness::new(LaneSizes::default(), vec![kind]).await;
    let job = h
        .start_job("j", "x", Priority::Normal, vec![nt("k", "a")])
        .await;
    h.run();
    tokio::time::timeout(WAIT, started.notified())
        .await
        .expect("timed out waiting for the walk to start");
    h.scheduler.close().await; // no clock advance: close itself must flush
                               // Wait until the run loop has finished, as Go's `<-h.done` does.
    let deadline = Instant::now() + WAIT;
    while h
        .scheduler
        .running_tasks()
        .iter()
        .any(|run| run.kind == "k")
    {
        assert!(Instant::now() < deadline, "timed out waiting for shutdown");
        tokio::time::sleep(StdDuration::from_millis(1)).await;
    }
    let tk = h.task("k", "a").await;
    assert_eq!(
        (tk.state, tk.attempts),
        (TaskState::Pending, 0),
        "after shutdown: state {:?} attempts {} checkpoint {:?}",
        tk.state,
        tk.attempts,
        tk.checkpoint
    );
    assert_eq!(
        serde_json::to_string(&tk.checkpoint).unwrap_or_default(),
        "{\"n\":7}"
    );
    assert_eq!(
        h.get_job(&job.id).await.state,
        JobState::Running,
        "job state = {:?}, want running",
        h.get_job(&job.id).await.state
    );

    let mut kind = Kind::new("k", {
        let seen = Arc::clone(&seen);
        move |_task, runtime: Runtime| {
            let seen = Arc::clone(&seen);
            boxed(async move {
                let text = runtime
                    .checkpoint()
                    .as_ref()
                    .map(|value| serde_json::to_string(value).unwrap_or_default())
                    .unwrap_or_default();
                seen.lock().expect("seen").push(text);
                Ok(())
            })
        }
    });
    kind.preemptible = true;
    let second = h.new_scheduler(vec![kind]);
    h.run_with(second);
    h.wait_job("job completed", &job.id, |job| {
        job.state == JobState::Completed
    })
    .await;
    assert_eq!(
        *seen.lock().expect("seen"),
        vec![String::new(), "{\"n\":7}".to_string()],
        "checkpoints seen = {:?}, want the second run to resume from the first",
        seen.lock().expect("seen")
    );
    h.stop().await;
}

#[tokio::test]
async fn timeout_counts_as_failed_attempt() {
    let started = Arc::new(tokio::sync::Notify::new());
    let mut kind = Kind::new("slow", {
        let started = Arc::clone(&started);
        move |_task, runtime: Runtime| {
            let started = Arc::clone(&started);
            boxed(async move {
                started.notify_one();
                runtime.cancel_token().cancelled().await;
                Err(TaskFailure::plain("context canceled"))
            })
        }
    });
    kind.timeout = Duration(5 * MINUTE.0);
    kind.max_attempts = 3;
    kind.backoff = Some(Arc::new(steps(&[MINUTE])));
    let h = Harness::new(LaneSizes::default(), vec![kind]).await;
    h.run();
    h.start_job("j", "x", Priority::Normal, vec![nt("slow", "a")])
        .await;
    tokio::time::timeout(WAIT, started.notified())
        .await
        .expect("timed out waiting for the slow task to start");
    h.advance(Duration(4 * MINUTE.0 + 59 * SECOND.0));
    settle().await;
    assert_eq!(
        h.scheduler.running_tasks().len(),
        1,
        "running = {} before the timeout, want 1",
        h.scheduler.running_tasks().len()
    );
    h.advance(SECOND);
    let tk = h
        .wait_task("timed out", "slow", "a", |tk| {
            tk.state == TaskState::Pending && tk.attempts == 1
        })
        .await;
    assert!(
        tk.last_error.contains("timed out"),
        "last_error = {:?}, want a timeout",
        tk.last_error
    );
    h.stop().await;
}

#[tokio::test]
async fn no_progress_cancels_a_hung_task() {
    let started = Arc::new(tokio::sync::Notify::new());
    let poke = Arc::new(tokio::sync::Notify::new());
    let ack = Arc::new(tokio::sync::Notify::new());
    let mut kind = Kind::new("walk", {
        let started = Arc::clone(&started);
        let poke = Arc::clone(&poke);
        let ack = Arc::clone(&ack);
        move |_task, runtime: Runtime| {
            let started = Arc::clone(&started);
            let poke = Arc::clone(&poke);
            let ack = Arc::clone(&ack);
            boxed(async move {
                started.notify_one();
                let token = runtime.cancel_token();
                loop {
                    tokio::select! {
                        _ = poke.notified() => {
                            runtime.report(to_raw(&json!({"n": 1})));
                            ack.notify_one();
                        }
                        _ = token.cancelled() => {
                            return Err(TaskFailure::plain("context canceled"));
                        }
                    }
                }
            })
        }
    });
    kind.no_progress = Duration(30 * MINUTE.0);
    kind.max_attempts = 1;
    let h = Harness::new(LaneSizes::default(), vec![kind]).await;
    h.run();
    h.start_job("j", "x", Priority::Normal, vec![nt("walk", "lib")])
        .await;
    tokio::time::timeout(WAIT, started.notified())
        .await
        .expect("timed out waiting for the walk to start");
    h.advance(Duration(29 * MINUTE.0));
    tokio::time::timeout(WAIT, async {
        poke.notify_one();
        ack.notified().await;
    })
    .await
    .expect("timed out waiting for the report");
    h.advance(Duration(29 * MINUTE.0)); // 58 minutes in, 29 since the report
    settle().await;
    assert_eq!(
        h.scheduler.running_tasks().len(),
        1,
        "running = {}, want the task alive after a report",
        h.scheduler.running_tasks().len()
    );
    h.advance(Duration(2 * MINUTE.0));
    let tk = h
        .wait_task("no progress", "walk", "lib", |tk| {
            tk.state == TaskState::Failed
        })
        .await;
    assert!(
        tk.last_error.contains("no progress"),
        "last_error = {:?}, want no progress",
        tk.last_error
    );
    h.stop().await;
}

#[tokio::test]
async fn panic_is_recovered_and_logged() {
    let calls = Arc::new(AtomicI64::new(0));
    let mut kind = Kind::new("p", {
        let calls = Arc::clone(&calls);
        move |_task, _runtime| {
            let calls = Arc::clone(&calls);
            boxed(async move {
                if calls.fetch_add(1, Ordering::SeqCst) == 0 {
                    panic!("boom");
                }
                Ok(())
            })
        }
    });
    kind.backoff = Some(Arc::new(steps(&[MINUTE])));
    let h = Harness::new(LaneSizes::default(), vec![kind]).await;
    h.run();
    let job = h
        .start_job("j", "x", Priority::Normal, vec![nt("p", "a")])
        .await;
    let tk = h
        .wait_task("retry after panic", "p", "a", |tk| {
            tk.state == TaskState::Pending && tk.attempts == 1
        })
        .await;
    assert_eq!(
        tk.last_error, "panic: boom",
        "last_error = {:?}",
        tk.last_error
    );
    h.advance(MINUTE);
    h.wait_job("job completed", &job.id, |job| {
        job.state == JobState::Completed
    })
    .await;

    let store = Arc::clone(&h.store);
    let job_id = job.id.clone();
    h.wait_for("job log written", move || {
        let store = Arc::clone(&store);
        let job_id = job_id.clone();
        async move {
            store
                .job_logs(&job_id, 0, 0)
                .await
                .map(|lines| !lines.is_empty())
                .unwrap_or(false)
        }
    })
    .await;
    let logs = h.store.job_logs(&job.id, 0, 0).await.expect("logs");
    let panic_line = logs
        .iter()
        .find(|line| line.message == "task panicked")
        .unwrap_or_else(|| panic!("no panic line in the job log: {logs:?}"));
    let attrs = panic_line
        .attrs
        .as_ref()
        .and_then(|value| value.as_object())
        .unwrap_or_else(|| panic!("panic line has no attrs: {panic_line:?}"));
    assert_eq!(
        (
            attrs.get("kind").and_then(|v| v.as_str()),
            attrs.get("key").and_then(|v| v.as_str()),
            attrs.get("task").and_then(|v| v.as_str())
        ),
        (Some("p"), Some("a"), Some(tk.id.as_str())),
        "panic attrs = {attrs:?}"
    );
    assert_eq!(
        attrs.get("panic").and_then(|v| v.as_str()),
        Some("panic: boom"),
        "panic attr = {:?}",
        attrs.get("panic")
    );
    assert!(
        attrs
            .get("stack")
            .and_then(|v| v.as_str())
            .map(|stack| !stack.is_empty())
            .unwrap_or(false),
        "no stack in the panic attrs: {attrs:?}"
    );
    assert!(
        h.process_log().contains("task panicked"),
        "panic missing from the process log"
    );
    h.stop().await;
}

#[tokio::test]
async fn progress_result_warnings_and_checkpoint_flush_once_per_tick() {
    let g = Gate::new();
    let gate = g.clone();
    let kind = Kind::new("k", move |task, runtime: Runtime| {
        let gate = gate.clone();
        boxed(async move {
            runtime.report(to_raw(&json!({"n": 1})));
            runtime.report(to_raw(&json!({"n": 2})));
            runtime.save_checkpoint(json!({"cp": 9}));
            runtime
                .set_result(|_prev| to_raw(&json!({"found": 1})))
                .await;
            runtime
                .set_result(|prev| {
                    let mut map = prev
                        .and_then(|value| {
                            serde_json::from_str::<serde_json::Value>(value.get()).ok()
                        })
                        .and_then(|value| value.as_object().cloned())
                        .unwrap_or_default();
                    let found = map.get("found").and_then(|v| v.as_i64()).unwrap_or(0);
                    map.insert("found".to_string(), json!(found + 1));
                    to_raw(&serde_json::Value::Object(map))
                })
                .await;
            runtime.warn("changes feed gap").await;
            gate.wait(&task.key, &runtime).await
        })
    });
    let h = Harness::new(LaneSizes::default(), vec![kind]).await;
    h.run();
    let job = h
        .start_job("j", "x", Priority::Normal, vec![nt("k", "a")])
        .await;
    g.expect_start(&["a"]).await;
    settle().await;
    let before = h.get_job(&job.id).await;
    assert!(
        before.progress.is_none() && before.result.is_none(),
        "flushed before the tick: progress {:?} result {:?}",
        before.progress,
        before.result
    );
    assert!(
        h.task("k", "a").await.checkpoint.is_none(),
        "checkpoint flushed before the tick"
    );
    let job_id = job.id.clone();
    let task_id = h.task("k", "a").await.id;
    let store = Arc::clone(&h.store);
    let clock = Arc::clone(&h.clock);
    h.wait_for("flush on a tick", move || {
        let store = Arc::clone(&store);
        let clock = Arc::clone(&clock);
        let job_id = job_id.clone();
        let task_id = task_id.clone();
        async move {
            clock.advance(SECOND);
            // Go waits for the job's progress and the task's checkpoint: the
            // flush writes the job buffers first, so on a slower driver one can
            // be visible before the other.
            let flushed_job = store
                .get_job(&job_id)
                .await
                .map(|job| job.progress.is_some())
                .unwrap_or(false);
            let flushed_checkpoint = store
                .get_task(&task_id)
                .await
                .map(|task| task.checkpoint.is_some())
                .unwrap_or(false);
            flushed_job && flushed_checkpoint
        }
    })
    .await;
    let job = h.get_job(&job.id).await;
    assert_eq!(job.progress, Some(to_raw(&json!({"n": 2}))));
    assert_eq!(job.result, Some(to_raw(&json!({"found": 2}))));
    assert_eq!(job.warnings, Some(json!(["changes feed gap"])));
    assert_eq!(h.task("k", "a").await.checkpoint, Some(json!({"cp": 9})));
    g.release();
    h.wait_job("job completed", &job.id, |job| {
        job.state == JobState::Completed
    })
    .await;
    h.stop().await;
}

#[tokio::test]
async fn live_stream_stored_log_and_process_mirror() {
    let g = Gate::new();
    let gate = g.clone();
    let kind = Kind::new("k", move |task, runtime: Runtime| {
        let gate = gate.clone();
        boxed(async move {
            runtime.log(Level::Debug, "deep detail", vec![("n", json!(1))]);
            runtime.log(Level::Info, "walked", vec![("dir", json!("/a"))]);
            runtime.log(Level::Warn, "odd file", Vec::new());
            gate.wait(&task.key, &runtime).await
        })
    });
    let h = Harness::new(LaneSizes::default(), vec![kind]).await;
    let (mut all, cancel_all) = h.scheduler.subscribe_cancellable(LogFilter::default());
    let (mut warns, cancel_warns) = h.scheduler.subscribe_cancellable(LogFilter {
        min_level: "warn".to_string(),
        ..LogFilter::default()
    });
    let (mut other, cancel_other) = h.scheduler.subscribe_cancellable(LogFilter {
        kind: "nothing".to_string(),
        ..LogFilter::default()
    });
    h.run();
    let job = h
        .start_job("j", "x", Priority::Normal, vec![nt("k", "a")])
        .await;
    g.expect_start(&["a"]).await;
    let scheduler = Arc::clone(&h.scheduler);
    h.wait_for("lines buffered", move || {
        let scheduler = Arc::clone(&scheduler);
        async move {
            scheduler
                .recent(&LogFilter {
                    kind: "k".to_string(),
                    ..LogFilter::default()
                })
                .len()
                >= 4
        }
    })
    .await;

    let mut messages = Vec::new();
    while messages.len() < 4 {
        let event = tokio::time::timeout(WAIT, all.recv())
            .await
            .unwrap_or_else(|_| panic!("live stream gave {messages:?}"))
            .expect("the live stream closed");
        assert_eq!(
            (
                event.job_id.as_str(),
                event.kind.as_str(),
                event.key.as_str()
            ),
            (job.id.as_str(), "k", "a"),
            "event = {event:?}"
        );
        messages.push(event.line.message);
    }
    assert_eq!(
        messages.join("|"),
        "task started|deep detail|walked|odd file",
        "live lines = {:?}",
        messages.join("|")
    );
    let warn = tokio::time::timeout(WAIT, warns.recv())
        .await
        .expect("warn-level subscriber got nothing")
        .expect("warn-level stream closed");
    assert_eq!(
        warn.line.message, "odd file",
        "warn-level subscriber got {:?}",
        warn.line.message
    );
    if let Ok(Some(event)) = other.try_recv().map(Some) {
        panic!("filtered subscriber got {:?}", event.line.message);
    }
    cancel_all();
    cancel_warns();
    cancel_other();

    g.release();
    h.wait_job("job completed", &job.id, |job| {
        job.state == JobState::Completed
    })
    .await;
    let scheduler = Arc::clone(&h.scheduler);
    h.wait_for("recent lines dropped", move || {
        let scheduler = Arc::clone(&scheduler);
        async move { scheduler.recent(&LogFilter::default()).is_empty() }
    })
    .await;

    // Stored: info and above only, with the duration line kept out of the job
    // log.
    let store = Arc::clone(&h.store);
    let job_id = job.id.clone();
    h.wait_for("stored log", move || {
        let store = Arc::clone(&store);
        let job_id = job_id.clone();
        async move {
            store
                .job_logs(&job_id, 0, 0)
                .await
                .map(|lines| lines.len() == 2)
                .unwrap_or(false)
        }
    })
    .await;
    let logs = h.store.job_logs(&job.id, 0, 0).await.expect("logs");
    assert_eq!(
        (
            logs[0].message.as_str(),
            logs[0].level.as_str(),
            logs[1].message.as_str(),
            logs[1].level.as_str()
        ),
        ("walked", "info", "odd file", "warn"),
        "stored log = {logs:?}"
    );
    let plog = h.process_log();
    for want in [
        "walked",
        "odd file",
        "deep detail",
        "task finished",
        "duration_ms=",
        "kind=k",
    ] {
        assert!(plog.contains(want), "process log lacks {want:?}:\n{plog}");
    }
    h.stop().await;
}

#[tokio::test]
async fn subscribe_cancel_closes_channel() {
    let h = Harness::new(LaneSizes::default(), Vec::new()).await;
    let (mut channel, cancel) = h.scheduler.subscribe_cancellable(LogFilter::default());
    cancel();
    cancel();
    assert!(
        channel.recv().await.is_none(),
        "channel still open after cancel"
    );
    h.stop().await;
}

#[tokio::test]
async fn start_job_on_active_job_promotes_it() {
    let rec = Arc::new(Recorder::default());
    let h = Harness::new(
        LaneSizes {
            workers: 1,
            ..LaneSizes::default()
        },
        vec![quick_kind("k", Arc::clone(&rec), &[])],
    )
    .await;
    let first = h
        .start_job("scan", "lib", Priority::Normal, vec![nt("k", "a")])
        .await;
    let (again, promoted) = h
        .scheduler
        .start_job(
            &NewJob {
                kind: "scan".to_string(),
                key: "lib".to_string(),
                priority: Priority::Requested,
                ..NewJob::default()
            },
            vec![nt("k", "b")],
        )
        .await
        .expect("second start");
    assert!(
        promoted && again.id == first.id,
        "second start = {} promoted {promoted}, want the first job",
        again.id
    );
    assert_eq!(
        (again.priority, again.tasks_total),
        (Priority::Requested, 2),
        "job = priority {:?} total {}, want requested and 2",
        again.priority,
        again.tasks_total
    );
    for (key, pending) in h.pending().await {
        assert_eq!(
            pending.priority,
            Priority::Requested,
            "{key} pending at {:?}, want requested",
            pending.priority
        );
    }
    // A different, lower start never lowers it.
    h.scheduler
        .start_job(
            &NewJob {
                kind: "scan".to_string(),
                key: "lib".to_string(),
                priority: Priority::Background,
                ..NewJob::default()
            },
            Vec::new(),
        )
        .await
        .expect("lower start");
    assert_eq!(
        h.get_job(&first.id).await.priority,
        Priority::Requested,
        "priority after a lower start = {:?}",
        h.get_job(&first.id).await.priority
    );
    h.run();
    h.wait_job("completed", &first.id, |job| {
        job.state == JobState::Completed
    })
    .await;
    h.stop().await;
}

#[tokio::test]
async fn retry_task_runs_at_requested() {
    let h = Harness::new(LaneSizes::default(), Vec::new()).await;
    let priorities: Arc<Mutex<Vec<Priority>>> = Arc::new(Mutex::new(Vec::new()));
    let fail = Arc::new(AtomicI64::new(1));
    let mut kind = Kind::new("k", {
        let priorities = Arc::clone(&priorities);
        let fail = Arc::clone(&fail);
        move |task, _runtime| {
            let priorities = Arc::clone(&priorities);
            let fail = Arc::clone(&fail);
            boxed(async move {
                priorities.lock().expect("priorities").push(task.priority);
                if fail.load(Ordering::SeqCst) == 1 {
                    return Err(TaskFailure::plain("first"));
                }
                Ok(())
            })
        }
    });
    kind.max_attempts = 1;
    h.scheduler.register(kind).expect("register");
    h.run();
    h.start_job("j", "x", Priority::Background, vec![nt("k", "a")])
        .await;
    let tk = h
        .wait_task("failed", "k", "a", |tk| tk.state == TaskState::Failed)
        .await;
    fail.store(0, Ordering::SeqCst);
    h.scheduler.retry_task(&tk.id).await.expect("retry");
    let seen = Arc::clone(&priorities);
    h.wait_for("second run", move || {
        let seen = Arc::clone(&seen);
        async move { seen.lock().expect("priorities").len() == 2 }
    })
    .await;
    assert_eq!(
        *priorities.lock().expect("priorities"),
        vec![Priority::Background, Priority::Requested],
        "priorities = {:?}, want background then requested",
        priorities.lock().expect("priorities")
    );
    h.stop().await;
}

#[tokio::test]
async fn enqueue_from_handler_joins_the_job() {
    let rec = Arc::new(Recorder::default());
    let h = Harness::new(
        LaneSizes::default(),
        vec![
            quick_kind("child", Arc::clone(&rec), &[]),
            Kind::new("parent", |_task, runtime: Runtime| {
                boxed(async move {
                    runtime
                        .enqueue(vec![nt("child", "c1"), nt("child", "c2")])
                        .await
                        .map_err(|e| TaskFailure::plain(e.to_string()))?;
                    runtime
                        .enqueue_into(
                            NewJob {
                                kind: "other".to_string(),
                                key: "y".to_string(),
                                priority: Priority::Background,
                                ..NewJob::default()
                            },
                            vec![nt("child", "c3")],
                        )
                        .await
                        .map_err(|e| TaskFailure::plain(e.to_string()))
                })
            }),
        ],
    )
    .await;
    h.run();
    let job = h
        .start_job("j", "x", Priority::Normal, vec![nt("parent", "p")])
        .await;
    h.wait_job("job completed", &job.id, |job| {
        job.state == JobState::Completed
    })
    .await;
    let wait = Arc::clone(&rec);
    h.wait_for("children", move || {
        let wait = Arc::clone(&wait);
        async move { wait.count() == 3 }
    })
    .await;
    let done = h.get_job(&job.id).await;
    assert_eq!(
        (done.tasks_total, done.tasks_done),
        (3, 3),
        "job counters = total {} done {}, want 3 and 3",
        done.tasks_total,
        done.tasks_done
    );
    h.stop().await;
}

#[tokio::test]
async fn unknown_kind_is_refused() {
    let h = Harness::new(LaneSizes::default(), Vec::new()).await;
    assert!(
        h.scheduler
            .enqueue(Priority::Normal, vec![nt("nope", "a")])
            .await
            .is_err(),
        "enqueue of an unregistered kind succeeded"
    );
    assert!(
        h.scheduler
            .start_job(
                &NewJob {
                    kind: "j".to_string(),
                    key: "x".to_string(),
                    priority: Priority::Normal,
                    ..NewJob::default()
                },
                vec![nt("nope", "a")],
            )
            .await
            .is_err(),
        "start with an unregistered kind succeeded"
    );
    h.stop().await;
}

#[tokio::test]
async fn start_job_with_no_tasks_completes_at_once() {
    let h = Harness::new(
        LaneSizes {
            workers: 1,
            ..LaneSizes::default()
        },
        vec![quick_kind("k", Arc::new(Recorder::default()), &[])],
    )
    .await;
    let spec = NewJob {
        kind: "metadata".to_string(),
        key: "empty-lib".to_string(),
        priority: Priority::Requested,
        ..NewJob::default()
    };
    let (job, promoted) = h
        .scheduler
        .start_job(&spec, Vec::new())
        .await
        .expect("start");
    assert!(!promoted, "start = promoted {promoted}");
    assert_eq!(job.state, JobState::Completed);
    assert!(!job.finished_at.is_zero(), "empty job has no finish time");
    assert_eq!(job.tasks_total, 0);
    // The (kind, key) slot is free again.
    let (again, promoted) = h
        .scheduler
        .start_job(&spec, vec![nt("k", "a")])
        .await
        .expect("start");
    assert!(!promoted, "start after an empty job = promoted {promoted}");
    assert_ne!(again.id, job.id, "want a new job");
    h.stop().await;
}

// =====================================================================
// priority_test.go
// =====================================================================

/// A one-worker scheduler whose only worker is held by a task until released;
/// tasks of kind "k" record their keys in order.
struct Blocked {
    h: Harness,
    rec: Arc<Recorder>,
    blocker: Gate,
}

impl Blocked {
    async fn new(age_after: Duration) -> Blocked {
        let rec = Arc::new(Recorder::default());
        let blocker = Gate::new();
        let h = Harness::new(
            LaneSizes {
                workers: 1,
                ..LaneSizes::default()
            },
            vec![
                quick_kind("k", Arc::clone(&rec), &[]),
                owned_kind("block", blocker.handler()),
            ],
        )
        .await;
        h.set_age_after(age_after);
        h.run();
        h.start_job("blocker", "x", Priority::Requested, vec![nt("block", "x")])
            .await;
        blocker.expect_start(&["x"]).await;
        Blocked { h, rec, blocker }
    }

    /// Releases the blocker and returns the keys of `n` tasks in the order they
    /// ran.
    async fn order(&self, n: usize) -> String {
        self.blocker.release();
        let rec = Arc::clone(&self.rec);
        self.h
            .wait_for("tasks to run", move || {
                let rec = Arc::clone(&rec);
                async move { rec.count() == n }
            })
            .await;
        self.rec.list().join(",")
    }

    async fn job(&self, key: &str, p: Priority) -> Job {
        self.h.start_job("j", key, p, vec![nt("k", key)]).await
    }
}

#[tokio::test]
async fn aged_background_task_orders_as_normal_oldest_first() {
    let b = Blocked::new(Duration::ZERO).await;
    b.job("bg-old", Priority::Background).await;
    b.h.advance(Duration(7 * HOUR.0));
    b.job("normal-new", Priority::Normal).await;
    let got = b.order(2).await;
    assert_eq!(
        got, "bg-old,normal-new",
        "order = {got}, want the aged background task first (normal, older)"
    );
    b.h.stop().await;
}

#[tokio::test]
async fn background_task_below_threshold_stays_behind_normal() {
    let b = Blocked::new(Duration::ZERO).await;
    b.job("bg", Priority::Background).await;
    b.h.advance(Duration(5 * HOUR.0 + 59 * MINUTE.0));
    b.job("normal", Priority::Normal).await;
    let got = b.order(2).await;
    assert_eq!(got, "normal,bg", "order = {got}, want normal first");
    b.h.stop().await;
}

#[tokio::test]
async fn aged_background_task_still_ranks_below_requested() {
    let b = Blocked::new(Duration::ZERO).await;
    b.job("bg-old", Priority::Background).await;
    b.h.advance(Duration(30 * HOUR.0));
    b.job("requested-new", Priority::Requested).await;
    let got = b.order(2).await;
    assert_eq!(
        got, "requested-new,bg-old",
        "order = {got}, want requested first: aging stops at normal"
    );
    b.h.stop().await;
}

#[tokio::test]
async fn normal_task_never_ages_to_requested() {
    let b = Blocked::new(Duration::ZERO).await;
    b.job("normal-old", Priority::Normal).await;
    b.h.advance(Duration(100 * HOUR.0));
    b.job("requested-new", Priority::Requested).await;
    let got = b.order(2).await;
    assert_eq!(
        got, "requested-new,normal-old",
        "order = {got}, want requested first"
    );
    b.h.stop().await;
}

#[tokio::test]
async fn idle_task_never_ages() {
    let b = Blocked::new(Duration::ZERO).await;
    b.job("idle-old", Priority::Idle).await;
    b.h.advance(Duration(100 * HOUR.0));
    b.job("background-new", Priority::Background).await;
    let got = b.order(2).await;
    assert_eq!(
        got, "background-new,idle-old",
        "order = {got}, want background first: idle does not age"
    );
    b.h.stop().await;
}

#[tokio::test]
async fn aging_counts_from_eligibility_not_creation() {
    let b = Blocked::new(Duration::ZERO).await;
    // Created now, but not eligible for ten hours.
    let late = b.h.now().add(Duration(10 * HOUR.0));
    b.h.scheduler
        .start_job(
            &NewJob {
                kind: "j".to_string(),
                key: "late".to_string(),
                priority: Priority::Background,
                ..NewJob::default()
            },
            vec![NewTask {
                kind: "k".to_string(),
                key: "late".to_string(),
                run_after: late,
                ..NewTask::default()
            }],
        )
        .await
        .expect("start");
    b.h.advance(Duration(10 * HOUR.0 + 30 * MINUTE.0));
    b.job("normal", Priority::Normal).await;
    let got = b.order(2).await;
    assert_eq!(
        got, "normal,late",
        "order = {got}, want normal first: the task has been eligible for 30 minutes"
    );
    b.h.stop().await;
}

#[tokio::test]
async fn aging_counts_from_resume_of_a_paused_job() {
    let b = Blocked::new(Duration::ZERO).await;
    let paused = b.job("bg", Priority::Background).await;
    b.h.scheduler.pause_job(&paused.id).await.expect("pause");
    b.h.advance(Duration(10 * HOUR.0));
    b.h.scheduler.resume_job(&paused.id).await.expect("resume");
    b.job("normal", Priority::Normal).await;
    let got = b.order(2).await;
    assert_eq!(
        got, "normal,bg",
        "order = {got}, want normal first: time spent paused is not waiting"
    );
    b.h.stop().await;
}

#[tokio::test]
async fn order_stays_right_when_only_some_background_tasks_have_aged() {
    let b = Blocked::new(Duration::ZERO).await;
    b.job("bg-a", Priority::Background).await; // 7h old below: aged
    b.h.advance(Duration(4 * HOUR.0));
    b.job("bg-b", Priority::Background).await; // 3h old below: not yet
    b.h.advance(Duration(3 * HOUR.0));
    b.job("normal-c", Priority::Normal).await;
    b.job("requested-d", Priority::Requested).await;
    let got = b.order(4).await;
    assert_eq!(
        got, "requested-d,bg-a,normal-c,bg-b",
        "order = {got}, want requested-d,bg-a,normal-c,bg-b"
    );
    b.h.stop().await;
}

#[tokio::test]
async fn age_threshold_setting_is_read() {
    let b = Blocked::new(HOUR).await;
    b.job("bg-old", Priority::Background).await;
    b.h.advance(Duration(90 * MINUTE.0));
    b.job("normal-new", Priority::Normal).await;
    let got = b.order(2).await;
    assert_eq!(
        got, "bg-old,normal-new",
        "order = {got}, want the background task aged after one hour"
    );
    b.h.stop().await;
}

#[tokio::test]
async fn background_tasks_keep_creation_order_while_unaged() {
    let b = Blocked::new(Duration::ZERO).await;
    for key in ["bg-1", "bg-2", "bg-3"] {
        b.job(key, Priority::Background).await;
        b.h.advance(MINUTE);
    }
    let got = b.order(3).await;
    assert_eq!(got, "bg-1,bg-2,bg-3", "order = {got}, want creation order");
    b.h.stop().await;
}

#[tokio::test]
async fn promote_raises_the_job_and_its_pending_tasks() {
    let b = Blocked::new(Duration::ZERO).await;
    let first = b.job("first", Priority::Normal).await;
    b.h.advance(SECOND);
    let second =
        b.h.start_job(
            "j",
            "second",
            Priority::Background,
            vec![nt("k", "second-1"), nt("k", "second-2")],
        )
        .await;
    b.h.scheduler
        .promote(&second.id, Priority::Requested)
        .await
        .expect("promote");
    assert_eq!(
        b.h.get_job(&second.id).await.priority,
        Priority::Requested,
        "job priority = {:?}, want requested",
        b.h.get_job(&second.id).await.priority
    );
    for (key, pending) in b.h.pending().await {
        if key.starts_with("k/second") {
            assert_eq!(
                pending.priority,
                Priority::Requested,
                "{key} pending at {:?}, want requested",
                pending.priority
            );
        }
    }
    let got = b.order(3).await;
    assert!(
        got.starts_with("second-") && got.ends_with(",first"),
        "order = {got}, want both promoted tasks before the older normal job ({})",
        first.id
    );
    b.h.stop().await;
}

#[tokio::test]
async fn promote_only_raises() {
    let b = Blocked::new(Duration::ZERO).await;
    let job =
        b.h.start_job("j", "x", Priority::Normal, vec![nt("k", "x")])
            .await;
    for p in [Priority::Normal, Priority::Background, Priority::Idle] {
        b.h.scheduler.promote(&job.id, p).await.expect("promote");
        assert_eq!(
            b.h.get_job(&job.id).await.priority,
            Priority::Normal,
            "after promote to {p:?}, job priority = {:?}, want normal",
            b.h.get_job(&job.id).await.priority
        );
        assert_eq!(
            b.h.pending().await["k/x"].priority,
            Priority::Normal,
            "after promote to {p:?}, task priority = {:?}, want normal",
            b.h.pending().await["k/x"].priority
        );
    }
    // And it dispatches as normal, behind a requested task started later.
    b.h.advance(SECOND);
    b.job("r", Priority::Requested).await;
    let got = b.order(2).await;
    assert_eq!(got, "r,x", "order = {got}, want r,x");
    b.h.stop().await;
}

#[tokio::test]
async fn dedup_moves_pending_task_up_to_the_requested_job() {
    let b = Blocked::new(Duration::ZERO).await;
    b.job("normal-a", Priority::Normal).await;
    b.h.advance(SECOND);
    let scheduled = b.job("shared", Priority::Normal).await;
    b.h.advance(SECOND);
    b.job("normal-b", Priority::Normal).await;
    b.h.advance(SECOND);
    // An admin's job finds the same file.
    let (admin, _) =
        b.h.scheduler
            .start_job(
                &NewJob {
                    kind: "scan".to_string(),
                    key: "lib".to_string(),
                    priority: Priority::Requested,
                    ..NewJob::default()
                },
                vec![nt("k", "shared")],
            )
            .await
            .expect("start");
    let moved = b.h.task("k", "shared").await;
    assert_eq!(
        (moved.job_id.as_str(), moved.priority),
        (admin.id.as_str(), Priority::Requested),
        "task = job {} at {:?}, want the admin job at requested",
        moved.job_id,
        moved.priority
    );
    assert_eq!(
        b.h.get_job(&admin.id).await.tasks_total,
        1,
        "admin job total = {}, want 1",
        b.h.get_job(&admin.id).await.tasks_total
    );
    assert_eq!(
        b.h.get_job(&scheduled.id).await.tasks_total,
        0,
        "scheduled job total = {}, want 0 after the move",
        b.h.get_job(&scheduled.id).await.tasks_total
    );
    let got = b.order(3).await;
    assert_eq!(
        got, "shared,normal-a,normal-b",
        "order = {got}, want the moved task first"
    );
    b.h.stop().await;
}

#[tokio::test]
async fn dedup_never_moves_a_task_down() {
    let b = Blocked::new(Duration::ZERO).await;
    let high = b.job("shared", Priority::Requested).await;
    let (low, _) =
        b.h.scheduler
            .start_job(
                &NewJob {
                    kind: "scan".to_string(),
                    key: "lib".to_string(),
                    priority: Priority::Background,
                    ..NewJob::default()
                },
                vec![nt("k", "shared")],
            )
            .await
            .expect("start");
    let tk = b.h.task("k", "shared").await;
    assert_eq!(
        (tk.job_id.as_str(), tk.priority),
        (high.id.as_str(), Priority::Requested),
        "task = job {} at {:?}, want it left in the requested job",
        tk.job_id,
        tk.priority
    );
    assert_eq!(
        b.h.get_job(&low.id).await.tasks_total,
        0,
        "lower job total = {}, want 0: it counts the task as covered",
        b.h.get_job(&low.id).await.tasks_total
    );
    b.order(1).await;
    b.h.stop().await;
}

/// A scheduler with room for four tasks and `disk` disk slots, where "walk" is
/// preemptible and "probe" is not; both need disk.
struct Preempt {
    h: Harness,
    walk: Gate,
    probe: Gate,
}

impl Preempt {
    async fn new(disk: i64) -> Preempt {
        let walk = Gate::new();
        let probe = Gate::new();
        let mut walk_kind = owned_kind("walk", walk.handler());
        walk_kind.lanes = vec![LANE_DISK.to_string()];
        walk_kind.preemptible = true;
        let mut probe_kind = owned_kind("probe", probe.handler());
        probe_kind.lanes = vec![LANE_DISK.to_string()];
        let h = Harness::new(
            LaneSizes {
                workers: 4,
                disk,
                ..LaneSizes::default()
            },
            vec![walk_kind, probe_kind],
        )
        .await;
        h.run();
        Preempt { h, walk, probe }
    }

    /// Starts a walk job and waits until it runs.
    async fn start_walk(&self, key: &str, level: Priority) -> Job {
        let job = self
            .h
            .start_job("scan", key, level, vec![nt("walk", key)])
            .await;
        self.walk.expect_start(&[key]).await;
        self.h.advance(SECOND);
        job
    }

    async fn wait_pending(&self, kind: &str, key: &str) -> Task {
        let what = format!("{kind} {key} pending");
        self.h
            .wait_task(&what, kind, key, |tk| tk.state == TaskState::Pending)
            .await
    }
}

#[tokio::test]
async fn requested_task_preempts_lower_level_walk_holding_its_lane() {
    let p = Preempt::new(1).await;
    let job = p.start_walk("w", Priority::Normal).await;

    p.h.start_job(
        "req",
        "r",
        Priority::Requested,
        vec![nt("probe", "r1"), nt("probe", "r2")],
    )
    .await;
    // The preemptor gets the freed slot, not the boosted walk.
    p.probe.expect_start(&["r1"]).await;
    let w = p.wait_pending("walk", "w").await;
    assert_eq!(
        (w.priority, w.boost, w.bumped, w.attempts),
        (Priority::Requested, true, true, 0),
        "preempted walk = {:?} boost {} bumped {} attempts {}, want requested, boosted, bumped, 0 attempts",
        w.priority,
        w.boost,
        w.bumped,
        w.attempts
    );
    assert_eq!(
        p.h.get_job(&job.id).await.priority,
        Priority::Normal,
        "walk's job = {:?}, want its own level (normal) kept",
        p.h.get_job(&job.id).await.priority
    );

    // The boosted walk takes the next free slot, ahead of the preemptor's other
    // task.
    p.probe.release();
    p.walk.expect_start(&["w"]).await;
    p.walk.expect_quiet().await;
    p.walk.release();
    p.probe.expect_start(&["r2"]).await;
    p.probe.release();
    p.h.stop().await;
}

#[tokio::test]
async fn preempted_background_walk_returns_at_normal_ahead_of_normal_work() {
    let p = Preempt::new(1).await;
    p.start_walk("w", Priority::Background).await;
    p.h.start_job(
        "scan",
        "older-normal",
        Priority::Normal,
        vec![nt("probe", "n")],
    )
    .await;
    p.h.advance(SECOND);
    p.h.start_job("req", "r", Priority::Requested, vec![nt("probe", "r")])
        .await;
    p.probe.expect_start(&["r"]).await;
    let w = p.wait_pending("walk", "w").await;
    assert_eq!(
        (w.priority, w.boost),
        (Priority::Normal, true),
        "preempted walk = {:?} boost {}, want one level up (normal) and boosted",
        w.priority,
        w.boost
    );
    p.probe.release();
    p.walk.expect_start(&["w"]).await; // before "n", which is normal and older
    p.probe.expect_quiet().await;
    p.walk.release();
    p.probe.expect_start(&["n"]).await;
    p.probe.release();
    p.h.stop().await;
}

#[tokio::test]
async fn bump_is_applied_once() {
    let p = Preempt::new(1).await;
    p.start_walk("w", Priority::Background).await;

    p.h.start_job("req", "r1", Priority::Requested, vec![nt("probe", "r1")])
        .await;
    p.probe.expect_start(&["r1"]).await;
    let w = p.wait_pending("walk", "w").await;
    assert_eq!(
        w.priority,
        Priority::Normal,
        "first preemption: walk at {:?}, want normal",
        w.priority
    );
    p.probe.release();
    p.walk.expect_start(&["w"]).await;

    // Preempted again, as a normal task below a new requested one.
    p.h.start_job("req", "r2", Priority::Requested, vec![nt("probe", "r2")])
        .await;
    p.probe.expect_start(&["r2"]).await;
    let w = p.wait_pending("walk", "w").await;
    assert_eq!(
        (w.priority, w.boost, w.bumped),
        (Priority::Normal, true, true),
        "second preemption: walk = {:?} boost {} bumped {}, want normal, boosted, bumped (not raised again)",
        w.priority,
        w.boost,
        w.bumped
    );
    p.probe.release();
    p.walk.expect_start(&["w"]).await;
    p.walk.release();
    p.h.stop().await;
}

#[tokio::test]
async fn equal_levels_never_preempt() {
    let p = Preempt::new(1).await;
    p.start_walk("w", Priority::Requested).await;
    p.h.start_job("req", "r", Priority::Requested, vec![nt("probe", "r")])
        .await;
    p.probe.expect_quiet().await;
    let tk = p.h.task("walk", "w").await;
    assert_eq!(
        (tk.state, tk.bumped),
        (TaskState::Running, false),
        "walk = {:?} bumped {}, want still running and untouched",
        tk.state,
        tk.bumped
    );
    p.walk.release();
    p.probe.expect_start(&["r"]).await;
    p.probe.release();
    p.h.stop().await;
}

#[tokio::test]
async fn only_requested_tasks_preempt() {
    let p = Preempt::new(1).await;
    p.start_walk("w", Priority::Idle).await;
    p.h.start_job("scan", "n", Priority::Normal, vec![nt("probe", "n")])
        .await;
    p.probe.expect_quiet().await;
    assert_eq!(
        p.h.task("walk", "w").await.state,
        TaskState::Running,
        "walk is not running: a normal task does not preempt"
    );
    p.walk.release();
    p.probe.expect_start(&["n"]).await;
    p.probe.release();
    p.h.stop().await;
}

#[tokio::test]
async fn non_preemptible_kind_is_never_a_victim() {
    let p = Preempt::new(1).await;
    p.h.start_job("scan", "n", Priority::Background, vec![nt("probe", "n")])
        .await;
    p.probe.expect_start(&["n"]).await;
    p.h.start_job("req", "r", Priority::Requested, vec![nt("walk", "r")])
        .await;
    p.walk.expect_quiet().await;
    let tk = p.h.task("probe", "n").await;
    assert_eq!(
        (tk.state, tk.attempts),
        (TaskState::Running, 0),
        "probe = {:?} attempts {}, want left running",
        tk.state,
        tk.attempts
    );
    p.probe.release();
    p.walk.expect_start(&["r"]).await;
    p.walk.release();
    p.h.stop().await;
}

#[tokio::test]
async fn nobody_is_killed_when_no_single_victim_unblocks_the_task() {
    // Two workers, one disk slot. The disk is held by a probe (not a victim); a
    // preemptible task holds the other worker. The requested task waits on both
    // lanes, and killing the preemptible one would free only a worker.
    let walk = Gate::new();
    let probe = Gate::new();
    let mut walk_kind = owned_kind("walk", walk.handler());
    walk_kind.preemptible = true;
    let mut probe_kind = owned_kind("probe", probe.handler());
    probe_kind.lanes = vec![LANE_DISK.to_string()];
    let h = Harness::new(
        LaneSizes {
            workers: 2,
            disk: 1,
            ..LaneSizes::default()
        },
        vec![walk_kind, probe_kind],
    )
    .await;
    h.run();
    h.start_job("scan", "p", Priority::Background, vec![nt("probe", "p")])
        .await;
    probe.expect_start(&["p"]).await;
    h.start_job("scan", "w", Priority::Background, vec![nt("walk", "w")])
        .await;
    walk.expect_start(&["w"]).await;
    h.start_job("req", "r", Priority::Requested, vec![nt("probe", "r")])
        .await;
    probe.expect_quiet().await;
    let tk = h.task("walk", "w").await;
    assert_eq!(
        (tk.state, tk.bumped),
        (TaskState::Running, false),
        "walk = {:?} bumped {}, want left running",
        tk.state,
        tk.bumped
    );
    probe.release();
    probe.expect_start(&["r"]).await;
    probe.release();
    walk.release();
    h.stop().await;
}

#[tokio::test]
async fn nobody_is_killed_when_one_victim_is_not_enough() {
    // Two walks hold two disk slots, then the governor cuts the lane to one: a
    // requested task would need two slots freed, and only one victim is allowed.
    let walk = Gate::new();
    let probe = Gate::new();
    let disk = Arc::new(AtomicI64::new(2));
    let mut walk_kind = owned_kind("walk", walk.handler());
    walk_kind.lanes = vec![LANE_DISK.to_string()];
    walk_kind.preemptible = true;
    let mut probe_kind = owned_kind("probe", probe.handler());
    probe_kind.lanes = vec![LANE_DISK.to_string()];
    let h = Harness::with_governor(
        LaneSizes::default(),
        vec![walk_kind, probe_kind],
        Some(Arc::new(DiskGovernor {
            disk: Arc::clone(&disk),
        })),
    )
    .await;
    h.run();
    h.start_job("scan", "w1", Priority::Normal, vec![nt("walk", "w1")])
        .await;
    h.start_job("scan", "w2", Priority::Normal, vec![nt("walk", "w2")])
        .await;
    walk.expect_start(&["w1", "w2"]).await;
    disk.store(1, Ordering::SeqCst);
    h.start_job("req", "r", Priority::Requested, vec![nt("probe", "r")])
        .await;
    probe.expect_quiet().await;
    for key in ["w1", "w2"] {
        let tk = h.task("walk", key).await;
        assert_eq!(
            (tk.state, tk.bumped),
            (TaskState::Running, false),
            "walk {key} = {:?} bumped {}, want left running",
            tk.state,
            tk.bumped
        );
    }
    walk.release();
    walk.release();
    disk.store(2, Ordering::SeqCst);
    h.scheduler.wake();
    probe.expect_start(&["r"]).await;
    probe.release();
    h.stop().await;
}

#[tokio::test]
async fn nothing_is_killed_when_the_requested_task_has_room() {
    let p = Preempt::new(2).await;
    p.start_walk("w", Priority::Normal).await;
    p.h.start_job("req", "r", Priority::Requested, vec![nt("probe", "r")])
        .await;
    p.probe.expect_start(&["r"]).await;
    let tk = p.h.task("walk", "w").await;
    assert_eq!(
        (tk.state, tk.bumped),
        (TaskState::Running, false),
        "walk = {:?} bumped {}, want left running",
        tk.state,
        tk.bumped
    );
    p.probe.release();
    p.walk.release();
    p.h.stop().await;
}

#[tokio::test]
async fn victim_is_lowest_level_then_most_recently_started() {
    let p = Preempt::new(3).await;
    p.start_walk("normal", Priority::Normal).await;
    p.start_walk("bg-early", Priority::Background).await;
    p.start_walk("bg-late", Priority::Background).await;
    p.h.start_job("req", "r", Priority::Requested, vec![nt("probe", "r")])
        .await;
    p.probe.expect_start(&["r"]).await;
    let tk = p.wait_pending("walk", "bg-late").await;
    assert!(
        tk.bumped,
        "bg-late = bumped {}, want it preempted",
        tk.bumped
    );
    for key in ["normal", "bg-early"] {
        let tk = p.h.task("walk", key).await;
        assert_eq!(
            (tk.state, tk.bumped),
            (TaskState::Running, false),
            "walk {key} = {:?} bumped {}, want left running",
            tk.state,
            tk.bumped
        );
    }
    p.probe.release();
    p.walk.expect_start(&["bg-late"]).await;
    for _ in 0..3 {
        p.walk.release();
    }
    p.h.stop().await;
}

#[tokio::test]
async fn only_one_victim_per_requested_task() {
    // A batch of requested tasks arrives while one walk holds the only slot: the
    // walk is preempted once, not once per task.
    let p = Preempt::new(1).await;
    p.start_walk("w", Priority::Normal).await;
    p.h.start_job(
        "req",
        "r",
        Priority::Requested,
        vec![nt("probe", "r1"), nt("probe", "r2"), nt("probe", "r3")],
    )
    .await;
    p.probe.next().await;
    p.probe.expect_quiet().await;
    let w = p.h.task("walk", "w").await;
    assert!(
        w.state == TaskState::Pending || w.state == TaskState::Running,
        "walk = {:?}",
        w.state
    );
    p.probe.release();
    p.walk.expect_start(&["w"]).await;
    p.walk.release();
    for _ in 0..2 {
        p.probe.next().await;
        p.probe.release();
    }
    p.h.stop().await;
}

#[tokio::test]
async fn promoting_a_job_to_requested_preempts() {
    let p = Preempt::new(1).await;
    p.start_walk("w", Priority::Background).await;
    let waiting =
        p.h.start_job("scan", "n", Priority::Normal, vec![nt("probe", "n")])
            .await;
    p.probe.expect_quiet().await;
    p.h.scheduler
        .promote(&waiting.id, Priority::Requested)
        .await
        .expect("promote");
    p.probe.expect_start(&["n"]).await;
    let tk = p.wait_pending("walk", "w").await;
    assert!(
        tk.bumped,
        "walk bumped = {}, want preempted by the promote",
        tk.bumped
    );
    p.probe.release();
    p.walk.expect_start(&["w"]).await;
    p.walk.release();
    p.h.stop().await;
}

#[tokio::test]
async fn dedup_move_into_a_requested_job_preempts() {
    let p = Preempt::new(1).await;
    p.start_walk("w", Priority::Background).await;
    p.h.start_job(
        "scan",
        "lib-a",
        Priority::Normal,
        vec![nt("probe", "shared")],
    )
    .await;
    p.probe.expect_quiet().await;
    p.h.start_job(
        "scan",
        "lib-b",
        Priority::Requested,
        vec![nt("probe", "shared")],
    )
    .await;
    p.probe.expect_start(&["shared"]).await;
    let tk = p.wait_pending("walk", "w").await;
    assert!(
        tk.bumped,
        "walk bumped = {}, want preempted by the move",
        tk.bumped
    );
    p.probe.release();
    p.walk.expect_start(&["w"]).await;
    p.walk.release();
    p.h.stop().await;
}

#[tokio::test]
async fn aged_background_task_never_preempts() {
    let p = Preempt::new(1).await;
    p.start_walk("w", Priority::Idle).await;
    p.h.start_job("scan", "bg", Priority::Background, vec![nt("probe", "bg")])
        .await;
    p.h.advance(Duration(24 * HOUR.0));
    p.h.scheduler.wake();
    p.probe.expect_quiet().await;
    let tk = p.h.task("walk", "w").await;
    assert_eq!(
        (tk.state, tk.bumped),
        (TaskState::Running, false),
        "walk = {:?} bumped {}, want left running: aging is not a preemption trigger",
        tk.state,
        tk.bumped
    );
    p.walk.release();
    p.probe.expect_start(&["bg"]).await;
    p.probe.release();
    p.h.stop().await;
}

#[tokio::test]
async fn preempted_walk_resumes_from_its_checkpoint() {
    let seen: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
    let started = Arc::new(tokio::sync::Notify::new());
    let mut walk_kind = Kind::new("walk", {
        let seen = Arc::clone(&seen);
        let started = Arc::clone(&started);
        move |_task, runtime: Runtime| {
            let seen = Arc::clone(&seen);
            let started = Arc::clone(&started);
            boxed(async move {
                let text = runtime
                    .checkpoint()
                    .as_ref()
                    .map(|value| serde_json::to_string(value).unwrap_or_default())
                    .unwrap_or_default();
                let first = {
                    let mut seen = seen.lock().expect("seen");
                    seen.push(text);
                    seen.len() == 1
                };
                if !first {
                    return Ok(());
                }
                runtime.save_checkpoint(json!({"dir": "m"}));
                started.notify_one();
                runtime.cancel_token().cancelled().await;
                Err(TaskFailure::plain("context canceled"))
            })
        }
    });
    walk_kind.lanes = vec![LANE_DISK.to_string()];
    walk_kind.preemptible = true;
    let probe = quick_kind("probe", Arc::new(Recorder::default()), &[LANE_DISK]);
    let h = Harness::new(
        LaneSizes {
            disk: 1,
            ..LaneSizes::default()
        },
        vec![walk_kind, probe],
    )
    .await;
    h.run();
    h.start_job("scan", "w", Priority::Normal, vec![nt("walk", "w")])
        .await;
    tokio::time::timeout(WAIT, started.notified())
        .await
        .expect("timed out waiting for the walk to start");
    h.start_job("req", "r", Priority::Requested, vec![nt("probe", "r")])
        .await;
    let watch = Arc::clone(&seen);
    h.wait_for("walk to run again", move || {
        let watch = Arc::clone(&watch);
        async move { watch.lock().expect("seen").len() == 2 }
    })
    .await;
    assert_eq!(
        *seen.lock().expect("seen"),
        vec![String::new(), "{\"dir\":\"m\"}".to_string()],
        "checkpoints seen = {:?}, want the second run to resume from the first's",
        seen.lock().expect("seen")
    );
    h.stop().await;
}

// =====================================================================
// observe_test.go (the parts that run the scheduler)
// =====================================================================

#[tokio::test]
async fn observer_sees_queue_wait_and_every_outcome() {
    let failing = {
        let mut kind = Kind::new("bad", |_task, _runtime| {
            boxed(async { Err(TaskFailure::plain("boom")) })
        });
        kind.max_attempts = 2;
        kind.backoff = Some(Arc::new(steps(&[MINUTE])));
        kind
    };
    let perm = Kind::new("perm", |_task, _runtime| {
        boxed(async { Err(TaskFailure::permanent("never")) })
    });
    let rec = Arc::new(Recorder::default());
    let h = Harness::new(
        LaneSizes {
            workers: 1,
            ..LaneSizes::default()
        },
        vec![failing, perm, quick_kind("ok", Arc::clone(&rec), &[])],
    )
    .await;
    // The task waits 90 seconds on the fake clock before a worker is free.
    h.enqueue(Priority::Normal, vec![nt("ok", "a")]).await;
    h.advance(Duration(90 * SECOND.0));
    h.run();
    let obs = Arc::clone(&h.obs);
    h.wait_for("the task to succeed", move || {
        let obs = Arc::clone(&obs);
        async move { obs.count("ok:succeeded") == 1 }
    })
    .await;
    let (starts, _) = h.obs.snapshot();
    assert_eq!(
        starts,
        vec![Duration(90 * SECOND.0)],
        "queue wait = {starts:?}, want [1m30s]"
    );

    // Two attempts: the first is retried, the second is out of attempts.
    h.enqueue(Priority::Normal, vec![nt("bad", "b")]).await;
    let obs = Arc::clone(&h.obs);
    h.wait_for("the retry", move || {
        let obs = Arc::clone(&obs);
        async move { obs.count("bad:retried") == 1 }
    })
    .await;
    h.advance(MINUTE);
    let obs = Arc::clone(&h.obs);
    h.wait_for("the failure", move || {
        let obs = Arc::clone(&obs);
        async move { obs.count("bad:failed") == 1 }
    })
    .await;

    h.enqueue(Priority::Normal, vec![nt("perm", "c")]).await;
    let obs = Arc::clone(&h.obs);
    h.wait_for("the permanent failure", move || {
        let obs = Arc::clone(&obs);
        async move { obs.count("perm:failed") == 1 }
    })
    .await;
    h.stop().await;
}

#[tokio::test]
async fn observer_sees_cancel_and_interruption() {
    let g = Gate::new();
    let mut kind = owned_kind("g", g.handler());
    kind.preemptible = true;
    let h = Harness::new(
        LaneSizes {
            workers: 2,
            ..LaneSizes::default()
        },
        vec![kind],
    )
    .await;
    h.run();
    let cancel_me = h
        .start_job("j", "cancel", Priority::Normal, vec![nt("g", "c")])
        .await;
    g.expect_start(&["c"]).await;
    h.scheduler.cancel_job(&cancel_me.id).await.expect("cancel");
    let obs = Arc::clone(&h.obs);
    h.wait_for("the canceled outcome", move || {
        let obs = Arc::clone(&obs);
        async move { obs.count("g:canceled") == 1 }
    })
    .await;

    let pause_me = h
        .start_job("j", "pause", Priority::Normal, vec![nt("g", "p")])
        .await;
    g.expect_start(&["p"]).await;
    h.scheduler.pause_job(&pause_me.id).await.expect("pause");
    let obs = Arc::clone(&h.obs);
    h.wait_for("the interrupted outcome", move || {
        let obs = Arc::clone(&obs);
        async move { obs.count("g:interrupted") == 1 }
    })
    .await;
    h.stop().await;
}

#[tokio::test]
async fn queue_counts_pending_by_priority_and_running() {
    let g = Gate::new();
    let h = Harness::new(
        LaneSizes {
            workers: 1,
            ..LaneSizes::default()
        },
        vec![owned_kind("g", g.handler())],
    )
    .await;
    h.run();
    h.start_job("j", "run", Priority::Normal, vec![nt("g", "1")])
        .await;
    g.expect_start(&["1"]).await;
    h.start_job("j", "wait-req", Priority::Requested, vec![nt("g", "2")])
        .await;
    h.start_job("j", "wait-idle", Priority::Idle, vec![nt("g", "3")])
        .await;
    h.start_job("j", "wait-idle2", Priority::Idle, vec![nt("g", "4")])
        .await;
    let scheduler = Arc::clone(&h.scheduler);
    h.wait_for("the queue to fill", move || {
        let scheduler = Arc::clone(&scheduler);
        async move {
            scheduler
                .queue()
                .pending
                .get(&Priority::Idle)
                .copied()
                .unwrap_or(0)
                == 2
        }
    })
    .await;

    let q = h.scheduler.queue();
    assert_eq!(
        (
            q.running,
            q.pending.get(&Priority::Requested).copied().unwrap_or(0),
            q.pending.get(&Priority::Normal).copied().unwrap_or(0)
        ),
        (1, 1, 0),
        "queue = {q:?}, want 1 running, 1 requested pending, 2 idle"
    );
    assert!(
        !q.lanes.is_empty() && q.lanes[0].used >= 0,
        "lanes = {:?}",
        q.lanes
    );
    for _ in 0..4 {
        g.release();
    }
    h.stop().await;
}

#[tokio::test]
async fn paused_jobs_tasks_are_not_counted_as_pending() {
    let g = Gate::new();
    let h = Harness::new(
        LaneSizes {
            workers: 1,
            ..LaneSizes::default()
        },
        vec![owned_kind("g", g.handler())],
    )
    .await;
    h.run();
    h.start_job("j", "run", Priority::Normal, vec![nt("g", "1")])
        .await;
    g.expect_start(&["1"]).await;
    let waiting = h
        .start_job("j", "w", Priority::Normal, vec![nt("g", "2")])
        .await;
    let scheduler = Arc::clone(&h.scheduler);
    h.wait_for("a pending task", move || {
        let scheduler = Arc::clone(&scheduler);
        async move {
            scheduler
                .queue()
                .pending
                .get(&Priority::Normal)
                .copied()
                .unwrap_or(0)
                == 1
        }
    })
    .await;
    h.scheduler.pause_job(&waiting.id).await.expect("pause");
    assert_eq!(
        h.scheduler
            .queue()
            .pending
            .get(&Priority::Normal)
            .copied()
            .unwrap_or(0),
        0,
        "pending normal after pausing its job, want 0"
    );
    g.release();
    h.stop().await;
}

#[tokio::test]
async fn describe_reports_attempt_budget_and_aging() {
    let g = Gate::new();
    let mut kind = owned_kind("g", g.handler());
    kind.max_attempts = 5;
    let h = Harness::new(
        LaneSizes {
            workers: 1,
            ..LaneSizes::default()
        },
        vec![kind],
    )
    .await;
    h.set_age_after(HOUR);
    h.run();
    h.start_job("j", "run", Priority::Normal, vec![nt("g", "1")])
        .await;
    g.expect_start(&["1"]).await;
    h.start_job("j", "bg", Priority::Background, vec![nt("g", "2")])
        .await;
    let tk = h.wait_task("the background task", "g", "2", |_| true).await;

    let info = h.scheduler.describe(&tk.id).await.expect("describe");
    assert_eq!(
        (info.max_attempts, info.aged, info.task.priority),
        (5, false, Priority::Background),
        "info = {info:?}, want 5 attempts, not aged, background"
    );
    h.advance(Duration(2 * HOUR.0));
    let info = h.scheduler.describe(&tk.id).await.expect("describe");
    assert_eq!(
        (info.aged, info.task.priority),
        (true, Priority::Background),
        "info = {info:?}, want aged with the stored priority unchanged"
    );
    assert!(
        matches!(
            h.scheduler.describe("no-such-task").await,
            Err(Error::NotFound)
        ),
        "unknown task is not ErrNotFound"
    );
    g.release();
    g.release();
    h.stop().await;
}

#[tokio::test]
async fn run_prune_applies_the_policy_now_and_every_hour() {
    let h = Harness::new(
        LaneSizes::default(),
        vec![quick_kind("q", Arc::new(Recorder::default()), &[])],
    )
    .await;
    for key in ["a", "b", "c"] {
        let job = h
            .start_job("j", key, Priority::Normal, vec![nt("q", key)])
            .await;
        h.scheduler.cancel_job(&job.id).await.expect("cancel");
        h.advance(SECOND);
    }
    let keep = Arc::new(AtomicI64::new(2));
    let policy = {
        let keep = Arc::clone(&keep);
        move || PrunePolicy {
            keep_jobs: keep.load(Ordering::SeqCst),
            ..PrunePolicy::default()
        }
    };
    h.run_prune(policy);

    let store = Arc::clone(&h.store);
    h.wait_for("the first pass to keep two jobs", move || {
        let store = Arc::clone(&store);
        async move {
            store
                .list_jobs(&[])
                .await
                .map(|jobs| jobs.len() == 2)
                .unwrap_or(false)
        }
    })
    .await;

    keep.store(1, Ordering::SeqCst); // a settings change applies at the next pass
                                     // The pass arms its hourly timer only once it is done; advance after that
                                     // so the one advance cannot fall short of the due time.
    h.wait_armed("the prune loop to arm its hourly timer", 1)
        .await;
    h.advance(Duration(Scheduler::PRUNE_EVERY.0 + SECOND.0));
    let store = Arc::clone(&h.store);
    h.wait_for("the hourly pass to keep one job", move || {
        let store = Arc::clone(&store);
        async move {
            store
                .list_jobs(&[])
                .await
                .map(|jobs| jobs.len() == 1)
                .unwrap_or(false)
        }
    })
    .await;
    h.stop().await;
}

#[tokio::test]
async fn run_prune_plans_again_when_its_schedule_changes_and_runs_no_pass() {
    let h = Harness::new(
        LaneSizes::default(),
        vec![quick_kind("q", Arc::new(Recorder::default()), &[])],
    )
    .await;
    for key in ["a", "b", "c"] {
        let job = h
            .start_job("j", key, Priority::Normal, vec![nt("q", key)])
            .await;
        h.scheduler.cancel_job(&job.id).await.expect("cancel");
        h.advance(SECOND);
    }
    let keep = Arc::new(AtomicI64::new(2));
    let plans: Arc<Mutex<Vec<Timestamp>>> = Arc::new(Mutex::new(Vec::new()));
    let schedule = crate::schedule::Live::new(
        crate::schedule::Schedule::Every(Scheduler::PRUNE_EVERY),
        Arc::new(crate::schedule::ServerZone::default()),
    );
    {
        let keep = Arc::clone(&keep);
        let plans = Arc::clone(&plans);
        h.run_prune_on(
            Arc::clone(&schedule),
            move |at| plans.lock().expect("plans").push(at),
            move || PrunePolicy {
                keep_jobs: keep.load(Ordering::SeqCst),
                ..PrunePolicy::default()
            },
        );
    }
    h.wait_armed("the prune loop to arm its hourly timer", 1)
        .await;
    let first = plans.lock().expect("plans")[0];

    // A new schedule plans the wait again and prunes nothing: the policy now
    // keeps one job, but no pass has run to apply it.
    keep.store(1, Ordering::SeqCst);
    let every = Duration(10 * MINUTE.0);
    schedule.set(crate::schedule::Schedule::Every(every));
    let seen = Arc::clone(&plans);
    h.wait_for("the wait to be planned again", move || {
        let seen = Arc::clone(&seen);
        async move { seen.lock().expect("plans").len() >= 2 }
    })
    .await;
    let second = plans.lock().expect("plans")[1];
    assert!(
        second.0 < first.0,
        "the shorter interval plans an earlier pass"
    );
    assert_eq!(h.store.list_jobs(&[]).await.expect("jobs").len(), 2);

    // The new time is the one that runs the pass.
    h.wait_armed("the prune loop to arm its new timer", 1).await;
    h.advance(Duration(every.0 + SECOND.0));
    let store = Arc::clone(&h.store);
    h.wait_for("the pass at the new time", move || {
        let store = Arc::clone(&store);
        async move {
            store
                .list_jobs(&[])
                .await
                .map(|jobs| jobs.len() == 1)
                .unwrap_or(false)
        }
    })
    .await;
    h.stop().await;
}
