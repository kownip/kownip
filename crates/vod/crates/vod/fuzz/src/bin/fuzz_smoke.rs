//! Stable-toolchain fuzz smoke driver.
//!
//! `cargo fuzz run FuzzMP4` is the real thing (coverage-guided libFuzzer) and
//! needs nightly. This binary runs the same seed corpus and the same property
//! functions through a deterministic mutator, so a boring `cargo run` in CI or
//! on a stable toolchain still exercises every target.
//!
//!   cargo run --release --bin fuzz_smoke -- [iterations] [target]
//!
//! Environment: `VOD_FUZZ_ITERS` (default 20000 per target),
//! `VOD_FUZZ_SEED` (u64, default 0x5eed), `VOD_FUZZ_FAIL_DIR` (default
//! `target/fuzz-failures`). Exits non-zero and writes the offending input when
//! a property fails.

use std::time::Instant;

const DEFAULT_ITERS: u64 = 20_000;
const MAX_INPUT: usize = 256 * 1024;

fn main() {
    let mut args = std::env::args().skip(1);
    let mut iterations = std::env::var("VOD_FUZZ_ITERS")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(DEFAULT_ITERS);
    let mut only: Option<String> = None;
    let mut write_seeds: Option<String> = None;
    let mut positional = Vec::new();
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--write-seeds" => {
                write_seeds = Some(args.next().unwrap_or_else(|| {
                    eprintln!("--write-seeds needs a directory");
                    std::process::exit(2);
                }));
            }
            other => positional.push(other.to_string()),
        }
    }
    if let Some(first) = positional.first() {
        if let Ok(n) = first.parse() {
            iterations = n;
            if let Some(target) = positional.get(1) {
                only = Some(target.clone());
            }
        } else {
            only = Some(first.clone());
        }
    }
    if let Some(dir) = write_seeds {
        write_generated_seeds(&dir);
        return;
    }

    let seed = std::env::var("VOD_FUZZ_SEED")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(0x5eed_u64);
    let fail_dir =
        std::env::var("VOD_FUZZ_FAIL_DIR").unwrap_or_else(|_| "target/fuzz-failures".into());
    let targets: Vec<&str> = match only.as_deref() {
        Some(name) => {
            if !vod_fuzz::TARGETS.contains(&name) {
                eprintln!("unknown target {name}; want one of {:?}", vod_fuzz::TARGETS);
                std::process::exit(2);
            }
            vec![name]
        }
        None => vod_fuzz::TARGETS.to_vec(),
    };

    let mut failed = false;
    for (index, target) in targets.iter().enumerate() {
        let seeds = vod_fuzz::seeds(target);
        if seeds.is_empty() {
            eprintln!("{target}: no seeds under seeds/{target}/");
            failed = true;
            continue;
        }
        let start = Instant::now();
        // Every seed runs unchanged first, exactly like `cargo fuzz run`
        // replays its corpus before it mutates anything.
        for (i, seed) in seeds.iter().enumerate() {
            if let Err(error) = vod_fuzz::check(target, seed) {
                fail(target, &fail_dir, i as u64, seed, &error);
                failed = true;
            }
        }
        let mut rng = Rng::new(seed ^ (index as u64).wrapping_mul(0x9e37_79b9_7f4a_7c15));
        let mut max_seen = seeds.iter().map(Vec::len).max().unwrap_or(0);
        for i in 0..iterations {
            let base = &seeds[(rng.next() as usize) % seeds.len()];
            let input = mutate(&mut rng, base, &seeds);
            max_seen = max_seen.max(input.len());
            if let Err(error) = vod_fuzz::check(target, &input) {
                fail(target, &fail_dir, i, &input, &error);
                failed = true;
                break;
            }
        }
        let elapsed = start.elapsed();
        println!(
            "{target}: {} seeds + {} mutations, max {} bytes, {:.2}s ({:.0} exec/s)",
            seeds.len(),
            iterations,
            max_seen,
            elapsed.as_secs_f64(),
            iterations as f64 / elapsed.as_secs_f64().max(1e-9)
        );
    }
    if failed {
        std::process::exit(1);
    }
}

fn fail(target: &str, dir: &str, iteration: u64, input: &[u8], error: &str) {
    eprintln!("{target}: FAILED at case {iteration}: {error}");
    let dir = std::path::Path::new(dir);
    if std::fs::create_dir_all(dir).is_ok() {
        let hash = fnv1a(input);
        let path = dir.join(format!("{target}-{hash:016x}.bin"));
        if std::fs::write(&path, input).is_ok() {
            eprintln!("{target}: wrote {}", path.display());
        }
    }
}

fn fnv1a(data: &[u8]) -> u64 {
    let mut hash = 0xcbf2_9ce4_8422_2325u64;
    for byte in data {
        hash ^= *byte as u64;
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    hash
}

fn write_generated_seeds(dir: &str) {
    for target in vod_fuzz::TARGETS {
        let seeds = vod_fuzz::generated_seeds(target);
        if seeds.is_empty() {
            continue;
        }
        let out = std::path::Path::new(dir).join(target);
        if let Err(error) = std::fs::create_dir_all(&out) {
            eprintln!("{}: {error}", out.display());
            std::process::exit(1);
        }
        for (i, seed) in seeds.iter().enumerate() {
            let path = out.join(format!("generated_{i}"));
            if let Err(error) = std::fs::write(&path, seed) {
                eprintln!("{}: {error}", path.display());
                std::process::exit(1);
            }
        }
        println!(
            "{target}: wrote {} generated seeds to {}",
            seeds.len(),
            out.display()
        );
    }
}

/// xorshift64* — deterministic, no dependency, good enough for a smoke sweep.
struct Rng(u64);
impl Rng {
    fn new(seed: u64) -> Self {
        Rng(if seed == 0 {
            0x9e37_79b9_7f4a_7c15
        } else {
            seed
        })
    }
    fn next(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x >> 12;
        x ^= x << 25;
        x ^= x >> 27;
        self.0 = x;
        x.wrapping_mul(0x2545_f491_4f6c_dd1d)
    }
    fn below(&mut self, n: usize) -> usize {
        if n == 0 {
            0
        } else {
            (self.next() % n as u64) as usize
        }
    }
}

fn mutate(rng: &mut Rng, base: &[u8], corpus: &[Vec<u8>]) -> Vec<u8> {
    let mut out = base.to_vec();
    let rounds = 1 + rng.below(4);
    for _ in 0..rounds {
        if out.len() > MAX_INPUT {
            out.truncate(MAX_INPUT);
        }
        match rng.below(8) {
            0 | 1 => {
                if !out.is_empty() {
                    let i = rng.below(out.len());
                    out[i] ^= 1 << rng.below(8);
                }
            }
            2 => {
                if !out.is_empty() {
                    let i = rng.below(out.len());
                    out[i] = rng.next() as u8;
                }
            }
            3 => {
                let at = rng.below(out.len() + 1);
                let n = 1 + rng.below(32);
                let mut bytes = Vec::with_capacity(n);
                for _ in 0..n {
                    bytes.push(rng.next() as u8);
                }
                out.splice(at..at, bytes);
            }
            4 => {
                if !out.is_empty() {
                    let at = rng.below(out.len());
                    let n = 1 + rng.below((out.len() - at).min(64));
                    out.drain(at..at + n);
                }
            }
            5 => {
                if out.len() > 1 {
                    let at = 1 + rng.below(out.len() - 1);
                    out.truncate(at);
                }
            }
            6 => {
                let other = &corpus[rng.below(corpus.len())];
                if !other.is_empty() {
                    let at = rng.below(out.len() + 1);
                    let from = rng.below(other.len());
                    let n = 1 + rng.below((other.len() - from).min(4096));
                    out.splice(at..at, other[from..from + n].iter().copied());
                }
            }
            _ => {
                if !out.is_empty() {
                    let at = rng.below(out.len());
                    let n = 1 + rng.below((out.len() - at).min(64));
                    let chunk = out[at..at + n].to_vec();
                    let to = rng.below(out.len() + 1);
                    out.splice(to..to, chunk);
                }
            }
        }
    }
    out.truncate(MAX_INPUT);
    out
}
