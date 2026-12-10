//! `internal/catalog/search/tasks_test.go` and `bench_test.go`, ported: the
//! `search.reindex` job against a real scheduler, and the latency checks.

use std::sync::Arc;
use std::time::{Duration as StdDuration, Instant};

use super::tasks::register;
use super::tests::{new_env, titles, Env};
use super::*;
use moss_catalog::{MovieUpdate, KIND_MOVIES};
use moss_platform::db::dbtest;
use moss_platform::tasks::{self, Job, JobState, Scheduler, TaskState};
use moss_platform::timestamp::{Duration, MILLISECOND};

/// Runs a scheduler with the `search.reindex` kind registered.
struct Sched {
    scheduler: Arc<Scheduler>,
    starter: Starter,
    cancel: tokio_util::sync::CancellationToken,
    handle: tokio::task::JoinHandle<()>,
}

impl Sched {
    async fn start(e: &Env) -> Sched {
        let scheduler = Arc::new(Scheduler::new(
            Arc::new(tasks::Store::new(e.db.db().clone())),
            tasks::Options {
                flush_interval: Duration(10 * MILLISECOND.0),
                ..tasks::Options::default()
            },
        ));
        register(&scheduler, &e.index).expect("register");
        let starter = Starter::new(Arc::clone(&scheduler));
        let cancel = tokio_util::sync::CancellationToken::new();
        let running = Arc::clone(&scheduler);
        let token = cancel.clone();
        let handle = tokio::spawn(async move {
            let _ = running.run(token).await;
        });
        Sched {
            scheduler,
            starter,
            cancel,
            handle,
        }
    }

    async fn stop(self) {
        self.scheduler.close().await;
        self.cancel.cancel();
        self.handle.abort();
    }
}

/// Waits for a job to reach `want`, failing after ten seconds.
async fn wait_job(sched: &Scheduler, id: &str, want: JobState) -> Job {
    let deadline = Instant::now() + StdDuration::from_secs(10);
    loop {
        let job = sched.store().get_job(id).await.expect("job");
        if job.state == want {
            return job;
        }
        assert!(
            Instant::now() < deadline,
            "job is {:?}, want {want:?}",
            job.state
        );
        tokio::time::sleep(StdDuration::from_millis(5)).await;
    }
}

#[tokio::test]
async fn reindex_job_rebuilds_the_index_and_reports_the_count() {
    let mut e = new_env().await;
    let films = e.library("Films", KIND_MOVIES).await;
    e.movie(
        &films,
        "Batman",
        1989,
        MovieUpdate {
            overview: "Gotham".to_string(),
            ..MovieUpdate::default()
        },
    )
    .await;
    // A movie written while the store keeps no index is missing from it, as
    // after a restore of the database from before the index existed.
    e.set_indexer(false).await;
    e.movie(&films, "Batwing", 1990, MovieUpdate::default())
        .await;
    e.set_indexer(true).await;
    let before = titles(&e.search(Query::text("bat")).await);
    assert_eq!(
        before.len(),
        1,
        "the fixture index finds {before:?}, want only the indexed movie"
    );

    let sched = Sched::start(&e).await;
    let (job, promoted) = sched.starter.start("user-1").await.expect("start");
    assert!(
        !promoted
            && job.kind == JOB_KIND
            && job.key == JOB_KEY
            && job.priority == tasks::Priority::Requested
            && job.created_by == "user-1",
        "job = {job:?} promoted {promoted}"
    );
    let done = wait_job(&sched.scheduler, &job.id, JobState::Completed).await;

    let got = titles(&e.search(Query::text("bat")).await);
    assert_eq!(
        got.len(),
        2,
        "after the job, search = {got:?}, want both movies"
    );
    let result = done.result.expect("job result");
    let progress: Progress = serde_json::from_str(result.get()).expect("progress");
    assert!(
        progress.total > 0 && progress.done == progress.total,
        "result = {progress:?}, want every entry written"
    );
    sched.stop().await;
}

#[tokio::test]
async fn reindex_start_while_active_returns_the_active_job_promoted() {
    let e = new_env().await;
    let scheduler = Arc::new(Scheduler::new(
        Arc::new(tasks::Store::new(e.db.db().clone())),
        tasks::Options::default(),
    ));
    register(&scheduler, &e.index).expect("register");
    let starter = Starter::new(Arc::clone(&scheduler)); // never run: the job stays queued

    let (first, promoted) = starter.start("").await.expect("first start");
    assert!(!promoted, "first start promoted");
    let (second, promoted) = starter.start("someone").await.expect("second start");
    assert!(
        second.id == first.id && promoted,
        "second start = job {} promoted {promoted}, want the active {} promoted",
        second.id,
        first.id
    );
    scheduler.close().await;
}

#[tokio::test]
async fn reindex_failure_is_retried_and_leaves_the_old_index() {
    let e = new_env().await;
    let films = e.library("Films", KIND_MOVIES).await;
    e.movie(&films, "Batman", 1989, MovieUpdate::default())
        .await;
    let sched = Sched::start(&e).await;
    // The rebuild reads every episode, so a missing table fails it.
    if let Err(error) =
        e.db.execute("ALTER TABLE episodes RENAME TO episodes_gone")
            .await
    {
        sched.stop().await;
        panic!("cannot break the catalog on this driver: {error}");
    }
    let (job, _) = sched.starter.start("").await.expect("start");
    let deadline = Instant::now() + StdDuration::from_secs(10);
    loop {
        let pending = sched
            .scheduler
            .store()
            .job_tasks(&job.id, TaskState::Pending, 0)
            .await
            .expect("tasks");
        if pending.len() == 1 && pending[0].attempts == 1 && !pending[0].last_error.is_empty() {
            break; // failed once, waiting out its backoff
        }
        assert!(
            Instant::now() < deadline,
            "the failed rebuild was not scheduled for a retry: {pending:?}"
        );
        tokio::time::sleep(StdDuration::from_millis(5)).await;
    }
    let got = titles(&e.search(Query::text("bat")).await);
    assert_eq!(
        got.len(),
        1,
        "the failed rebuild changed the index: {got:?}"
    );
    sched.stop().await;
}

// --- the benchmark corpus ----------------------------------------------------

const BENCH_MOVIES: i64 = 10_000;
const BENCH_SERIES: i64 = 2_000;
const BENCH_EPISODES: i64 = 50; // per series: 100k in total

const BENCH_WORDS: &[&str] = &[
    "the", "a", "of", "and", "night", "day", "star", "war", "love", "man", "woman", "king",
    "queen", "dark", "light", "last", "first", "great", "little", "big", "lost", "found", "return",
    "rise", "fall", "city", "river", "mountain", "sea", "island", "house", "home", "road", "blood",
    "fire", "ice", "storm", "shadow", "ghost", "dream", "secret", "story", "time", "life", "death",
    "world", "space", "planet", "moon", "sun", "winter", "summer", "spring", "autumn", "red",
    "blue", "black", "white", "green", "gold", "silver", "iron", "stone", "glass", "heart", "soul",
    "mind", "eye", "hand", "game", "hunt", "run", "escape", "chase", "battle", "legend", "myth",
    "hero", "villain", "spy", "agent", "doctor", "captain", "brother", "sister", "father",
    "mother", "son", "daughter", "friend", "stranger", "family", "school", "murder", "mystery",
    "wild", "garden",
];

/// Go's `rand.New(rand.NewPCG(1, 2))`: a deterministic corpus either way.
struct Pcg {
    state: u64,
    inc: u64,
}

impl Pcg {
    fn new(seed1: u64, seed2: u64) -> Pcg {
        let mut pcg = Pcg {
            state: 0,
            inc: (seed2 << 1) | 1,
        };
        pcg.next();
        pcg.state = pcg.state.wrapping_add(seed1);
        pcg.next();
        pcg
    }

    fn next(&mut self) -> u32 {
        let old = self.state;
        self.state = old.wrapping_mul(6364136223846793005).wrapping_add(self.inc);
        let xorshifted = (((old >> 18) ^ old) >> 27) as u32;
        let rot = (old >> 59) as u32;
        xorshifted.rotate_right(rot)
    }

    fn int_n(&mut self, n: usize) -> usize {
        // Go's Rand.IntN uses the high bits; the corpus only has to be
        // plausible and deterministic.
        ((u64::from(self.next()) * n as u64) >> 32) as usize
    }
}

fn bench_title(r: &mut Pcg, n: usize) -> String {
    let words: Vec<&str> = (0..n)
        .map(|_| BENCH_WORDS[r.int_n(BENCH_WORDS.len())])
        .collect();
    let mut title = words.join(" ");
    let first = title.remove(0).to_uppercase().to_string();
    format!("{first}{title}")
}

/// Fills an empty catalog with the benchmark corpus through plain inserts, then
/// builds the index with [`Index::rebuild`].
async fn seed_corpus(db: &dbtest::TestDb) -> Arc<Index> {
    let mut r = Pcg::new(1, 2);
    let mut tx = db.db().begin().await.expect("begin");
    let mut id = 0i64;
    let mut next = || {
        id += 1;
        format!("00000000-0000-4000-8000-{id:012}")
    };

    let movies = next();
    let shows = next();
    tx.execute(
        tx.query(
            "INSERT INTO libraries (id, name, kind, root_path, created_at) VALUES (?, 'Films', 'movies', '/m', 1)",
        )
        .bind(movies.clone()),
    )
    .await
    .expect("films library");
    tx.execute(
        tx.query(
            "INSERT INTO libraries (id, name, kind, root_path, created_at) VALUES (?, 'Shows', 'shows', '/s', 1)",
        )
        .bind(shows.clone()),
    )
    .await
    .expect("shows library");

    for i in 0..BENCH_MOVIES {
        let m = next();
        let words = 1 + r.int_n(4);
        let title = bench_title(&mut r, words);
        let overview = bench_title(&mut r, 25);
        tx.execute(
            tx.query(
                "INSERT INTO movies (id, library_id, title, sort_title, year, match_status, overview, added_at, updated_at)
			VALUES (?, ?, ?, ?, ?, 'matched', ?, 1, 1)",
            )
            .bind(m.clone())
            .bind(movies.clone())
            .bind(title.clone())
            .bind(title.to_lowercase())
            .bind(1950 + (r.int_n(75) as i64))
            .bind(overview),
        )
        .await
        .expect("movie");
        let file = next();
        tx.execute(
            tx.query(
                "INSERT INTO video_files (id, owner_kind, owner_id, library_id, rel_path, size, mtime_ms, version, added_at)
			VALUES (?, 'movie', ?, ?, ?, 1, 1, 'v1', 1)",
            )
            .bind(file)
            .bind(m)
            .bind(movies.clone())
            .bind(format!("m{i}.mkv")),
        )
        .await
        .expect("movie file");
    }
    for i in 0..BENCH_SERIES {
        let s = next();
        let season = next();
        let words = 1 + r.int_n(3);
        let title = bench_title(&mut r, words);
        let overview = bench_title(&mut r, 25);
        tx.execute(
            tx.query(
                "INSERT INTO series (id, library_id, title, sort_title, year, match_status, overview, added_at, updated_at)
			VALUES (?, ?, ?, ?, ?, 'matched', ?, 1, 1)",
            )
            .bind(s.clone())
            .bind(shows.clone())
            .bind(title.clone())
            .bind(title.to_lowercase())
            .bind(1960 + (r.int_n(65) as i64))
            .bind(overview),
        )
        .await
        .expect("series");
        tx.execute(
            tx.query("INSERT INTO seasons (id, series_id, number, added_at, updated_at) VALUES (?, ?, 1, 1, 1)")
                .bind(season.clone())
                .bind(s.clone()),
        )
        .await
        .expect("season");
        for n in 1..=BENCH_EPISODES {
            let e = next();
            let words = 1 + r.int_n(4);
            let title = bench_title(&mut r, words);
            let overview = bench_title(&mut r, 20);
            tx.execute(
                tx.query(
                    "INSERT INTO episodes (id, season_id, series_id, number, title, overview, match_status, added_at, updated_at)
				VALUES (?, ?, ?, ?, ?, ?, 'matched', 1, 1)",
                )
                .bind(e.clone())
                .bind(season.clone())
                .bind(s.clone())
                .bind(n)
                .bind(title)
                .bind(overview),
            )
            .await
            .expect("episode");
            let file = next();
            tx.execute(
                tx.query(
                    "INSERT INTO video_files (id, owner_kind, owner_id, library_id, rel_path, size, mtime_ms, version, added_at)
				VALUES (?, 'episode', ?, ?, ?, 1, 1, 'v1', 1)",
                )
                .bind(file)
                .bind(e)
                .bind(shows.clone())
                .bind(format!("s{i}/e{n}.mkv")),
            )
            .await
            .expect("episode file");
        }
    }
    tx.commit().await.expect("commit");

    let index = Arc::new(Index::new(db.db().clone()));
    let start = Instant::now();
    index.ensure_schema().await.expect("schema");
    eprintln!("index built in {:?}", start.elapsed());
    index
}

/// 2-3 character type-ahead prefixes, common and rare.
const BENCH_QUERIES: &[&str] = &[
    "th", "the", "da", "dar", "st", "sta", "lo", "los", "wi", "win", "bl", "blo", "mo", "moo",
    "gh", "gho", "ki", "kin", "se", "sec", "ri", "riv", "my", "mys", "a", "ma",
];

/// The latency target (decision Q22) is p95 under 50 ms for a 2-3 character
/// query at 10k titles plus 100k episodes. Set `KOWNIP_SEARCH_LATENCY=1` to run
/// it, since seeding takes a while; [`benchmark_search`] reports the per-query
/// time on the same corpus.
#[tokio::test]
async fn search_latency() {
    if std::env::var("KOWNIP_SEARCH_LATENCY")
        .unwrap_or_default()
        .is_empty()
    {
        eprintln!("set KOWNIP_SEARCH_LATENCY=1 to seed 110k titles and check p95 latency");
        return;
    }
    let db = dbtest::open_test_db().await;
    let start = Instant::now();
    let index = seed_corpus(&db).await;
    eprintln!(
        "seeded and indexed {} titles and {} episodes in {:?}",
        BENCH_MOVIES + BENCH_SERIES,
        BENCH_SERIES * BENCH_EPISODES,
        start.elapsed()
    );

    let mut took: Vec<StdDuration> = Vec::new();
    for _ in 0..5 {
        for query in BENCH_QUERIES {
            if query.chars().count() < 2 {
                continue;
            }
            let t0 = Instant::now();
            let page = index
                .search(&Query {
                    text: (*query).to_string(),
                    limit: 20,
                    scope: Scope {
                        all: true,
                        libraries: Vec::new(),
                    },
                    ..Query::default()
                })
                .await
                .expect("search");
            took.push(t0.elapsed());
            assert!(!page.hits.is_empty(), "query {query:?} found nothing");
        }
    }
    took.sort();
    let p50 = took[took.len() / 2];
    let p95 = took[took.len() * 95 / 100];
    let worst = took[took.len() - 1];
    eprintln!(
        "{} queries: p50 {p50:?}, p95 {p95:?}, max {worst:?}",
        took.len()
    );
    assert!(
        p95 < StdDuration::from_millis(50),
        "p95 = {p95:?}, want under 50ms"
    );
}

/// Go's `BenchmarkSearch`: the per-query time over the same corpus. Ignored by
/// default; run with `cargo test --release -- --ignored benchmark_search`.
#[tokio::test]
#[ignore]
async fn benchmark_search() {
    let db = dbtest::open_test_db().await;
    let index = seed_corpus(&db).await;
    let rounds: usize = std::env::var("KOWNIP_BENCH_ROUNDS")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(100);
    let mut took: Vec<StdDuration> = Vec::new();
    let start = Instant::now();
    for i in 0..rounds {
        let query = BENCH_QUERIES[i % BENCH_QUERIES.len()];
        let t0 = Instant::now();
        index
            .search(&Query {
                text: query.to_string(),
                limit: 20,
                scope: Scope {
                    all: true,
                    libraries: Vec::new(),
                },
                ..Query::default()
            })
            .await
            .expect("search");
        took.push(t0.elapsed());
    }
    let total = start.elapsed();
    took.sort();
    eprintln!(
        "{rounds} queries: total {total:?}, per query {:?}, p50 {:?}, p95 {:?}, max {:?}",
        total / rounds as u32,
        took[took.len() / 2],
        took[took.len() * 95 / 100],
        took[took.len() - 1]
    );
}

/// The search index's rebuild route (admin's jobs API, with this crate's
/// starter) answers 202 with the job's `Location`. Moved from admin's
/// jobsapi tests, which sit below search.
#[tokio::test]
async fn reindex_returns_location_of_the_job() {
    use http_body_util::BodyExt as _;
    use tower::ServiceExt as _;

    let e = new_env().await;
    let scheduler = Arc::new(Scheduler::new(
        Arc::new(tasks::Store::new(e.db.db().clone())),
        tasks::Options {
            procs: 4,
            ..tasks::Options::default()
        },
    ));
    register(&scheduler, &e.index).expect("register");
    let mut mux = moss_platform::api::Mux::new();
    moss_admin::jobsapi::Handler::new(Arc::clone(&scheduler))
        .with_reindex(Arc::new(Starter::new(Arc::clone(&scheduler))))
        .routes(&mut mux);
    let router = moss_catalog::testing::with_users(mux.router());

    let request = axum::extract::Request::builder()
        .method(::http::Method::POST)
        .uri("/api/v1/admin/search/reindex")
        .header("X-User", "root")
        .header("X-Admin", "1")
        .body(axum::body::Body::empty())
        .expect("request");
    let response = router.oneshot(request).await.expect("response");
    let status = response.status().as_u16();
    let location = response
        .headers()
        .get(::http::header::LOCATION)
        .and_then(|value| value.to_str().ok())
        .unwrap_or_default()
        .to_string();
    let body = response
        .into_body()
        .collect()
        .await
        .expect("body")
        .to_bytes();
    let out: serde_json::Value = serde_json::from_slice(&body).unwrap_or_default();
    assert_eq!(status, 202, "= {status} {out}");
    assert_eq!(
        location,
        format!("/api/v1/jobs/{}", out["id"].as_str().expect("id")),
    );
}
