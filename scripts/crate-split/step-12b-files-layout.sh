#!/usr/bin/env bash
# M-L2 step 12b: moss-files layout change (owner, 2026-12-10), renames only.
#
# - core/ is flattened into the crate root: core/keys.rs -> keys.rs,
#   core/tree.rs and core/tree/ -> tree.rs and tree/, core/bytes.rs and
#   core/bytes/ -> bytes.rs and bytes/; core/mod.rs goes and lib.rs declares
#   the three (`pub mod`, as core/mod.rs did).
# - serve/mount.rs (the signed /x/ links) -> serve/links.rs, module `links`.
#   jobs/mount/ (the library mount) stays.
#
# Rewrites crate::core::<m> to crate::<m>, moss_files::core:: to
# moss_files::, and serve::mount to serve::links, in code and doc links.
# Idempotent; fails on leftover paths.
#
# Usage: scripts/crate-split/step-12b-files-layout.sh

set -euo pipefail

root=$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)
cd "$root"

f=crates/files/src
[[ -d $f/core || -f $f/keys.rs ]] || { echo "step 12b: run after step 12 (crates/files)" >&2; exit 1; }

mv_path() { # from to
    [[ -e $1 ]] || return 0
    [[ -e $2 ]] && { echo "step 12b: both $1 and $2 exist" >&2; exit 1; }
    git mv "$1" "$2" 2>/dev/null || mv "$1" "$2"
}
mv_path $f/core/keys.rs $f/keys.rs
mv_path $f/core/tree.rs $f/tree.rs
mv_path $f/core/tree $f/tree
mv_path $f/core/bytes.rs $f/bytes.rs
mv_path $f/core/bytes $f/bytes
if [[ -f $f/core/mod.rs ]]; then git rm -q $f/core/mod.rs 2>/dev/null || rm $f/core/mod.rs; fi
[[ -d $f/core ]] && rmdir $f/core
mv_path $f/serve/mount.rs $f/serve/links.rs

perl -0pi -e '
    s/^pub mod core;\npub mod download;\npub mod http;\npub mod jobs;\npub mod serve;\n/pub mod bytes;\npub mod download;\npub mod http;\npub mod jobs;\npub mod keys;\npub mod serve;\npub mod tree;\n/m;
    s/\nuse crate::core::\{bytes, keys, tree\};\n//;
    s{//! - \[`core`\]: what every way in shares: access keys \(\[`core::keys`\]\), the\n//!   one tree of the catalog \(\[`core::tree`\], as a file system in\n//!   \[`core::tree::fs`\]\) and the byte server \(\[`core::bytes`\]\)\.\n}
     {//! - What every way in shares: access keys ([`keys`]), the one tree of the\n//!   catalog ([`tree`], as a file system in [`tree::fs`]) and the byte\n//!   server ([`bytes`]).\n};
' $f/lib.rs
perl -0pi -e 's/^pub mod mount;\n/pub mod links;\n/m; s/\(\[`mount`\]\)/([`links`])/' $f/serve/mod.rs

find crates src tests benches examples -name '*.rs' -print0 2>/dev/null | xargs -0 perl -pi -e '
    s|crates/files/src/core/|crates/files/src/|g;
    s/\bcrate::core::(bytes|keys|tree)\b/crate::$1/g;
    s/\bmoss_files::core::(bytes|keys|tree)\b/moss_files::$1/g;
    s/\b(crate|moss_files)::\{core::(bytes|keys|tree)\b/$1::{$2/g;
    s/(\b(?:crate|moss_files)::\{[^}]*,\s*)core::(bytes|keys|tree)\b/$1$2/g;
    s/\bserve::mount\b/serve::links/g;
'

cargo fmt --all

status=0
left=$(grep -rnE '\b(crate|moss_files)::core::|core::(bytes|keys|tree)\b|crates/files/src/core/|\bserve::mount\b|`core`' crates src tests 2>/dev/null || true)
[[ -n "$left" ]] && { echo "step 12b: leftover paths:" >&2; echo "$left" >&2; status=1; }
[[ -e $f/core || -e $f/serve/mount.rs ]] && { echo "step 12b: core/ or serve/mount.rs left" >&2; status=1; }
grep -q '^pub mod links;$' $f/serve/mod.rs || { echo "step 12b: serve/mod.rs does not declare links" >&2; status=1; }
exit $status
