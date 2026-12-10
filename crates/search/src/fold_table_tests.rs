//! The search fold of every Unicode scalar value, against a checked-in table.
//!
//! `tests/fixtures/search-fold.txt` lists each scalar value that `fold` changes,
//! as `<code point hex> <folded utf-8 hex>`. A value that is not listed folds to
//! itself. A change here changes what the search index holds, so it needs a new
//! `SCHEMA_VERSION`.

use std::fmt::Write as _;

use super::normalize::fold;

#[test]
fn fold_table_matches_the_checked_in_file() {
    let mut table = String::new();
    for c in '\0'..=char::MAX {
        let input = c.to_string();
        let folded = fold(&input);
        if folded != input {
            writeln!(table, "{:X} {}", c as u32, hex::encode(folded)).expect("write");
        }
    }
    moss_platform::golden::check(
        concat!(env!("CARGO_MANIFEST_DIR"), "/../.."),
        "search-fold.txt",
        &table,
    );
}
