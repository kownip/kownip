use std::sync::atomic::{AtomicI64, Ordering};

use super::*;
use moss_platform::schedule::Schedule as Plan;
use moss_platform::timestamp::HOUR;

/// A timestamp `n` seconds after the epoch (a `Timestamp` counts milliseconds).
fn ts(n: i64) -> Timestamp {
    Timestamp(n * 1000)
}

#[test]
fn a_server_timer_is_unknown_until_it_reports() {
    let clock = Arc::new(AtomicI64::new(100_000));
    let c = Arc::clone(&clock);
    let reg = Registry::with_clock(Arc::new(move || Timestamp(c.load(Ordering::SeqCst))));
    reg.register("tasks.prune", "Prune history", &Plan::Every(HOUR), false);
    let first = reg.snapshot();
    assert_eq!(first[0].next_run, None);
    assert_eq!(first[0].next_run_reason, "Has not run yet");
    assert_eq!(first[0].cadence_s, Some(3600));

    reg.planned("tasks.prune", ts(160));
    let planned = reg.snapshot();
    assert_eq!(planned[0].next_run, Some(ts(160)));
    assert!(planned[0].next_run_reason.is_empty());
    assert_eq!(planned[0].last_run, None);

    reg.ran("tasks.prune");
    let ran = reg.snapshot();
    assert_eq!(ran[0].last_run, Some(ts(100)));
    // The timer plans its next run itself; a pass does not guess it.
    assert_eq!(ran[0].next_run, Some(ts(160)));
    reg.planned("tasks.prune", ts(100).add(HOUR));
    assert_eq!(reg.snapshot()[0].next_run, Some(ts(100).add(HOUR)));

    clock.store(5_000_000, Ordering::SeqCst);
    reg.ran("tasks.prune");
    assert_eq!(reg.snapshot()[0].last_run, Some(ts(5_000)));
    // An unknown id changes nothing.
    reg.ran("nope");
    assert_eq!(reg.snapshot().len(), 1);
}
