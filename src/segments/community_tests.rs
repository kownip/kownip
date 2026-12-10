//! Community sources against a stub server: parsing, refetch ages, the
//! token bucket, 429, the IntroDB sync and the lookup job.

use std::collections::HashMap;
use std::io::Write as _;
use std::sync::Arc;
use std::time::Duration as StdDuration;

use http::StatusCode;
use sha2::Digest as _;

use super::community::{
    self, due, parse_aniskip, parse_theintrodb, plan, Bucket, Client, Endpoints, Lookup,
    LookupError, Sources, Target, FOUND_MAX_AGE_MS, NONE_MAX_AGE_MS,
};
use super::scope::{LibraryMode, LibraryScope, Scope};
use super::store;
use super::tasks_tests::{seed_season, wait_job};
use super::{Kind, Source};
use crate::mock::http::{ok, FakeHttp};
use moss_platform::db::dbtest::open_test_db;
use moss_platform::tasks::{self as sched, JobState, Scheduler};
use moss_platform::timestamp::{Duration, MILLISECOND};

const DUR: i64 = 1_320_000;

fn target(id: &str) -> Target {
    Target {
        file_id: id.to_string(),
        content_key: format!("1000:{DUR}"),
        duration_ms: DUR,
        library_id: "lib".to_string(),
        owner_id: "ser".to_string(),
        added_at: 0,
        tmdb: Some("1399".to_string()),
        mal: None,
        season: Some(1),
        episode: Some(1),
    }
}

fn stub_ends(base: &str) -> Endpoints {
    Endpoints {
        introdb_data: format!("{base}/introdb"),
        theintrodb: base.to_string(),
        aniskip: base.to_string(),
    }
}

#[test]
fn theintrodb_answers_become_candidates_with_the_group_duration() {
    let body = br#"{"tvdb_id":121361,"type":"tv","season":1,"episode":1,
        "group_duration_ms":1320000,
        "intro":[{"start_ms":30000,"end_ms":90000}],
        "credits":[{"start_ms":1200000,"end_ms":1230000},{"start_ms":1250000,"end_ms":null}],
        "recap":[]}"#;
    let got = parse_theintrodb(body).expect("parse");
    assert_eq!(got.len(), 3);
    assert_eq!(
        (got[0].kind, got[0].start_ms, got[0].end_ms),
        (Kind::Intro, 30_000, Some(90_000))
    );
    assert!(got.iter().all(|c| c.source == Source::Theintrodb));
    assert!(got.iter().all(|c| c.ref_duration_ms == Some(1_320_000)));
    let finals: Vec<_> = got.iter().filter(|c| c.is_final).collect();
    assert_eq!(finals.len(), 1);
    assert_eq!((finals[0].start_ms, finals[0].end_ms), (1_250_000, None));
    assert!(parse_theintrodb(b"not json").is_err());
}

#[test]
fn aniskip_answers_become_candidates_with_the_episode_length() {
    let body = br#"{"found":true,"results":[
        {"interval":{"startTime":28.783,"endTime":118.783},"skipType":"op","episodeLength":1500.04},
        {"interval":{"startTime":1387.996,"endTime":1500},"skipType":"ed","episodeLength":1500.04},
        {"interval":{"startTime":1,"endTime":2},"skipType":"mixed-op"}]}"#;
    let got = parse_aniskip(body).expect("parse");
    assert_eq!(got.len(), 2);
    assert_eq!(
        (
            got[0].kind,
            got[0].start_ms,
            got[0].end_ms,
            got[0].ref_duration_ms
        ),
        (Kind::Intro, 28_783, Some(118_783), Some(1_500_040))
    );
    assert_eq!((got[1].kind, got[1].is_final), (Kind::Credits, true));
    assert!(parse_aniskip(br#"{"found":false,"results":[]}"#)
        .unwrap()
        .is_empty());
}

#[test]
fn refetch_ages_and_scope_decide_what_is_asked() {
    let t = target("f1");
    let now = 100 * FOUND_MAX_AGE_MS;
    let at = |age: i64, found: bool| Lookup {
        content_key: t.content_key.clone(),
        fetched_at: now - age,
        found,
    };
    let s = Source::Theintrodb;
    assert!(due(s, &t, None, now), "never asked");
    assert!(!due(s, &t, Some(&at(FOUND_MAX_AGE_MS - 1, true)), now));
    assert!(due(s, &t, Some(&at(FOUND_MAX_AGE_MS, true)), now));
    assert!(!due(s, &t, Some(&at(NONE_MAX_AGE_MS - 1, false)), now));
    assert!(due(s, &t, Some(&at(NONE_MAX_AGE_MS, false)), now));
    let mut changed = at(0, true);
    changed.content_key = "other".to_string();
    assert!(due(s, &t, Some(&changed), now), "the file changed");
    let no_tmdb = Target {
        tmdb: None,
        ..target("f2")
    };
    assert!(!due(s, &no_tmdb, None, now));
    assert!(!due(Source::Aniskip, &t, None, now), "no MAL id");

    let on = Sources {
        theintrodb: true,
        ..Sources::default()
    };
    let targets = vec![target("f1"), no_tmdb];
    let none = HashMap::new();
    assert_eq!(
        plan(&on, &targets, &none, &Scope::default(), now),
        vec![("f1".to_string(), Source::Theintrodb)]
    );
    assert!(plan(&Sources::default(), &targets, &none, &Scope::default(), now).is_empty());
    let mut off = Scope::default();
    off.libraries.insert(
        "lib".to_string(),
        LibraryScope {
            mode: LibraryMode::Off,
            ..LibraryScope::default()
        },
    );
    assert!(plan(&on, &targets, &none, &off, now).is_empty());
    off.series.insert("ser".to_string(), true);
    assert_eq!(
        plan(&on, &targets, &none, &off, now).len(),
        1,
        "series include"
    );
}

#[tokio::test(start_paused = true)]
async fn the_bucket_spreads_requests_and_holds_after_a_429() {
    let b = Bucket::new(3, StdDuration::from_secs(3));
    let start = tokio::time::Instant::now();
    for _ in 0..3 {
        b.take().await;
    }
    assert!(
        start.elapsed() < StdDuration::from_millis(5),
        "a full bucket"
    );
    b.take().await;
    let one = start.elapsed();
    assert!(
        one >= StdDuration::from_millis(990) && one <= StdDuration::from_millis(1100),
        "{one:?}"
    );
    b.hold(StdDuration::from_secs(10)).await;
    b.take().await;
    assert!(start.elapsed() >= one + StdDuration::from_secs(10));
}

#[tokio::test]
async fn lookups_send_the_ids_and_duration_and_honour_429() {
    let stub = FakeHttp::start(|seen| match seen.path.as_str() {
        "/v4/media" if seen.q("tmdb_id") == "1399" => {
            ok(r#"{"intro":[{"start_ms":30000,"end_ms":90000}],"group_duration_ms":1320000}"#)
        }
        "/v4/media" if seen.q("tmdb_id") == "429" => (
            StatusCode::TOO_MANY_REQUESTS,
            vec![("retry-after", "2".to_string())],
            String::new(),
        ),
        _ => (StatusCode::NOT_FOUND, vec![], String::new()),
    })
    .await;
    let client = Client::new(stub_ends(&stub.url()));
    let got = client.theintrodb(&target("f1")).await.expect("lookup");
    assert_eq!(got.len(), 1);
    let seen = stub.seen();
    assert_eq!(seen[0].q("season"), "1");
    assert_eq!(seen[0].q("episode"), "1");
    assert_eq!(seen[0].q("duration_ms"), DUR.to_string());
    assert_eq!(seen[0].q("details"), "true");

    let movie = Target {
        tmdb: Some("603".to_string()),
        season: None,
        episode: None,
        ..target("m1")
    };
    assert!(client.theintrodb(&movie).await.expect("404").is_empty());
    assert_eq!(stub.seen()[1].q("season"), "", "a movie has no season");

    let limited = Target {
        tmdb: Some("429".to_string()),
        ..target("f3")
    };
    assert_eq!(
        client.theintrodb(&limited).await,
        Err(LookupError::RateLimited(StdDuration::from_secs(2)))
    );
}

fn scheduler(db: &moss_platform::db::Db) -> Arc<Scheduler> {
    Arc::new(Scheduler::new(
        Arc::new(sched::Store::new(db.clone())),
        sched::Options {
            flush_interval: Duration(10 * MILLISECOND.0),
            procs: 4,
            ..sched::Options::default()
        },
    ))
}

/// With every source off, a pass asks for nothing and sends nothing.
#[tokio::test]
async fn off_means_no_tasks_and_no_requests() {
    let db = open_test_db().await;
    seed_season(&db, 2).await;
    let stub = FakeHttp::start(|_| ok("{}")).await;
    let s = scheduler(db.db());
    let c = community::register(
        &s,
        db.db().clone(),
        Sources::default(),
        stub_ends(&stub.url()),
    )
    .expect("register");
    assert_eq!(c.pass(0).await.expect("pass").0, 0);
    assert!(stub.seen().is_empty());
}

/// The lookup job asks TheIntroDB once per episode, stores and resolves the
/// answers, and a second pass asks again only when the answers age.
#[tokio::test]
async fn the_lookup_job_stores_answers_and_waits_for_them_to_age() {
    let db = open_test_db().await;
    seed_season(&db, 2).await;
    db.execute(
        "INSERT INTO external_ids (owner_kind, owner_id, provider, external_id) \
         VALUES ('series', 'ser', 'tmdb', '1399')",
    )
    .await
    .unwrap();
    let stub = FakeHttp::start(|seen| match seen.q("episode") {
        "1" => ok(r#"{"intro":[{"start_ms":30000,"end_ms":90000}],"credits":[]}"#),
        _ => ok(r#"{"intro":[],"credits":[]}"#),
    })
    .await;
    let s = scheduler(db.db());
    let sources = Sources {
        theintrodb: true,
        ..Sources::default()
    };
    let c = community::register(&s, db.db().clone(), sources, stub_ends(&stub.url()))
        .expect("register");
    let cancel = tokio_util::sync::CancellationToken::new();
    let running = Arc::clone(&s);
    let token = cancel.clone();
    let handle = tokio::spawn(async move {
        let _ = running.run(token).await;
    });

    let now = moss_platform::timestamp::Timestamp::now().0;
    let (n, job) = c.pass(now).await.expect("pass");
    assert_eq!(n, 2, "two episodes, no special");
    let job = job.expect("job");
    let job = wait_job(&s, &job.id).await;
    assert_eq!(job.state, JobState::Completed, "{job:?}");
    assert_eq!(stub.seen().len(), 2);

    let segs = store::resolve_file(&db, "f1").await.unwrap();
    let intro = segs.iter().find(|x| x.kind == Kind::Intro).expect("intro");
    assert_eq!((intro.source, intro.start_ms), (Source::Theintrodb, 30_000));
    let done = community::lookups(&db).await.unwrap();
    assert!(done[&("f1".to_string(), Source::Theintrodb)].found);
    assert!(!done[&("f2".to_string(), Source::Theintrodb)].found);

    assert_eq!(
        c.pass_tasks(now + 1000).await.unwrap().len(),
        0,
        "answers are fresh"
    );
    assert_eq!(
        c.pass_tasks(now + NONE_MAX_AGE_MS + 60_000)
            .await
            .unwrap()
            .len(),
        1,
        "only the empty answer aged"
    );
    cancel.cancel();
    let _ = handle.await;
}

/// The IntroDB sync imports the export once per manifest and day.
#[tokio::test]
async fn the_introdb_sync_imports_a_checked_export_once() {
    let db = open_test_db().await;
    seed_season(&db, 2).await;
    db.execute(
        "INSERT INTO external_ids (owner_kind, owner_id, provider, external_id) \
         VALUES ('series', 'ser', 'imdb', 'tt0000001')",
    )
    .await
    .unwrap();
    let csv = "imdb_id,is_movie,season,episode,segment,start_ms,end_ms,confidence,submission_count,updated_at\n\
               tt0000001,f,1,2,intro,40000,95000,0.9,3,2026-11-01\n";
    let mut gz = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
    gz.write_all(csv.as_bytes()).unwrap();
    let gz = gz.finish().unwrap();
    let sha: String = sha2::Sha256::digest(&gz)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    let manifest =
        serde_json::json!({ "files": [{ "name": "segments.csv.gz", "sha256": sha }] }).to_string();
    let stub = FakeHttp::start(|_| ok("{}")).await;
    let s = scheduler(db.db());
    let sources = Sources {
        introdb: true,
        ..Sources::default()
    };
    let c = community::register(&s, db.db().clone(), sources, stub_ends(&stub.url()))
        .expect("register");
    let tasks = c.pass_tasks(0).await.unwrap();
    assert_eq!(tasks.len(), 1);
    assert_eq!(tasks[0].kind, community::KIND_SYNC);

    let mut bad = manifest.replace(&sha, &"0".repeat(64));
    assert!(
        community::import_introdb_export(&db, &bad, &gz, 0)
            .await
            .is_err(),
        "sha256"
    );
    bad.clear();
    let (rows, files) = community::import_introdb_export(&db, &manifest, &gz, 1000)
        .await
        .expect("import");
    assert_eq!((rows, files), (1, 1));
    let segs = store::resolve_file(&db, "f2").await.unwrap();
    let intro = segs.iter().find(|x| x.kind == Kind::Intro).expect("intro");
    assert_eq!((intro.source, intro.start_ms), (Source::Introdb, 40_000));
    assert!(c.pass_tasks(2000).await.unwrap().is_empty(), "synced today");
    assert_eq!(
        c.pass_tasks(1000 + community::SYNC_EVERY_MS)
            .await
            .unwrap()
            .len(),
        1
    );
    assert!(stub.seen().is_empty(), "the import itself sends nothing");

    assert_eq!(sources.attributions().len(), 1, "ODbL line while on");
    assert!(Sources::default().attributions().is_empty());
}

/// The passes have a Schedules row and "Run now" (question 29 (c)): a run
/// starts the due tasks at `requested` for the admin, and one with nothing
/// due starts no job.
#[tokio::test]
async fn the_passes_have_a_schedules_row_and_run_now() {
    let db = open_test_db().await;
    seed_season(&db, 2).await;
    db.execute(
        "INSERT INTO external_ids (owner_kind, owner_id, provider, external_id) \
         VALUES ('series', 'ser', 'tmdb', '1399')",
    )
    .await
    .unwrap();
    let stub = FakeHttp::start(|_| ok(r#"{"intro":[],"credits":[]}"#)).await;
    let s = scheduler(db.db());
    let sources = Sources {
        theintrodb: true,
        ..Sources::default()
    };
    let c = community::register(&s, db.db().clone(), sources, stub_ends(&stub.url()))
        .expect("register");
    let schedules = Arc::new(moss_platform::schedules::Registry::new());
    let background = moss_platform::background::Background::new();
    // The scheduler does not run: the timer's first pass and "Run now" join
    // one job, so what "Run now" did stays in view.
    c.start_timer(Arc::clone(&schedules), &background);

    let row = schedules
        .snapshot()
        .into_iter()
        .find(|s| s.id == community::SCHEDULE_ID)
        .expect("a Schedules row");
    assert_eq!(row.scope, "server");
    assert_eq!(row.cadence_s, Some(3600));
    assert!(row.runs_as_task);

    let started = schedules
        .run_now(community::SCHEDULE_ID, "admin")
        .await
        .expect("run now");
    assert_eq!(started.len(), 1);
    let job = s.store().get_job(&started[0].0.id).await.expect("job");
    assert_eq!(job.kind, community::JOB_KIND);
    assert_eq!(job.priority, sched::Priority::Requested);
    assert!(job.state.active());
    assert!(background.close(StdDuration::from_secs(1)).await.is_empty());

    // Once both episodes were asked about, nothing is due: no job.
    let cancel = tokio_util::sync::CancellationToken::new();
    let (running, token) = (Arc::clone(&s), cancel.clone());
    let handle = tokio::spawn(async move {
        let _ = running.run(token).await;
    });
    let job = wait_job(&s, &job.id).await;
    assert_eq!(job.state, JobState::Completed, "{job:?}");
    let started = schedules
        .run_now(community::SCHEDULE_ID, "admin")
        .await
        .expect("run now");
    assert!(started.is_empty(), "{started:?}");
    cancel.cancel();
    handle.await.unwrap();
}
