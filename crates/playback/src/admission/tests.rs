//! The admission limiter tests, ported from
//! `internal/playback/admission/admission_test.go`.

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
        id: moss_vodengine::Id::new(id),
        spec: spec.clone(),
        reason: reason.to_string(),
        running,
        ..TranscodeEvent::default()
    }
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
