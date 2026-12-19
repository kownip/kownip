//! The scheduler's behaviour tests: the dispatcher started for real, handlers
//! that block until the test releases them, and time driven by the fake clock.
//! Port of `scheduler_test.go`, `priority_test.go` and the scheduler-driven
//! half of `observe_test.go`.
//!
//! Every wait is bounded: a channel receive has a five-second timeout that
//! fails the test, and a store poll has the same deadline. Nothing waits for a
//! duration and hopes.

use std::sync::{Arc, Mutex};
use std::time::{Duration as StdDuration, Instant};

use tokio::sync::{mpsc, Semaphore};
use tokio::task::JoinHandle;
use tokio_util::sync::CancellationToken;

use serde_json::json;

use crate::tasks::clock::FakeClock;
use crate::tasks::*;
use moss_platform::db::{dbtest, Db};
use moss_platform::timestamp::{Duration, Timestamp, HOUR, MILLISECOND, MINUTE, SECOND};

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
    age_after: Arc<Mutex<Duration>>,
    scheduler: Arc<Scheduler>,
    obs: Arc<Observed>,
    log: LogCapture,
    _log_guard: tracing::subscriber::DefaultGuard,
    runs: Mutex<Vec<(CancellationToken, JoinHandle<()>)>>,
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
        let log_guard = moss_platform::testlog::capture(subscriber);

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

            age_after,
            scheduler: Arc::new(scheduler),
            obs,
            log,
            _log_guard: log_guard,
            runs: Mutex::new(Vec::new()),
            _guard: guard,
        }
    }

    fn now(&self) -> Timestamp {
        self.clock.current()
    }

    fn advance(&self, d: Duration) {
        self.clock.advance(d);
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

    async fn stop(&self) {
        self.scheduler.close().await;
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

/// A governor that closes the segments lane for the quiet hours and the urgent
/// one for a transcode, until `open`.
#[derive(Default)]
struct Closed {
    open: std::sync::atomic::AtomicBool,
}

const QUIET_AT: Timestamp = Timestamp(1_700_000_000_000 + 3_600_000);

impl Governor for Closed {
    fn capacity(&self, lane: &str, configured: i64) -> i64 {
        self.hold(lane).map_or(configured, |_| 0)
    }

    fn hold(&self, lane: &str) -> Option<Hold> {
        if self.open.load(std::sync::atomic::Ordering::SeqCst) {
            return None;
        }
        match lane {
            LANE_SEGMENTS => Some(Hold {
                reason: HoldReason::QuietHours,
                until: Some(QUIET_AT),
            }),
            LANE_SEGMENTS_NOW => Some(Hold {
                reason: HoldReason::Transcoding,
                until: None,
            }),
            _ => None,
        }
    }
}

fn work(q: &QueueStat, work: Work) -> WorkStat {
    let found = q.work.iter().find(|w| w.work == work);
    found.expect("every kind of work is listed").clone()
}

fn lane(q: &QueueStat, name: &str) -> LaneStat {
    let found = q.lanes.iter().find(|lane| lane.name == name);
    found.expect("every sized lane is listed").clone()
}

#[tokio::test]
async fn an_idle_queue_lists_every_kind_of_work() {
    let h = Harness::new(LaneSizes::default(), Vec::new()).await;
    let q = h.scheduler.queue();
    assert_eq!(
        q.work.iter().map(|w| w.work).collect::<Vec<_>>(),
        Work::ALL.to_vec()
    );
    assert!(q
        .work
        .iter()
        .all(|w| (w.running, w.waiting, w.held, w.hold) == (0, 0, 0, None)));
    assert_eq!(work(&q, Work::Details).limit, Some(2), "two lanes of one");
    assert_eq!(
        work(&q, Work::Other).limit,
        None,
        "only the workers limit it"
    );
    assert!(q.next.is_empty() && q.pending.is_empty() && q.running == 0);
}

#[tokio::test]
async fn the_queue_says_what_waits_what_is_on_hold_and_what_starts_next() {
    let gate = Gate::new();
    let mut walk = owned_kind("walk", gate.handler());
    walk.lanes = vec![LANE_DISK.to_string()];
    let mut read = owned_kind("read", gate.handler());
    read.lanes = vec![LANE_DISK.to_string(), LANE_SEGMENTS.to_string()];
    let mut read_now = owned_kind("read_now", gate.handler());
    read_now.lanes = vec![LANE_DISK.to_string(), LANE_SEGMENTS_NOW.to_string()];
    let sizes = LaneSizes {
        workers: 4,
        disk: 1,
        ..LaneSizes::default()
    };
    let governor = Arc::new(Closed::default());
    let kinds = vec![walk, read, read_now, owned_kind("tidy", gate.handler())];
    let h = Harness::with_governor(sizes, kinds, Some(governor.clone())).await;
    h.run();
    h.enqueue(Priority::Normal, vec![nt("walk", "a")]).await;
    gate.expect_start(&["a"]).await;

    for (level, kind, key) in [
        (Priority::Background, "walk", "c"),
        (Priority::Requested, "walk", "b"),
        (Priority::Normal, "read", "r1"),
        (Priority::Normal, "read", "r2"),
        (Priority::Requested, "read_now", "n1"),
    ] {
        h.enqueue(level, vec![nt(kind, key)]).await;
        h.advance(MILLISECOND);
    }
    // One that waits for its time is neither on hold nor next.
    let mut later = nt("walk", "later");
    later.run_after = h.now().add(HOUR);
    h.enqueue(Priority::Requested, vec![later]).await;

    let q = h.scheduler.queue();
    let next: Vec<&str> = q.next.iter().map(|t| t.key.as_str()).collect();
    assert_eq!(
        next,
        ["b", "c"],
        "by priority, without the held and the later"
    );
    assert_eq!(q.next[0].priority, Priority::Requested);

    let files = work(&q, Work::Files);
    assert_eq!((files.running, files.limit), (1, Some(1)));
    assert_eq!((files.waiting, files.held, files.hold), (3, 0, None));
    let intros = work(&q, Work::Intros);
    assert_eq!((intros.running, intros.limit), (0, Some(2)));
    assert_eq!((intros.waiting, intros.held), (3, 3));
    let quiet = Some(Hold {
        reason: HoldReason::QuietHours,
        until: Some(QUIET_AT),
    });
    assert_eq!(intros.hold, quiet, "the hold of most of them");

    assert_eq!(lane(&q, LANE_DISK).waiting, 6, "a read needs the disk too");
    let segments = lane(&q, LANE_SEGMENTS);
    assert_eq!((segments.waiting, segments.capacity), (2, 0));
    assert_eq!(segments.hold, quiet);
    let now = lane(&q, LANE_SEGMENTS_NOW);
    assert_eq!(now.waiting, 1);
    assert_eq!(now.hold.map(|h| h.reason), Some(HoldReason::Transcoding));
    assert_eq!(
        q.work.iter().map(|w| w.waiting).sum::<i64>(),
        q.pending.values().sum::<i64>(),
        "the kinds of work and the priorities count the same tasks"
    );

    governor
        .open
        .store(true, std::sync::atomic::Ordering::SeqCst);
    let q = h.scheduler.queue();
    assert_eq!(work(&q, Work::Intros).hold, None);
    let next: Vec<&str> = q.next.iter().map(|t| t.key.as_str()).collect();
    assert_eq!(next, ["b", "n1", "r1", "r2", "c"]);
    h.stop().await;
}

/// A "late" kind that waits for "early" tasks, each on a lane of its own;
/// "other" shares the lane of "early".
async fn early_and_late() -> (Harness, Gate) {
    let gate = Gate::new();
    let h = Harness::new(
        LaneSizes {
            tmdb: 1,
            ..LaneSizes::default()
        },
        vec![
            Kind {
                lanes: vec![LANE_TMDB.to_string()],
                ..owned_kind("early", gate.handler())
            },
            Kind {
                lanes: vec![LANE_TMDB.to_string()],
                ..owned_kind("other", gate.handler())
            },
            Kind {
                lanes: vec![LANE_TMDB_DETAILS.to_string()],
                after: vec!["early".to_string()],
                ..owned_kind("late", gate.handler())
            },
        ],
    )
    .await;
    (h, gate)
}

#[tokio::test]
async fn a_kind_waits_for_another_kinds_ready_and_running_tasks() {
    let (h, gate) = early_and_late().await;
    let seed = vec![nt("late", "late-a"), nt("early", "early-a")];
    h.start_job("j", "a", Priority::Normal, seed).await;
    h.start_job("j", "b", Priority::Normal, vec![nt("early", "early-b")])
        .await;
    // A retry that is not due and a lower priority hold nothing back.
    let due = NewTask {
        run_after: h.now().add(HOUR),
        ..nt("early", "early-retry")
    };
    h.enqueue(Priority::Normal, vec![due]).await;
    h.enqueue(Priority::Idle, vec![nt("early", "early-idle")])
        .await;
    h.run();
    for _ in 0..2 {
        let key = gate.next_start().await.expect("early start");
        assert!(key.starts_with("early-"), "started {key}");
        gate.expect_quiet().await;
        gate.release();
    }
    gate.expect_start(&["late-a", "early-idle"]).await;
    h.stop().await;
}

#[tokio::test]
async fn a_started_task_does_not_hold_back_the_kind_it_waited_for() {
    let (h, gate) = early_and_late().await;
    h.run();
    h.enqueue(Priority::Normal, vec![nt("late", "late-a")])
        .await;
    gate.expect_start(&["late-a"]).await;
    h.enqueue(Priority::Normal, vec![nt("early", "early-a")])
        .await;
    gate.expect_start(&["early-a"]).await;
    h.stop().await;
}

#[tokio::test]
async fn pausing_a_job_frees_the_tasks_that_waited_for_it() {
    let (h, gate) = early_and_late().await;
    h.run();
    h.enqueue(Priority::Normal, vec![nt("other", "other-a")])
        .await;
    gate.expect_start(&["other-a"]).await;
    let seed = vec![nt("early", "early-a")];
    let job = h.start_job("j", "a", Priority::Normal, seed).await;
    h.enqueue(Priority::Normal, vec![nt("late", "late-a")])
        .await;
    gate.expect_quiet().await;
    h.scheduler.pause_job(&job.id).await.expect("pause");
    gate.expect_start(&["late-a"]).await;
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
                .and_then(|lane| lane.hold)
                .inspect(|hold| assert_eq!(hold.reason, HoldReason::Unavailable))
                .and_then(|hold| hold.until)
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

#[path = "timed_tests.rs"]
mod timed;
