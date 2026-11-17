//! Folding parity against Go, for every Unicode scalar value.
//!
//! `parity/fixtures/search-fold.txt` lists every scalar value whose Go `fold`
//! differs from the input as `<code point hex> <folded utf-8 hex>`, one per
//! line; `search-fold.txt.sha256` holds the SHA-256 of Go's *full* table, one
//! `<cp hex>\t<folded utf-8 hex>` line per scalar including the unchanged ones,
//! so a port proves it matches every code point instead of only the ones it
//! noticed. The files were written by `parity/gotools/folddump`, which calls
//! Go's own unexported `fold` through `//go:linkname`; they are read-only.

use std::collections::HashMap;

use sha2::{Digest as _, Sha256};

use super::normalize::fold;

/// The fixtures, relative to the crate's own directory.
const FOLD_TABLE: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../parity/fixtures/search-fold.txt"
);
const FOLD_SHA256: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../parity/fixtures/search-fold.txt.sha256"
);

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

struct Fixture {
    /// Code points whose folded form differs from the input, as Go answered.
    differing: HashMap<u32, String>,
    sha256: String,
    scalars: u64,
    differing_count: u64,
}

fn fixture() -> Fixture {
    let raw = std::fs::read_to_string(FOLD_TABLE).expect("read search-fold.txt");
    let mut differing = HashMap::new();
    for line in raw.lines() {
        if line.is_empty() {
            continue;
        }
        let (cp, folded) = line
            .split_once(' ')
            .unwrap_or_else(|| panic!("search-fold.txt: malformed line {line:?}"));
        let cp = u32::from_str_radix(cp, 16).expect("search-fold.txt: code point");
        differing.insert(cp, folded.to_string());
    }
    let summary = std::fs::read_to_string(FOLD_SHA256).expect("read search-fold.txt.sha256");
    // "<sha256>  <n> scalars, <m> differing"
    let parts: Vec<&str> = summary.split_whitespace().collect();
    let sha256 = parts[0].to_string();
    let scalars = parts[1].parse::<u64>().expect("scalar count");
    let differing_count = parts[3].parse::<u64>().expect("differing count");
    Fixture {
        differing,
        sha256,
        scalars,
        differing_count,
    }
}

/// Rebuilds Go's full fold table from the Rust `fold` and compares both the
/// table's SHA-256 and the list of code points that change.
#[test]
fn fold_table_matches_go_for_every_scalar() {
    let fixture = fixture();

    let mut digest = Sha256::new();
    let mut scalars = 0u64;
    let mut differing = 0u64;
    let mut mismatch_count = 0u64;
    let mut mismatches: Vec<String> = Vec::new();

    for cp in 0..=0x10FFFFu32 {
        let Some(c) = char::from_u32(cp) else {
            continue; // surrogates are not scalar values
        };
        let input = c.to_string();
        let folded = fold(&input);
        scalars += 1;
        digest.update(format!("{cp:X}\t{}\n", hex(folded.as_bytes())).as_bytes());

        if folded != input {
            differing += 1;
        }
        let want = fixture
            .differing
            .get(&cp)
            .cloned()
            .unwrap_or_else(|| hex(input.as_bytes()));
        if hex(folded.as_bytes()) != want {
            mismatch_count += 1;
            if mismatches.len() < 40 {
                mismatches.push(format!(
                    "U+{cp:04X}: Go {want:?} ({}), rust {:?} ({})",
                    String::from_utf8_lossy(&unhex(&want)),
                    hex(folded.as_bytes()),
                    folded.escape_debug()
                ));
            }
        }
    }

    let sha256 = hex(&digest.finalize());
    assert!(
        mismatches.is_empty(),
        "{mismatch_count} scalar value(s) fold differently from Go, first {}:\n{}",
        mismatches.len(),
        mismatches.join("\n")
    );
    assert_eq!(scalars, fixture.scalars, "scalar values in Go's table");
    assert_eq!(
        differing, fixture.differing_count,
        "code points whose folded form differs from the input"
    );
    assert_eq!(sha256, fixture.sha256, "sha256 of the full fold table");
}

fn unhex(text: &str) -> Vec<u8> {
    (0..text.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&text[i..i + 2], 16).expect("hex"))
        .collect()
}
