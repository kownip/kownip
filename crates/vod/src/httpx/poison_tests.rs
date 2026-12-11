//! A panic while a request holds a lock or a mark of running work (V-R1):
//! the next request on the same file is answered, and answered in time.
use super::*;
use crate::poison::hooks;
use std::{
    panic::{catch_unwind, AssertUnwindSafe},
    sync::{mpsc, Arc},
    time::Duration,
};

fn corpus() -> Option<String> {
    std::env::var_os("VOD_TEST_CORPUS").map(|c| c.to_string_lossy().into_owned())
}

fn engine(root: &str, cues_min_size: u64) -> Arc<Engine> {
    let source = crate::source::DirSource::new(root.to_string());
    let mut engine = Engine::new(Arc::new(source), 4000).unwrap();
    engine.set_mkv_cues_min_size(cues_min_size);
    Arc::new(engine)
}

fn get(engine: &Arc<Engine>, path: &str) -> Response {
    engine.handle_request(&Request {
        method: "GET".into(),
        path: path.into(),
        ..Default::default()
    })
}

/// Panic at `site` in one request, then ask again from another thread: the
/// answer must come within the time limit (a stale mark made it wait for
/// ever) and be the segment.
fn next_request_is_answered(engine: &Arc<Engine>, path: &str, site: &'static str) {
    hooks::arm(site);
    let panicked = catch_unwind(AssertUnwindSafe(|| get(engine, path))).is_err();
    assert!(panicked, "the hook at {site} did not fire");
    let (tx, rx) = mpsc::channel();
    let (engine, path_owned) = (engine.clone(), path.to_string());
    std::thread::spawn(move || {
        let _ = tx.send(get(&engine, &path_owned));
    });
    let response = rx
        .recv_timeout(Duration::from_secs(30))
        .unwrap_or_else(|_| panic!("{path}: no answer after a panic at {site}"));
    assert_eq!(response.status, 200, "{path} after a panic at {site}");
    assert!(!response.body.is_empty());
}

// The whole-file load parses the frames under the metadata lock. The panic
// ends the load (the shared flight of every request for the file): its
// result must be published, or the next request joins a flight that never
// ends.
#[test]
fn a_panic_in_a_whole_file_load() {
    let Some(root) = corpus() else { return };
    let engine = engine(&root, u64::MAX);
    next_request_is_answered(
        &engine,
        "/hls/avc_aac.mkv/seg-2-v1-a1.ts",
        "mkv frame parse",
    );
}

// A Cues-loaded asset stays cached while its windows are read: a window read
// that panics must not leave its "running" mark, and a panic under the
// window-state lock must not leave the asset unusable.
#[test]
fn a_panic_in_a_cues_window_read() {
    let Some(root) = corpus() else { return };
    let engine = engine(&root, 0);
    let path = "/hls/avc_aac.mkv/seg-2-v1-a1.ts";
    next_request_is_answered(&engine, path, "mkv window read");
    // The window is now among the recent ones; another segment reads anew.
    next_request_is_answered(
        &engine,
        "/hls/avc_aac.mkv/seg-1-v1-a1.ts",
        "mkv window harvest",
    );
    let again = get(&engine, path);
    assert_eq!(again.status, 200);
}
