//! The admission limiter tests, ported from
//! `internal/playback/admission/admission_test.go`.

use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::{Arc, Mutex};

use super::*;

fn secs(n: i64) -> Duration {
    Duration(n * 1_000_000_000)
}

/// A clock the test advances by hand.
struct Clock(Mutex<Timestamp>);

impl Clock {
    fn new() -> Arc<Clock> {
        Arc::new(Clock(Mutex::new(Timestamp(1_793_102_400_000))))
    }

    fn now(&self) -> Timestamp {
        *self.0.lock().expect("clock")
    }

    fn add(&self, seconds: i64) {
        let mut now = self.0.lock().expect("clock");
        *now = Timestamp(now.0 + seconds * 1000);
    }
}

fn new_limiter(max_streams: i64, vod_max: i64, ttl_seconds: i64) -> (Limiter, Arc<Clock>) {
    let clock = Clock::new();
    let mut limiter = Limiter::new(max_streams, vod_max, secs(ttl_seconds));
    let handle = Arc::clone(&clock);
    limiter.set_clock(Some(Arc::new(move || handle.now())));
    (limiter, clock)
}

fn spec(height: i64) -> TranscodeSpec {
    TranscodeSpec {
        video_codec: "h264".to_string(),
        max_height: height,
        ..TranscodeSpec::default()
    }
}

fn event(kind: &str, id: &str, spec: &TranscodeSpec, reason: &str, running: i64) -> TranscodeEvent {
    TranscodeEvent {
        kind: kind.to_string(),
        id: crate::vodengine::Id::new(id),
        spec: spec.clone(),
        reason: reason.to_string(),
        running,
        ..TranscodeEvent::default()
    }
}

#[test]
fn under_cap_is_admitted() {
    let (limiter, _) = new_limiter(2, 0, 3600);
    for id in ["a", "b"] {
        assert!(limiter.admit(id, Some(&spec(720))).1, "admit {id}");
    }
}

#[test]
fn over_cap_is_refused_with_retry_hint() {
    let (limiter, _) = new_limiter(1, 0, 3600);
    assert!(limiter.admit("a", Some(&spec(720))).1);
    let (retry, ok) = limiter.admit("b", Some(&spec(720)));
    assert!(!ok, "second admit admitted over the cap");
    assert_eq!(retry, RETRY_AFTER);
}

#[test]
fn unlimited_when_zero() {
    let (limiter, _) = new_limiter(0, 0, 3600);
    for i in 0..50 {
        assert!(limiter.admit("a", Some(&spec(720))).1, "admit {i}");
    }
}

#[test]
fn expired_slots_free_capacity() {
    let (limiter, clock) = new_limiter(1, 0, 3600);
    assert!(limiter.admit("a", Some(&spec(720))).1);
    clock.add(3601);
    assert!(
        limiter.admit("b", Some(&spec(720))).1,
        "admit refused after the first slot's link expired"
    );
}

#[test]
fn end_event_releases_the_stream_viewers() {
    let (limiter, _) = new_limiter(2, 0, 3600);
    let (id, spec720) = ("a", spec(720));
    assert!(limiter.admit(id, Some(&spec720)).1);
    limiter.observe(&event("start", id, &spec720, "", 1));
    assert!(
        limiter.admit(id, Some(&spec720)).1,
        "second viewer of the same stream refused"
    );
    assert!(
        !limiter.admit("b", Some(&spec(480))).1,
        "a third viewer was admitted over the cap"
    );

    limiter.observe(&event("end", id, &spec720, "idle", 0));
    assert!(
        limiter.admit("b", Some(&spec(480))).1,
        "admit refused after the stream ended"
    );
}

#[test]
fn transient_end_keeps_the_viewers() {
    let (limiter, _) = new_limiter(1, 0, 3600);
    let (id, spec720) = ("a", spec(720));
    limiter.admit(id, Some(&spec720));
    limiter.observe(&event("start", id, &spec720, "", 1));
    limiter.observe(&event("end", id, &spec720, "seek", 0));
    assert!(
        !limiter.admit("b", Some(&spec(480))).1,
        "a seek freed its viewer's slot"
    );
}

#[test]
fn vod_cap_refuses_a_new_stream() {
    let (limiter, _) = new_limiter(0, 1, 3600);
    limiter.observe(&event("start", "a", &spec(720), "", 1));
    let (retry, ok) = limiter.admit("b", Some(&spec(480)));
    assert!(!ok, "admit admitted a second stream over vod's cap");
    assert_eq!(retry, RETRY_AFTER);
}

#[test]
fn vod_cap_lets_a_viewer_share_the_running_stream() {
    let (limiter, _) = new_limiter(0, 1, 3600);
    let id = "a";
    limiter.observe(&event("start", id, &spec(720), "", 1));
    assert!(
        limiter.admit(id, Some(&spec(720))).1,
        "a viewer of the running stream was refused at vod's cap"
    );
    // A different quality is a different stream, so it needs its own run.
    assert!(
        !limiter.admit(id, Some(&spec(480))).1,
        "a different quality was admitted over vod's cap"
    );
}

#[test]
fn reject_callback_fires() {
    let rejections = Arc::new(AtomicI64::new(0));
    let counter = Arc::clone(&rejections);
    let clock = Clock::new();
    let mut limiter = Limiter::new(1, 0, secs(3600)).with_on_reject(Arc::new(move || {
        counter.fetch_add(1, Ordering::Relaxed);
    }));
    let handle = Arc::clone(&clock);
    limiter.set_clock(Some(Arc::new(move || handle.now())));

    limiter.admit("a", Some(&spec(720)));
    limiter.admit("b", Some(&spec(720)));
    assert_eq!(rejections.load(Ordering::Relaxed), 1);
}

#[test]
fn concurrent_admit_honours_the_cap() {
    let (limiter, _) = new_limiter(4, 0, 3600);
    let limiter = Arc::new(limiter);
    let mut handles = Vec::new();
    for _ in 0..40 {
        let limiter = Arc::clone(&limiter);
        handles.push(std::thread::spawn(move || {
            limiter.admit("a", Some(&spec(720))).1
        }));
    }
    let mut admitted = 0;
    for handle in handles {
        if handle.join().expect("thread") {
            admitted += 1;
        }
    }
    assert_eq!(admitted, 4);
}

#[test]
fn active_counts_live_viewers() {
    let (limiter, clock) = new_limiter(4, 0, 3600);
    assert_eq!(limiter.active(), 0);
    limiter.admit("a", Some(&spec(720)));
    limiter.admit("a", Some(&spec(720)));
    limiter.admit("b", Some(&spec(480)));
    assert_eq!(limiter.active(), 3);
    clock.add(3601);
    assert_eq!(limiter.active(), 0);
}

#[test]
fn caps_can_change_live() {
    let (limiter, _) = new_limiter(1, 0, 3600);
    assert!(limiter.admit("a", None).1);
    assert!(!limiter.admit("b", None).1, "second viewer over a cap of 1");
    limiter.set_max_streams(2);
    assert!(limiter.admit("b", None).1);
    limiter.set_max_streams(0);
    assert!(limiter.admit("c", None).1);
}

#[test]
fn busy_until_is_the_latest_slot_expiry() {
    let (limiter, clock) = new_limiter(0, 0, 100);
    assert_eq!(limiter.busy_until(), None);
    let first = clock.now();
    assert!(limiter.admit("a", Some(&spec(720))).1);
    clock.add(30);
    assert!(limiter.admit("b", Some(&spec(720))).1);
    assert_eq!(limiter.busy_until(), Some(Timestamp(first.0 + 130_000)));
    clock.add(100);
    assert_eq!(limiter.busy_until(), None, "every slot expired");
}

#[test]
fn on_idle_runs_when_an_end_releases_the_last_slot() {
    let idle = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let (limiter, _) = new_limiter(0, 0, 3600);
    let limiter = {
        let idle = Arc::clone(&idle);
        limiter.with_on_idle(Arc::new(move || {
            idle.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        }))
    };
    let count = || idle.load(std::sync::atomic::Ordering::SeqCst);
    let (a, b) = (spec(720), spec(480));
    assert!(limiter.admit("a", Some(&a)).1);
    assert!(limiter.admit("b", Some(&b)).1);
    limiter.observe(&event("start", "a", &a, "", 1));
    limiter.observe(&event("start", "b", &b, "", 2));
    limiter.observe(&event("end", "a", &a, "seek", 1));
    assert_eq!(count(), 0, "a transient end keeps the slot");
    limiter.observe(&event("start", "a", &a, "", 2));
    limiter.observe(&event("end", "a", &a, "idle", 1));
    assert_eq!(count(), 0, "another viewer still holds a slot");
    limiter.observe(&event("end", "b", &b, "finished", 0));
    assert_eq!(count(), 1, "the last slot is released");
    limiter.observe(&event("end", "b", &b, "finished", 0));
    assert_eq!(count(), 1, "nothing left to release");
}
