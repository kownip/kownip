//! Time to build one segment of a loaded file: an HLS TS segment and an HLS
//! fMP4 segment, each the minimum of many runs after a warm-up. Run with:
//!   VOD_TEST_CORPUS=<corpus> cargo bench -q --bench segment_bench
//! `SEGMENT_BENCH_DIR` and `SEGMENT_BENCH_FILES` (comma-separated names) pick
//! other files, `SEGMENT_BENCH_N` the runs and `SEGMENT_BENCH_SEGMENT` the
//! segment number (default 3), `SEGMENT_BENCH_KINDS` the kinds (`ts,fmp4`).
use std::sync::Arc;
use std::time::{Duration, Instant};
use vod::httpx::{Engine, Request};
use vod::source::DirSource;

fn main() {
    let dir = std::env::var("SEGMENT_BENCH_DIR")
        .or_else(|_| std::env::var("VOD_TEST_CORPUS"))
        .expect("SEGMENT_BENCH_DIR or VOD_TEST_CORPUS");
    let files = std::env::var("SEGMENT_BENCH_FILES").unwrap_or("avc_aac.mp4,avc_aac.mkv".into());
    let runs: u32 = env_number("SEGMENT_BENCH_N", 200);
    let segment: u32 = env_number("SEGMENT_BENCH_SEGMENT", 3);
    let kinds = std::env::var("SEGMENT_BENCH_KINDS").unwrap_or("ts,fmp4".into());
    let engine = Arc::new(Engine::new(Arc::new(DirSource::new(dir)), 4000).unwrap());
    for name in files.split(',') {
        for (kind, path) in [
            ("ts", format!("/hls/{name}/seg-{segment}-v1-a1.ts")),
            ("fmp4", format!("/hlsfmp4/{name}/seg-{segment}-v1-a1.m4s")),
        ] {
            if !kinds.split(',').any(|k| k == kind) {
                continue;
            }
            let request = Request {
                method: "GET".into(),
                path,
                ..Default::default()
            };
            let first = engine.handle_request(&request);
            assert_eq!(first.status, 200, "{name} {kind}: {:?}", first.status_error);
            let mut best = Duration::MAX;
            let mut total = Duration::ZERO;
            for _ in 0..runs {
                let start = Instant::now();
                let response = engine.handle_request(&request);
                let took = start.elapsed();
                assert_eq!(response.body.len(), first.body.len());
                best = best.min(took);
                total += took;
            }
            println!(
                "{name:<32} {kind:<5} {:>9} bytes  min {:>8.1} us  mean {:>8.1} us",
                first.body.len(),
                best.as_secs_f64() * 1e6,
                total.as_secs_f64() * 1e6 / runs as f64,
            );
        }
    }
}

fn env_number(name: &str, default: u32) -> u32 {
    std::env::var(name)
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(default)
}
