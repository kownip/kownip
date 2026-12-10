#!/usr/bin/env bash
# M-L2 step 1a: move the release and naming modules into the `moss-release`
# crate (crates/release) and rewrite the paths that name them.
#
#   src/release/mod.rs  -> crates/release/src/lib.rs
#   src/release/*.rs    -> crates/release/src/*.rs
#   src/naming/         -> crates/release/src/naming/   (moss_release::naming)
#
# Inside the moved files `crate::release::` becomes `crate::`; everywhere else
# `crate::release` / `moss::release` become `moss_release` and `crate::naming` /
# `moss::naming` become `moss_release::naming`.
#
# Idempotent: the moves run only while src/release or src/naming exist, and the
# rewrite finds nothing to change the second time. A branch that rebases over
# this step runs it to rewrite the paths in its own changes.
#
# Usage: scripts/crate-split/step-01-release.sh
set -euo pipefail
cd "$(dirname "${BASH_SOURCE[0]}")/../.."

if [[ -d src/release ]]; then
    mkdir -p crates/release/src
    git mv src/release/mod.rs crates/release/src/lib.rs
    for f in src/release/*; do
        git mv "$f" crates/release/src/
    done
    rmdir src/release 2>/dev/null || true
fi
if [[ -d src/naming ]]; then
    mkdir -p crates/release/src
    git mv src/naming crates/release/src/naming
fi
if [[ -f examples/release_parse.rs ]]; then
    mkdir -p crates/release/examples
    git mv examples/release_parse.rs crates/release/examples/release_parse.rs
fi

# Tracked and new .rs files that exist in the work tree.
rs_files() {
    git ls-files -z --cached --others --exclude-standard -- "$@" \
        | while IFS= read -r -d '' f; do
            [[ $f == *.rs && -f $f ]] && printf '%s\0' "$f"
        done
}

# Inside the crate.
rs_files crates/release | xargs -0 -r perl -pi -e '
    s/(?<![\$\w])crate::release::/crate::/g;
    s/(?<![\$\w])moss::release\b/moss_release/g;
    s/(?<![\$\w])moss::naming\b/moss_release::naming/g;
'

# Everywhere else.
rs_files src tests benches examples crates ':!crates/release' | xargs -0 -r perl -pi -e '
    s/(?<![\$\w])(?:crate|moss)::release\b/moss_release/g;
    s/(?<![\$\w])(?:crate|moss)::naming\b/moss_release::naming/g;
    s{`src/release`}{`crates/release`}g;
'

# The one `use crate::release::{self, ..}` (its `release::` uses would lose
# their name).
f=src/catalog/file_quality.rs
if [[ -f $f ]]; then
    perl -pi -e '
        s/^use moss_release::\{self, Quality\};/use moss_release::Quality;/;
        s/\[`release::LANGUAGES`\]/[`moss_release::LANGUAGES`]/;
        s/= release::parse\(name\)/= moss_release::parse(name)/;
    ' "$f"
fi

# Imports move: `moss_release` sorts apart from `crate::`.
cargo fmt --all
