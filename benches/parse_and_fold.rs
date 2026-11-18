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
    time("scan::parse_movie", 100_000, || {
        black_box(moss::scan::parse_movie(black_box(path)));
    });
    time("search::normalize::fold", 100_000, || {
        black_box(moss::search::normalize::fold(black_box(
            "Amélie – Le Fabuleux Destin",
        )));
    });
}
