#!/usr/bin/env bash
# M-L2 step 1b: move the usenet module into the `moss-usenet` crate
# (crates/usenet) and rewrite the paths that name it.
#
#   src/usenet/mod.rs -> crates/usenet/src/lib.rs
#   src/usenet/*      -> crates/usenet/src/*
#
# Inside the moved files `crate::usenet::` becomes `crate::` and the archive
# fixture path drops its `src/usenet` prefix; everywhere else `crate::usenet` /
# `moss::usenet` become `moss_usenet`.
#
# Idempotent: the move runs only while src/usenet exists. A branch that rebases
# over this step runs it to rewrite the paths in its own changes.
#
# Usage: scripts/crate-split/step-01-usenet.sh
set -euo pipefail
cd "$(dirname "${BASH_SOURCE[0]}")/../.."

if [[ -d src/usenet ]]; then
    mkdir -p crates/usenet/src
    git mv src/usenet/mod.rs crates/usenet/src/lib.rs
    for f in src/usenet/*; do
        git mv "$f" crates/usenet/src/
    done
    rmdir src/usenet 2>/dev/null || true
fi

# Tracked and new .rs files that exist in the work tree.
rs_files() {
    git ls-files -z --cached --others --exclude-standard -- "$@" \
        | while IFS= read -r -d '' f; do
            [[ $f == *.rs && -f $f ]] && printf '%s\0' "$f"
        done
}

rs_files crates/usenet | xargs -0 -r perl -pi -e '
    s/(?<![\$\w])crate::usenet::/crate::/g;
    s/(?<![\$\w])moss::usenet\b/moss_usenet/g;
    s{/src/usenet/archive/testdata/}{/src/archive/testdata/}g;
    s{`src/usenet/`}{`crates/usenet/`}g;
'

rs_files src tests benches examples crates ':!crates/usenet' | xargs -0 -r perl -pi -e '
    s/(?<![\$\w])(?:crate|moss)::usenet\b/moss_usenet/g;
'

# Imports move: `moss_usenet` sorts apart from `crate::`.
cargo fmt --all
