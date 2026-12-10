#!/usr/bin/env bash
# M-L2 step 10: move the acquisition module into the `moss-acquisition` crate
# (crates/acquisition) and rewrite the paths that name it.
#
#   src/acquisition/mod.rs -> crates/acquisition/src/lib.rs
#   src/acquisition/*      -> crates/acquisition/src/*
#
# Inside the crate `crate::acquisition::` becomes `crate::` and
# `moss::acquisition` becomes `crate`. Everywhere else `crate::acquisition` /
# `moss::acquisition` become `moss_acquisition`, except inside string literals
# (log targets and log lines name modules as text). Bare `acquisition::` paths
# are not rewritten: admin has an `acquisition` module of its own, and no file
# imports `use crate::acquisition::{self, ..}` (the script fails if one does).
# The InfiniDysk list in scripts/check-usenet-boundary.sh follows the move.
#
# Idempotent: the moves run only while the sources exist. A branch that rebases
# over this step runs it to rewrite the paths in its own changes. It exits
# non-zero if a form it must rewrite is left (also a "crate::.." string path),
# and warns about forms it does not rewrite (grouped `use crate::{..}` imports,
# `super::` paths to the root).
#
# Usage: scripts/crate-split/step-10-acquisition.sh
set -euo pipefail
cd "$(dirname "${BASH_SOURCE[0]}")/../.."

dst=crates/acquisition/src
if [[ -f src/acquisition/mod.rs ]]; then
    mkdir -p "$dst"
    git mv src/acquisition/mod.rs "$dst/lib.rs"
fi
if [[ -d src/acquisition ]]; then
    for f in src/acquisition/*; do
        if [[ -e "$f" ]]; then git mv "$f" "$dst/"; fi
    done
    rmdir src/acquisition 2>/dev/null || true
fi
if [[ ! -f crates/acquisition/Cargo.toml ]]; then
    echo "step-10-acquisition: crates/acquisition/Cargo.toml is missing (it comes with the step-10 commit)" >&2
    exit 1
fi

perl -0pi -e 's/^pub mod acquisition;\n//mg' src/lib.rs
# Every crate root denies unsafe code (scripts/check-usenet-boundary.sh).
if ! grep -q '^#!\[deny(unsafe_code)\]' "$dst/lib.rs"; then
    perl -0pi -e 's/\A((?:\/\/![^\n]*\n)*)/$1#![deny(unsafe_code)]\n/' "$dst/lib.rs"
fi
perl -pi -e 's{^(\s+)src/acquisition/}{$1crates/acquisition/src/}' scripts/check-usenet-boundary.sh

# Tracked and new .rs files that exist in the work tree.
rs_files() {
    git ls-files -z --cached --others --exclude-standard -- "$@" \
        | while IFS= read -r -d '' f; do
            if [[ $f == *.rs && -f $f ]]; then printf '%s\0' "$f"; fi
        done
}

# Inside the crate.
rs_files crates/acquisition | xargs -0 -r perl -pi -e '
    s/(?<![\$\w])crate::acquisition::/crate::/g;
    s/(?<![\$\w"])moss::acquisition\b/crate/g;
'

# Everywhere else, not inside a string literal (an odd number of quotes
# before the match on its line).
outside=(src tests benches examples crates ':!crates/acquisition')
rs_files "${outside[@]}" | xargs -0 -r perl -pi -e '
    sub in_str { my $n = () = $_[0] =~ /(?<!\\)"/g; $n % 2 }
    s/(?<![\$\w"])(?:crate|moss)::acquisition\b/in_str($`) ? $& : "moss_acquisition"/ge;
    s{`src/acquisition}{`crates/acquisition/src}g;
'

status=0
while IFS= read -r hit; do
    echo "step-10-acquisition: not rewritten, fix by hand: $hit" >&2
    status=1
done < <(rs_files "${outside[@]}" | xargs -0 -r perl -0ne '
    while (/(^|[^\$\w"])crate::acquisition\b|use moss_acquisition(::\{\s*self\b|;)/mg) { print "$ARGV: $&\n" }
' || true)
while IFS= read -r hit; do
    echo "step-10-acquisition: not rewritten, fix by hand: $hit" >&2
    status=1
done < <(rs_files crates/acquisition | xargs -0 -r perl -0ne '
    while (/(^|[^\$\w])crate::acquisition\b/mg) { print "$ARGV: $&\n" }
' || true)
while IFS= read -r hit; do
    echo "step-10-acquisition: string path not rewritten, fix by hand: $hit" >&2
    status=1
done < <(rs_files "${outside[@]}" | xargs -0 -r perl -ne '
    print "$ARGV:$.: $&\n" while /"crate::acquisition\b/g; close ARGV if eof;
' || true)
while IFS= read -r hit; do
    echo "step-10-acquisition: warning: check this path by hand: $hit" >&2
done < <(rs_files "${outside[@]}" | xargs -0 -r perl -0ne '
    while (/use crate::\{([^;]*?)\};/sg) {
        print "$ARGV: use crate::{..} names acquisition\n"
            if $1 =~ /(^|[\s,{])acquisition(::|[\s,}]|$)/;
    }
    (my $m = $ARGV) =~ s{^src/}{};
    $m =~ s{(/mod)?\.rs$}{};
    my $depth = ($m =~ tr{/}{}) + 1;
    while (/\b((?:super::)+)acquisition\b/g) {
        my $n = () = $1 =~ /super::/g;
        print "$ARGV: $1acquisition\n" if $ARGV =~ m{^src/} && $n >= $depth;
    }
' || true)

# Imports move: `moss_acquisition` sorts apart from `crate::`.
cargo fmt --all
exit $status
