#!/usr/bin/env bash
# M-L2 step 2: move platform, timestamp, schedule and http into the
# `moss-platform` crate (crates/platform) and rewrite the paths that name them.
#
#   src/platform/mod.rs -> crates/platform/src/lib.rs
#   src/platform/*      -> crates/platform/src/*
#   src/timestamp.rs    -> crates/platform/src/timestamp.rs   (moss_platform::timestamp)
#   src/schedule.rs     -> crates/platform/src/schedule.rs    (moss_platform::schedule)
#   src/schedule/       -> crates/platform/src/schedule/
#   src/http/mod.rs     -> crates/platform/src/http/pages.rs  (moss_platform::http::pages)
#
# Inside the crate `crate::platform::` becomes `crate::` and the old
# `crate::http::{not_found, method_not_allowed}` become
# `crate::http::pages::..`. Everywhere else `crate::platform` /
# `moss::platform` become `moss_platform`, `crate::timestamp` and
# `crate::schedule` become `moss_platform::timestamp` / `::schedule`, and
# `crate::http::` becomes `moss_platform::http::pages::`. String literals
# (tracing targets such as "moss::platform::tasks") are left alone.
# `golden::check` takes the caller's manifest dir: each call passes
# `env!("CARGO_MANIFEST_DIR")`. The test certificate is
# `moss_platform::tls::testing::TestCert` (was `tls::tests::TestCert`).
#
# Idempotent: the moves run only while the sources exist. A branch that rebases
# over this step runs it to rewrite the paths in its own changes. It exits
# non-zero if a form it must rewrite is left, and warns about forms it does not
# rewrite (grouped `use crate::{..}` imports, `super::` paths).
#
# Usage: scripts/crate-split/step-02-platform.sh
set -euo pipefail
cd "$(dirname "${BASH_SOURCE[0]}")/../.."

dst=crates/platform/src
if [[ -f src/platform/mod.rs ]]; then
    mkdir -p "$dst"
    git mv src/platform/mod.rs "$dst/lib.rs"
fi
if [[ -d src/platform ]]; then
    for f in src/platform/*; do
        if [[ -e "$f" ]]; then git mv "$f" "$dst/"; fi
    done
    rmdir src/platform 2>/dev/null || true
fi
for f in timestamp.rs schedule.rs schedule; do
    if [[ -e "src/$f" ]]; then git mv "src/$f" "$dst/$f"; fi
done
if [[ -f src/http/mod.rs ]]; then
    git mv src/http/mod.rs "$dst/http/pages.rs"
    rmdir src/http 2>/dev/null || true
fi

# Tracked and new .rs files that exist in the work tree.
rs_files() {
    git ls-files -z --cached --others --exclude-standard -- "$@" \
        | while IFS= read -r -d '' f; do
            if [[ $f == *.rs && -f $f ]]; then printf '%s\0' "$f"; fi
        done
}

# Inside the crate.
rs_files crates/platform | xargs -0 -r perl -pi -e '
    s/(?<![\$\w"])crate::http::(not_found|method_not_allowed)\b/crate::http::pages::$1/g;
    s/(?<![\$\w"])crate::platform::/crate::/g;
    s/(?<![\$\w"])moss::platform\b/moss_platform/g;
    s/(?<![\$\w"])moss::(timestamp|schedule)\b/moss_platform::$1/g;
'

# Everywhere else.
outside=(src tests benches examples crates ':!crates/platform')
rs_files "${outside[@]}" | xargs -0 -r perl -pi -e '
    s/(?<![\$\w"])(?:crate|moss)::platform\b/moss_platform/g;
    s/(?<![\$\w"])(?:crate|moss)::(timestamp|schedule)\b/moss_platform::$1/g;
    s/(?<![\$\w"])(?:crate|moss)::http::(?!pages::)/moss_platform::http::pages::/g;
    s/moss_platform::tls::tests::TestCert\b/moss_platform::tls::testing::TestCert/g;
    s/use moss_platform::tls::\{self, tests::TestCert\};/use moss_platform::tls::{self, testing::TestCert};/g;
'

# `golden::check` calls gain the caller's manifest dir (whole-file mode: after
# fmt the argument sits on the next line).
rs_files "${outside[@]}" | xargs -0 -r perl -0pi -e '
    s/moss_platform::golden::check\((?!\s*env!)/moss_platform::golden::check(env!("CARGO_MANIFEST_DIR"), /g;
'

# The one grouped import that names platform (src/admin/images.rs).
f=src/admin/images.rs
if [[ -f $f ]]; then
    perl -0pi -e '
        s/use crate::\{\n    catalog,\n    platform::api::\{self, Failure, Level\},\n\};/use crate::catalog;\nuse moss_platform::api::{self, Failure, Level};/;
    ' "$f"
fi

status=0
while IFS= read -r hit; do
    echo "step-02-platform: not rewritten, fix by hand: $hit" >&2
    status=1
done < <(rs_files "${outside[@]}" | xargs -0 -r grep -nE '(^|[^$[:alnum:]_"])crate::(platform|timestamp|schedule|http)\b|use moss_platform(::\{self|;)' || true)
while IFS= read -r hit; do
    echo "step-02-platform: warning: check this path by hand: $hit" >&2
done < <(rs_files "${outside[@]}" | xargs -0 -r perl -0ne '
    while (/use crate::\{([^;]*?)\};/sg) {
        print "$ARGV: use crate::{..} names platform, timestamp, schedule or http\n"
            if $1 =~ /(^|[\s,{])(platform|timestamp|schedule|http)(::|[\s,}]|$)/;
    }
    # A `super::` chain that climbs to the crate root (src/a/b.rs needs two).
    (my $m = $ARGV) =~ s{^src/}{};
    $m =~ s{(/mod)?\.rs$}{};
    my $depth = ($m =~ tr{/}{}) + 1;
    while (/\b((?:super::)+)(platform|timestamp|schedule|http)\b/g) {
        my $n = () = $1 =~ /super::/g;
        print "$ARGV: $1$2\n" if $ARGV =~ m{^src/} && $n >= $depth;
    }
' || true)

# Imports move: `moss_platform` sorts apart from `crate::`.
cargo fmt --all
exit $status
