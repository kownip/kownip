//! The metadata task tests: ports of `tasks_test.go`. The kinds run on a real
//! scheduler over a real catalog store, with a scripted provider, a scripted
//! changes feed and the serialized fake clock.

use std::sync::{Arc, Mutex};
use std::time::{Duration as StdDuration, Instant};

use async_trait::async_trait;
use tokio_util::sync::CancellationToken;

use super::fake::{Failure, ScriptedProvider};
use super::store::Store as MetadataStore;
use super::*;
use crate::catalog::{self, Library, Movie, Series};
use crate::platform::db::dbtest;
use crate::platform::tasks::clock::FakeClock;
use crate::platform::tasks::{
    self, Clock, Job, JobSpec, JobState, NewTask, Priority, Scheduler, TaskState,
};
use crate::timestamp::{Duration, Timestamp, HOUR, MILLISECOND, MINUTE};

const WAIT: StdDuration = StdDuration::from_secs(5);

/// Go's `t0`.
fn t0() -> Timestamp {
    Timestamp(1_700_000_000_000)
}

fn wait_timeout(what: &str) {
    panic!("timed out waiting for {what}");
}

async fn wait_async<F, Fut>(what: &str, mut cond: F)
where
    F: FnMut() -> Fut,
    Fut: std::future::Future<Output = bool>,
{
    let deadline = Instant::now() + WAIT;
    loop {
        if cond().await {
            return;
        }
        if Instant::now() >= deadline {
            wait_timeout(what);
        }
        tokio::time::sleep(StdDuration::from_millis(2)).await;
    }
}

/// A scripted changes feed, as Go's `fakeFeed`.
#[derive(Default)]
struct FakeFeed {
    movies: Mutex<Vec<String>>,
    series: Mutex<Vec<String>>,
    err: Mutex<Option<Failure>>,
    window: Mutex<Duration>,
    ranges: Mutex<Vec<(Timestamp, Timestamp)>>,
    traffic: Mutex<Vec<bool>>,
}

impl FakeFeed {
    fn set_err(&self, failure: Option<Failure>) {
        if let Ok(mut err) = self.err.lock() {
            *err = failure;
        }
    }

    fn last_range(&self) -> Option<(Timestamp, Timestamp)> {
        self.ranges
            .lock()
            .ok()
            .and_then(|ranges| ranges.last().copied())
    }

    fn range_count(&self) -> usize {
        self.ranges.lock().map(|ranges| ranges.len()).unwrap_or(0)
    }

    fn traffic(&self, index: usize) -> bool {
        self.traffic
            .lock()
            .ok()
            .and_then(|traffic| traffic.get(index).copied())
            .unwrap_or(false)
    }
}

#[async_trait]
impl ChangesProvider for FakeFeed {
    fn name(&self) -> &str {
        "tmdb"
    }

    fn changes_window(&self) -> Duration {
        self.window.lock().map(|window| *window).unwrap_or_default()
    }

    async fn movie_changes(&self, since: Timestamp, until: Timestamp) -> Result<Vec<String>> {
        if let Ok(mut ranges) = self.ranges.lock() {
            ranges.push((since, until));
        }
        if let Ok(mut traffic) = self.traffic.lock() {
            traffic.push(super::is_task_traffic());
        }
        if let Some(failure) = self.err.lock().ok().and_then(|err| *err) {
            return Err(failure.error());
        }
        Ok(self.movies.lock().map(|m| m.clone()).unwrap_or_default())
    }

    async fn series_changes(&self, _since: Timestamp, _until: Timestamp) -> Result<Vec<String>> {
        if let Some(failure) = self.err.lock().ok().and_then(|err| *err) {
            return Err(failure.error());
        }
        Ok(self.series.lock().map(|s| s.clone()).unwrap_or_default())
    }
}

struct Tfx {
    db: dbtest::TestDb,
    fc: Arc<FakeClock>,
    cat: Arc<catalog::Store>,
    sched: Arc<Scheduler>,
    prov: Arc<ScriptedProvider>,
    feed: Arc<FakeFeed>,
    m: Arc<Tasks>,
    lib: Library,
    runs: Mutex<Vec<(CancellationToken, tokio::task::JoinHandle<()>)>>,
}

impl Tfx {
    async fn new() -> Tfx {
        let db = dbtest::open_test_db().await;
        let cat = Arc::new(catalog::Store::new(db.db().clone()));
        let mut lib = Library {
            name: "Films".to_string(),
            kind: catalog::KIND_MOVIES.to_string(),
            storage_type: "local".to_string(),
            root_path: tempfile::tempdir()
                .expect("root")
                .keep()
                .to_string_lossy()
                .into_owned(),
            ..Library::default()
        };
        cat.create_library(&mut lib).await.expect("library");

        let prov = Arc::new(ScriptedProvider {
            name: "tmdb".to_string(),
            search: vec![Candidate {
                external_id: "603".into(),
                title: "The Matrix".into(),
                year: 1999,
                popularity: 1.0,
                ..Candidate::default()
            }],
            infos: std::collections::BTreeMap::from([(
                "603".to_string(),
                MovieInfo {
                    provider: "tmdb".into(),
                    external_id: "603".into(),
                    title: "The Matrix".into(),
                    year: 1999,
                    ..MovieInfo::default()
                },
            )]),
            series_search: vec![Candidate {
                external_id: "1399".into(),
                title: "Game of Thrones".into(),
                year: 2011,
                popularity: 1.0,
                ..Candidate::default()
            }],
            series: std::collections::BTreeMap::from([(
                "1399".to_string(),
                SeriesInfo {
                    provider: "tmdb".into(),
                    external_id: "1399".into(),
                    title: "Game of Thrones".into(),
                    year: 2011,
                    ..SeriesInfo::default()
                },
            )]),
            ..ScriptedProvider::default()
        });
        let feed = Arc::new(FakeFeed {
            window: Mutex::new(Duration(14 * 24 * HOUR.0)),
            ..FakeFeed::default()
        });
        let fc = Arc::new(FakeClock::at_time(t0()));
        let clock = Arc::clone(&fc);
        let service = Arc::new(
            Service::new(
                Arc::clone(&cat) as Arc<dyn MetadataStore>,
                vec![Arc::clone(&prov) as Arc<dyn Provider>],
                super::ServiceConfig {
                    data_dir: tempfile::tempdir()
                        .expect("data")
                        .keep()
                        .to_string_lossy()
                        .into_owned(),
                    now: Some(Arc::new(move || clock.now())),
                    ..super::ServiceConfig::default()
                },
            )
            .expect("service"),
        );
        let sched = Arc::new(Scheduler::new(
            Arc::new(tasks::Store::new(db.db().clone())),
            tasks::Options {
                clock: Some(Arc::clone(&fc) as Arc<dyn Clock>),
                flush_interval: Duration(5 * MILLISECOND.0),
                ..tasks::Options::default()
            },
        ));
        let m = super::register(
            &sched,
            service,
            Deps {
                feeds: vec![Arc::clone(&feed) as Arc<dyn ChangesProvider>],
                clock: Some(Arc::clone(&fc) as Arc<dyn Clock>),
                zone: None,
            },
        );
        let cancel = CancellationToken::new();
        let running = Arc::clone(&sched);
        let token = cancel.clone();
        let handle = tokio::spawn(async move {
            let _ = running.run(token).await;
        });
        Tfx {
            db,
            fc,
            cat,
            sched,
            prov,
            feed,
            m,
            lib,
            runs: Mutex::new(vec![(cancel, handle)]),
        }
    }

    async fn stop(&self) {
        self.sched.close().await;
        let runs: Vec<(CancellationToken, tokio::task::JoinHandle<()>)> = self
            .runs
            .lock()
            .map(|mut runs| std::mem::take(&mut *runs))
            .unwrap_or_default();
        for (cancel, handle) in runs {
            cancel.cancel();
            handle.abort();
        }
    }

    async fn movie(&self, title: &str, status: &str) -> Movie {
        let mut movie = Movie {
            library_id: self.lib.id.clone(),
            title: title.to_string(),
            sort_title: title.to_lowercase(),
            year: 1999,
            match_status: status.to_string(),
            ..Movie::default()
        };
        self.cat.create_movie(&mut movie).await.expect("movie");
        movie
    }

    async fn series(&self, library_id: &str, title: &str, status: &str) -> Series {
        let mut series = Series {
            library_id: library_id.to_string(),
            title: title.to_string(),
            sort_title: title.to_lowercase(),
            year: 2011,
            match_status: status.to_string(),
            ..Series::default()
        };
        self.cat.create_series(&mut series).await.expect("series");
        series
    }

    async fn get_movie(&self, id: &str) -> Movie {
        self.cat.get_movie(id).await.expect("movie")
    }

    async fn done(&self, id: &str) -> Job {
        self.wait_job(&format!("job {id} to finish"), id, |job| {
            !job.state.active()
        })
        .await
    }

    async fn wait_job<F>(&self, what: &str, id: &str, cond: F) -> Job
    where
        F: Fn(&Job) -> bool,
    {
        let deadline = Instant::now() + WAIT;
        loop {
            if let Ok(job) = self.sched.store().get_job(id).await {
                if cond(&job) {
                    return job;
                }
            }
            if Instant::now() >= deadline {
                wait_timeout(what);
            }
            tokio::time::sleep(StdDuration::from_millis(2)).await;
        }
    }

    async fn wait_attempts(&self, id: &str, n: i64) {
        let what = format!("attempt {n} of job {id} to be scheduled");
        wait_async(&what, || async {
            let tasks = self
                .sched
                .store()
                .job_tasks(id, TaskState::Pending, 10)
                .await
                .unwrap_or_default();
            tasks.len() == 1 && tasks[0].attempts == n
        })
        .await;
    }

    /// Walks one failing metadata task through its three attempts (Q20).
    async fn q20_timeline(&self, job_id: &str, count: impl Fn() -> usize) {
        wait_async("the first attempt", || async { count() >= 1 }).await;
        self.wait_attempts(job_id, 1).await;
        self.fc.advance(Duration(4 * MINUTE.0));
        tokio::time::sleep(StdDuration::from_millis(40)).await;
        assert_eq!(count(), 1, "attempt ran before the 5 minute backoff");
        self.fc.advance(Duration(MINUTE.0));
        wait_async("the second attempt", || async { count() >= 2 }).await;
        self.wait_attempts(job_id, 2).await;
        self.fc.advance(Duration(59 * MINUTE.0));
        tokio::time::sleep(StdDuration::from_millis(40)).await;
        assert_eq!(count(), 2, "attempt ran before the 1 hour backoff");
        self.fc.advance(Duration(HOUR.0));
        wait_async("the third attempt", || async { count() >= 3 }).await;
    }

    async fn wait_task_failed_q20(&self, job_id: &str) {
        self.wait_job(&format!("job {job_id} to fail its task"), job_id, |job| {
            job.tasks_failed == 1
        })
        .await;
        let failed = self
            .sched
            .store()
            .job_tasks(job_id, TaskState::Failed, 10)
            .await
            .expect("failed tasks");
        assert_eq!(failed.len(), 1, "one failed task");
        assert_eq!(failed[0].attempts, 3, "all attempts used");
    }

    async fn wait_armed(&self, d: Duration) {
        let when = Timestamp(self.fc.now().0 + d.0 / 1_000_000);
        wait_async("the timer to be armed", || async { self.fc.armed_at(when) }).await;
    }

    async fn changes_job_count(&self) -> usize {
        self.sched
            .store()
            .list_jobs(&[])
            .await
            .unwrap_or_default()
            .into_iter()
            .filter(|job| job.key == format!("{}tmdb", super::tasks::CHANGES_KEY))
            .count()
    }
}

fn counts(job: &Job) -> Counts {
    match &job.result {
        Some(value) => serde_json::from_str(value.get()).expect("counts"),
        None => Counts::default(),
    }
}

fn warnings(job: &Job) -> Vec<String> {
    match &job.warnings {
        Some(value) => serde_json::from_value(value.clone()).expect("warnings"),
        None => Vec::new(),
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn kinds_are_registered() {
    let f = Tfx::new().await;
    for kind in [KIND_MOVIE, KIND_SERIES, KIND_TITLE_ART, KIND_CHANGES] {
        f.sched
            .enqueue(
                Priority::Idle,
                vec![NewTask::new(kind, &format!("nope-{kind}"))],
            )
            .await
            .unwrap_or_else(|e| panic!("kind {kind} not registered: {e}"));
    }
    assert!(
        f.sched
            .enqueue(Priority::Idle, vec![NewTask::new("metadata.other", "x")])
            .await
            .is_err(),
        "an unknown kind was accepted"
    );
    f.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn movie_task_refreshes_title() {
    let f = Tfx::new().await;
    let movie = f.movie("the matrix", catalog::MATCH_UNMATCHED).await;
    let (job, _) = f
        .sched
        .start_job(
            &JobSpec {
                kind: JOB_KIND.to_string(),
                key: "lib-x".to_string(),
                subject: None,
                priority: Priority::Normal,
                created_by: String::new(),
                params: None,
            },
            vec![NewTask::new(KIND_MOVIE, &movie.id)],
        )
        .await
        .expect("start");
    let job = f.done(&job.id).await;
    assert_eq!(job.state, JobState::Completed, "{}", job.error);
    let got = f.get_movie(&movie.id).await;
    assert_eq!(got.title, "The Matrix");
    assert_eq!(got.match_status, catalog::MATCH_MATCHED);
    assert_eq!(counts(&job).matched, 1);
    f.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn series_task_refreshes_series() {
    let f = Tfx::new().await;
    let series = f
        .series(
            &f.lib.id.clone(),
            "game of thrones",
            catalog::MATCH_UNMATCHED,
        )
        .await;
    let (job, _) = f
        .sched
        .start_job(
            &JobSpec {
                kind: JOB_KIND.to_string(),
                key: "lib-y".to_string(),
                subject: None,
                priority: Priority::Normal,
                created_by: String::new(),
                params: None,
            },
            vec![NewTask::new(KIND_SERIES, &series.id)],
        )
        .await
        .expect("start");
    let job = f.done(&job.id).await;
    assert_eq!(counts(&job).matched, 1, "state {:?}", job.state);
    let got = f.cat.get_series(&series.id).await.expect("series");
    assert_eq!(got.title, "Game of Thrones");
    f.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn title_task_for_vanished_title_is_done() {
    let f = Tfx::new().await;
    let (job, _) = f
        .sched
        .start_job(
            &JobSpec {
                kind: JOB_KIND.to_string(),
                key: "lib-z".to_string(),
                subject: None,
                priority: Priority::Normal,
                created_by: String::new(),
                params: None,
            },
            vec![NewTask::new(KIND_MOVIE, "deleted-movie")],
        )
        .await
        .expect("start");
    let job = f.done(&job.id).await;
    assert_eq!(job.state, JobState::Completed);
    assert_eq!(job.tasks_failed, 0);
    f.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn full_refresh_seeds_one_task_per_non_manual_title() {
    let f = Tfx::new().await;
    let matched = f.movie("the matrix", catalog::MATCH_MATCHED).await;
    f.cat
        .set_external_id(catalog::OWNER_MOVIE, &matched.id, "tmdb", "603")
        .await
        .expect("external id");
    f.movie("the matrix", catalog::MATCH_UNMATCHED).await;
    let manual = f.movie("hand picked", catalog::MATCH_MANUAL).await;

    let (job, promoted) =
        f.m.start_library(&f.lib.id, Priority::Requested, "user-1")
            .await
            .expect("start library");
    assert!(!promoted);
    assert_eq!(job.kind, JOB_KIND);
    assert_eq!(job.key, f.lib.id);
    assert_eq!(job.priority, Priority::Requested);
    assert_eq!(job.created_by, "user-1");
    assert_eq!(job.tasks_total, 2, "the manual title is not seeded");
    let job = f.done(&job.id).await;
    assert_eq!(counts(&job).matched, 2, "a matched title is fetched again");
    assert_eq!(f.get_movie(&manual.id).await.title, "hand picked");
    for fetch in f.prov.fetches() {
        assert_eq!(fetch, "603");
    }
    f.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn credits_backfill_queues_once() {
    let f = Tfx::new().await;
    f.movie("the matrix", catalog::MATCH_UNMATCHED).await;
    f.movie("manual", catalog::MATCH_MANUAL).await;
    f.db.db()
        .query("INSERT INTO credits_backfill_pending (library_id) VALUES (?)")
        .bind(&f.lib.id)
        .execute(f.db.db())
        .await
        .expect("pending");
    f.m.enqueue_credits_backfill().await.expect("backfill");
    f.m.enqueue_credits_backfill()
        .await
        .expect("backfill again");
    let jobs = f.sched.store().list_jobs(&[]).await.expect("jobs");
    assert_eq!(jobs.len(), 1, "{jobs:?}");
    assert_eq!(jobs[0].key, format!("credits-backfill:{}", f.lib.id));
    assert_eq!(jobs[0].tasks_total, 1);
    let job = f.done(&jobs[0].id).await;
    assert_eq!(job.state, JobState::Completed);
    let pending = f.cat.credits_backfill_libraries().await.expect("pending");
    assert!(pending.is_empty(), "{pending:?}");
    f.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn full_refresh_of_shows_library() {
    let f = Tfx::new().await;
    let mut lib = Library {
        name: "Shows".to_string(),
        kind: catalog::KIND_SHOWS.to_string(),
        storage_type: "local".to_string(),
        root_path: tempfile::tempdir()
            .expect("root")
            .keep()
            .to_string_lossy()
            .into_owned(),
        ..Library::default()
    };
    f.cat.create_library(&mut lib).await.expect("library");
    for status in [catalog::MATCH_UNMATCHED, catalog::MATCH_MANUAL] {
        let mut series = Series {
            library_id: lib.id.clone(),
            title: "game of thrones".to_string(),
            sort_title: format!("got-{status}"),
            year: 2011,
            match_status: status.to_string(),
            ..Series::default()
        };
        f.cat.create_series(&mut series).await.expect("series");
    }
    let (job, _) =
        f.m.start_library(&lib.id, Priority::Requested, "")
            .await
            .expect("start");
    assert_eq!(job.tasks_total, 1);
    f.done(&job.id).await;
    f.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn full_refresh_while_job_active_promotes_it() {
    let f = Tfx::new().await;
    f.prov.set_fail(Some(Failure::Unavailable)); // keeps the first job active
    f.movie("the matrix", catalog::MATCH_UNMATCHED).await;
    let (first, _) =
        f.m.start_library(&f.lib.id, Priority::Background, "")
            .await
            .expect("first");
    let (second, promoted) =
        f.m.start_library(&f.lib.id, Priority::Requested, "admin")
            .await
            .expect("second");
    assert!(promoted);
    assert_eq!(second.id, first.id);
    assert_eq!(second.priority, Priority::Requested);
    f.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn start_library_unknown_library() {
    let f = Tfx::new().await;
    let error =
        f.m.start_library("nope", Priority::Requested, "")
            .await
            .expect_err("unknown library");
    assert!(error.is_not_found(), "{error}");
    f.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn manual_match_titles_are_skipped() {
    let f = Tfx::new().await;
    let manual = f.movie("hand picked", catalog::MATCH_MANUAL).await;
    let (job, _) = f
        .sched
        .start_job(
            &JobSpec {
                kind: JOB_KIND.to_string(),
                key: "k".to_string(),
                subject: None,
                priority: Priority::Normal,
                created_by: String::new(),
                params: None,
            },
            vec![NewTask::new(KIND_MOVIE, &manual.id)],
        )
        .await
        .expect("start");
    let job = f.done(&job.id).await;
    let counts = counts(&job);
    assert_eq!(counts.skipped, 1);
    assert_eq!(counts.matched, 0);
    assert_eq!(f.prov.calls(), 0, "provider called for a manual title");
    f.stop().await;
}

/// Records what a handler would enqueue, as Go's `fakeRuntime`.
#[derive(Default)]
struct FakeEnqueuer {
    specs: Mutex<Vec<(JobSpec, Vec<NewTask>)>>,
}

#[async_trait]
impl JobEnqueuer for FakeEnqueuer {
    async fn enqueue_into(&self, spec: JobSpec, tasks: Vec<NewTask>) -> tasks::Result<()> {
        if let Ok(mut specs) = self.specs.lock() {
            specs.push((spec, tasks));
        }
        Ok(())
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn hand_off_switch_off_skips_lookup() {
    let f = Tfx::new().await;
    let lib = f
        .cat
        .update_library(
            &f.lib.id,
            &catalog::LibraryPatch {
                auto_metadata: Some(false),
                ..catalog::LibraryPatch::default()
            },
        )
        .await
        .expect("update");
    let rt = FakeEnqueuer::default();
    let n = super::hand_off(
        &rt,
        &lib,
        Priority::Normal,
        vec![TitleRef {
            kind: catalog::OWNER_MOVIE.to_string(),
            id: "m1".to_string(),
        }],
    )
    .await
    .expect("hand off");
    assert_eq!(n, 0);
    assert!(rt.specs.lock().map(|s| s.is_empty()).unwrap_or(false));
    f.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn hand_off_switch_on_enqueues_into_library_job() {
    let f = Tfx::new().await;
    let rt = FakeEnqueuer::default();
    let n = super::hand_off(
        &rt,
        &f.lib,
        Priority::Background,
        vec![
            TitleRef {
                kind: catalog::OWNER_MOVIE.to_string(),
                id: "m1".to_string(),
            },
            TitleRef {
                kind: catalog::OWNER_SERIES.to_string(),
                id: "s1".to_string(),
            },
        ],
    )
    .await
    .expect("hand off");
    assert_eq!(n, 2);
    {
        let specs = rt.specs.lock().expect("specs");
        let (spec, tasks) = &specs[0];
        assert_eq!(spec.kind, JOB_KIND);
        assert_eq!(spec.key, f.lib.id);
        assert_eq!(spec.priority, Priority::Background);
        assert_eq!(tasks.len(), 2);
        assert_eq!(
            (tasks[0].kind.as_str(), tasks[0].key.as_str()),
            (KIND_MOVIE, "m1")
        );
        assert_eq!(
            (tasks[1].kind.as_str(), tasks[1].key.as_str()),
            (KIND_SERIES, "s1")
        );
    }
    assert!(super::hand_off(
        &rt,
        &f.lib,
        Priority::Normal,
        vec![TitleRef {
            kind: "music".to_string(),
            id: "x".to_string(),
        }],
    )
    .await
    .is_err());
    f.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn new_libraries_start_with_automatic_lookup_on() {
    let f = Tfx::new().await;
    let lib = f.cat.get_library(&f.lib.id).await.expect("library");
    assert!(lib.auto_metadata, "automatic lookup is off");
    f.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn per_title_refresh_is_standalone_at_requested() {
    let f = Tfx::new().await;
    let movie = f.movie("the matrix", catalog::MATCH_UNMATCHED).await;
    f.prov.set_fail(Some(Failure::Unavailable)); // hold it pending to inspect it
    f.m.refresh_title(&TitleRef {
        kind: catalog::OWNER_MOVIE.to_string(),
        id: movie.id.clone(),
    })
    .await
    .expect("refresh title");
    wait_async("the lane to pause", || async { f.prov.calls() >= 1 }).await;
    let deadline = Instant::now() + WAIT;
    let task = loop {
        if let Some(task) = f
            .sched
            .store()
            .list_pending()
            .await
            .unwrap_or_default()
            .into_iter()
            .next()
        {
            break task;
        }
        assert!(
            Instant::now() < deadline,
            "timed out waiting for the pending task"
        );
        tokio::time::sleep(StdDuration::from_millis(2)).await;
    };
    assert_eq!(task.kind, KIND_MOVIE);
    assert_eq!(task.key, movie.id);
    assert_eq!(task.job_id, "");
    assert_eq!(task.priority, Priority::Requested);
    // Asking again does not double it.
    f.m.refresh_title(&TitleRef {
        kind: catalog::OWNER_MOVIE.to_string(),
        id: movie.id.clone(),
    })
    .await
    .expect("refresh again");
    assert!(f
        .m
        .refresh_title(&TitleRef {
            kind: "music".to_string(),
            id: "x".to_string(),
        })
        .await
        .is_err());
    f.prov.set_fail(None);
    f.fc.advance(Duration(2 * tasks::DEFAULT_LANE_PAUSE.0));
    wait_async("the title to be refreshed", || async {
        f.get_movie(&movie.id).await.match_status == catalog::MATCH_MATCHED
    })
    .await;
    f.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn retries_on_provider_failure() {
    let f = Tfx::new().await;
    let movie = f.movie("the matrix", catalog::MATCH_UNMATCHED).await;
    f.prov.set_fail(Some(Failure::Other));
    let (job, _) = f
        .sched
        .start_job(
            &JobSpec {
                kind: JOB_KIND.to_string(),
                key: "k".to_string(),
                subject: None,
                priority: Priority::Normal,
                created_by: String::new(),
                params: None,
            },
            vec![NewTask::new(KIND_MOVIE, &movie.id)],
        )
        .await
        .expect("start");
    wait_async("the first attempt to fail", || async {
        let tasks = f
            .sched
            .store()
            .job_tasks(&job.id, TaskState::Pending, 10)
            .await
            .unwrap_or_default();
        tasks.len() == 1 && tasks[0].attempts == 1
    })
    .await;
    f.prov.set_fail(None);
    f.fc.advance(Duration(5 * MINUTE.0));
    let job = f.done(&job.id).await;
    assert_eq!(job.state, JobState::Completed);
    assert_eq!(job.tasks_failed, 0);
    assert_eq!(
        f.get_movie(&movie.id).await.match_status,
        catalog::MATCH_MATCHED
    );
    f.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn task_fails_after_attempts_are_used() {
    let f = Tfx::new().await;
    let movie = f.movie("the matrix", catalog::MATCH_UNMATCHED).await;
    f.prov.set_fail(Some(Failure::Other));
    let (job, _) = f
        .sched
        .start_job(
            &JobSpec {
                kind: JOB_KIND.to_string(),
                key: "k".to_string(),
                subject: None,
                priority: Priority::Normal,
                created_by: String::new(),
                params: None,
            },
            vec![NewTask::new(KIND_MOVIE, &movie.id)],
        )
        .await
        .expect("start");
    for i in 1..=3usize {
        wait_async(&format!("attempt {i}"), || async { f.prov.calls() >= i }).await;
        if i < 3 {
            // Wait until the retry is scheduled before moving time past it.
            f.wait_attempts(&job.id, i as i64).await;
        }
        f.fc.advance(Duration(2 * HOUR.0));
    }
    let job = f
        .wait_job("the task to fail", &job.id, |job| job.tasks_failed == 1)
        .await;
    assert_eq!(job.tasks_failed, 1);
    f.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn movie_task_retries_per_q_20() {
    let f = Tfx::new().await;
    let movie = f.movie("the matrix", catalog::MATCH_UNMATCHED).await;
    f.prov.set_fail(Some(Failure::Other));
    let (job, _) = f
        .sched
        .start_job(
            &JobSpec {
                kind: JOB_KIND.to_string(),
                key: "k".to_string(),
                subject: None,
                priority: Priority::Normal,
                created_by: String::new(),
                params: None,
            },
            vec![NewTask::new(KIND_MOVIE, &movie.id)],
        )
        .await
        .expect("start");
    f.q20_timeline(&job.id, || f.prov.calls()).await;
    f.wait_task_failed_q20(&job.id).await;
    f.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn series_task_retries_per_q_20() {
    let f = Tfx::new().await;
    let series = f
        .series(
            &f.lib.id.clone(),
            "game of thrones",
            catalog::MATCH_UNMATCHED,
        )
        .await;
    f.prov.set_fail(Some(Failure::Other));
    let (job, _) = f
        .sched
        .start_job(
            &JobSpec {
                kind: JOB_KIND.to_string(),
                key: "k".to_string(),
                subject: None,
                priority: Priority::Normal,
                created_by: String::new(),
                params: None,
            },
            vec![NewTask::new(KIND_SERIES, &series.id)],
        )
        .await
        .expect("start");
    f.q20_timeline(&job.id, || f.prov.calls()).await;
    f.wait_task_failed_q20(&job.id).await;
    let counts = counts(&f.done(&job.id).await);
    assert_eq!(
        counts.matched + counts.unmatched + counts.skipped,
        0,
        "a failed task counts nothing"
    );
    f.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn changes_task_retries_per_q_20() {
    let f = Tfx::new().await;
    f.cat
        .set_provider_sync_at("tmdb", SYNC_SCOPE, t0())
        .await
        .expect("sync");
    f.feed.set_err(Some(Failure::Other)); // not an outage: it must burn attempts
    let (job, _) =
        f.m.start_changes("tmdb", Priority::Normal)
            .await
            .expect("start changes");
    f.q20_timeline(&job.id, || f.feed.range_count()).await;
    f.wait_task_failed_q20(&job.id).await;
    // The failed runs never move the last-run time (Q23).
    let at = f
        .cat
        .provider_sync_at("tmdb", SYNC_SCOPE)
        .await
        .expect("sync");
    assert_eq!(at, Some(t0()));
    f.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn provider_outage_is_unavailable() {
    let f = Tfx::new().await;
    let movie = f.movie("the matrix", catalog::MATCH_UNMATCHED).await;
    f.prov.set_fail(Some(Failure::Unavailable));
    let (job, _) = f
        .sched
        .start_job(
            &JobSpec {
                kind: JOB_KIND.to_string(),
                key: "k".to_string(),
                subject: None,
                priority: Priority::Normal,
                created_by: String::new(),
                params: None,
            },
            vec![NewTask::new(KIND_MOVIE, &movie.id)],
        )
        .await
        .expect("start");
    wait_async("the first call", || async { f.prov.calls() == 1 }).await;
    // The lane is paused: no second call, no attempt used.
    tokio::time::sleep(StdDuration::from_millis(40)).await;
    assert_eq!(f.prov.calls(), 1, "called during the pause");
    // Wait for the requeue to land before reading its attempts; the pause
    // itself does not use an attempt.
    let deadline = Instant::now() + WAIT;
    let attempts = loop {
        let tasks = f
            .sched
            .store()
            .job_tasks(&job.id, TaskState::Pending, 10)
            .await
            .unwrap_or_default();
        if tasks.len() == 1 {
            break tasks[0].attempts;
        }
        assert!(
            Instant::now() < deadline,
            "timed out waiting for the requeue"
        );
        tokio::time::sleep(StdDuration::from_millis(2)).await;
    };
    assert_eq!(attempts, 0, "an attempt was used");
    f.prov.set_fail(None);
    f.fc.advance(Duration(2 * tasks::DEFAULT_LANE_PAUSE.0));
    let job = f.done(&job.id).await;
    assert_eq!(job.state, JobState::Completed);
    assert_eq!(job.tasks_failed, 0);
    f.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn timed_refresh_first_run_only_records_now() {
    let f = Tfx::new().await;
    if let Ok(mut movies) = f.feed.movies.lock() {
        *movies = vec!["603".to_string()];
    }
    let (job, _) =
        f.m.start_changes("tmdb", Priority::Normal)
            .await
            .expect("start");
    let job = f.done(&job.id).await;
    assert_eq!(job.state, JobState::Completed);
    assert_eq!(job.tasks_total, 1, "only the feed task");
    assert_eq!(
        f.feed.range_count(),
        0,
        "the feed was asked on the first run"
    );
    let at = f
        .cat
        .provider_sync_at("tmdb", SYNC_SCOPE)
        .await
        .expect("sync");
    assert_eq!(at, Some(t0()));
    f.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn timed_refresh_refreshes_only_changed_held_titles() {
    let f = Tfx::new().await;
    let held = f.movie("the matrix", catalog::MATCH_MATCHED).await;
    f.cat
        .set_external_id(catalog::OWNER_MOVIE, &held.id, "tmdb", "603")
        .await
        .expect("external id");
    let other = f.movie("something else", catalog::MATCH_MATCHED).await;
    f.cat
        .set_external_id(catalog::OWNER_MOVIE, &other.id, "tmdb", "999")
        .await
        .expect("external id");
    f.cat
        .set_provider_sync_at("tmdb", SYNC_SCOPE, t0())
        .await
        .expect("sync");
    if let Ok(mut movies) = f.feed.movies.lock() {
        *movies = vec!["603".to_string(), "424242".to_string()];
    }

    f.fc.advance(Duration(24 * HOUR.0));
    let (job, _) =
        f.m.start_changes("tmdb", Priority::Normal)
            .await
            .expect("start");
    let job = f.done(&job.id).await;
    assert_eq!(job.tasks_total, 2, "the feed task plus one title");
    let counts = counts(&job);
    assert_eq!(counts.changed, 1);
    assert_eq!(counts.matched, 1);
    assert_eq!(f.prov.fetches(), vec!["603".to_string()]);
    assert_eq!(
        f.feed.last_range(),
        Some((t0(), Timestamp(t0().0 + 24 * HOUR.0 / 1_000_000))),
        "since the last run until now"
    );
    assert!(warnings(&job).is_empty(), "no warning inside the window");
    assert!(f.feed.traffic(0), "the feed call was not task traffic");
    let at = f
        .cat
        .provider_sync_at("tmdb", SYNC_SCOPE)
        .await
        .expect("sync");
    assert_eq!(at, Some(Timestamp(t0().0 + 24 * HOUR.0 / 1_000_000)));
    f.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn timed_refresh_refreshes_changed_series() {
    let f = Tfx::new().await;
    let series = f
        .series(
            &f.lib.id.clone(),
            "game of thrones",
            catalog::MATCH_UNMATCHED,
        )
        .await;
    f.cat
        .set_external_id(catalog::OWNER_SERIES, &series.id, "tmdb", "1399")
        .await
        .expect("external id");
    f.cat
        .set_provider_sync_at("tmdb", SYNC_SCOPE, t0())
        .await
        .expect("sync");
    if let Ok(mut changed) = f.feed.series.lock() {
        *changed = vec!["1399".to_string()];
    }
    f.fc.advance(Duration(HOUR.0));
    let (job, _) =
        f.m.start_changes("tmdb", Priority::Normal)
            .await
            .expect("start");
    let counts = counts(&f.done(&job.id).await);
    assert_eq!(counts.changed, 1);
    assert_eq!(counts.matched, 1);
    f.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn timed_refresh_gap_warning() {
    let f = Tfx::new().await;
    let held = f.movie("the matrix", catalog::MATCH_MATCHED).await;
    f.cat
        .set_external_id(catalog::OWNER_MOVIE, &held.id, "tmdb", "603")
        .await
        .expect("external id");
    f.cat
        .set_provider_sync_at("tmdb", SYNC_SCOPE, t0())
        .await
        .expect("sync");
    if let Ok(mut movies) = f.feed.movies.lock() {
        *movies = vec!["603".to_string()];
    }

    f.fc.advance(Duration(20 * 24 * HOUR.0)); // beyond the 14 day window
    let now = f.fc.now();
    let (job, _) =
        f.m.start_changes("tmdb", Priority::Normal)
            .await
            .expect("start");
    let job = f.done(&job.id).await;

    let warnings = warnings(&job);
    assert_eq!(warnings.len(), 1, "{warnings:?}");
    assert!(warnings[0].contains("changes may have been missed"));
    let range = f.feed.last_range().expect("range");
    assert_eq!(range.0, Timestamp(now.0 - 14 * 24 * HOUR.0 / 1_000_000));
    assert_eq!(counts(&job).matched, 1);
    let at = f
        .cat
        .provider_sync_at("tmdb", SYNC_SCOPE)
        .await
        .expect("sync");
    assert_eq!(at, Some(now));
    f.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn timed_refresh_feed_unreachable_retries_and_keeps_time() {
    let f = Tfx::new().await;
    f.cat
        .set_provider_sync_at("tmdb", SYNC_SCOPE, t0())
        .await
        .expect("sync");
    f.feed.set_err(Some(Failure::Unavailable));
    f.fc.advance(Duration(HOUR.0));
    let (job, _) =
        f.m.start_changes("tmdb", Priority::Normal)
            .await
            .expect("start");
    wait_async("the feed to be asked", || async {
        f.feed.range_count() >= 1
    })
    .await;
    tokio::time::sleep(StdDuration::from_millis(40)).await;
    let at = f
        .cat
        .provider_sync_at("tmdb", SYNC_SCOPE)
        .await
        .expect("sync");
    assert_eq!(at, Some(t0()), "the last run moved while the feed was down");
    let stored = f.sched.store().get_job(&job.id).await.expect("job");
    assert_eq!(stored.tasks_failed, 0);
    assert!(stored.state.active(), "lane pause, no attempt used");
    f.feed.set_err(None);
    f.fc.advance(Duration(2 * tasks::DEFAULT_LANE_PAUSE.0));
    let job = f.done(&job.id).await;
    assert_eq!(job.state, JobState::Completed);
    f.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn timed_refresh_without_key_leaves_time_alone() {
    let f = Tfx::new().await;
    f.cat
        .set_provider_sync_at("tmdb", SYNC_SCOPE, t0())
        .await
        .expect("sync");
    f.feed.set_err(Some(Failure::NotConfigured));
    f.fc.advance(Duration(HOUR.0));
    let (job, _) =
        f.m.start_changes("tmdb", Priority::Normal)
            .await
            .expect("start");
    let job = f.done(&job.id).await;
    assert_eq!(job.state, JobState::Completed);
    let at = f
        .cat
        .provider_sync_at("tmdb", SYNC_SCOPE)
        .await
        .expect("sync");
    assert_eq!(at, Some(t0()), "the last run changed");
    f.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn changes_task_for_unknown_provider_is_permanent_failure() {
    let f = Tfx::new().await;
    let (job, _) = f
        .sched
        .start_job(
            &JobSpec {
                kind: JOB_KIND.to_string(),
                key: "changes:nope".to_string(),
                subject: None,
                priority: Priority::Normal,
                created_by: String::new(),
                params: None,
            },
            vec![NewTask::new(KIND_CHANGES, "nope")],
        )
        .await
        .expect("start");
    f.wait_job("the task to fail", &job.id, |job| job.tasks_failed == 1)
        .await;
    f.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn run_timed_starts_refresh_now_and_every_tick() {
    let f = Tfx::new().await;
    let cancel = CancellationToken::new();
    let runner = Arc::clone(&f.m);
    let token = cancel.clone();
    let handle = tokio::spawn(async move { runner.run_timed(token).await });

    wait_async("the boot run", || async {
        f.changes_job_count().await == 1
    })
    .await;
    wait_async("the boot run to finish", || async {
        f.sched
            .store()
            .list_jobs(&[JobState::Queued, JobState::Running])
            .await
            .map(|jobs| jobs.is_empty())
            .unwrap_or(false)
    })
    .await;
    f.wait_armed(Duration(24 * HOUR.0)).await;
    f.fc.advance(Duration(24 * HOUR.0));
    wait_async("the second run", || async {
        f.changes_job_count().await == 2
    })
    .await;
    cancel.cancel();
    let _ = tokio::time::timeout(WAIT, handle).await;
    f.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn run_timed_follows_a_changed_interval_without_a_pass() {
    let f = Tfx::new().await;
    let cancel = CancellationToken::new();
    let runner = Arc::clone(&f.m);
    let token = cancel.clone();
    let handle = tokio::spawn(async move { runner.run_timed(token).await });
    wait_async("the boot run", || async {
        f.changes_job_count().await == 1
    })
    .await;
    f.wait_armed(Duration(24 * HOUR.0)).await;
    f.m.set_changes_schedule(crate::schedule::Schedule::Every(Duration(HOUR.0)));
    f.wait_armed(Duration(HOUR.0)).await;
    assert_eq!(
        f.changes_job_count().await,
        1,
        "a new interval starts no pass"
    );
    cancel.cancel();
    let _ = tokio::time::timeout(WAIT, handle).await;
    f.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn run_timed_stops_with_context() {
    let f = Tfx::new().await;
    let cancel = CancellationToken::new();
    let runner = Arc::clone(&f.m);
    let token = cancel.clone();
    let handle = tokio::spawn(async move { runner.run_timed(token).await });
    f.wait_armed(super::tasks::DEFAULT_TICK).await;
    cancel.cancel();
    tokio::time::timeout(WAIT, handle)
        .await
        .expect("RunTimed did not stop")
        .expect("join");
    f.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn queued_title_art_runs_on_the_requested_title() {
    let f = Tfx::new().await;
    let mut hit = catalog::TitleMetadata {
        kind: catalog::TITLE_MOVIE.into(),
        provider: "tmdb".into(),
        provider_id: "603".into(),
        title: "The Matrix".into(),
        year: 1999,
        ..catalog::TitleMetadata::default()
    };
    f.cat.upsert_title_metadata(&mut hit).await.expect("hit");
    assert!(!hit.detailed);

    f.m.queue_title_art(&hit.id).await.expect("queue");
    wait_async("the art task to fill the title", || async {
        f.cat
            .get_title_metadata(&hit.id)
            .await
            .is_ok_and(|t| t.detailed)
    })
    .await;
    assert_eq!(
        f.prov.fetches(),
        vec!["603".to_string()],
        "one details call"
    );
    f.stop().await;
}
