#!/usr/bin/env bash
# M-L2 step 13: cleanup after the moves.
#
# - Drops the dependencies of the moss package (the root Cargo.toml's
#   [dependencies] and [dev-dependencies]) that its own code (src/, tests/,
#   benches/, examples/) no longer names: they moved with the code into the
#   crates. Workspace declarations that no package uses any more go too.
#   Feature unification is unchanged: every crate still resolves with the
#   same features (checked by hand with cargo tree, all targets).
# - Retires scripts/check-module-cycles.py and its make check line: src/ has
#   no feature modules left to cycle, and Cargo refuses crate cycles.
#
# The boundary scripts (vod, mock, usenet) are hand edits of this step.
# Idempotent: a rerun finds nothing to remove.
#
# Usage: scripts/crate-split/step-13-cleanup.sh

set -euo pipefail

root=$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)
cd "$root"

[[ -f Cargo.toml && -d crates/files && -d crates/search ]] \
    || { echo "step 13: run after step 12 (crates/files, crates/search)" >&2; exit 1; }

normal='argon2 aws-lc-rs flate2 getrandom hex hmac http-body image ipnet itoa
nfsserve postgres regex rustix serde_ignored sqlx subtle sysinfo
unicode-normalization webauthn-rs-proto x509-parser toml croner chrono
iana-time-zone roxmltree sha1 librqbit rusty-chromaprint bytes'
dev='rcgen md-5'

# Remove `<name>.workspace = true` / `<name> = {..}` lines from one section
# of the [package] part (the sections after [package]; the workspace tables
# come before it).
drop() {
    local section=$1; shift
    NAMES="$*" SECTION="$section" perl -0pi -e '
        my %drop = map { $_ => 1 } split " ", $ENV{NAMES};
        my $want = $ENV{SECTION};
        my ($head, $pkg) = /\A(.*?)(^\[package\]\n.*)\z/ms or die "no [package]\n";
        my $in = 0;
        $pkg = join "", map {
            $in = ($1 eq $want) if /^\[([^\]]+)\]/;
            ($in && /^([A-Za-z0-9_-]+)\s*(?:\.workspace|=)/ && $drop{$1}) ? "" : $_
        } split /^/m, $pkg;
        $_ = $head . $pkg;
    ' Cargo.toml
}
drop dependencies $normal
drop dev-dependencies $dev

# A workspace declaration that no package names any more.
used=$(cargo metadata --no-deps --format-version 1 --offline \
    | python3 -c 'import json, sys; print(" ".join({d["name"] for p in json.load(sys.stdin)["packages"] for d in p["dependencies"]}))')
unused=$(USED="$used" perl -ne '
    BEGIN { %used = map { $_ => 1 } split " ", $ENV{USED} }
    $in = ($1 eq "workspace.dependencies") if /^\[([^\]]+)\]/;
    next unless $in && /^([A-Za-z0-9_-]+)\s*=\s*(.*)$/;
    my ($key, $spec) = ($1, $2);
    my $pkg = $spec =~ /\bpackage\s*=\s*"([^"]+)"/ ? $1 : $key;
    print "$key\n" unless $used{$pkg};
' Cargo.toml | tr '\n' ' ')
if [[ -n "$unused" ]]; then
    NAMES="$unused" perl -0pi -e '
        my %drop = map { $_ => 1 } split " ", $ENV{NAMES};
        my ($ws, $rest) = /\A(.*?^\[workspace\.dependencies\]\n.*?)(^\[(?!workspace\.dependencies).*)\z/ms or die;
        # A declaration and the comment lines right above it go together.
        my @out; my @pending;
        for (split /^/m, $ws) {
            if (/^#/) { push @pending, $_; next }
            if (/^([A-Za-z0-9_-]+)\s*=/ && $drop{$1}) { @pending = (); next }
            push @out, @pending, $_; @pending = ();
        }
        $_ = join("", @out, @pending) . $rest;
    ' Cargo.toml
fi

if [[ -f scripts/check-module-cycles.py ]]; then
    git rm -q scripts/check-module-cycles.py 2>/dev/null || rm scripts/check-module-cycles.py
fi
perl -ni -e 'print unless m{python3 scripts/check-module-cycles\.py}' Makefile

cargo update --workspace --offline -q

status=0
grep -q 'check-module-cycles' Makefile && { echo "step 13: make check still runs the cycle script" >&2; status=1; }
for n in $normal; do
    sed -n '/^\[package\]/,$p' Cargo.toml | sed -n '/^\[dependencies\]/,/^\[/p' \
        | grep -qE "^$n[ .=]" && { echo "step 13: moss still depends on $n" >&2; status=1; }
done
exit $status
