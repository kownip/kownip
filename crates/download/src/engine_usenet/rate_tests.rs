//! The download rate: the meter with fixed instants, and the time left that
//! the engine lists for a downloading job.

use std::sync::Arc;
use std::time::{Duration, Instant};

use super::rate::{RateMeter, MIN_SPAN, RESOLUTION, WINDOW};
use super::*;

const MB: u64 = 1_000_000;

fn secs(s: f64) -> Duration {
    Duration::from_secs_f64(s)
}

#[test]
fn no_sample_or_a_short_span_gives_no_rate() {
    let t0 = Instant::now();
    let mut meter = RateMeter::default();
    assert_eq!(meter.rate(t0), None);
    meter.record(t0, 0);
    assert_eq!(meter.rate(t0), None);
    meter.record(t0 + secs(0.5), 4 * MB);
    assert_eq!(meter.rate(t0 + secs(0.5)), None, "under {MIN_SPAN:?}");
}

#[test]
fn a_steady_download_gives_its_rate() {
    let t0 = Instant::now();
    let mut meter = RateMeter::default();
    // 8 MB/s in 1 MB chunks for 20 s.
    for i in 0..=160u64 {
        meter.record(t0 + Duration::from_millis(i * 125), i * MB);
        if i >= 8 {
            assert_eq!(
                meter.rate(t0 + Duration::from_millis(i * 125)),
                Some(8 * MB),
                "after {} ms",
                i * 125
            );
        }
    }
}

#[test]
fn small_reads_keep_few_samples_and_the_same_rate() {
    let t0 = Instant::now();
    let mut meter = RateMeter::default();
    // 16 KB reads every 1 ms for 20 s: 16 MB/s.
    for i in 0..=20_000u64 {
        meter.record(t0 + Duration::from_millis(i), i * 16_000);
    }
    let bound = (WINDOW.as_millis() / RESOLUTION.as_millis()) as usize + 3;
    assert!(
        meter.len() <= bound,
        "{} samples, at most {bound}",
        meter.len()
    );
    assert_eq!(meter.rate(t0 + Duration::from_secs(20)), Some(16_000_000));
}

#[test]
fn the_rate_follows_a_change_within_the_window() {
    let t0 = Instant::now();
    let mut meter = RateMeter::default();
    // 10 MB/s for 10 s, then 2 MB/s.
    for s in 0..=10u64 {
        meter.record(t0 + Duration::from_secs(s), s * 10 * MB);
    }
    for s in 11..=20u64 {
        meter.record(t0 + Duration::from_secs(s), 100 * MB + (s - 10) * 2 * MB);
    }
    let now = t0 + Duration::from_secs(20);
    assert_eq!(
        meter.rate(now),
        Some(2 * MB),
        "only the last {WINDOW:?} count"
    );
}

#[test]
fn a_stall_makes_the_rate_fall_to_zero() {
    let t0 = Instant::now();
    let mut meter = RateMeter::default();
    // A burst of 20 MB in 2 s, then nothing.
    for i in 0..=20u64 {
        meter.record(t0 + Duration::from_millis(i * 100), i * MB);
    }
    let burst = meter.rate(t0 + secs(2.0)).unwrap();
    assert_eq!(burst, 10 * MB);
    let later = meter.rate(t0 + secs(4.0)).unwrap();
    assert_eq!(later, 5 * MB, "20 MB over the 4 s since the anchor");
    assert!(later < burst);
    assert_eq!(
        meter.rate(t0 + secs(2.0) + WINDOW + secs(0.1)),
        Some(0),
        "no bytes in the whole window"
    );
}

#[test]
fn a_reset_or_a_restart_clears_the_rate() {
    let t0 = Instant::now();
    let mut meter = RateMeter::default();
    meter.record(t0, 0);
    meter.record(t0 + secs(2.0), 20 * MB);
    assert_eq!(meter.rate(t0 + secs(2.0)), Some(10 * MB));

    meter.reset();
    assert_eq!(meter.rate(t0 + secs(2.0)), None);

    // A lower count than before: the download started again.
    meter.record(t0 + secs(3.0), 30 * MB);
    meter.record(t0 + secs(4.0), MB);
    assert_eq!(
        meter.rate(t0 + secs(4.5)),
        None,
        "only the new sample is kept"
    );
    meter.record(t0 + secs(5.0), 4 * MB);
    assert_eq!(meter.rate(t0 + secs(5.0)), Some(3 * MB));
}

/// A downloader on a provider it never calls: the jobs below do not run.
async fn idle_downloader(folder: &Path) -> Arc<UsenetRuntime> {
    let runtimes = UsenetRuntimes::new(folder.to_path_buf());
    let config = crate::usenet_testkit::downloader(
        "dl",
        vec![crate::usenet_testkit::account("news", 9, 1, 0)],
    );
    runtimes.ensure(&config).await.unwrap()
}

/// Puts a job of `total` bytes in the engine, checked and not started.
fn put_job(engine: &UsenetEngine, id: &str, total: u64) {
    engine.jobs.lock().unwrap().insert(
        id.to_string(),
        Job {
            passwords: super::Passwords::default(),
            name: id.to_string(),
            category: "kownip".into(),
            on_demand: false,
            verify: Verify::Header,
            state: State::Importing,
            release: None,
            files: Vec::new(),
            total,
            dir: engine.folder.join("kownip").join(id),
            unpack: None,
            nzb: Vec::new(),
            progress: None,
            rate: RateMeter::default(),
            nzb_bytes: None,
            finished_at: None,
            retry_attempt: 0,
            retry_at: None,
            retryable: false,
            disk_failed: false,
            added_ms: 0,
            finished_ms: None,
            held: false,
            articles: 0,
            checkpoint: None,
            missing: Arc::default(),
            cancel: engine.stopped.child_token(),
            task: None,
        },
    );
}

fn item(engine: &UsenetEngine, id: &str, now: Instant) -> DownloadItem {
    engine
        .items_at("kownip", now)
        .into_iter()
        .find(|i| i.id == id)
        .unwrap()
}

#[tokio::test]
async fn a_downloading_job_lists_its_time_left() {
    let folder = tempfile::tempdir().unwrap();
    let downloader = idle_downloader(folder.path()).await;
    let engine = downloader.engine();
    put_job(engine, "job", 100 * MB);
    let t0 = Instant::now();

    let checking = item(engine, "job", t0);
    assert_eq!(checking.status, ItemStatus::Checking);
    assert_eq!(
        checking.eta, None,
        "a check that does not wait has no time left"
    );

    engine.set_at("job", State::Downloading { done: 0 }, t0);
    assert_eq!(item(engine, "job", t0).eta, None, "nothing measured yet");

    // 20 MB in 2 s: 10 MB/s, 80 MB left, 8 s.
    engine.advance("job", 10 * MB, 0, t0 + secs(1.0));
    engine.advance("job", 20 * MB, 0, t0 + secs(2.0));
    let now = item(engine, "job", t0 + secs(2.0));
    assert_eq!(now.status, ItemStatus::Downloading);
    assert_eq!(now.remaining_bytes, Some(80 * MB));
    assert_eq!(now.eta, Some(Duration::from_secs(8)));

    // A stall: the rate falls to 0 and no time left is given.
    let stalled = item(engine, "job", t0 + secs(2.0) + WINDOW + secs(0.1));
    assert_eq!(stalled.eta, None, "no time left at 0 bytes/s");

    // The download starts again: the old rate is gone, and with it the time
    // left.
    engine.set_at("job", State::Downloading { done: 0 }, t0 + secs(10.0));
    assert_eq!(item(engine, "job", t0 + secs(10.0)).eta, None);

    engine.set_at("job", State::Completed, t0 + secs(20.0));
    let done = item(engine, "job", t0 + secs(20.0));
    assert_eq!(done.eta, None);
}

#[tokio::test]
async fn advance_leaves_a_job_that_no_longer_downloads() {
    let folder = tempfile::tempdir().unwrap();
    let downloader = idle_downloader(folder.path()).await;
    let engine = downloader.engine();
    put_job(engine, "job", 10 * MB);
    let t0 = Instant::now();
    engine.set_at("job", State::Failed("gone".into()), t0);
    engine.advance("job", 5 * MB, 0, t0 + secs(1.0));
    let failed = item(engine, "job", t0 + secs(1.0));
    assert_eq!(failed.status, ItemStatus::Failed);
    assert_eq!(failed.eta, None);
}

#[tokio::test]
async fn a_job_that_repairs_or_unpacks_shows_its_step_and_fetches_nothing() {
    let folder = tempfile::tempdir().unwrap();
    let downloader = idle_downloader(folder.path()).await;
    let engine = downloader.engine();
    put_job(engine, "job", 100 * MB);
    let t0 = Instant::now();
    engine.set_at("job", State::Downloading { done: 40 * MB }, t0);
    let unpacking = |unpacking| {
        engine.jobs.lock().unwrap().get_mut("job").unwrap().unpack = Some(unpacking);
        let (snapshots, pending) = engine.job_snapshots(t0);
        (item(engine, "job", t0), snapshots[0].state, pending)
    };
    let (fetching, state, pending) = unpacking(Unpacking::Fetching);
    assert_eq!(
        (fetching.status, fetching.step),
        (ItemStatus::Downloading, None)
    );
    assert_eq!((state, pending), (JobState::Downloading, 60 * MB));
    for (way, step) in [
        (Unpacking::Repairing(Arc::default()), "Repairing"),
        (Unpacking::Extracting(Arc::default()), "Extracting"),
    ] {
        let (item, state, pending) = unpacking(way);
        assert_eq!(item.status, ItemStatus::Checking);
        assert_eq!(item.step.as_deref(), Some(step));
        assert_eq!((item.step_percent, item.remaining_bytes), (Some(0), None));
        assert_eq!((state, pending), (JobState::Checking, 0));
    }
}
