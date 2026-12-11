//! The metadata task tests: ports of `tasks_test.go`. The kinds run on a real
//! scheduler over a real catalog store, with a scripted provider, a scripted
//! changes feed and the serialized fake clock.

use std::sync::{Arc, Mutex};
use std::time::{Duration as StdDuration, Instant};

use async_trait::async_trait;
use tokio_util::sync::CancellationToken;

use super::store::Store as MetadataStore;
use super::*;
use crate::testing::{Failure, ScriptedProvider};
use moss_catalog::{Library, Movie, Series};
use moss_jobs::tasks::clock::FakeClock;
use moss_jobs::tasks::{
    self, Clock, Job, JobSpec, JobState, NewTask, Priority, Scheduler, TaskState,
};
use moss_platform::db::dbtest;
use moss_platform::timestamp::{Duration, Timestamp, HOUR, MILLISECOND};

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
    _db: dbtest::TestDb,
    fc: Arc<FakeClock>,
    cat: Arc<moss_catalog::Store>,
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
        let cat = Arc::new(moss_catalog::Store::new(db.db().clone()));
        let mut lib = Library {
            name: "Films".to_string(),
            kind: moss_catalog::KIND_MOVIES.to_string(),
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
            _db: db,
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

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn per_title_refresh_is_standalone_at_requested() {
    let f = Tfx::new().await;
    let movie = f.movie("the matrix", moss_catalog::MATCH_UNMATCHED).await;
    f.prov.set_fail(Some(Failure::Unavailable)); // hold it pending to inspect it
    f.m.refresh_title(&TitleRef {
        kind: moss_catalog::OWNER_MOVIE.to_string(),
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
        kind: moss_catalog::OWNER_MOVIE.to_string(),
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
        f.get_movie(&movie.id).await.match_status == moss_catalog::MATCH_MATCHED
    })
    .await;
    f.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn task_fails_after_attempts_are_used() {
    let f = Tfx::new().await;
    let movie = f.movie("the matrix", moss_catalog::MATCH_UNMATCHED).await;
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
async fn timed_refresh_refreshes_changed_series() {
    let f = Tfx::new().await;
    let series = f
        .series(
            &f.lib.id.clone(),
            "game of thrones",
            moss_catalog::MATCH_UNMATCHED,
        )
        .await;
    f.cat
        .set_external_id(moss_catalog::OWNER_SERIES, &series.id, "tmdb", "1399")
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
