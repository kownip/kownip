#!/usr/bin/env bash
# M-L2 step 4: move mock into the `moss-mock` crate (crates/mock), a
# dev-dependency of every crate whose tests use it, and an optional dependency
# of moss behind its `mock` feature (for the tmdb-stub binary). Rewrite the
# paths that name it.
#
#   src/mock/mod.rs    -> crates/mock/src/lib.rs
#   src/mock/*         -> crates/mock/src/*
#   src/mock/tmdb/tests.rs -> src/metadata/mock_tmdb_tests.rs (they test moss's
#                         TMDB/TVDB clients against the stub, so they live with
#                         the clients)
#
# Inside the crate the fixture paths under the repo root gain `../../`.
# Everywhere else `crate::mock` / `moss::mock` become `moss_mock`. The tests
# moved into metadata name the stub as `moss_mock::tmdb::Server`.
#
# Idempotent: the moves run only while the sources exist. A branch that rebases
# over this step runs it to rewrite the paths in its own changes. It exits
# non-zero if a form it must rewrite is left, and warns about forms it does not
# rewrite (grouped `use crate::{..}` imports, `super::` paths to the root).
#
# Usage: scripts/crate-split/step-04-mock.sh
set -euo pipefail
cd "$(dirname "${BASH_SOURCE[0]}")/../.."

dst=crates/mock/src
if [[ -f src/mock/tmdb/tests.rs ]]; then
    git mv src/mock/tmdb/tests.rs src/metadata/mock_tmdb_tests.rs
fi
if [[ -f src/mock/mod.rs ]]; then
    mkdir -p "$dst"
    git mv src/mock/mod.rs "$dst/lib.rs"
fi
if [[ -d src/mock ]]; then
    for f in src/mock/*; do
        if [[ -e "$f" ]]; then git mv "$f" "$dst/"; fi
    done
    rmdir src/mock 2>/dev/null || true
fi
if [[ ! -f crates/mock/Cargo.toml ]]; then
    echo "step-04-mock: crates/mock/Cargo.toml is missing (it comes with the step-4 commit)" >&2
    exit 1
fi

# The module declarations follow the moves.
perl -0pi -e 's/\n*#\[cfg\(any\(test, feature = "mock"\)\)\]\npub mod mock;\n/\n/' src/lib.rs
# (The `Alias` doc line sat above `mod tests;`; it goes back to `Alias`.)
perl -0pi -e '
    s/(\/\/\/ An alternative title of a title\.\n)#\[cfg\(test\)\]\nmod tests;\nmod tvdb;\n\n/mod tvdb;\n\n$1/;
    s/\n#\[cfg\(test\)\]\nmod tests;\n/\n/;
' "$dst/tmdb/mod.rs"
if ! grep -q '^mod mock_tmdb_tests;' src/metadata/mod.rs; then
    perl -0pi -e 's/^#\[cfg\(test\)\]\nmod tests;\n/#[cfg(test)]\nmod mock_tmdb_tests;\n#[cfg(test)]\nmod tests;\n/m
        or die "step-04-mock: no `mod tests;` in src/metadata/mod.rs\n"' src/metadata/mod.rs
fi
perl -0pi -e 's/^use super::Server;\n/use moss_mock::tmdb::Server;\n/m' src/metadata/mock_tmdb_tests.rs

# Tracked and new .rs files that exist in the work tree.
rs_files() {
    git ls-files -z --cached --others --exclude-standard -- "$@" \
        | while IFS= read -r -d '' f; do
            if [[ $f == *.rs && -f $f ]]; then printf '%s\0' "$f"; fi
        done
}

# Inside the crate.
rs_files crates/mock | xargs -0 -r perl -pi -e '
    s/(?<![\$\w"])crate::mock::/crate::/g;
    s{env!\("CARGO_MANIFEST_DIR"\)\)\.join\("testdata/}{env!("CARGO_MANIFEST_DIR")).join("../../testdata/}g;
'

# Everywhere else.
outside=(src tests benches examples crates ':!crates/mock')
rs_files "${outside[@]}" | xargs -0 -r perl -pi -e '
    s/(?<![\$\w"])(?:crate|moss)::mock\b/moss_mock/g;
'
# `use moss_mock::{self, ..}` / `use moss_mock;`: name the crate.
rs_files "${outside[@]}" \
    | xargs -0 -r perl -0ne 'print "$ARGV\0" if /use moss_mock::\{\s*self\b|^use moss_mock;/m' \
    | xargs -0 -r perl -0pi -e '
        s/use moss_mock::\{\s*self,\s*([^}]*)\}/use moss_mock::{$1}/g;
        s/^use moss_mock;\n//mg;
        s/use moss_mock::\{([\w]+)\};/use moss_mock::$1;/g;
    ' || true
# A bare `mock::` path named the old module through `self`; outside the crate
# it can only mean that module.
rs_files "${outside[@]}" | xargs -0 -r perl -pi -e '
    s/(?<![\$\w:"])mock::(http|oidc|tmdb|vod)\b/moss_mock::$1/g;
'

status=0
while IFS= read -r hit; do
    echo "step-04-mock: not rewritten, fix by hand: $hit" >&2
    status=1
done < <(rs_files "${outside[@]}" | xargs -0 -r perl -0ne '
    while (/(^|[^\$\w"])crate::mock\b|use moss_mock(::\{\s*self\b|;)/mg) { print "$ARGV: $&\n" }
' || true)
while IFS= read -r hit; do
    echo "step-04-mock: warning: check this path by hand: $hit" >&2
done < <(rs_files "${outside[@]}" | xargs -0 -r perl -0ne '
    while (/use crate::\{([^;]*?)\};/sg) {
        print "$ARGV: use crate::{..} names mock\n"
            if $1 =~ /(^|[\s,{])mock(::|[\s,}]|$)/;
    }
    # A `super::` chain that climbs to the crate root (src/a/b.rs needs two).
    (my $m = $ARGV) =~ s{^src/}{};
    $m =~ s{(/mod)?\.rs$}{};
    my $depth = ($m =~ tr{/}{}) + 1;
    while (/\b((?:super::)+)mock\b/g) {
        my $n = () = $1 =~ /super::/g;
        print "$ARGV: $1mock\n" if $ARGV =~ m{^src/} && $n >= $depth;
    }
' || true)

# Imports move: `moss_mock` sorts apart from `crate::`.
cargo fmt --all
exit $status
