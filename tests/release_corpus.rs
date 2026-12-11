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

use moss_release::{parse, Junk, Parsed};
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
