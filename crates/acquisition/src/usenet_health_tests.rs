//! Usenet health checks against the fake NNTP server: schedule, seeding,
//! the two-miss rule and each action, inconclusive checks, the blocklist,
//! playback misses, the request bound and the open-stream yield. The admin
//! health-check route and files listing over the same fixture are tested in
//! moss: admin/titles/health_tests.rs.

use std::sync::Arc;
use std::time::Duration as StdDuration;

use infinidysk_testkit::LoopbackServer;
use serde_json::json;
use tokio::io::AsyncReadExt as _;

use super::blocklist::Blocklist;
use super::usenet_health::*;
use crate::testing::usenet_health::*;
use moss_download::engine_usenet;
use moss_download::usenet_testkit::{counting_proxy, release, ARTICLE};
use moss_download::OnUnhealthy;
use moss_platform::timestamp::Timestamp;
use moss_release::{
    decide, Context, FormatSet, Profile, Propers, Protocol, RejectionCode, Release as Candidate,
    TermSet,
};

// ---- schedule ----

#[test]
fn the_schedule_doubles_the_age() {
    let now = POSTED + 10 * DAY;
    // posted + 2 × (now − posted) = now + 10 days.
    assert_eq!(next_check_at(POSTED, now, 0.0), now + 10 * DAY);
    assert_eq!(
        next_check_at(POSTED, POSTED + 40 * DAY, 0.0),
        POSTED + 80 * DAY
    );
}

#[test]
fn the_schedule_clamps_to_one_and_ninety_days() {
    // A post from an hour ago waits a day, not an hour.
    let now = POSTED + 60 * MIN;
    assert_eq!(next_check_at(POSTED, now, 0.0), now + DAY);
    // A post from the future too.
    assert_eq!(next_check_at(now + DAY, now, 0.0), now + DAY);
    // A post from 3 years ago waits 90 days.
    let now = POSTED + 3 * 365 * DAY;
    assert_eq!(next_check_at(POSTED, now, 0.0), now + 90 * DAY);
}

#[test]
fn the_schedule_jitter_stays_within_ten_percent() {
    let now = POSTED + 10 * DAY;
    assert_eq!(next_check_at(POSTED, now, 1.0), now + 11 * DAY);
    assert_eq!(next_check_at(POSTED, now, -1.0), now + 9 * DAY);
    // Out-of-range jitter is clamped.
    assert_eq!(next_check_at(POSTED, now, 7.0), now + 11 * DAY);
    // Clamp first, then jitter: 90 days ± 9.
    let old = POSTED + 3 * 365 * DAY;
    assert_eq!(next_check_at(POSTED, old, 1.0), old + 99 * DAY);
    assert_eq!(next_check_at(POSTED, old, -1.0), old + 81 * DAY);
    for _ in 0..500 {
        let at = schedule(POSTED, now);
        assert!(at >= now + 9 * DAY && at <= now + 11 * DAY, "{at}");
    }
}

// ---- seeding ----

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn seeding_counts_a_full_import_check_as_the_first_health_check() {
    let e = env(Setup {
        verify: Some("full"),
        ..Setup::new("sf")
    })
    .await;
    assert_eq!(e.health.seed(now()).await.unwrap(), 1);
    let row = e.row().await.unwrap();
    let imported: i64 =
        e.db.db()
            .query("SELECT created_at FROM usenet_downloads WHERE download_id = ?")
            .bind(JOB_ID)
            .fetch_one(e.db.db())
            .await
            .unwrap()
            .get("created_at")
            .unwrap();
    assert_eq!(row.state, state::HEALTHY);
    assert_eq!(row.last_check_at, Some(imported));
    assert_eq!(row.posted_at, Some(POSTED));
    // The post is years old: 90 days ± 10 %.
    assert!(row.next_check_at >= imported + 81 * DAY, "{row:?}");
    assert!(row.next_check_at <= imported + 99 * DAY, "{row:?}");
    // Seeding again adds nothing.
    assert_eq!(e.health.seed(now()).await.unwrap(), 0);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn seeding_makes_a_file_without_a_full_check_due_now() {
    let e = env(Setup {
        verify: Some("sample"),
        ..Setup::new("ss")
    })
    .await;
    let at = now();
    e.health.seed(at).await.unwrap();
    let row = e.row().await.unwrap();
    assert_eq!(row.state, state::UNKNOWN);
    assert_eq!(row.last_check_at, None);
    assert_eq!(row.next_check_at, at);
    assert_eq!(
        due(e.db.db(), at, 10).await.unwrap(),
        std::slice::from_ref(&e.file_id)
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn seeding_drops_the_row_of_a_file_that_left_the_catalog() {
    let e = env(Setup::new("sd")).await;
    e.health.seed(now()).await.unwrap();
    assert!(e.row().await.is_some());
    e.catalog
        .mark_file_removed(&e.file_id, Timestamp::now())
        .await
        .unwrap();
    e.health.seed(now()).await.unwrap();
    assert!(e.row().await.is_none());
}

// ---- checks ----

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_check_with_every_article_present_is_healthy() {
    let e = env(Setup::new("ch")).await;
    e.health.seed(now()).await.unwrap();
    e.set("misses = 1, state = 'suspect'").await;
    let at = now();
    let h = e.health.check(&e.file_id).await.unwrap().unwrap();
    assert_eq!(h.state, state::HEALTHY);
    let row = e.row().await.unwrap();
    assert_eq!(row.misses, 0);
    assert_eq!(row.missing_count, 0);
    assert!(row.next_check_at >= at + 81 * DAY, "{row:?}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn one_miss_makes_the_file_suspect_without_an_action() {
    let e = env(Setup {
        missing: &[5, 77],
        ..Setup::new("c1")
    })
    .await;
    e.health.seed(now()).await.unwrap();
    let at = now();
    let h = e.health.check(&e.file_id).await.unwrap().unwrap();
    assert_eq!(h.state, state::SUSPECT);
    assert_eq!(h.missing_count, 2);
    let row = e.row().await.unwrap();
    assert_eq!(row.misses, 1);
    let soon = row.next_check_at - at;
    assert!((15 * MIN..15 * MIN + 60_000).contains(&soon), "{row:?}");
    assert!(!e.removed().await);
    assert!(e.marker.exists());
    assert!(e.blocked().await.is_empty());
    assert!(e.events().await.is_empty());
    assert!(e.searches.0.lock().unwrap().is_empty());
}

/// Checks the file twice with segment 5 gone.
async fn two_misses(prefix: &str, action: OnUnhealthy) -> Env {
    let e = env(Setup {
        missing: &[5],
        action,
        ..Setup::new(prefix)
    })
    .await;
    e.health.seed(now()).await.unwrap();
    let first = e.health.check(&e.file_id).await.unwrap().unwrap();
    assert_eq!(first.state, state::SUSPECT);
    e.health.check(&e.file_id).await.unwrap();
    e
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_second_miss_with_research_blocklists_removes_and_searches() {
    let e = two_misses("cr", OnUnhealthy::Research).await;
    let blocked = e.blocked().await;
    assert_eq!(blocked.len(), 1);
    assert_eq!(blocked[0].release_title, TITLE);
    assert_eq!(blocked[0].reason, REASON);
    assert_eq!(blocked[0].grab_id.as_deref(), Some("g1"));
    assert_eq!(blocked[0].indexer_id.as_deref(), Some("i1"));
    assert!(e.removed().await);
    assert!(!e.marker.exists());
    assert!(e.row().await.is_none());
    let events = e.events().await;
    assert_eq!(events.len(), 1, "{events:?}");
    assert_eq!(events[0]["reason"], REASON);
    assert_eq!(events[0]["action"], "research");
    assert_eq!(events[0]["removed"], true);
    assert_eq!(events[0]["missing"], 1);
    assert_eq!(
        *e.searches.0.lock().unwrap(),
        [Owner::Movie(e.movie.id.clone())]
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn research_does_not_search_an_unmonitored_film() {
    let e = env(Setup {
        missing: &[5],
        ..Setup::new("cu")
    })
    .await;
    e.db.db()
        .query("UPDATE movies SET monitored = FALSE WHERE id = ?")
        .bind(e.movie.id.as_str())
        .execute(e.db.db())
        .await
        .unwrap();
    e.health.seed(now()).await.unwrap();
    e.health.check(&e.file_id).await.unwrap();
    e.health.check(&e.file_id).await.unwrap();
    assert!(e.removed().await);
    assert_eq!(e.blocked().await.len(), 1);
    assert_eq!(e.events().await.len(), 1);
    assert!(e.searches.0.lock().unwrap().is_empty());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_second_miss_with_remove_blocklists_and_removes_without_a_search() {
    let e = two_misses("cm", OnUnhealthy::Remove).await;
    assert_eq!(e.blocked().await.len(), 1);
    assert!(e.removed().await);
    assert!(!e.marker.exists());
    let events = e.events().await;
    assert_eq!(events.len(), 1, "{events:?}");
    assert_eq!(events[0]["action"], "remove");
    assert!(e.searches.0.lock().unwrap().is_empty());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_second_miss_with_nothing_only_writes_the_history_event() {
    let e = two_misses("cn", OnUnhealthy::Nothing).await;
    assert!(e.blocked().await.is_empty());
    assert!(!e.removed().await);
    assert!(e.marker.exists());
    let row = e.row().await.unwrap();
    assert_eq!(row.state, state::UNHEALTHY);
    assert_eq!(row.misses, 2);
    assert!(row.next_check_at > now() + DAY / 2, "{row:?}");
    let events = e.events().await;
    assert_eq!(events.len(), 1, "{events:?}");
    assert_eq!(events[0]["action"], "nothing");
    assert_eq!(events[0]["removed"], false);
    // A later miss of a file already unhealthy writes no second event.
    e.health.check(&e.file_id).await.unwrap();
    assert_eq!(e.events().await.len(), 1);
    assert!(e.searches.0.lock().unwrap().is_empty());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_blocklist_stops_a_new_grab_of_the_same_release() {
    let e = two_misses("cb", OnUnhealthy::Research).await;
    let blocklist: Vec<_> = Blocklist::new(e.db.db().clone()).blocked().await.unwrap();
    let profile: Profile = serde_json::from_value(json!({
        "name": "HD",
        "items": [{"qualities": ["webdl-1080p"], "allowed": true}],
        "cutoff": 0,
        "upgrade_allowed": false,
    }))
    .unwrap();
    let (formats, terms) = (FormatSet::default(), TermSet::default());
    let ctx = Context {
        profile: &profile,
        formats: &formats,
        terms: &terms,
        limits: &[],
        runtime_minutes: Some(100.0),
        blocklist: &blocklist,
        held: None,
        propers: Propers::default(),
        preferred_protocol: None,
        prefer_indexer_flags: false,
        anime: false,
    };
    let codes = |name: &str| -> Vec<RejectionCode> {
        decide(&ctx, &Candidate::new(name, Protocol::Usenet))
            .rejections
            .iter()
            .map(|r| r.code)
            .collect()
    };
    assert!(codes(TITLE).contains(&RejectionCode::Blocklisted));
    assert!(!codes("The.Movie.2021.1080p.WEB-DL.H.264-OTHER").contains(&RejectionCode::Blocklisted));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_connection_error_is_inconclusive_and_never_acts() {
    let closed = moss_mock::http::closed_port().await;
    let e = env(Setup {
        port: Some(closed),
        ..Setup::new("ce")
    })
    .await;
    e.health.seed(now()).await.unwrap();
    // One miss already: a failed check must not count as the second.
    e.set("state = 'suspect', misses = 1").await;
    let at = now();
    let h = tokio::time::timeout(StdDuration::from_secs(60), e.health.check(&e.file_id))
        .await
        .expect("the check ends")
        .unwrap()
        .unwrap();
    assert_eq!(h.state, state::INCONCLUSIVE);
    let row = e.row().await.unwrap();
    assert_eq!(row.misses, 1);
    let later = row.next_check_at - at;
    assert!((30 * MIN..30 * MIN + 120_000).contains(&later), "{row:?}");
    let error = row.last_error.unwrap();
    assert!(!error.contains("127.0.0.1"), "{error}");
    assert!(!e.removed().await);
    assert!(e.blocked().await.is_empty());
    assert!(e.events().await.is_empty());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_check_keeps_at_most_ten_requests_in_flight() {
    let r = release("cf");
    let nntp = LoopbackServer::start(r.served(&[])).await.unwrap();
    let nntp: &'static LoopbackServer = Box::leak(Box::new(nntp));
    let proxy = counting_proxy(nntp.addr(), StdDuration::from_millis(2)).await;
    // 20 connections × 4 pipelined: the pool alone would allow 80.
    let e = env(Setup {
        port: Some(proxy.addr.port()),
        connections: 20,
        ..Setup::new("cf")
    })
    .await;
    e.health.seed(now()).await.unwrap();
    let h = e.health.check(&e.file_id).await.unwrap().unwrap();
    assert_eq!(h.state, state::HEALTHY);
    let peak = proxy.peak.load(std::sync::atomic::Ordering::SeqCst);
    assert!((2..=MAX_IN_FLIGHT).contains(&peak), "peak {peak}");

    // The proxy does see more when the bound is raised.
    let proxy = counting_proxy(nntp.addr(), StdDuration::from_millis(2)).await;
    let wide = env(Setup {
        port: Some(proxy.addr.port()),
        connections: 20,
        ..Setup::new("cf")
    })
    .await;
    let health = UsenetHealth::new(
        wide.db.db().clone(),
        Arc::clone(&wide.catalog),
        None,
        &moss_platform::background::Background::new(),
    )
    .with_in_flight(60);
    health.seed(now()).await.unwrap();
    health.check(&wide.file_id).await.unwrap();
    let peak = proxy.peak.load(std::sync::atomic::Ordering::SeqCst);
    assert!(peak > MAX_IN_FLIGHT, "peak {peak}");
}

// ---- stream signals ----

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_job_does_not_start_a_file_while_a_stream_is_open() {
    let e = env(Setup::new("cy")).await;
    e.health.seed(now()).await.unwrap();
    let open = engine_usenet::engine(&e.server).await.unwrap().activity();
    let result = e.health.tick(BUDGET, &|_| {}).await.unwrap();
    assert!(result.yielded, "{result:?}");
    assert_eq!(result.checked, 0);
    assert_eq!(result.left, 1);
    assert_eq!(e.row().await.unwrap().state, state::UNKNOWN);
    drop(open);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_stream_counts_as_open_from_its_first_provider_read_until_dropped() {
    let e = env(Setup::new("co")).await;
    let engine = engine_usenet::engine(&e.server).await.unwrap();
    let mut reader = engine
        .open_blob(&e.layout, &e.release.files[0].name)
        .unwrap();
    // Nothing of the file is in the fast start store: the read goes to
    // the provider and counts the stream.
    let mut byte = [0u8; 1];
    reader.read_exact(&mut byte).await.unwrap();
    assert!(engine.busy());
    drop(reader);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_streaming_miss_makes_the_file_due_and_keeps_its_state() {
    let e = env(Setup {
        missing: &[3],
        verify: Some("full"),
        ..Setup::new("cs")
    })
    .await;
    e.health.seed(now()).await.unwrap();
    assert!(e.row().await.unwrap().next_check_at > now() + DAY);

    let engine = engine_usenet::engine(&e.server).await.unwrap();
    let mut reader = engine
        .open_blob(&e.layout, &e.release.files[0].name)
        .unwrap();
    let mut buf = Vec::new();
    reader.read_to_end(&mut buf).await.unwrap();
    drop(reader);
    // The missing article reads as zeros.
    assert!(buf[3 * ARTICLE..4 * ARTICLE].iter().all(|b| *b == 0));

    let at = now();
    assert_eq!(drain_misses(e.db.db(), at).await.unwrap(), 1);
    let row = e.row().await.unwrap();
    assert_eq!(row.next_check_at, at);
    assert_eq!(row.state, state::HEALTHY);
    // Taken once: nothing left to drain.
    assert_eq!(drain_misses(e.db.db(), at + 1).await.unwrap(), 0);
}

// Playback reads through a disabled client's provider too.

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_stream_of_a_disabled_client_holds_the_job_back() {
    let e = env(Setup {
        enabled: false,
        ..Setup::new("cdy")
    })
    .await;
    e.health.seed(now()).await.unwrap();
    let open = engine_usenet::engine(&e.server).await.unwrap().activity();
    let result = e.health.tick(BUDGET, &|_| {}).await.unwrap();
    assert!(result.yielded, "{result:?}");
    assert_eq!(result.checked, 0);
    drop(open);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_streaming_miss_of_a_disabled_client_is_taken() {
    let e = env(Setup {
        missing: &[3],
        verify: Some("full"),
        enabled: false,
        ..Setup::new("cdm")
    })
    .await;
    e.health.seed(now()).await.unwrap();
    assert!(e.row().await.unwrap().next_check_at > now() + DAY);
    let engine = engine_usenet::engine(&e.server).await.unwrap();
    let mut reader = engine
        .open_blob(&e.layout, &e.release.files[0].name)
        .unwrap();
    let mut buf = Vec::new();
    reader.read_to_end(&mut buf).await.unwrap();
    drop(reader);
    let at = now();
    assert_eq!(drain_misses(e.db.db(), at).await.unwrap(), 1);
    assert_eq!(e.row().await.unwrap().next_check_at, at);
}

// --- timed runs (question 29 (a)) --------------------------------------------

fn health_scheduler(e: &Env) -> Arc<moss_platform::tasks::Scheduler> {
    let s = Arc::new(moss_platform::tasks::Scheduler::new(
        Arc::new(moss_platform::tasks::Store::new(e.db.db().clone())),
        moss_platform::tasks::Options::default(),
    ));
    register(&s, &e.health).unwrap();
    s
}

/// No file due: the timer's start creates no job row.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_timed_start_with_no_file_due_creates_no_job() {
    let e = env(Setup {
        verify: Some("full"),
        ..Setup::new("ti")
    })
    .await;
    e.health.seed(now()).await.unwrap();
    let s = health_scheduler(&e);
    assert_eq!(start(&s).await.unwrap(), Start::Idle);
    assert!(s.store().list_jobs(&[]).await.unwrap().is_empty());

    // The idle pass still counts as the last run: it checked for work.
    let schedules = moss_platform::schedules::Registry::new();
    schedules.register(
        SCHEDULE_ID,
        "Usenet health check",
        &moss_platform::schedule::Schedule::Every(EVERY),
        true,
    );
    pass(&s, &schedules).await;
    let row = schedules.snapshot().remove(0);
    assert!(row.last_run.is_some(), "{row:?}");
    assert!(s.store().list_jobs(&[]).await.unwrap().is_empty());
}

/// A due file found healthy: the job ran and left no history.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_timed_check_that_found_every_file_healthy_leaves_no_job() {
    let e = env(Setup {
        verify: Some("sample"),
        ..Setup::new("th")
    })
    .await;
    e.health.seed(now()).await.unwrap();
    let s = health_scheduler(&e);
    let token = tokio_util::sync::CancellationToken::new();
    let run = {
        let (s, token) = (Arc::clone(&s), token.clone());
        tokio::spawn(async move { s.run(token).await })
    };
    assert_eq!(start(&s).await.unwrap(), Start::Started);
    let job = s.store().list_jobs(&[]).await.unwrap().remove(0);
    tokio::time::timeout(StdDuration::from_secs(20), s.until_job_done(&job.id))
        .await
        .expect("the job ends");
    assert_eq!(e.row().await.unwrap().state, state::HEALTHY);
    assert!(s.store().list_jobs(&[]).await.unwrap().is_empty());
    token.cancel();
    run.await.unwrap().unwrap();
}
