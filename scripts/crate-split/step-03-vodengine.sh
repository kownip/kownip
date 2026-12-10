#!/usr/bin/env bash
# M-L2 step 3: move vodengine and storage into the `moss-vodengine` crate
# (crates/vodengine), the only crate that names `vod`, and rewrite the paths
# that name them.
#
#   src/vodengine/mod.rs -> crates/vodengine/src/lib.rs
#   src/vodengine/*      -> crates/vodengine/src/*
#   src/storage/         -> crates/vodengine/src/storage/   (moss_vodengine::storage)
#   tests/vod_link.rs    -> crates/vodengine/tests/vod_link.rs
#
# Inside the crate `crate::vodengine::` becomes `crate::` (`crate::storage`
# stays), and the fixture paths under the repo root gain `../../`. Everywhere
# else `crate::vodengine` / `moss::vodengine` become `moss_vodengine` and
# `crate::storage` / `moss::storage` become `moss_vodengine::storage`; a
# `use moss_vodengine::{self, ..}` or `use moss_vodengine;` goes and that file's
# bare `vodengine::` paths name the crate. The mock's two direct vod constants
# go through the crate (`moss_vodengine::CONTEXT_CANCELED`, `::ERR_TRANSCODE_OFF`).
#
# Idempotent: the moves run only while the sources exist. A branch that rebases
# over this step runs it to rewrite the paths in its own changes. It exits
# non-zero if a form it must rewrite is left, and warns about forms it does not
# rewrite (grouped `use crate::{..}` imports, `super::` paths to the root).
#
# Usage: scripts/crate-split/step-03-vodengine.sh
set -euo pipefail
cd "$(dirname "${BASH_SOURCE[0]}")/../.."

dst=crates/vodengine/src
if [[ -f src/vodengine/mod.rs ]]; then
    mkdir -p "$dst"
    git mv src/vodengine/mod.rs "$dst/lib.rs"
fi
if [[ -d src/vodengine ]]; then
    for f in src/vodengine/*; do
        if [[ -e "$f" ]]; then git mv "$f" "$dst/"; fi
    done
    rmdir src/vodengine 2>/dev/null || true
fi
if [[ -d src/storage ]]; then
    mkdir -p "$dst"
    git mv src/storage "$dst/storage"
fi
if [[ -f tests/vod_link.rs ]]; then
    mkdir -p crates/vodengine/tests
    git mv tests/vod_link.rs crates/vodengine/tests/vod_link.rs
fi

# The module declarations follow the moves: moss drops `vodengine`, `storage`
# and its `pub use vod;`; the crate root declares `storage`.
perl -0pi -e '
    s/^pub mod (?:vodengine|storage);\n//mg;
    s/\n*(?:\/\/\/[^\n]*\n)*pub use vod;\n/\n/;
' src/lib.rs
if ! grep -q '^pub mod storage;' "$dst/lib.rs"; then
    perl -0pi -e 's/^pub mod indexdb;\n/pub mod indexdb;\npub mod storage;\n/m or die "step-03-vodengine: no `pub mod indexdb;` in lib.rs\n"' "$dst/lib.rs"
fi
if [[ ! -f crates/vodengine/Cargo.toml ]]; then
    echo "step-03-vodengine: crates/vodengine/Cargo.toml is missing (it comes with the step-3 commit)" >&2
    exit 1
fi

# Tracked and new .rs files that exist in the work tree.
rs_files() {
    git ls-files -z --cached --others --exclude-standard -- "$@" \
        | while IFS= read -r -d '' f; do
            if [[ $f == *.rs && -f $f ]]; then printf '%s\0' "$f"; fi
        done
}

# Inside the crate.
rs_files crates/vodengine | xargs -0 -r perl -pi -e '
    s/(?<![\$\w"])crate::vodengine::/crate::/g;
    s/(?<![\$\w"])moss::vodengine\b/moss_vodengine/g;
    s/(?<![\$\w"])moss::storage\b/moss_vodengine::storage/g;
    s{env!\("CARGO_MANIFEST_DIR"\)\)\.join\("testdata/}{env!("CARGO_MANIFEST_DIR")).join("../../testdata/}g;
    s{env!\("CARGO_MANIFEST_DIR"\), "/tests/fixtures/}{env!("CARGO_MANIFEST_DIR"), "/../../tests/fixtures/}g;
'

# Everywhere else.
outside=(src tests benches examples crates ':!crates/vodengine')
rs_files "${outside[@]}" | xargs -0 -r perl -pi -e '
    s/(?<![\$\w"])(?:crate|moss)::vodengine\b/moss_vodengine/g;
    s/(?<![\$\w"])(?:crate|moss)::storage\b/moss_vodengine::storage/g;
    s/(?<![\$\w:"])vod::error::CONTEXT_CANCELED\b/moss_vodengine::CONTEXT_CANCELED/g;
    s/(?<![\$\w:"])vod::api::ERR_TRANSCODE_OFF\b/moss_vodengine::ERR_TRANSCODE_OFF/g;
    # The stream openers tests share moved to `storage::local::testing`.
    s/\bmoss_vodengine::storage::local::stream_tests::/moss_vodengine::storage::local::testing::/g;
'

# `use moss_vodengine::{self, ..}` / `use moss_vodengine;`: name the crate.
rs_files "${outside[@]}" \
    | xargs -0 -r perl -0ne 'print "$ARGV\0" if /use moss_vodengine::\{\s*self\b|^use moss_vodengine;/m' \
    | xargs -0 -r perl -0pi -e '
        s/use moss_vodengine::\{\s*self,\s*([^}]*)\}/use moss_vodengine::{$1}/g;
        s/^use moss_vodengine;\n//mg;
        s/use moss_vodengine::\{([\w]+)\};/use moss_vodengine::$1;/g;
    ' || true
# A bare `vodengine::` path named the old module through `self`; outside the
# crate it can only mean that module (the crate is `moss_vodengine`).
rs_files "${outside[@]}" | xargs -0 -r perl -pi -e '
    s/(?<![\$\w:"])vodengine::/moss_vodengine::/g;
'

status=0
while IFS= read -r hit; do
    echo "step-03-vodengine: not rewritten, fix by hand: $hit" >&2
    status=1
done < <(rs_files "${outside[@]}" | xargs -0 -r perl -0ne '
    while (/(^|[^\$\w"])crate::(vodengine|storage)\b|use moss_vodengine(::\{\s*self\b|;)/mg) { print "$ARGV: $&\n" }
' || true)
while IFS= read -r hit; do
    echo "step-03-vodengine: warning: check this path by hand: $hit" >&2
done < <(rs_files "${outside[@]}" | xargs -0 -r perl -0ne '
    while (/use crate::\{([^;]*?)\};/sg) {
        print "$ARGV: use crate::{..} names vodengine or storage\n"
            if $1 =~ /(^|[\s,{])(vodengine|storage)(::|[\s,}]|$)/;
    }
    # A `super::` chain that climbs to the crate root (src/a/b.rs needs two).
    (my $m = $ARGV) =~ s{^src/}{};
    $m =~ s{(/mod)?\.rs$}{};
    my $depth = ($m =~ tr{/}{}) + 1;
    while (/\b((?:super::)+)(vodengine|storage)\b/g) {
        my $n = () = $1 =~ /super::/g;
        print "$ARGV: $1$2\n" if $ARGV =~ m{^src/} && $n >= $depth;
    }
' || true)

# Imports move: `moss_vodengine` sorts apart from `crate::`.
cargo fmt --all
exit $status
