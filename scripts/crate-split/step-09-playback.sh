#!/usr/bin/env bash
# M-L2 step 9: move the playback, lounge and scan modules into the
# `moss-playback` crate (crates/playback) and rewrite the paths that name them.
#
#   src/playback/mod.rs -> crates/playback/src/lib.rs
#   src/playback/*      -> crates/playback/src/*
#   src/lounge/         -> crates/playback/src/lounge/   (moss_playback::lounge)
#   src/scan/           -> crates/playback/src/scan/     (moss_playback::scan)
#
# Inside the crate `crate::playback::` becomes `crate::`, `crate::lounge` and
# `crate::scan` stay, and paths from CARGO_MANIFEST_DIR to the repo root gain
# `../../`. Everywhere else `crate::playback` / `moss::playback` become
# `moss_playback`, and `crate::lounge` / `crate::scan` (or `moss::..`) become
# `moss_playback::lounge` / `moss_playback::scan`, except inside string
# literals (log targets and log lines name modules as text). A
# `use moss_playback::{self, ..}`
# or `use moss_playback;` goes, and the bare `playback::` paths of that file,
# and of its child module files that take its names through `use super::*`,
# name the crate. No other bare `playback::` path is rewritten: server has a
# `playback` module of its own. (`use moss_playback::scan::{self, ..}` still
# binds `scan`, so bare `scan::` and `lounge::` paths need nothing.)
#
# Idempotent: the moves run only while the sources exist. A branch that rebases
# over this step runs it to rewrite the paths in its own changes. It exits
# non-zero if a form it must rewrite is left (also a "crate::.." string path),
# and warns about forms it does not rewrite (grouped `use crate::{..}` imports,
# `super::` paths to the root).
#
# Usage: scripts/crate-split/step-09-playback.sh
set -euo pipefail
cd "$(dirname "${BASH_SOURCE[0]}")/../.."

dst=crates/playback/src
if [[ -f src/playback/mod.rs ]]; then
    mkdir -p "$dst"
    git mv src/playback/mod.rs "$dst/lib.rs"
fi
if [[ -d src/playback ]]; then
    for f in src/playback/*; do
        if [[ -e "$f" ]]; then git mv "$f" "$dst/"; fi
    done
    rmdir src/playback 2>/dev/null || true
fi
for m in lounge scan; do
    if [[ -d src/$m ]]; then
        mkdir -p "$dst"
        git mv "src/$m" "$dst/$m"
    fi
done
if [[ ! -f crates/playback/Cargo.toml ]]; then
    echo "step-09-playback: crates/playback/Cargo.toml is missing (it comes with the step-9 commit)" >&2
    exit 1
fi

# The module declarations follow the move: lounge and scan become modules of
# the new crate.
perl -0pi -e 's/^pub mod (playback|lounge|scan);\n//mg' src/lib.rs
for m in lounge scan; do
    if ! grep -q "^pub mod $m;" "$dst/lib.rs"; then
        perl -0pi -e "s/^(pub mod [\\w]+;\\n)(?!pub mod )/\$1pub mod $m;\\n/m" "$dst/lib.rs"
    fi
done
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
rs_files crates/playback | xargs -0 -r perl -pi -e '
    s/(?<![\$\w])crate::playback::/crate::/g;
    s/(?<![\$\w"])moss::playback\b/crate/g;
    s/(?<![\$\w"])moss::(lounge|scan)\b/crate::$1/g;
'
# Paths from the manifest dir (the repo root before, crates/playback after)
# gain `../../`; a path that already starts with it was rewritten.
rs_files crates/playback | xargs -0 -r perl -0pi -e '
    s{(env!\("CARGO_MANIFEST_DIR"\),\s*")/(?!\.\./\.\./)}{$1/../../}g;
'

# Everywhere else.
outside=(src tests benches examples crates ':!crates/playback')
# Not inside a string literal (an odd number of quotes before the match on
# its line): log targets and log lines name modules as text.
rs_files "${outside[@]}" | xargs -0 -r perl -pi -e '
    sub in_str { my $n = () = $_[0] =~ /(?<!\\)"/g; $n % 2 }
    s/(?<![\$\w"])(?:crate|moss)::playback\b/in_str($`) ? $& : "moss_playback"/ge;
    s/(?<![\$\w"])(?:crate|moss)::(lounge|scan)\b/in_str($`) ? $& : "moss_playback::$1"/ge;
    s{`src/playback}{`crates/playback/src}g;
    s{`src/(lounge|scan)}{`crates/playback/src/$1}g;
'
# include_str!/include_bytes! paths from moss files into the moved folders.
rs_files src tests benches examples | xargs -0 -r perl -pi -e '
    use File::Spec;
    s{(include_(?:str|bytes)!\(")([^"]+)(")}{
        my ($a, $path, $z) = ($1, $2, $3);
        my $dir = $ARGV; $dir =~ s{/[^/]+$}{};
        my $abs = File::Spec->canonpath("$dir/$path");
        1 while $abs =~ s{(^|/)(?!\.\./)[^/]+/\.\./}{$1};
        if ($abs =~ m{^src/(playback|lounge|scan)(/.*)$}) {
            my $new = ($1 eq "playback" ? "crates/playback/src" : "crates/playback/src/$1") . $2;
            my $up = () = $dir =~ m{[^/]+}g;
            $a . ("../" x $up) . $new . $z
        } else { "$a$path$z" }
    }ge;
'
# `use moss_playback::{self, ..}` / `use moss_playback;`: name the crate, in
# that file and in the child module files that take its names through
# `use super::*` (src/a/b.rs under src/a/mod.rs or src/a.rs; a `#[path]`
# tests file src/a/b_tests.rs under src/a/b.rs).
named=()
while IFS= read -r -d '' f; do named+=("$f"); done < <(rs_files "${outside[@]}" \
    | xargs -0 -r perl -0ne 'print "$ARGV\0" if /use moss_playback::\{\s*self\b|^use moss_playback;/m' || true)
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
        s/use moss_playback::\{\s*self,\s*([^}]*)\}/use moss_playback::{$1}/g;
        s/^use moss_playback;\n//mg;
        s/use moss_playback::\{([\w]+)\};/use moss_playback::$1;/g;
    ' "${named[@]}"
    # Not after one `.` (`x.playback::<T>()`); after `..` it is a path.
    perl -pi -e 's/(?:(?<![\$\w:".])|(?<=\.\.))playback::/moss_playback::/g' \
        "${named[@]}" ${children[@]+"${children[@]}"}
fi

status=0
while IFS= read -r hit; do
    echo "step-09-playback: not rewritten, fix by hand: $hit" >&2
    status=1
done < <(rs_files "${outside[@]}" | xargs -0 -r perl -0ne '
    while (/(^|[^\$\w"])crate::(playback|lounge|scan)\b|use moss_playback(::\{\s*self\b|;)/mg) { print "$ARGV: $&\n" }
' || true)
while IFS= read -r hit; do
    echo "step-09-playback: not rewritten, fix by hand: $hit" >&2
    status=1
done < <(rs_files crates/playback | xargs -0 -r perl -0ne '
    while (/(^|[^\$\w])crate::playback\b/mg) { print "$ARGV: $&\n" }
' || true)
# The rewrite outside the crate leaves strings alone (log targets name
# modules), but a path in a string attribute (`deserialize_with = "crate::..`)
# must follow the move.
while IFS= read -r hit; do
    echo "step-09-playback: string path not rewritten, fix by hand: $hit" >&2
    status=1
done < <(rs_files "${outside[@]}" | xargs -0 -r perl -ne '
    print "$ARGV:$.: $&\n" while /"crate::(?:playback|lounge|scan)\b/g; close ARGV if eof;
' || true)
while IFS= read -r hit; do
    echo "step-09-playback: warning: check this path by hand: $hit" >&2
done < <(rs_files "${outside[@]}" | xargs -0 -r perl -0ne '
    while (/use crate::\{([^;]*?)\};/sg) {
        print "$ARGV: use crate::{..} names playback, lounge or scan\n"
            if $1 =~ /(^|[\s,{])(playback|lounge|scan)(::|[\s,}]|$)/;
    }
    # A `super::` chain that climbs to the crate root (src/a/b.rs needs two).
    (my $m = $ARGV) =~ s{^src/}{};
    $m =~ s{(/mod)?\.rs$}{};
    my $depth = ($m =~ tr{/}{}) + 1;
    while (/\b((?:super::)+)(playback|lounge|scan)\b/g) {
        my $n = () = $1 =~ /super::/g;
        print "$ARGV: $1$2\n" if $ARGV =~ m{^src/} && $n >= $depth;
    }
' || true)

# Imports move: `moss_playback` sorts apart from `crate::`.
cargo fmt --all
exit $status
