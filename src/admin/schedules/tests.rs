use std::sync::atomic::{AtomicI64, Ordering};

use super::*;
use crate::timestamp::HOUR;

/// A timestamp `n` seconds after the epoch (a `Timestamp` counts milliseconds).
fn ts(n: i64) -> Timestamp {
    Timestamp(n * 1000)
}

fn lib(id: &str, name: &str, interval_s: i64, last: Timestamp) -> Library {
    Library {
        id: id.to_string(),
        name: name.to_string(),
        scan_interval_s: interval_s,
        last_scan_at: last,
        ..Library::default()
    }
}

#[test]
fn manual_scans_have_no_next_run_and_say_why() {
    let s = scan_schedule(&lib("l1", "Films", 0, ts(5)), ts(10));
    assert_eq!(s.next_run, None);
    assert_eq!(s.next_run_reason, "Manual scans only");
    assert_eq!(s.cadence_s, None);
    assert_eq!(s.last_run, Some(ts(5)));
}

#[test]
fn a_library_never_scanned_is_due_now() {
    let now = ts(1_000);
    let s = scan_schedule(&lib("l1", "Films", 3600, Timestamp(0)), now);
    assert_eq!(s.last_run, None);
    assert_eq!(s.next_run, Some(now));
    assert_eq!(s.cadence_s, Some(3600));
    assert!(s.next_run_reason.is_empty());
}

#[test]
fn the_scan_cadence_boundaries() {
    let last = ts(1_000);
    let l = lib("l1", "Films", 3600, last);
    let due = last.add(HOUR);
    // Before the interval ends: the next run is the end of the interval.
    let before = Timestamp(due.0 - 1000);
    assert_eq!(scan_schedule(&l, before).next_run, Some(due));
    // Exactly at the end: still that time.
    assert_eq!(scan_schedule(&l, due).next_run, Some(due));
    // Past it: overdue, so the timer starts it at its next check, now.
    let after = Timestamp(due.0 + 60_000);
    assert_eq!(scan_schedule(&l, after).next_run, Some(after));
}

#[test]
fn a_server_timer_is_unknown_until_it_reports() {
    let clock = Arc::new(AtomicI64::new(100_000));
    let c = Arc::clone(&clock);
    let reg = Registry::with_clock(Arc::new(move || Timestamp(c.load(Ordering::SeqCst))));
    reg.register("tasks.prune", "Prune history", HOUR, false);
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
    assert_eq!(ran[0].next_run, Some(ts(100).add(HOUR)));

    clock.store(5_000_000, Ordering::SeqCst);
    reg.ran("tasks.prune");
    assert_eq!(reg.snapshot()[0].next_run, Some(ts(5_000).add(HOUR)));
    // An unknown id changes nothing.
    reg.ran("nope");
    assert_eq!(reg.snapshot().len(), 1);
}

struct Libs(Vec<Library>);

#[async_trait::async_trait]
impl LibraryLister for Libs {
    async fn list_libraries(&self) -> crate::catalog::Result<Vec<Library>> {
        Ok(self.0.clone())
    }
}

#[tokio::test]
async fn items_list_server_timers_then_libraries_by_name() {
    let reg = Arc::new(Registry::with_clock(Arc::new(|| ts(50))));
    reg.register("metadata.sweep", "Sweep", Duration(24 * HOUR.0), false);
    reg.register("metadata.changes", "Changes", Duration(24 * HOUR.0), true);
    let libs = Libs(vec![
        lib("b", "Shows", 0, Timestamp(0)),
        lib("a", "Films", 60, Timestamp(0)),
    ]);
    let h = Handler::new(reg, Arc::new(libs));
    let ids: Vec<String> = h
        .items()
        .await
        .expect("items")
        .into_iter()
        .map(|s| s.id)
        .collect();
    assert_eq!(
        ids,
        ["metadata.changes", "metadata.sweep", "scan.a", "scan.b"]
    );
}

#[test]
fn the_wire_shape_has_null_times_and_a_reason() {
    let s = scan_schedule(&lib("l1", "Films", 0, Timestamp(0)), Timestamp(0));
    let v = serde_json::to_value(&s).expect("json");
    assert_eq!(v["id"], "scan.l1");
    assert_eq!(v["scope"], "library");
    assert_eq!(v["library_id"], "l1");
    assert!(v["next_run"].is_null() && v["last_run"].is_null() && v["cadence_s"].is_null());
    assert_eq!(v["next_run_reason"], "Manual scans only");
    assert_eq!(v["runs_as_task"], true);
}
