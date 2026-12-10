#!/usr/bin/env bash
# M-L2 step 11: move the admin module into the `moss-admin` crate
# (crates/admin) and rewrite the paths that name it.
#
#   src/admin/mod.rs -> crates/admin/src/lib.rs
#   src/admin/*      -> crates/admin/src/*
#
# Inside the crate `crate::admin::` becomes `crate::` and
# `moss::admin` becomes `crate`. Everywhere else `crate::admin` /
# `moss::admin` become `moss_admin`, except inside string literals
# (log targets and log lines name modules as text). Bare `admin::` paths
# are not rewritten: no file imports `use crate::admin::{self, ..}` or
# `use crate::admin;` (the script fails if one does).
#
# Idempotent: the moves run only while the sources exist. A branch that rebases
# over this step runs it to rewrite the paths in its own changes. It exits
# non-zero if a form it must rewrite is left (also a "crate::.." string path),
# and warns about forms it does not rewrite (grouped `use crate::{..}` imports,
# `super::` paths to the root).
#
# Usage: scripts/crate-split/step-11-admin.sh
set -euo pipefail
cd "$(dirname "${BASH_SOURCE[0]}")/../.."

dst=crates/admin/src
if [[ -f src/admin/mod.rs ]]; then
    mkdir -p "$dst"
    git mv src/admin/mod.rs "$dst/lib.rs"
fi
if [[ -d src/admin ]]; then
    for f in src/admin/*; do
        if [[ -e "$f" ]]; then git mv "$f" "$dst/"; fi
    done
    rmdir src/admin 2>/dev/null || true
fi
if [[ ! -f crates/admin/Cargo.toml ]]; then
    echo "step-11-admin: crates/admin/Cargo.toml is missing (it comes with the step-11 commit)" >&2
    exit 1
fi

perl -0pi -e 's/^pub mod admin;\n//mg' src/lib.rs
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
rs_files crates/admin | xargs -0 -r perl -pi -e '
    s/(?<![\$\w])crate::admin::/crate::/g;
    s/(?<![\$\w"])moss::admin\b/crate/g;
'

# Everywhere else, not inside a string literal (an odd number of quotes
# before the match on its line).
outside=(src tests benches examples crates ':!crates/admin')
rs_files "${outside[@]}" | xargs -0 -r perl -pi -e '
    sub in_str { my $n = () = $_[0] =~ /(?<!\\)"/g; $n % 2 }
    s/(?<![\$\w"])(?:crate|moss)::admin\b/in_str($`) ? $& : "moss_admin"/ge;
    s{`src/admin}{`crates/admin/src}g;
'

status=0
while IFS= read -r hit; do
    echo "step-11-admin: not rewritten, fix by hand: $hit" >&2
    status=1
done < <(rs_files "${outside[@]}" | xargs -0 -r perl -0ne '
    while (/(^|[^\$\w"])crate::admin\b|use moss_admin(::\{\s*self\b|;)/mg) { print "$ARGV: $&\n" }
' || true)
while IFS= read -r hit; do
    echo "step-11-admin: not rewritten, fix by hand: $hit" >&2
    status=1
done < <(rs_files crates/admin | xargs -0 -r perl -0ne '
    while (/(^|[^\$\w])crate::admin\b/mg) { print "$ARGV: $&\n" }
' || true)
while IFS= read -r hit; do
    echo "step-11-admin: string path not rewritten, fix by hand: $hit" >&2
    status=1
done < <(rs_files "${outside[@]}" | xargs -0 -r perl -ne '
    print "$ARGV:$.: $&\n" while /"crate::admin\b/g; close ARGV if eof;
' || true)
while IFS= read -r hit; do
    echo "step-11-admin: warning: check this path by hand: $hit" >&2
done < <(rs_files "${outside[@]}" | xargs -0 -r perl -0ne '
    while (/use crate::\{([^;]*?)\};/sg) {
        print "$ARGV: use crate::{..} names admin\n"
            if $1 =~ /(^|[\s,{])admin(::|[\s,}]|$)/;
    }
    (my $m = $ARGV) =~ s{^src/}{};
    $m =~ s{(/mod)?\.rs$}{};
    my $depth = ($m =~ tr{/}{}) + 1;
    while (/\b((?:super::)+)admin\b/g) {
        my $n = () = $1 =~ /super::/g;
        print "$ARGV: $1admin\n" if $ARGV =~ m{^src/} && $n >= $depth;
    }
' || true)

# Imports move: `moss_admin` sorts apart from `crate::`.
cargo fmt --all
exit $status
