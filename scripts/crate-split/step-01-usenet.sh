#!/usr/bin/env bash
# M-L2 step 1b: move the usenet module into the `moss-usenet` crate
# (crates/usenet) and rewrite the paths that name it.
#
#   src/usenet/mod.rs -> crates/usenet/src/lib.rs
#   src/usenet/*      -> crates/usenet/src/*
#
# Inside the moved files `crate::usenet::` becomes `crate::` and the archive
# fixture path drops its `src/usenet` prefix; everywhere else `crate::usenet` /
# `moss::usenet` become `moss_usenet`. A `use moss_usenet::{self, ..}` loses
# the `self` and that file's `usenet::` paths are spelled `moss_usenet::`.
#
# Idempotent: the move runs only while the sources exist. A branch that rebases
# over this step runs it to rewrite the paths in its own changes. It exits
# non-zero if a form it must rewrite is left, and warns about forms it does not
# rewrite (grouped `use crate::{.., usenet, ..}` imports, `super::usenet` paths).
#
# Usage: scripts/crate-split/step-01-usenet.sh
set -euo pipefail
cd "$(dirname "${BASH_SOURCE[0]}")/../.."

if [[ -f src/usenet/mod.rs ]]; then
    mkdir -p crates/usenet/src
    git mv src/usenet/mod.rs crates/usenet/src/lib.rs
fi
if [[ -d src/usenet ]]; then
    for f in src/usenet/*; do
        if [[ -e "$f" ]]; then git mv "$f" crates/usenet/src/; fi
    done
    rmdir src/usenet 2>/dev/null || true
fi

# Tracked and new .rs files that exist in the work tree.
rs_files() {
    git ls-files -z --cached --others --exclude-standard -- "$@" \
        | while IFS= read -r -d '' f; do
            if [[ $f == *.rs && -f $f ]]; then printf '%s\0' "$f"; fi
        done
}

rs_files crates/usenet | xargs -0 -r perl -pi -e '
    s/(?<![\$\w])crate::usenet::/crate::/g;
    s/(?<![\$\w])moss::usenet\b/moss_usenet/g;
    s{/src/usenet/archive/testdata/}{/src/archive/testdata/}g;
    s{`src/usenet/`}{`crates/usenet/`}g;
'

outside=(src tests benches examples crates ':!crates/usenet')
rs_files "${outside[@]}" | xargs -0 -r perl -pi -e '
    s/(?<![\$\w])(?:crate|moss)::usenet\b/moss_usenet/g;
'

# `use moss_usenet::{self, ..}`: drop the `self` and name the crate.
rs_files "${outside[@]}" | xargs -0 -r grep -l --null 'use moss_usenet::{self, ' \
    | xargs -0 -r perl -0pi -e '
        s/use moss_usenet::\{self, ([^}]*)\}/use moss_usenet::{$1}/g;
        s/(?<![\w:])usenet::/moss_usenet::/g;
        s/use moss_usenet::\{([\w]+)\};/use moss_usenet::$1;/g;
    ' || true

status=0
while IFS= read -r hit; do
    echo "step-01-usenet: not rewritten, fix by hand: $hit" >&2
    status=1
done < <(rs_files "${outside[@]}" | xargs -0 -r grep -nE 'use moss_usenet::\{self|(^|[^$[:alnum:]_])crate::usenet\b' || true)
while IFS= read -r hit; do
    echo "step-01-usenet: warning: check this path by hand: $hit" >&2
done < <(rs_files "${outside[@]}" | xargs -0 -r perl -0ne '
    while (/use crate::\{([^;]*?)\};/sg) {
        print "$ARGV: use crate::{..} names usenet\n"
            if $1 =~ /(^|[\s,{])usenet(::|[\s,}]|$)/;
    }
    while (/\bsuper::(?:super::)*usenet\b/g) { print "$ARGV: super::usenet\n" }
' || true)

# Imports move: `moss_usenet` sorts apart from `crate::`.
cargo fmt --all
exit $status
