//! Each timed job keeps the period and first run its timer had before it
//! became a job (optimizations M-X1), on tokio's paused clock.

use std::sync::{Arc, Mutex};
use std::time::Duration as Std;

use tokio::time::Instant;

use super::*;
use crate::acquisition::{poll, requests};
use moss_platform::schedule::{Live, Schedule, ServerZone};

const START_MS: i64 = 1_700_000_000_000;
const MIN: u64 = 60;
const HOURS: u64 = 3600;

/// Runs `timer` on the paused clock for `window` seconds and returns the
/// second of each run after the start.
async fn runs(timer: Timer, window: u64) -> Vec<u64> {
    let background = Background::new();
    let seen = Arc::new(Mutex::new(Vec::new()));
    let start = Instant::now();
    let clock: Arc<dyn Fn() -> Timestamp + Send + Sync> =
        Arc::new(move || Timestamp(START_MS + start.elapsed().as_millis() as i64));
    let record = Arc::clone(&seen);
    timer.with_clock(clock).spawn(&background, None, move |_| {
        let record = Arc::clone(&record);
        async move { record.lock().unwrap().push(start.elapsed().as_secs()) }
    });
    tokio::time::sleep(Std::from_secs(window)).await;
    assert!(background.close(Std::from_secs(1)).await.is_empty());
    let seen = seen.lock().unwrap().clone();
    seen
}

fn every(d: Duration) -> Arc<Live> {
    Live::new(
        Schedule::Every(d),
        Arc::new(ServerZone::new(chrono_tz::UTC)),
    )
}

#[tokio::test(start_paused = true)]
async fn the_download_refresh_runs_at_start_then_every_minute() {
    let timer = poll::refresh_timer(&poll::PollWaker::default());
    assert_eq!(runs(timer, 3 * MIN + 1).await, vec![0, 60, 120, 180]);
}

#[tokio::test(start_paused = true)]
async fn a_wake_runs_the_download_refresh_soon() {
    let waker = poll::PollWaker::default();
    let wake = waker.clone();
    tokio::spawn(async move {
        tokio::time::sleep(Std::from_secs(10)).await;
        wake.wake();
    });
    let timer = poll::refresh_timer(&waker);
    assert_eq!(runs(timer, 71).await, vec![0, 10, 70]);
}

#[tokio::test(start_paused = true)]
async fn the_request_sweep_runs_at_start_then_every_fifteen_minutes() {
    let timer = requests::sweep_timer();
    assert_eq!(runs(timer, 30 * MIN + 1).await, vec![0, 900, 1800]);
}

#[tokio::test(start_paused = true)]
async fn the_history_prune_runs_at_start_then_on_its_schedule() {
    let timer = prune_timer(every(Duration(6 * HOUR.0)));
    assert_eq!(
        runs(timer, 12 * HOURS + 1).await,
        vec![0, 6 * HOURS, 12 * HOURS]
    );
}

#[tokio::test(start_paused = true)]
async fn the_title_sweep_runs_a_minute_after_start_then_on_its_schedule() {
    let timer = sweep_timer(every(Duration(DAY.0)));
    assert_eq!(
        runs(timer, 24 * HOURS + MIN + 1).await,
        vec![MIN, 24 * HOURS + MIN]
    );
}

#[tokio::test(start_paused = true)]
async fn the_log_purge_runs_a_minute_after_start_then_hourly() {
    assert_eq!(
        runs(purge_timer(), 2 * HOURS + MIN + 1).await,
        vec![MIN, HOURS + MIN, 2 * HOURS + MIN]
    );
}

#[tokio::test(start_paused = true)]
async fn the_snapshot_runs_ten_minutes_after_start_then_daily() {
    assert_eq!(
        runs(snapshot_timer(), 24 * HOURS + 10 * MIN + 1).await,
        vec![10 * MIN, 24 * HOURS + 10 * MIN]
    );
}
