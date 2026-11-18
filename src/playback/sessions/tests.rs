//! The session registry tests, ported from
//! `internal/playback/sessions/sessions_test.go`.

use super::*;

const TEST_IDLE: i64 = 30;
const TEST_DROP: i64 = 300;

fn t0() -> Timestamp {
    // 2026-10-29T12:00:00Z
    Timestamp(1_793_275_200_000)
}

fn new_registry() -> Registry {
    Registry::new(secs(TEST_IDLE), secs(TEST_DROP))
}

fn secs(n: i64) -> Duration {
    Duration(n * 1_000_000_000)
}

fn start_at(registry: &Registry, now: Timestamp, mode: &str) -> String {
    registry
        .start(
            Session {
                user: User {
                    id: "local".to_string(),
                    name: "local".to_string(),
                },
                item: Item {
                    id: "movie-1".to_string(),
                    kind: "movie".to_string(),
                    title: "Alien".to_string(),
                    year: 1979,
                    ..Item::default()
                },
                file_id: "file-1".to_string(),
                mode: mode.to_string(),
                expires_at: now.add(secs(3600)),
                ..Session::default()
            },
            now,
        )
        .expect("start")
}

#[test]
fn start_assigns_id_and_times() {
    let registry = new_registry();
    let id = start_at(&registry, t0(), "remux");
    assert_eq!(id.len(), 32, "id {id:?}: want 32 hex chars");
    let other = start_at(&registry, t0(), "remux");
    assert_ne!(id, other, "two sessions share an id");

    let views = registry.snapshot(t0());
    assert_eq!(views.len(), 2);
    let view = &views[0];
    assert_eq!(view.session.started_at, t0());
    assert_eq!(view.session.last_seen_at, t0());
    assert_eq!(view.session.item.title, "Alien");
    assert_eq!(view.session.user.id, "local");
    assert_eq!(view.session.file_id, "file-1");
}

#[test]
fn lifecycle_by_gap() {
    // (name, after seconds, listed, idle)
    let cases = [
        ("fresh", 0, true, false),
        ("just under idle", TEST_IDLE - 1, true, false),
        ("idle at the gap", TEST_IDLE, true, true),
        ("idle before drop", TEST_DROP - 1, true, true),
        ("dropped at the gap", TEST_DROP, false, false),
    ];
    for (name, after, want_listed, want_idle) in cases {
        let registry = new_registry();
        start_at(&registry, t0(), "remux");
        let views = registry.snapshot(t0().add(secs(after)));
        assert_eq!(views.len() == 1, want_listed, "{name}");
        if want_listed {
            assert_eq!(views[0].idle, want_idle, "{name}");
        }
    }
}

#[test]
fn touch_keeps_session_active() {
    let registry = new_registry();
    let id = start_at(&registry, t0(), "remux");

    let at = t0().add(secs(TEST_IDLE));
    assert!(registry.touch(&id, at), "touch of a live session");
    let views = registry.snapshot(at);
    assert!(!views[0].idle);
    assert_eq!(views[0].session.last_seen_at, at);
}

#[test]
fn touch_revives_dropped_session() {
    let registry = new_registry();
    let id = start_at(&registry, t0(), "remux");

    let paused = t0().add(secs(TEST_DROP + 60));
    assert_eq!(registry.snapshot(paused).len(), 0, "dropped session listed");
    assert!(registry.touch(&id, paused), "touch before link expiry");
    assert_eq!(registry.snapshot(paused).len(), 1, "revived session listed");
}

#[test]
fn link_expiry_removes_session() {
    let registry = new_registry();
    let id = start_at(&registry, t0(), "transcode");

    let expiry = t0().add(secs(3600));
    // Keep the session fresh so only the link expiry can end it.
    assert!(registry.touch(&id, expiry.sub(secs(1))));
    assert_eq!(registry.snapshot(expiry.sub(secs(1))).len(), 1);
    assert_eq!(registry.snapshot(expiry).len(), 0);
    assert!(!registry.touch(&id, expiry), "touch after link expiry");
}

#[test]
fn readers_hide_expired_sessions_without_a_sweep() {
    // Profile P5: the sweep runs at most once a second, so every reader must
    // treat an expired session as absent itself. Here the expired session is
    // still in the map when the readers are asked.
    let registry = new_registry();
    let id = start_at(&registry, t0(), "transcode");
    let expiry = t0().add(secs(3600));
    assert!(registry.touch(&id, expiry.sub(secs(1))));
    // A start one second before the check sets the sweep clock, so the pass is
    // not due yet.
    let live = start_at(&registry, expiry.sub(secs(1)), "remux");
    let now = expiry.add(Duration(500 * 1_000_000));

    assert_eq!(
        registry
            .inner
            .lock()
            .expect("sessions: lock")
            .sessions
            .len(),
        2,
        "the expired session is still held: the sweep is rate-limited"
    );
    let views = registry.snapshot(now);
    assert_eq!(views.len(), 1, "an expired session is not listed");
    assert_eq!(views[0].session.id, live, "the listed copy carries its id");
    assert_eq!(registry.counts(now), (1, 0), "counts skip the expired one");
    assert!(!registry.touch(&id, now), "touch after link expiry");
    // Bytes for an expired session are ignored the way they are for an
    // unknown one: nothing observes them.
    registry.add_bytes(&id, 10, now);
    assert_eq!(registry.snapshot(now).len(), 1);
    // Once the pass is due it drops the entry, and no answer changes.
    let later = now.add(secs(1));
    assert_eq!(registry.snapshot(later).len(), 1);
    assert_eq!(
        registry
            .inner
            .lock()
            .expect("sessions: lock")
            .sessions
            .len(),
        1,
        "the sweep dropped the expired session"
    );
}

#[test]
fn touch_unknown_and_bytes() {
    let registry = new_registry();
    assert!(!registry.touch("missing", t0()));
    registry.add_bytes("missing", 10, t0()); // must not panic

    let id = start_at(&registry, t0(), "remux");
    registry.add_bytes(&id, 100, t0());
    registry.add_bytes(&id, 23, t0());
    assert_eq!(registry.snapshot(t0())[0].session.bytes, 123);
}

#[test]
fn snapshot_newest_first() {
    let registry = new_registry();
    let older = start_at(&registry, t0(), "remux");
    let newer = start_at(&registry, t0().add(secs(1)), "remux");

    let views = registry.snapshot(t0().add(secs(1)));
    assert_eq!(views.len(), 2);
    assert_eq!(views[0].session.id, newer);
    assert_eq!(views[1].session.id, older);
}

#[test]
fn snapshot_empty_is_not_nil() {
    assert_eq!(new_registry().snapshot(t0()).len(), 0);
}

#[test]
fn counts() {
    // (name, modes, after seconds, active, transcodes)
    let cases: [(&str, &[&str], i64, usize, usize); 4] = [
        ("none", &[], 0, 0, 0),
        ("remux and transcode", &["remux", "transcode"], 0, 2, 1),
        ("idle still counts", &["transcode"], TEST_IDLE, 1, 1),
        (
            "dropped does not count",
            &["transcode", "remux"],
            TEST_DROP,
            0,
            0,
        ),
    ];
    for (name, modes, after, want_active, want_transcodes) in cases {
        let registry = new_registry();
        for mode in modes {
            start_at(&registry, t0(), mode);
        }
        let (active, transcodes) = registry.counts(t0().add(secs(after)));
        assert_eq!(
            (active, transcodes),
            (want_active, want_transcodes),
            "{name}"
        );
    }
}

#[test]
fn bitrate_window() {
    // (name, samples as (offset seconds, bytes), snapshot at, want bps)
    #[allow(clippy::type_complexity)]
    let cases: [(&str, Vec<(i64, u64)>, i64, i64); 4] = [
        ("no bytes", vec![], 0, 0),
        // 1250 B = 10 kbit over 10 s = 1 kbit/s
        ("one second of bytes", vec![(0, 1250)], 0, 1000),
        (
            "bytes older than the window are gone",
            vec![(0, 1250), (10, 2500)],
            10,
            2000,
        ),
        ("same second accumulates", vec![(0, 500)], 0, 1000),
    ];
    for (name, samples, at, want) in cases {
        let registry = new_registry();
        let id = start_at(&registry, t0(), "remux");
        for (offset, bytes) in samples {
            registry.add_bytes(&id, bytes, t0().add(secs(offset)));
        }
        if name == "same second accumulates" {
            registry.add_bytes(&id, 750, Timestamp(t0().0 + 400));
        }
        let got = registry.snapshot(t0().add(secs(at)))[0].bitrate_bps;
        assert_eq!(got, Some(want), "{name}");
    }
}

#[test]
fn bitrate_nil_when_idle() {
    let registry = new_registry();
    let id = start_at(&registry, t0(), "remux");
    registry.add_bytes(&id, 1250, t0());
    let view = &registry.snapshot(t0().add(secs(TEST_IDLE)))[0];
    assert!(view.idle);
    assert_eq!(view.bitrate_bps, None);
    let view = &registry.snapshot(t0())[0];
    assert!(!view.idle);
    assert!(view.bitrate_bps.is_some());
}

#[test]
fn bitrate_keeps_bounded_window() {
    let registry = new_registry();
    let id = start_at(&registry, t0(), "remux");
    for i in 0..1000 {
        registry.add_bytes(&id, 1, Timestamp(t0().0 + i * 100));
    }
    let inner = registry.inner.lock().expect("lock");
    let samples = inner.sessions[&id].window.len();
    assert!(
        samples <= RATE_WINDOW_MS as usize / 1000 + 1,
        "window holds {samples} samples"
    );
}

#[test]
fn start_keeps_facts() {
    let registry = new_registry();
    let id = registry
        .start(
            Session {
                mode: "transcode".to_string(),
                protocol: "hls".to_string(),
                packager: "fmp4".to_string(),
                duration_ms: 5_400_000,
                video: Some(Video {
                    codec: "hevc".to_string(),
                    width: 3840,
                    height: 2160,
                }),
                audio: Some(Audio {
                    codec: "aac".to_string(),
                    channels: 6,
                    language: "eng".to_string(),
                }),
                output: Some(Output {
                    video_codec: "h264".to_string(),
                    max_height: 720,
                    bitrate_bps: 4_000_000,
                }),
                expires_at: t0().add(secs(3600)),
                ..Session::default()
            },
            t0(),
        )
        .expect("start");
    let got = &registry.snapshot(t0())[0].session;
    assert_eq!(got.id, id);
    assert_eq!(got.protocol, "hls");
    assert_eq!(got.packager, "fmp4");
    assert_eq!(got.duration_ms, 5_400_000);
    assert_eq!(
        got.video,
        Some(Video {
            codec: "hevc".to_string(),
            width: 3840,
            height: 2160
        })
    );
    assert_eq!(
        got.audio,
        Some(Audio {
            codec: "aac".to_string(),
            channels: 6,
            language: "eng".to_string()
        })
    );
    assert_eq!(
        got.output,
        Some(Output {
            video_codec: "h264".to_string(),
            max_height: 720,
            bitrate_bps: 4_000_000
        })
    );
}
