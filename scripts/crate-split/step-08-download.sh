#!/usr/bin/env bash
# M-L2 step 8: move the download and indexer modules into the `moss-download`
# crate (crates/download) and rewrite the paths that name them.
#
#   src/download/mod.rs -> crates/download/src/lib.rs
#   src/download/*      -> crates/download/src/*
#   src/indexer/        -> crates/download/src/indexer/   (moss_download::indexer)
#
# Inside the crate `crate::download::` becomes `crate::` and `crate::indexer`
# stays. Everywhere else `crate::download` / `moss::download` become
# `moss_download` and `crate::indexer` / `moss::indexer` become
# `moss_download::indexer`. A `use moss_download::{self, ..}` or
# `use moss_download;` goes, and the bare `download::` paths of that file, and
# of its child module files that take its names through `use super::*`, name
# the crate. No other bare `download::` path is rewritten: export has a
# `download` module of its own. (`use moss_download::indexer::{self, ..}` still
# binds `indexer`, so bare `indexer::` paths need nothing.) The usenet
# boundary script names the adapter file by its new path.
#
# Idempotent: the moves run only while the sources exist. A branch that rebases
# over this step runs it to rewrite the paths in its own changes. It exits
# non-zero if a form it must rewrite is left, and warns about forms it does not
# rewrite (grouped `use crate::{..}` imports, `super::` paths to the root).
#
# Usage: scripts/crate-split/step-08-download.sh
set -euo pipefail
cd "$(dirname "${BASH_SOURCE[0]}")/../.."

dst=crates/download/src
if [[ -f src/download/mod.rs ]]; then
    mkdir -p "$dst"
    git mv src/download/mod.rs "$dst/lib.rs"
fi
if [[ -d src/download ]]; then
    for f in src/download/*; do
        if [[ -e "$f" ]]; then git mv "$f" "$dst/"; fi
    done
    rmdir src/download 2>/dev/null || true
fi
if [[ -d src/indexer ]]; then
    mkdir -p "$dst"
    git mv src/indexer "$dst/indexer"
fi
if [[ ! -f crates/download/Cargo.toml ]]; then
    echo "step-08-download: crates/download/Cargo.toml is missing (it comes with the step-8 commit)" >&2
    exit 1
fi

# The module declarations follow the move: indexer becomes a module of the
# new crate.
perl -0pi -e 's/^pub mod (download|indexer);\n//mg' src/lib.rs
if ! grep -q '^pub mod indexer;' "$dst/lib.rs"; then
    perl -0pi -e 's/^(pub mod [\w]+;\n)(?!pub mod )/$1pub mod indexer;\n/m' "$dst/lib.rs"
fi
# Every crate root denies unsafe code (scripts/check-usenet-boundary.sh).
if ! grep -q '^#!\[deny(unsafe_code)\]' "$dst/lib.rs"; then
    perl -0pi -e 's/\A((?:\/\/![^\n]*\n)*)/$1#![deny(unsafe_code)]\n/' "$dst/lib.rs"
fi
perl -pi -e 's{\bsrc/download/engine_usenet\.rs\b}{crates/download/src/engine_usenet.rs}g' \
    scripts/check-usenet-boundary.sh

# Tracked and new .rs files that exist in the work tree.
rs_files() {
    git ls-files -z --cached --others --exclude-standard -- "$@" \
        | while IFS= read -r -d '' f; do
            if [[ $f == *.rs && -f $f ]]; then printf '%s\0' "$f"; fi
        done
}

# Inside the crate.
rs_files crates/download | xargs -0 -r perl -pi -e '
    s/(?<![\$\w])crate::download::/crate::/g;
    s/(?<![\$\w"])moss::download\b/crate/g;
    s/(?<![\$\w"])moss::indexer\b/crate::indexer/g;
'

# Everywhere else.
outside=(src tests benches examples crates ':!crates/download')
rs_files "${outside[@]}" | xargs -0 -r perl -pi -e '
    s/(?<![\$\w"])(?:crate|moss)::download\b/moss_download/g;
    s/(?<![\$\w"])(?:crate|moss)::indexer\b/moss_download::indexer/g;
    s{`src/download}{`crates/download/src}g;
    s{`src/indexer}{`crates/download/src/indexer}g;
'
# `use moss_download::{self, ..}` / `use moss_download;`: name the crate, in
# that file and in the child module files that take its names through
# `use super::*` (src/a/b.rs under src/a/mod.rs or src/a.rs; a `#[path]`
# tests file src/a/b_tests.rs under src/a/b.rs).
named=()
while IFS= read -r -d '' f; do named+=("$f"); done < <(rs_files "${outside[@]}" \
    | xargs -0 -r perl -0ne 'print "$ARGV\0" if /use moss_download::\{\s*self\b|^use moss_download;/m' || true)
if ((${#named[@]})); then
    NAMED=$(printf '%s\n' "${named[@]}")
    export NAMED
    children=()
    while IFS= read -r -d '' f; do children+=("$f"); done < <(rs_files "${outside[@]}" \
        | xargs -0 -r perl -0ne '
            BEGIN { %named = map { $_ => 1 } split /\n/, $ENV{NAMED} }
            next unless /^\s*use super::\*;/m;
            (my $dir = $ARGV) =~ s{/[^/]+$}{};
            $dir =~ s{/[^/]+$}{} if $ARGV =~ m{/mod\.rs$};
            my @parents = ("$dir/mod.rs", "$dir.rs");
            (my $stem = $ARGV) =~ s{_tests\.rs$}{.rs};
            push @parents, $stem if $stem ne $ARGV;
            print "$ARGV\0" if grep { $named{$_} } @parents;
        ' || true)
    perl -0pi -e '
        s/use moss_download::\{\s*self,\s*([^}]*)\}/use moss_download::{$1}/g;
        s/^use moss_download;\n//mg;
        s/use moss_download::\{([\w]+)\};/use moss_download::$1;/g;
    ' "${named[@]}"
    # Not after one `.` (`x.download::<T>()`); after `..` it is a path.
    perl -pi -e 's/(?:(?<![\$\w:".])|(?<=\.\.))download::/moss_download::/g' \
        "${named[@]}" ${children[@]+"${children[@]}"}
fi

status=0
while IFS= read -r hit; do
    echo "step-08-download: not rewritten, fix by hand: $hit" >&2
    status=1
done < <(rs_files "${outside[@]}" | xargs -0 -r perl -0ne '
    while (/(^|[^\$\w"])crate::(download|indexer)\b|use moss_download(::\{\s*self\b|;)/mg) { print "$ARGV: $&\n" }
' || true)
while IFS= read -r hit; do
    echo "step-08-download: not rewritten, fix by hand: $hit" >&2
    status=1
done < <(rs_files crates/download | xargs -0 -r perl -0ne '
    while (/(^|[^\$\w])crate::download\b/mg) { print "$ARGV: $&\n" }
' || true)
# The rewrite outside the crate leaves strings alone (log targets name
# modules), but a path in a string attribute (`deserialize_with = "crate::..`)
# must follow the move.
while IFS= read -r hit; do
    echo "step-08-download: string path not rewritten, fix by hand: $hit" >&2
    status=1
done < <(rs_files "${outside[@]}" | xargs -0 -r perl -ne '
    print "$ARGV:$.: $&\n" while /"crate::(?:download|indexer)\b/g; close ARGV if eof;
' || true)
while IFS= read -r hit; do
    echo "step-08-download: warning: check this path by hand: $hit" >&2
done < <(rs_files "${outside[@]}" | xargs -0 -r perl -0ne '
    while (/use crate::\{([^;]*?)\};/sg) {
        print "$ARGV: use crate::{..} names download or indexer\n"
            if $1 =~ /(^|[\s,{])(download|indexer)(::|[\s,}]|$)/;
    }
    # A `super::` chain that climbs to the crate root (src/a/b.rs needs two).
    (my $m = $ARGV) =~ s{^src/}{};
    $m =~ s{(/mod)?\.rs$}{};
    my $depth = ($m =~ tr{/}{}) + 1;
    while (/\b((?:super::)+)(download|indexer)\b/g) {
        my $n = () = $1 =~ /super::/g;
        print "$ARGV: $1$2\n" if $ARGV =~ m{^src/} && $n >= $depth;
    }
' || true)

# Imports move: `moss_download` sorts apart from `crate::`.
cargo fmt --all
exit $status
