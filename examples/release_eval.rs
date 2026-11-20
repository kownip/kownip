//! Scores the release parser against a JSONL file of names that Sonarr and
//! Radarr labelled, and writes the disagreements, one file per field.
//!
//! Usage: `cargo run --release --example release_eval -- <corpus.jsonl> [out-dir]`

#[path = "../tests/release_corpus/compare.rs"]
mod compare;

use std::io::Write as _;
use std::time::Instant;

fn main() {
    let mut args = std::env::args().skip(1);
    let file = args
        .next()
        .expect("usage: release_eval <corpus.jsonl> [out-dir]");
    let out = args.next();
    let text = std::fs::read_to_string(&file).expect("read corpus");
    let rows: Vec<serde_json::Value> = text
        .lines()
        .filter_map(|l| serde_json::from_str(l).ok())
        .collect();
    let names: Vec<&str> = rows
        .iter()
        .filter_map(|r| r.get("title").and_then(|t| t.as_str()))
        .collect();
    let start = Instant::now();
    for n in &names {
        std::hint::black_box(moss::release::parse(n));
    }
    let per = start.elapsed().as_nanos() / names.len().max(1) as u128;
    println!("{} names, {per} ns per name", names.len());
    let scores = compare::score_all(&rows);
    for (field, s) in &scores {
        println!(
            "{field:<20} {:>7}/{:<7} {:6.2}%",
            s.agreed,
            s.checked,
            s.rate() * 100.0
        );
        if let Some(dir) = &out {
            std::fs::create_dir_all(dir).ok();
            let path = format!("{dir}/miss_{}.tsv", field.replace(['(', ')'], "_"));
            let mut f = std::fs::File::create(path).expect("write");
            for m in &s.misses {
                writeln!(f, "{m}").ok();
            }
        }
    }
}
