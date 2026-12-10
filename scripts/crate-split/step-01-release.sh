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
# `moss::naming` become `moss_release::naming`. A `use moss_release::{self, ..}`
# (from `use crate::release::{self, ..}`) would bind `moss_release`, not
# `release`: the `self` goes and that file's `release::` paths are spelled
# `moss_release::`.
#
# Idempotent: the moves run only while the sources exist, and the rewrite finds
# nothing to change the second time. A branch that rebases over this step runs
# it to rewrite the paths in its own changes. It exits non-zero if a form it
# must rewrite is left, and warns about forms it does not rewrite (grouped
# `use crate::{.., release, ..}` imports, `super::release` paths).
#
# Usage: scripts/crate-split/step-01-release.sh
set -euo pipefail
cd "$(dirname "${BASH_SOURCE[0]}")/../.."

if [[ -f src/release/mod.rs ]]; then
    mkdir -p crates/release/src
    git mv src/release/mod.rs crates/release/src/lib.rs
fi
if [[ -d src/release ]]; then
    for f in src/release/*; do
        if [[ -e "$f" ]]; then git mv "$f" crates/release/src/; fi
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
            if [[ $f == *.rs && -f $f ]]; then printf '%s\0' "$f"; fi
        done
}

# Inside the crate.
rs_files crates/release | xargs -0 -r perl -pi -e '
    s/(?<![\$\w])crate::release::/crate::/g;
    s/(?<![\$\w])moss::release\b/moss_release/g;
    s/(?<![\$\w])moss::naming\b/moss_release::naming/g;
'

# Everywhere else.
outside=(src tests benches examples crates ':!crates/release')
rs_files "${outside[@]}" | xargs -0 -r perl -pi -e '
    s/(?<![\$\w])(?:crate|moss)::release\b/moss_release/g;
    s/(?<![\$\w])(?:crate|moss)::naming\b/moss_release::naming/g;
    s{`src/release`}{`crates/release`}g;
'

# `use moss_release::{self, ..}`: drop the `self` and name the crate.
rs_files "${outside[@]}" | xargs -0 -r grep -l --null 'use moss_release::{self, ' \
    | xargs -0 -r perl -0pi -e '
        s/use moss_release::\{self, ([^}]*)\}/use moss_release::{$1}/g;
        s/(?<![\w:])release::/moss_release::/g;
        s/use moss_release::\{([\w]+)\};/use moss_release::$1;/g;
    ' || true

status=0
while IFS= read -r hit; do
    echo "step-01-release: not rewritten, fix by hand: $hit" >&2
    status=1
done < <(rs_files "${outside[@]}" | xargs -0 -r grep -nE 'use moss_release::\{self|(^|[^$[:alnum:]_])crate::(release|naming)\b' || true)
while IFS= read -r hit; do
    echo "step-01-release: warning: check this path by hand: $hit" >&2
done < <(rs_files "${outside[@]}" | xargs -0 -r perl -0ne '
    while (/use crate::\{([^;]*?)\};/sg) {
        print "$ARGV: use crate::{..} names release or naming\n"
            if $1 =~ /(^|[\s,{])(release|naming)(::|[\s,}]|$)/;
    }
    while (/\bsuper::(?:super::)*(release|naming)\b/g) { print "$ARGV: super::$1\n" }
' || true)

# Imports move: `moss_release` sorts apart from `crate::`.
cargo fmt --all
exit $status
