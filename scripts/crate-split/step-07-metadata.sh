#!/usr/bin/env bash
# M-L2 step 7: move the metadata and segments modules into the `moss-metadata`
# crate (crates/metadata) and rewrite the paths that name them.
#
#   src/metadata/mod.rs -> crates/metadata/src/lib.rs
#   src/metadata/*      -> crates/metadata/src/*
#   src/segments/       -> crates/metadata/src/segments/   (moss_metadata::segments)
#
# Inside the crate `crate::metadata::` becomes `crate::` (also in the serde
# `deserialize_with = "crate::metadata::.."` strings), `crate::segments` stays,
# and the test data paths under the repo root gain `../`. Everywhere else
# `crate::metadata` / `moss::metadata` become `moss_metadata` and
# `crate::segments` / `moss::segments` become `moss_metadata::segments`.
# A `use moss_metadata::{self, ..}` or `use moss_metadata;` goes, and bare
# `metadata::` paths in the moss package name the crate (not under crates/:
# moss-accounts has its own `metadata` module).
#
# Idempotent: the moves run only while the sources exist. A branch that rebases
# over this step runs it to rewrite the paths in its own changes. It exits
# non-zero if a form it must rewrite is left, and warns about forms it does not
# rewrite (grouped `use crate::{..}` imports, `super::` paths to the root).
#
# Usage: scripts/crate-split/step-07-metadata.sh
set -euo pipefail
cd "$(dirname "${BASH_SOURCE[0]}")/../.."

dst=crates/metadata/src
if [[ -f src/metadata/mod.rs ]]; then
    mkdir -p "$dst"
    git mv src/metadata/mod.rs "$dst/lib.rs"
fi
if [[ -d src/metadata ]]; then
    for f in src/metadata/*; do
        if [[ -e "$f" ]]; then git mv "$f" "$dst/"; fi
    done
    rmdir src/metadata 2>/dev/null || true
fi
if [[ -d src/segments ]]; then
    mkdir -p "$dst"
    git mv src/segments "$dst/segments"
fi
if [[ ! -f crates/metadata/Cargo.toml ]]; then
    echo "step-07-metadata: crates/metadata/Cargo.toml is missing (it comes with the step-7 commit)" >&2
    exit 1
fi

# The module declarations follow the move: segments becomes a module of the
# new crate, declared after metadata's own modules.
perl -0pi -e 's/^pub mod (metadata|segments);\n//mg' src/lib.rs
if ! grep -q '^pub mod segments;' "$dst/lib.rs"; then
    perl -0pi -e 's/^(pub mod [\w]+;\n)(?!pub mod )/$1pub mod segments;\n/m' "$dst/lib.rs"
fi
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
rs_files crates/metadata | xargs -0 -r perl -0ne 'print "$ARGV\0" if /use crate::metadata::\{\s*self\b/' \
    | xargs -0 -r perl -0pi -e '
        s/use crate::metadata::\{\s*self,\s*([^}]*)\}/use crate::metadata::{$1}/g;
        # The file named the module through `self`: its bare paths name the root.
        s/(?<![\$\w:"])metadata::/crate::/g;
    ' || true
rs_files crates/metadata | xargs -0 -r perl -pi -e '
    s/(?<![\$\w])crate::metadata::/crate::/g;
    s/(?<![\$\w"])moss::metadata\b/crate/g;
    s/(?<![\$\w"])moss::segments\b/crate::segments/g;
    s{env!\("CARGO_MANIFEST_DIR"\)\)\.join\("testdata/}{env!("CARGO_MANIFEST_DIR")).join("../../testdata/}g;
    s{env!\("CARGO_MANIFEST_DIR"\), "/testdata/}{env!("CARGO_MANIFEST_DIR"), "/../../testdata/}g;
'
# `format!("{}/testdata/..", env!("CARGO_MANIFEST_DIR"))`.
rs_files crates/metadata | xargs -0 -r perl -pi -e '
    s{"\{\}/testdata/}{"{}/../../testdata/}g if /env!\("CARGO_MANIFEST_DIR"\)/;
'
# include_str!/include_bytes! paths that climb to the repo root: the files moved
# one level deeper (src/metadata/x -> crates/metadata/src/x, likewise segments).
rs_files crates/metadata | xargs -0 -r perl -pi -e '
    s{(include_(?:str|bytes)!\(")((?:\.\./)+)(testdata|tests)/}{
        my ($p, $u, $t) = ($1, $2, $3);
        # One `../` per directory between the file and the repo root
        # (crates/metadata/src/a/b.rs: 4); a shorter climb is from before the move.
        my $need = () = $ARGV =~ m{/}g;
        my $have = () = $u =~ m{\.\./}g;
        $have < $need ? $p . ("../" x $need) . "$t/" : "$p$u$t/"
    }ge;
'

# Everywhere else.
outside=(src tests benches examples crates ':!crates/metadata')
rs_files "${outside[@]}" | xargs -0 -r perl -pi -e '
    s/(?<![\$\w"])(?:crate|moss)::metadata\b/moss_metadata/g;
    s/(?<![\$\w"])(?:crate|moss)::segments\b/moss_metadata::segments/g;
    s{`src/segments}{`crates/metadata/src/segments}g;
    s{`src/metadata}{`crates/metadata/src}g;
'
# `use moss_metadata::{self, ..}` / `use moss_metadata;`: name the crate.
rs_files "${outside[@]}" \
    | xargs -0 -r perl -0ne 'print "$ARGV\0" if /use moss_metadata::\{\s*self\b|^use moss_metadata;/m' \
    | xargs -0 -r perl -0pi -e '
        s/use moss_metadata::\{\s*self,\s*([^}]*)\}/use moss_metadata::{$1}/g;
        s/^use moss_metadata;\n//mg;
        s/use moss_metadata::\{([\w]+)\};/use moss_metadata::$1;/g;
    ' || true
# Those files, and the child modules that took `metadata` from them through
# `use super::*`, name it bare. Only the moss package can name the new crate
# (the crates under crates/ are below it, and moss-accounts has a `metadata`
# module of its own), and it declares no `metadata` module, so there a bare
# `metadata::` path can only mean the old module. If a branch adds one, the
# rewrite is skipped and the build shows what is left.
root_pkg=(src tests benches examples)
if rs_files "${root_pkg[@]}" | xargs -0 -r perl -0ne 'exit 1 if /^\s*(pub(\([\w ]+\))? )?mod metadata\b/m'; then
    rs_files "${root_pkg[@]}" | xargs -0 -r perl -pi -e '
        # Not after one `.` (`x.metadata::<T>()`); after `..` it is a path.
        s/(?:(?<![\$\w:".])|(?<=\.\.))metadata::/moss_metadata::/g;
    '
else
    echo "step-07-metadata: warning: the moss package has a module named metadata; bare metadata:: paths not rewritten" >&2
fi

status=0
while IFS= read -r hit; do
    echo "step-07-metadata: not rewritten, fix by hand: $hit" >&2
    status=1
done < <(rs_files "${outside[@]}" | xargs -0 -r perl -0ne '
    while (/(^|[^\$\w"])crate::(metadata|segments)\b|use moss_metadata(::\{\s*self\b|;)/mg) { print "$ARGV: $&\n" }
' || true)
while IFS= read -r hit; do
    echo "step-07-metadata: not rewritten, fix by hand: $hit" >&2
    status=1
done < <(rs_files crates/metadata | xargs -0 -r perl -0ne '
    while (/(^|[^\$\w])crate::metadata\b/mg) { print "$ARGV: $&\n" }
' || true)
# The rewrite outside the crate leaves strings alone (log targets name
# modules), but a path in a string attribute (`deserialize_with = "crate::..`)
# must follow the move.
while IFS= read -r hit; do
    echo "step-07-metadata: string path not rewritten, fix by hand: $hit" >&2
    status=1
done < <(rs_files "${outside[@]}" | xargs -0 -r perl -ne '
    print "$ARGV:$.: $&\n" while /"crate::(?:metadata|segments)\b/g; close ARGV if eof;
' || true)
while IFS= read -r hit; do
    echo "step-07-metadata: warning: check this path by hand: $hit" >&2
done < <(rs_files "${outside[@]}" | xargs -0 -r perl -0ne '
    while (/use crate::\{([^;]*?)\};/sg) {
        print "$ARGV: use crate::{..} names metadata or segments\n"
            if $1 =~ /(^|[\s,{])(metadata|segments)(::|[\s,}]|$)/;
    }
    # A `super::` chain that climbs to the crate root (src/a/b.rs needs two).
    (my $m = $ARGV) =~ s{^src/}{};
    $m =~ s{(/mod)?\.rs$}{};
    my $depth = ($m =~ tr{/}{}) + 1;
    while (/\b((?:super::)+)(metadata|segments)\b/g) {
        my $n = () = $1 =~ /super::/g;
        print "$ARGV: $1$2\n" if $ARGV =~ m{^src/} && $n >= $depth;
    }
' || true)

# Imports move: `moss_metadata` sorts apart from `crate::`.
cargo fmt --all
exit $status
