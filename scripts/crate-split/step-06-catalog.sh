#!/usr/bin/env bash
# M-L2 step 6: move catalog into the `moss-catalog` crate (crates/catalog)
# and rewrite the paths that name it.
#
#   src/catalog/mod.rs -> crates/catalog/src/lib.rs
#   src/catalog/*      -> crates/catalog/src/*
#
# Inside the crate `crate::catalog::` becomes `crate::`, and the fixture paths
# under the repo root gain `../../`. Everywhere else `crate::catalog` /
# `moss::catalog` become `moss_catalog`; a `use moss_catalog::{self, ..}` or
# `use moss_catalog;` goes, and bare `catalog::` paths name the crate.
#
# Idempotent: the moves run only while the sources exist. A branch that rebases
# over this step runs it to rewrite the paths in its own changes. It exits
# non-zero if a form it must rewrite is left, and warns about forms it does not
# rewrite (grouped `use crate::{..}` imports, `super::` paths to the root).
#
# Usage: scripts/crate-split/step-06-catalog.sh
set -euo pipefail
cd "$(dirname "${BASH_SOURCE[0]}")/../.."

dst=crates/catalog/src
if [[ -f src/catalog/mod.rs ]]; then
    mkdir -p "$dst"
    git mv src/catalog/mod.rs "$dst/lib.rs"
fi
if [[ -d src/catalog ]]; then
    for f in src/catalog/*; do
        if [[ -e "$f" ]]; then git mv "$f" "$dst/"; fi
    done
    rmdir src/catalog 2>/dev/null || true
fi
if [[ ! -f crates/catalog/Cargo.toml ]]; then
    echo "step-06-catalog: crates/catalog/Cargo.toml is missing (it comes with the step-6 commit)" >&2
    exit 1
fi

# The module declaration follows the move.
perl -0pi -e 's/^pub mod catalog;\n//m' src/lib.rs
# Every crate root denies unsafe code (scripts/check-usenet-boundary.sh).
if ! grep -q '^#!\[deny(unsafe_code)\]' "$dst/lib.rs"; then
    perl -0pi -e 's/\A((?:\/\/![^\n]*\n)*)/$1#![deny(unsafe_code)]\n/' "$dst/lib.rs"
fi

# Tracked and new .rs files that exist in the work tree.
rs_files() {
    git ls-files -z --cached --others --exclude-standard -- "$@" \
        | while IFS= read -r -d '' f; do
            if [[ $f == *.rs && -f $f ]]; then printf '%s\0' "$f"; fi
        done
}

# Inside the crate.
rs_files crates/catalog | xargs -0 -r perl -pi -e '
    s/(?<![\$\w"])crate::catalog::/crate::/g;
    # The shared fixtures moved from `tests` to `testing` (a path into a
    # `tests` submodule, like `crate::tests::store::..`, stays).
    s/(?<![\$\w"])crate::tests::(?=\{|\w+\b(?!::))/crate::testing::/g;
    s/(?<![\$\w"])crate::image_sizes::tests::/crate::image_sizes::testing::/g;
    s/(?<![\$\w"])moss::catalog\b/moss_catalog/g;
    s{env!\("CARGO_MANIFEST_DIR"\)\)\.join\("tests/fixtures/}{env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/}g;
    s{env!\("CARGO_MANIFEST_DIR"\), "/tests/fixtures/}{env!("CARGO_MANIFEST_DIR"), "/../../tests/fixtures/}g;
'
# golden::check(env!("CARGO_MANIFEST_DIR"), ..) reads <dir>/tests/fixtures.
rs_files crates/catalog | xargs -0 -r perl -0pi -e '
    s/golden::check\(\s*env!\("CARGO_MANIFEST_DIR"\)\s*,/golden::check(concat!(env!("CARGO_MANIFEST_DIR"), "\/..\/.."),/g;
'

# Everywhere else.
outside=(src tests benches examples crates ':!crates/catalog')
rs_files "${outside[@]}" | xargs -0 -r perl -pi -e '
    s/(?<![\$\w"])(?:crate|moss)::catalog\b/moss_catalog/g;
'
# `use moss_catalog::{self, ..}` / `use moss_catalog;`: name the crate.
rs_files "${outside[@]}" \
    | xargs -0 -r perl -0ne 'print "$ARGV\0" if /use moss_catalog::\{\s*self\b|^use moss_catalog;/m' \
    | xargs -0 -r perl -0pi -e '
        s/use moss_catalog::\{\s*self,\s*([^}]*)\}/use moss_catalog::{$1}/g;
        s/^use moss_catalog;\n//mg;
        s/use moss_catalog::\{([\w]+)\};/use moss_catalog::$1;/g;
        # The file named the module through `self`: its bare paths name the crate.
        s/(?<![\$\w:"])catalog::/moss_catalog::/g;
    ' || true
# A child module that took `catalog` from its parent through `use super::*`
# names it bare too. No moss module declares its own `catalog`, so outside the
# crate a bare `catalog::` path can only mean the old module; if a branch adds
# one, the general rewrite is skipped and the build shows what is left.
if git grep -qE '^\s*(pub(\([a-z]+\))? )?mod catalog\b' -- "${outside[@]}"; then
    echo "step-06-catalog: warning: a module named catalog exists; bare catalog:: paths not rewritten" >&2
else
    rs_files "${outside[@]}" | xargs -0 -r perl -pi -e '
        s/(?<![\$\w:"])catalog::/moss_catalog::/g;
    '
fi

# The fixtures other tests share moved to `testing` modules (after the bare
# rewrite, which makes some of these paths).
rs_files "${outside[@]}" | xargs -0 -r perl -pi -e '
    s/\bmoss_catalog::tests\b/moss_catalog::testing/g;
    s/\bmoss_catalog::image_sizes::tests\b/moss_catalog::image_sizes::testing/g;
'

status=0
while IFS= read -r hit; do
    echo "step-06-catalog: not rewritten, fix by hand: $hit" >&2
    status=1
done < <(rs_files "${outside[@]}" | xargs -0 -r perl -0ne '
    while (/(^|[^\$\w"])crate::catalog\b|use moss_catalog(::\{\s*self\b|;)/mg) { print "$ARGV: $&\n" }
' || true)
while IFS= read -r hit; do
    echo "step-06-catalog: warning: check this path by hand: $hit" >&2
done < <(rs_files "${outside[@]}" | xargs -0 -r perl -0ne '
    while (/use crate::\{([^;]*?)\};/sg) {
        print "$ARGV: use crate::{..} names catalog\n"
            if $1 =~ /(^|[\s,{])catalog(::|[\s,}]|$)/;
    }
    # A `super::` chain that climbs to the crate root (src/a/b.rs needs two).
    (my $m = $ARGV) =~ s{^src/}{};
    $m =~ s{(/mod)?\.rs$}{};
    my $depth = ($m =~ tr{/}{}) + 1;
    while (/\b((?:super::)+)catalog\b/g) {
        my $n = () = $1 =~ /super::/g;
        print "$ARGV: $1catalog\n" if $ARGV =~ m{^src/} && $n >= $depth;
    }
' || true)

# Imports move: `moss_catalog` sorts apart from `crate::`.
cargo fmt --all
exit $status
