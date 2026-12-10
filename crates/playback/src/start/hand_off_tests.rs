//! The playback start's probe hand-off over the real scanner: a start that
//! probes through [`moss_scan::Scanner`] (its [`Prober`] impl) waits for the
//! probe, then hands it off to the background (moved from the scan tests,
//! which cannot reach the start's test harness from their crate).

use std::sync::Arc;
use std::time::Duration as StdDuration;

use async_trait::async_trait;
use tokio_util::sync::CancellationToken;

use moss_catalog::probe::Prober;
use moss_platform::timestamp::Duration;
use moss_scan::testing::{Fixture, HANG_GUARD};
use moss_scan::Scanner;

/// A playback start over `file` that probes through `f`'s scanner: it waits
/// `timeout` for a probe and then hands it off for at most `hand_off`.
fn start_over(
    f: &Fixture,
    file: &moss_catalog::VideoFile,
    timeout: StdDuration,
    hand_off: StdDuration,
) -> crate::start::tests::Harness {
    start_with(
        Arc::clone(&f.scanner) as Arc<dyn Prober>,
        file,
        timeout,
        hand_off,
    )
}

/// [`start_over`] with any prober.
fn start_with(
    prober: Arc<dyn Prober>,
    file: &moss_catalog::VideoFile,
    timeout: StdDuration,
    hand_off: StdDuration,
) -> crate::start::tests::Harness {
    use crate::start::tests as st;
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
impl Prober for LateProber {
    async fn probe_now(&self, file_id: &str) -> moss_catalog::Result<moss_catalog::VideoFile> {
        self.joining.cancelled().await;
        moss_scan::probe_now(&self.scanner, file_id).await
    }

    async fn probe_in_background(&self, file_id: &str, max: Duration) {
        moss_scan::probe_in_background(&self.scanner, file_id, max.std()).await
    }
}

/// A start after the probe was saved. The handler still holds `file` as it
/// was before the probe, so the start asks the prober, which answers from the
/// saved row. Reading that row is real work, so this start's wait for the
/// prober is the hang guard: the short wait of the start that handed the probe
/// off would race the database.
fn later_start(f: &Fixture, file: &moss_catalog::VideoFile) -> crate::start::tests::Harness {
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
    assert_eq!(crate::start::tests::error_code(raw), "preparing");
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
    let body = crate::start::tests::VALID_BODY;

    let (status, headers, raw) = harness.post("m1", body).await;
    assert_preparing(status, &headers, &raw);
    tokio::time::sleep(StdDuration::from_millis(100)).await;
    assert_eq!(f.running_probes(), 1, "the probe stopped");

    gate.cancel();
    f.until_no_probe_runs().await;
    assert!(!f.file("Dune (2021).mkv").await.probed_at.is_zero());
    let (status, _, raw) = later_start(&f, &file).post("m1", body).await;
    assert_eq!(status, 200, "body = {}", String::from_utf8_lossy(&raw));
    let got: crate::start::tests::DecodedResponse = serde_json::from_slice(&raw).expect("decode");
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
    let (status, headers, raw) = harness.post("m1", crate::start::tests::VALID_BODY).await;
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
    let got = moss_scan::probe_now(&f.scanner, &file.id)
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
    let body = crate::start::tests::VALID_BODY;

    let (status, headers, raw) = harness.post("m1", body).await;
    assert_preparing(status, &headers, &raw);
    assert_eq!(
        f.running_probes(),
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
    let body = crate::start::tests::VALID_BODY;
    let spawn = |harness: Arc<crate::start::tests::Harness>| {
        tokio::spawn(async move { harness.post("m1", body).await })
    };
    let first = spawn(Arc::clone(&harness));
    let second = spawn(Arc::clone(&harness));
    for answer in [first, second] {
        let (status, headers, raw) = answer.await.expect("join");
        assert_preparing(status, &headers, &raw);
    }
    assert_eq!(f.running_probes(), 1);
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
    let body = crate::start::tests::VALID_BODY;
    for attempt in 0..2 {
        let (status, _, raw) = harness.post("m1", body).await;
        assert_eq!(
            status,
            422,
            "attempt {attempt}: {}",
            String::from_utf8_lossy(&raw)
        );
        assert_eq!(crate::start::tests::error_code(&raw), "probe_failed");
    }
    assert_eq!(
        f.engine.probes() - before,
        1,
        "the failure was probed again"
    );

    let task = f.probe_task_of("Broken (2000).mkv").await;
    let got = f.run_probe_task(task).await;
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
    let body = crate::start::tests::VALID_BODY;
    for attempt in 0..2 {
        let (status, headers, raw) = harness.post("m1", body).await;
        assert_eq!(
            status,
            503,
            "attempt {attempt}: {}",
            String::from_utf8_lossy(&raw)
        );
        assert_eq!(crate::start::tests::error_code(&raw), "source_unavailable");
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
