#!/usr/bin/env bash
# M-L2 step 5: move accounts into the `moss-accounts` crate (crates/accounts)
# and rewrite the paths that name it.
#
#   src/accounts/mod.rs -> crates/accounts/src/lib.rs
#   src/accounts/*      -> crates/accounts/src/*
#
# Inside the crate `crate::accounts::` becomes `crate::`, and the fixture paths
# under the repo root gain `../../`. Everywhere else `crate::accounts` /
# `moss::accounts` become `moss_accounts`; a `use moss_accounts::{self, ..}` or
# `use moss_accounts;` goes, and that file's bare `accounts::` paths name the
# crate (a bare path elsewhere may be a local module, as in spec_gate).
#
# `crate::USER_AGENT` (moss's lib root) moves with accounts to moss_platform.
#
# Idempotent: the moves run only while the sources exist. A branch that rebases
# over this step runs it to rewrite the paths in its own changes. It exits
# non-zero if a form it must rewrite is left, and warns about forms it does not
# rewrite (grouped `use crate::{..}` imports, `super::` paths to the root).
#
# Usage: scripts/crate-split/step-05-accounts.sh
set -euo pipefail
cd "$(dirname "${BASH_SOURCE[0]}")/../.."

dst=crates/accounts/src
if [[ -f src/accounts/mod.rs ]]; then
    mkdir -p "$dst"
    git mv src/accounts/mod.rs "$dst/lib.rs"
fi
if [[ -d src/accounts ]]; then
    for f in src/accounts/*; do
        if [[ -e "$f" ]]; then git mv "$f" "$dst/"; fi
    done
    rmdir src/accounts 2>/dev/null || true
fi
if [[ ! -f crates/accounts/Cargo.toml ]]; then
    echo "step-05-accounts: crates/accounts/Cargo.toml is missing (it comes with the step-5 commit)" >&2
    exit 1
fi

# The module declaration follows the move.
perl -0pi -e 's/^pub mod accounts;\n//m' src/lib.rs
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
rs_files crates/accounts | xargs -0 -r perl -pi -e '
    s/(?<![\$\w"])crate::accounts::/crate::/g;
    s/(?<![\$\w"])moss::accounts\b/moss_accounts/g;
    s{env!\("CARGO_MANIFEST_DIR"\)\)\.join\("tests/fixtures/}{env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/}g;
    s{env!\("CARGO_MANIFEST_DIR"\), "/tests/fixtures/}{env!("CARGO_MANIFEST_DIR"), "/../../tests/fixtures/}g;
'
# golden::check(env!("CARGO_MANIFEST_DIR"), ..) reads <dir>/tests/fixtures.
rs_files crates/accounts | xargs -0 -r perl -0pi -e '
    s/golden::check\(\s*env!\("CARGO_MANIFEST_DIR"\)\s*,/golden::check(concat!(env!("CARGO_MANIFEST_DIR"), "\/..\/.."),/g;
'

# accounts names moss's USER_AGENT, which moves to moss_platform with it.
rs_files src tests benches examples crates ':!crates/platform' | xargs -0 -r perl -pi -e '
    s/(?<![\$\w:"])(?:crate|moss)::USER_AGENT\b/moss_platform::USER_AGENT/g;
'

# Everywhere else.
outside=(src tests benches examples crates ':!crates/accounts')
rs_files "${outside[@]}" | xargs -0 -r perl -pi -e '
    s/(?<![\$\w"])(?:crate|moss)::accounts\b/moss_accounts/g;
    # The passkey helpers other tests share moved to `passkeys::testing`.
    s/\bmoss_accounts::passkeys::tests::/moss_accounts::passkeys::testing::/g;
'
# `use moss_accounts::{self, ..}` / `use moss_accounts;`: name the crate.
rs_files "${outside[@]}" \
    | xargs -0 -r perl -0ne 'print "$ARGV\0" if /use moss_accounts::\{\s*self\b|^use moss_accounts;/m' \
    | xargs -0 -r perl -0pi -e '
        s/use moss_accounts::\{\s*self,\s*([^}]*)\}/use moss_accounts::{$1}/g;
        s/^use moss_accounts;\n//mg;
        s/use moss_accounts::\{([\w]+)\};/use moss_accounts::$1;/g;
        # The file named the module through `self`: its bare paths name the crate.
        s/(?<![\$\w:"])accounts::/moss_accounts::/g;
    ' || true

status=0
while IFS= read -r hit; do
    echo "step-05-accounts: not rewritten, fix by hand: $hit" >&2
    status=1
done < <(rs_files "${outside[@]}" | xargs -0 -r perl -0ne '
    while (/(^|[^\$\w"])crate::accounts\b|use moss_accounts(::\{\s*self\b|;)/mg) { print "$ARGV: $&\n" }
' || true)
while IFS= read -r hit; do
    echo "step-05-accounts: warning: check this path by hand: $hit" >&2
done < <(rs_files "${outside[@]}" | xargs -0 -r perl -0ne '
    while (/use crate::\{([^;]*?)\};/sg) {
        print "$ARGV: use crate::{..} names accounts\n"
            if $1 =~ /(^|[\s,{])accounts(::|[\s,}]|$)/;
    }
    # A `super::` chain that climbs to the crate root (src/a/b.rs needs two).
    (my $m = $ARGV) =~ s{^src/}{};
    $m =~ s{(/mod)?\.rs$}{};
    my $depth = ($m =~ tr{/}{}) + 1;
    while (/\b((?:super::)+)accounts\b/g) {
        my $n = () = $1 =~ /super::/g;
        print "$ARGV: $1accounts\n" if $ARGV =~ m{^src/} && $n >= $depth;
    }
' || true)

# Imports move: `moss_accounts` sorts apart from `crate::`.
cargo fmt --all
exit $status
