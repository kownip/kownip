//! The three index benchmarks from internal/httpx/index_bench_test.go, for the
//! performance gate. Run with:
//!   VOD_TEST_CORPUS=<corpus> cargo bench -q -p vod --bench index_bench
use std::sync::Arc;
use std::time::Instant;
use vod::httpx::{decode_index, encode_index, Engine};
use vod::source::DirSource;

fn main() {
    let corpus = std::env::var("VOD_TEST_CORPUS").expect("VOD_TEST_CORPUS");
    let mut names: Vec<String> = std::fs::read_dir(&corpus)
        .expect("corpus")
        .flatten()
        .filter_map(|e| {
            let p = e.path();
            (p.extension().map(|x| x == "mkv").unwrap_or(false))
                .then(|| p.file_name().unwrap().to_string_lossy().into_owned())
        })
        .collect();
    names.sort();
    let n = std::env::var("BENCH_N")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(50u32);
    for name in names {
        let engine = Arc::new(Engine::new(Arc::new(DirSource::new(corpus.clone())), 4000).unwrap());
        let lease = match engine.load_asset(&vod::context::Context::background(), &name) {
            Ok(l) => l,
            Err(e) => {
                eprintln!("{}: cold parse failed: {}", name, e.message());
                continue;
            }
        };
        let asset = lease.asset();
        let blob = match encode_index(asset) {
            Ok(b) => b,
            Err(e) => {
                eprintln!("{}: encode: {}", name, e.message());
                continue;
            }
        };
        let start = Instant::now();
        for _ in 0..n {
            encode_index(asset).unwrap();
        }
        let enc = start.elapsed().as_nanos() as f64 / n as f64;
        let start = Instant::now();
        for _ in 0..n {
            decode_index(&blob).unwrap();
        }
        let dec = start.elapsed().as_nanos() as f64 / n as f64;
        drop(lease);
        drop(engine);

        // Warm start: store the blob in SQLite, then load it from a fresh engine.
        let tmp = tempfile::tempdir().unwrap();
        let db = Arc::new(vod::database::Database::sqlite(tmp.path().join("i.db")).unwrap());
        let store = Arc::new(vod::indexstore::Store::new(db).unwrap());
        let mut cold = Engine::new(Arc::new(DirSource::new(corpus.clone())), 4000).unwrap();
        cold.set_index_store(store.clone());
        if cold
            .load_asset(&vod::context::Context::background(), &name)
            .is_ok()
        {
            cold.flush_index_writes();
        }
        let mut warm = Engine::new(Arc::new(DirSource::new(corpus.clone())), 4000).unwrap();
        warm.set_index_store(store);
        let start = Instant::now();
        for _ in 0..n {
            // A cold memory tier, so the loop measures the persistent path.
            warm.invalidate(&name);
            let _ = warm.load_asset(&vod::context::Context::background(), &name);
        }
        let wl = start.elapsed().as_nanos() as f64 / n as f64;
        println!(
            "{:<24} encode {:>10.0} ns/op  decode {:>10.0} ns/op  warm {:>10.0} ns/op  blob {}",
            name,
            enc,
            dec,
            wl,
            blob.len()
        );
    }
}
