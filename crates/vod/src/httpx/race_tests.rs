//! Port of `internal/hardening/race_test.go`'s `TestConcurrentRangedRequests`.
//!
//! Serves overlapping and duplicate ranged requests concurrently through the
//! real engine path, full re-parses of the shared input bytes, and per-request
//! MKV readers over one buffer. Every concurrent response must be byte-identical
//! to its single-threaded baseline; the cache must hold one asset per file.
use super::Route;

fn corpus() -> Option<std::path::PathBuf> {
    std::env::var_os("VOD_TEST_CORPUS").map(std::path::PathBuf::from)
}

struct Job {
    uri: &'static str,
    is_init: bool,
    route: Route,
    base_sum: Vec<u8>,
}
