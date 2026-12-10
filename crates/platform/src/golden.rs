//! Golden files: output of moss itself, checked in under `tests/fixtures/`.
//!
//! After a deliberate change, rewrite all of them and review the diff:
//! `UPDATE_FIXTURES=1 cargo test --lib checked_in_file`

use std::collections::HashSet;

/// Compares `got` with the checked-in file `name` under `manifest_dir` (the
/// calling crate's `env!("CARGO_MANIFEST_DIR")`), or writes the file when
/// `UPDATE_FIXTURES` is set.
pub fn check(manifest_dir: &str, name: &str, got: &str) {
    let path = std::path::Path::new(manifest_dir)
        .join("tests/fixtures")
        .join(name);
    if std::env::var_os("UPDATE_FIXTURES").is_some() {
        std::fs::write(&path, got).unwrap_or_else(|e| panic!("write {}: {e}", path.display()));
        return;
    }
    let want =
        std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("read {}: {e}", path.display()));
    if got == want {
        return;
    }
    let (old, new): (HashSet<&str>, HashSet<&str>) =
        (want.lines().collect(), got.lines().collect());
    let removed = want.lines().filter(|line| !new.contains(line));
    let added = got.lines().filter(|line| !old.contains(line));
    let changes: Vec<String> = removed
        .map(|line| format!("- {line}"))
        .chain(added.map(|line| format!("+ {line}")))
        .collect();
    panic!(
        "{name} is not what moss writes now, {} changed lines:\n{}\n\
         if this is on purpose: UPDATE_FIXTURES=1 cargo test --lib checked_in_file, then review the diff",
        changes.len(),
        changes[..changes.len().min(40)].join("\n"),
    );
}
