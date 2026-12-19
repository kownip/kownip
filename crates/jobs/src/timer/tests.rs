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
async fn a_planned_timer_does_not_run_while_its_schedule_plans_nothing() {
    let zone = Arc::new(ServerZone::new(chrono_tz::UTC));
    let live = Live::new(Schedule::Manual, zone);
    let timer = Timer::new("", When::Planned(Arc::clone(&live))).first(First::After(secs(10)));
    let (background, runs) = record(timer, Duration::ZERO);
    tokio::time::sleep(secs(100_000)).await;
    assert!(runs.lock().unwrap().is_empty(), "off means off");
    live.set(Schedule::Every(Span::from_std(secs(60))));
    tokio::time::sleep(secs(130)).await;
    assert_eq!(
        *runs.lock().unwrap(),
        vec![100_060, 100_120],
        "it counts from the change"
    );
    live.set(Schedule::Manual);
    tokio::time::sleep(secs(1000)).await;
    assert_eq!(runs.lock().unwrap().len(), 2, "off again");
    background.close(secs(1)).await;
}
