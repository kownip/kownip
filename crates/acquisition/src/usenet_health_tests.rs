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
use moss_release::{
    decide, Context, FormatSet, Profile, Propers, Protocol, RejectionCode, Release as Candidate,
    TermSet,
};

// ---- schedule ----

// ---- seeding ----

// ---- checks ----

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

fn health_scheduler(e: &Env) -> Arc<moss_jobs::tasks::Scheduler> {
    let s = Arc::new(moss_jobs::tasks::Scheduler::new(
        Arc::new(moss_jobs::tasks::Store::new(e.db.db().clone())),
        moss_jobs::tasks::Options::default(),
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
    let schedules = moss_jobs::schedules::Registry::new();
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
