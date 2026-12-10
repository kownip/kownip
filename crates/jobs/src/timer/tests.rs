use std::sync::Mutex;

use super::*;
use moss_platform::schedule::{Schedule, ServerZone};
use moss_platform::timestamp::Duration as Span;

const START_MS: i64 = 1_700_000_000_000;

/// A wall clock that follows tokio's paused clock from `START_MS`.
fn paused_clock() -> Arc<dyn Fn() -> Timestamp + Send + Sync> {
    let base = Instant::now();
    Arc::new(move || Timestamp(START_MS + base.elapsed().as_millis() as i64))
}

/// Starts `timer` and records each run as seconds after the start; each run
/// takes `takes`.
fn record(timer: Timer, takes: Duration) -> (Background, Arc<Mutex<Vec<u64>>>) {
    let background = Background::new();
    let runs = Arc::new(Mutex::new(Vec::new()));
    let seen = Arc::clone(&runs);
    let start = Instant::now();
    timer
        .with_clock(paused_clock())
        .spawn(&background, None, move |_| {
            let seen = Arc::clone(&seen);
            async move {
                seen.lock().unwrap().push(start.elapsed().as_secs());
                tokio::time::sleep(takes).await;
            }
        });
    (background, runs)
}

fn secs(n: u64) -> Duration {
    Duration::from_secs(n)
}

#[tokio::test(start_paused = true)]
async fn the_first_run_waits_for_the_first_delay() {
    let timer = Timer::new("", When::Every(secs(100))).first(First::After(secs(10)));
    let (background, runs) = record(timer, Duration::ZERO);
    tokio::time::sleep(secs(9)).await;
    assert!(runs.lock().unwrap().is_empty());
    tokio::time::sleep(secs(2)).await;
    assert_eq!(*runs.lock().unwrap(), vec![10]);
    background.close(secs(1)).await;
}

#[tokio::test(start_paused = true)]
async fn the_period_counts_from_the_end_of_the_run() {
    let timer = Timer::new("", When::Every(secs(10))).first(First::Now);
    let (background, runs) = record(timer, secs(5));
    tokio::time::sleep(secs(31)).await;
    assert_eq!(*runs.lock().unwrap(), vec![0, 15, 30]);
    background.close(secs(10)).await;
}

#[tokio::test(start_paused = true)]
async fn wakes_are_debounced_up_to_the_cap() {
    let wake = Arc::new(Notify::new());
    let timer = Timer::new("", When::Every(secs(3600)))
        .wake(Arc::clone(&wake))
        .debounce(secs(2), secs(5));
    let (background, runs) = record(timer, Duration::ZERO);
    tokio::time::sleep(secs(1)).await;
    for _ in 0..8 {
        wake.notify_one();
        tokio::time::sleep(secs(1)).await;
    }
    assert_eq!(
        *runs.lock().unwrap(),
        vec![6],
        "the cap ends a burst of wakes"
    );
    tokio::time::sleep(secs(10)).await;
    assert_eq!(
        *runs.lock().unwrap(),
        vec![6, 10],
        "wakes after the cap are the next run, 2 s after the last"
    );
    background.close(secs(1)).await;
}

#[tokio::test(start_paused = true)]
async fn a_wake_during_a_run_gives_one_more_run() {
    let wake = Arc::new(Notify::new());
    let timer = Timer::new("", When::Every(secs(3600)))
        .first(First::Now)
        .wake(Arc::clone(&wake));
    let (background, runs) = record(timer, secs(5));
    tokio::time::sleep(secs(1)).await;
    wake.notify_one();
    wake.notify_one();
    tokio::time::sleep(secs(20)).await;
    assert_eq!(*runs.lock().unwrap(), vec![0, 5]);
    background.close(secs(10)).await;
}

#[tokio::test(start_paused = true)]
async fn a_schedule_change_plans_again_without_a_run() {
    let zone = Arc::new(ServerZone::new(chrono_tz::UTC));
    let live = Live::new(Schedule::Every(Span::from_std(secs(100))), zone);
    let schedules = Arc::new(Registry::new());
    schedules.register("t", "T", &live.get(), false);
    let timer = Timer::new(
        "t",
        When::Live {
            live: Arc::clone(&live),
            fallback: secs(1000),
        },
    )
    .first(First::After(secs(10)))
    .with_clock(paused_clock());
    let background = Background::new();
    let runs = Arc::new(Mutex::new(Vec::new()));
    let seen = Arc::clone(&runs);
    let start = Instant::now();
    timer.spawn(&background, Some(Arc::clone(&schedules)), move |_| {
        let seen = Arc::clone(&seen);
        async move { seen.lock().unwrap().push(start.elapsed().as_secs()) }
    });
    tokio::time::sleep(secs(5)).await;
    let planned = |s: &Registry| s.snapshot()[0].next_run.map(|t| (t.0 - START_MS) / 1000);
    assert_eq!(planned(&schedules), Some(10));
    live.set(Schedule::Every(Span::from_std(secs(50))));
    tokio::time::sleep(secs(1)).await;
    assert_eq!(
        planned(&schedules),
        Some(55),
        "planned again from now, without the first delay"
    );
    tokio::time::sleep(secs(50)).await;
    assert_eq!(*runs.lock().unwrap(), vec![55]);
    assert!(schedules.snapshot()[0].last_run.is_some());
    background.close(secs(1)).await;
}

#[tokio::test(start_paused = true)]
async fn an_aligned_timer_runs_on_the_grid() {
    let background = Background::new();
    let planned = Arc::new(Mutex::new(Vec::new()));
    let seen = Arc::clone(&planned);
    Timer::new("", When::Aligned(secs(10)))
        .with_clock(paused_clock())
        .spawn(&background, None, move |at| {
            let seen = Arc::clone(&seen);
            async move { seen.lock().unwrap().push(at.0) }
        });
    tokio::time::sleep(secs(25)).await;
    let got = planned.lock().unwrap().clone();
    assert_eq!(got.len(), 2, "{got:?}");
    assert!(got.iter().all(|at| at % 10_000 == 0), "{got:?}");
    assert_eq!(got[1] - got[0], 10_000);
    background.close(secs(1)).await;
}

#[tokio::test(start_paused = true)]
async fn cancel_stops_the_timer() {
    let timer = Timer::new("", When::Every(secs(10))).first(First::Now);
    let (background, runs) = record(timer, Duration::ZERO);
    tokio::time::sleep(secs(1)).await;
    assert!(background.close(secs(1)).await.is_empty());
    tokio::time::sleep(secs(60)).await;
    assert_eq!(*runs.lock().unwrap(), vec![0]);
}
