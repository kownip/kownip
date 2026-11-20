//! The release name parser against three sets:
//!
//! - `release_corpus/hand.jsonl`: edge cases with exact expectations, checked
//!   by hand. Every one must pass.
//! - `release_corpus/arr.jsonl`: a stratified sample of real names from the
//!   history and files of a Sonarr and a Radarr install, labelled by those
//!   apps. Labels are sometimes wrong (a
//!   quality set by hand at import, a scene numbering map), so each field
//!   must agree at a fixed rate, not always.
//! - random and very long input: no panic, time stays linear.

#[path = "release_corpus/compare.rs"]
mod compare;

use std::time::Instant;

use moss::release::{parse, Junk, Parsed};
use serde_json::{json, Value};

fn load(name: &str) -> Vec<Value> {
    let path = format!("{}/tests/release_corpus/{name}", env!("CARGO_MANIFEST_DIR"));
    let text = std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("read {path}: {e}"));
    text.lines()
        .filter(|l| !l.trim().is_empty())
        .map(|l| serde_json::from_str(l).unwrap_or_else(|e| panic!("{path}: {e}: {l}")))
        .collect()
}

/// The fields a hand case can name, as JSON.
fn fields(p: &Parsed) -> Value {
    let e = &p.episodes;
    json!({
        "title": p.title,
        "alt_titles": p.alt_titles,
        "year": p.year,
        "seasons": e.seasons,
        "episodes": e.episodes,
        "absolute": e.absolute,
        "air_date": e.air_date.map(|(y, m, d)| format!("{y:04}-{m:02}-{d:02}")),
        "part": e.part,
        "full_season": e.full_season,
        "complete": e.complete,
        "resolution": p.resolution,
        "quality": p.quality.name(),
        "codec": p.codec,
        "bit_depth": p.bit_depth,
        "hdr": p.hdr,
        "audio": p.audio,
        "channels": p.channels,
        "service": p.service,
        "languages": p.languages,
        "multi": p.multi,
        "dual": p.dual,
        "edition": p.edition,
        "version": p.revision.version,
        "real": p.revision.real,
        "repack": p.revision.repack,
        "group": p.group,
        "imdb": p.imdb,
        "tmdb": p.tmdb,
        "hardcoded_subs": p.hardcoded_subs,
        "extension": p.extension,
        "junk": p.junk.map(|j| match j {
            Junk::Empty => "Empty",
            Junk::Obfuscated => "Obfuscated",
            Junk::Password => "Password",
        }),
    })
}

#[test]
fn hand_checked_cases() {
    let cases = load("hand.jsonl");
    assert!(cases.len() >= 100, "hand cases: {}", cases.len());
    let mut failures = Vec::new();
    for case in &cases {
        let name = case["name"].as_str().expect("name");
        let got = fields(&parse(name));
        for (key, want) in case["expect"].as_object().expect("expect") {
            let have = got
                .get(key)
                .unwrap_or_else(|| panic!("unknown field {key}"));
            if have != want {
                failures.push(format!("{name}\n    {key}: want {want}, got {have}"));
            }
        }
    }
    assert!(
        failures.is_empty(),
        "{} failures:\n{}",
        failures.len(),
        failures.join("\n")
    );
}

/// Minimum agreement with the arr labels, per field. Measured on the sample
/// and set a little below, so a regression fails.
const FLOORS: &[(&str, f64)] = &[
    ("quality", 0.975),
    ("quality(file)", 0.955),
    ("episodes(history)", 0.99),
    ("group", 0.965),
    ("revision", 0.993),
    ("not-junk", 0.99),
    ("title(history)", 0.965),
    ("title(movie)", 0.92),
    ("year(movie)", 0.98),
];

#[test]
fn agrees_with_sonarr_and_radarr() {
    let rows = load("arr.jsonl");
    assert!(rows.len() >= 5000, "arr rows: {}", rows.len());
    let scores = compare::score_all(&rows);
    let mut report = String::new();
    let mut failed = false;
    for (field, floor) in FLOORS {
        let Some(s) = scores.get(field) else { continue };
        let line = format!(
            "{field:<20} {:>6}/{:<6} {:6.2}% (floor {:.1}%)\n",
            s.agreed,
            s.checked,
            s.rate() * 100.0,
            floor * 100.0
        );
        report.push_str(&line);
        if s.rate() < *floor {
            failed = true;
            for m in s.misses.iter().take(15) {
                report.push_str(&format!("    {m}\n"));
            }
        }
    }
    assert!(!failed, "agreement below floor:\n{report}");
}

/// A small deterministic generator (xorshift), so the test needs no crate.
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }
    fn pick<'a>(&mut self, xs: &[&'a str]) -> &'a str {
        xs[(self.next() % xs.len() as u64) as usize]
    }
}

const PIECES: &[&str] = &[
    "S01",
    "E05",
    "S01E05",
    "-",
    ".",
    " ",
    "_",
    "[",
    "]",
    "(",
    ")",
    "{",
    "}",
    "1080p",
    "2160p",
    "x264",
    "WEB",
    "DL",
    "WEB-DL",
    "BluRay",
    "REMUX",
    "DTS",
    "HD",
    "MA",
    "5",
    "1",
    "7.1",
    "DDP5",
    "H",
    "264",
    "2019",
    "1999",
    "12",
    "05",
    "v2",
    "AKA",
    "Season",
    "Complete",
    "Part",
    "of",
    "tt0133093",
    "tmdb",
    "REAL",
    "PROPER",
    "REPACK",
    "GRP",
    "The",
    "Show",
    "é",
    "字幕",
    "【",
    "】",
    "/",
    "\\",
    "\"",
    "@",
    "p0801",
    "yEnc",
    "password",
    "-Obfuscated",
    "[rarbg]",
    "www.",
    ".com",
    "0",
    "9999",
    "Ep",
    "1x05",
    "2024.05.12",
    "MULTi",
    "FRENCH",
    "HDR10+",
    "\u{0}",
    "\t",
    "~",
    "+",
    "'",
];

#[test]
fn random_input_does_not_panic() {
    let mut rng = Rng(0x9e37_79b9_7f4a_7c15);
    for _ in 0..20_000 {
        let n = (rng.next() % 30) as usize;
        let mut s = String::new();
        for _ in 0..n {
            s.push_str(rng.pick(PIECES));
        }
        let _ = parse(&s);
        // Random bytes too, made valid UTF-8 the lossy way.
        let bytes: Vec<u8> = (0..(rng.next() % 64)).map(|_| rng.next() as u8).collect();
        let _ = parse(&String::from_utf8_lossy(&bytes));
    }
}

#[test]
fn long_input_stays_linear() {
    let unit = "The.Show.S01E05.2160p.AMZN.WEB-DL.DDP5.1.HDR.H.265-GRP.";
    let small: String = unit.repeat(100);
    let large: String = unit.repeat(10_000);
    let t = Instant::now();
    let _ = parse(&small);
    let small_time = t.elapsed();
    let t = Instant::now();
    let _ = parse(&large);
    let large_time = t.elapsed();
    // 100 times the input may take at most about 100 times as long (with
    // room for noise); a quadratic step would take 10 000 times.
    assert!(
        large_time <= small_time * 1_000 + std::time::Duration::from_millis(50),
        "small {small_time:?}, large {large_time:?}"
    );
    let dashes = "-".repeat(200_000);
    let brackets = "[".repeat(100_000) + &"]".repeat(100_000);
    let digits = "1.".repeat(100_000);
    for s in [dashes, brackets, digits] {
        let t = Instant::now();
        let _ = parse(&s);
        assert!(
            t.elapsed().as_secs() < 2,
            "{:?} for {} bytes",
            t.elapsed(),
            s.len()
        );
    }
}
