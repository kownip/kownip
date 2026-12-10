#!/usr/bin/env bash
# M-L2 step 14b: the scan module of moss-playback becomes the `moss-scan`
# crate (crates/scan), below moss-playback, and the paths that name it are
# rewritten.
#
#   crates/playback/src/scan/mod.rs -> crates/scan/src/lib.rs
#   crates/playback/src/scan/*      -> crates/scan/src/*
#
# Inside the crate `crate::scan::` becomes `crate::` (and
# `moss_playback::scan` becomes `crate`). Everywhere else
# `crate::scan` / `moss_playback::scan` become `moss_scan`, except inside
# string literals (log targets and log lines name modules as text). A
# `use moss_scan::{self, ..}` or `use moss_scan;` goes, and the bare `scan::`
# paths of that file, and of its child module files that take its names
# through `use super::*`, name the crate.
#
# The playback start's Prober trait and the scan's probe timeout move to
# moss_catalog::probe (a hand edit of the step); this script rewrites their
# full paths: `crate::start::Prober` / `moss_playback::start::Prober` and
# `crate::start::PROBE_TIMEOUT` become `moss_catalog::probe::..`.
#
# The manifest lines: the workspace dependency, moss-scan for acquisition,
# admin and moss, moss-scan with `testing` as a dev-dependency of
# moss-playback, and moss-playback's chrono-tz and rustix, which only scan
# used. crates/scan/Cargo.toml comes with the step's commit.
#
# Other hand edits of the step (see its commit message): the lounge hook,
# the scan test harness as moss_scan::testing, and the hand-off tests that
# stay in moss-playback.
#
# Idempotent: the moves run only while the sources exist. A branch that
# rebases over this step runs it to rewrite the paths in its own changes. It
# exits non-zero if a form it must rewrite is left (also a string path).
#
# Usage: scripts/crate-split/step-14b-scan.sh
set -euo pipefail
cd "$(dirname "${BASH_SOURCE[0]}")/../.."

old=crates/playback/src/scan
dst=crates/scan/src
if [[ ! -f crates/scan/Cargo.toml ]]; then
    echo "step-14b-scan: crates/scan/Cargo.toml is missing (it comes with the step-14b commit)" >&2
    exit 1
fi
if [[ -f $old/mod.rs ]]; then
    mkdir -p "$dst"
    git mv "$old/mod.rs" "$dst/lib.rs"
fi
if [[ -d $old ]]; then
    for f in "$old"/*; do
        if [[ -e "$f" ]]; then git mv "$f" "$dst/"; fi
    done
    rmdir "$old" 2>/dev/null || true
fi

perl -0pi -e 's/^pub mod scan;\n//mg' crates/playback/src/lib.rs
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

all=(src tests benches examples crates)

# The Prober trait and the probe timeout are in moss_catalog::probe.
rs_files "${all[@]}" | xargs -0 -r perl -pi -e '
    s/(?<![\$\w"])(?:crate|moss_playback)::start::(Prober|PROBE_TIMEOUT)\b/moss_catalog::probe::$1/g;
'

# Inside the crate.
rs_files crates/scan | xargs -0 -r perl -pi -e '
    s/(?<![\$\w])crate::scan::/crate::/g;
    s/(?<![\$\w"])moss_playback::scan\b/crate/g;
    s{`crates/playback/src/scan}{`crates/scan/src}g;
'

# Everywhere else.
outside=(src tests benches examples crates ':!crates/scan')
rs_files "${outside[@]}" | xargs -0 -r perl -pi -e '
    sub in_str { my $n = () = $_[0] =~ /(?<!\\)"/g; $n % 2 }
    s/(?<![\$\w"])moss_playback::scan\b/in_str($`) ? $& : "moss_scan"/ge;
    s/(?<![\$\w":])crate::scan\b/in_str($`) ? $& : "moss_scan"/ge if $ARGV =~ m{^crates/playback/};
    s{`crates/playback/src/scan}{`crates/scan/src}g;
'
# `use moss_scan::{self, ..}` / `use moss_scan;`: name the crate, in that
# file and in the child module files that take its names through
# `use super::*` (src/a/b.rs under src/a/mod.rs or src/a.rs; a `#[path]`
# tests file src/a/b_tests.rs under src/a/b.rs).
named=()
while IFS= read -r -d '' f; do named+=("$f"); done < <(rs_files "${outside[@]}" \
    | xargs -0 -r perl -0ne 'print "$ARGV\0" if /use moss_scan::\{\s*self\b|^use moss_scan;/m' || true)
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
        s/use moss_scan::\{\s*self,\s*([^}]*)\}/use moss_scan::{$1}/g;
        s/^use moss_scan;\n//mg;
        s/use moss_scan::\{([\w]+)\};/use moss_scan::$1;/g;
    ' "${named[@]}"
    # Not after one `.` (`x.scan::<T>()`); after `..` it is a path.
    perl -pi -e 's/(?:(?<![\$\w:".])|(?<=\.\.))scan::/moss_scan::/g' \
        "${named[@]}" ${children[@]+"${children[@]}"}
fi

# The manifests.
manifest_line() { # <file> <after-regex> <line>: insert <line> after the first match, once
    local file=$1 after=$2 line=$3
    if ! grep -qxF -- "$line" "$file"; then
        AFTER=$after LINE=$line perl -0pi -e 'my $after = $ENV{AFTER}; s/^((?:$after).*\n)/$1$ENV{LINE}\n/m' "$file"
        grep -qxF -- "$line" "$file" || { echo "step-14b-scan: could not add '$line' to $file" >&2; exit 1; }
    fi
}
manifest_line Cargo.toml 'moss-playback = \{ path' 'moss-scan = { path = "crates/scan" }'
manifest_line Cargo.toml 'moss-playback\.workspace = true' 'moss-scan.workspace = true'
manifest_line crates/acquisition/Cargo.toml 'moss-playback\.workspace = true' 'moss-scan.workspace = true'
manifest_line crates/admin/Cargo.toml 'moss-playback\.workspace = true' 'moss-scan.workspace = true'
manifest_line crates/playback/Cargo.toml 'moss-platform = \{ workspace = true, features = \["testing"\] \}' \
    'moss-scan = { workspace = true, features = ["testing"] }'
perl -0pi -e 's/^chrono-tz\.workspace = true\n//m; s/^rustix\.workspace = true\n//m' crates/playback/Cargo.toml

status=0
while IFS= read -r hit; do
    echo "step-14b-scan: not rewritten, fix by hand: $hit" >&2
    status=1
done < <(rs_files "${outside[@]}" | xargs -0 -r perl -0ne '
    while (/(^|[^\$\w"])moss_playback::scan\b|use moss_scan(::\{\s*self\b|;)/mg) { print "$ARGV: $&\n" }
' || true)
while IFS= read -r hit; do
    echo "step-14b-scan: not rewritten, fix by hand: $hit" >&2
    status=1
done < <(rs_files crates/playback crates/scan | xargs -0 -r perl -0ne '
    while (/(^|[^\$\w"])crate::scan\b|(^|[^\$\w"])(?:crate|moss_playback)::start::(?:Prober|PROBE_TIMEOUT)\b/mg) { print "$ARGV: $&\n" }
' || true)
while IFS= read -r hit; do
    echo "step-14b-scan: not rewritten, fix by hand: $hit" >&2
    status=1
done < <(rs_files "${all[@]}" | xargs -0 -r perl -0ne '
    while (/moss_playback::start::(?:Prober|PROBE_TIMEOUT)\b|`crates\/playback\/src\/scan/mg) { print "$ARGV: $&\n" }
' || true)
# A path in a string (a log target, `deserialize_with = "crate::..`) must
# follow the move too.
while IFS= read -r hit; do
    echo "step-14b-scan: string path not rewritten, fix by hand: $hit" >&2
    status=1
done < <(rs_files "${all[@]}" | xargs -0 -r perl -ne '
    print "$ARGV:$.: $&\n" while /"moss_playback::scan\b/g;
    print "$ARGV:$.: $&\n" while $ARGV =~ m{^crates/(?:playback|scan)/} && /"crate::scan\b/g;
    close ARGV if eof;
' || true)

# Imports move: `moss_scan` sorts apart from `crate::`.
cargo fmt --all
exit $status
