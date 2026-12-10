//! Times the pure text paths of scanning and search. Run with `cargo bench`.
//! A plain `main` (no external harness): it prints nanoseconds per call.

use std::hint::black_box;
use std::time::Instant;

fn time(name: &str, iterations: u32, mut f: impl FnMut()) {
    let start = Instant::now();
    for _ in 0..iterations {
        f();
    }
    let per = start.elapsed().as_nanos() / u128::from(iterations);
    println!("{name:<24} {per:>8} ns/iter");
}

fn main() {
    let path =
        "Movies/The Lord of the Rings - The Return of the King (2003) {edition-Extended}.mkv";
    time("catalog::parse::parse_movie", 100_000, || {
        black_box(moss::catalog::parse::parse_movie(black_box(path)));
    });
    for name in [
        "The.Show.S01E05.2160p.AMZN.WEB-DL.DDP5.1.HDR.H.265-GRP",
        "Blade.Runner.2049.2017.2160p.UHD.BluRay.REMUX.HDR.HEVC.Atmos-EPSiLON",
        "[SubsPlease] Frieren - 05 (1080p) [ABCD1234].mkv",
    ] {
        time("release::parse", 100_000, || {
            black_box(moss::release::parse(black_box(name)));
        });
    }
    time("search::normalize::fold", 100_000, || {
        black_box(moss::search::normalize::fold(black_box(
            "Amélie – Le Fabuleux Destin",
        )));
    });
}
