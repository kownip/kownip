#!/usr/bin/env bash
# The mock boundary check.
#
# The moss-mock crate (crates/mock) holds stand-ins for testing and offline
# development (the fake TMDB API, the canned vod engine). Product code must
# never use it. This script fails when
#   - a crate's [dependencies] or [build-dependencies] (target sections and
#     `[dependencies.moss-mock]` tables included) name moss-mock, except
#     moss's optional one behind its `mock` feature (for the tmdb-stub
#     binary);
#   - a source file outside the allowed places names `moss_mock`.
#
# Allowed:
#   crates/mock/**              the crate itself
#   src/bin/tmdb-stub.rs        the stub's binary
#   unit-test files             tests.rs, *_tests.rs, anything under a tests/ dir
#   tests/, benches/, examples/ test, bench and example targets
#
# Usage: scripts/check-mock-boundary.sh

set -euo pipefail

root=$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)
cd "$root"

status=0

# Only [dev-dependencies] (and moss's optional dependency) may name moss-mock.
while IFS= read -r manifest; do
    while IFS= read -r entry; do
        [[ -z "$entry" ]] && continue
        if [[ "$manifest" == Cargo.toml && "$entry" == *"optional = true"* ]]; then
            continue
        fi
        echo "mock boundary: $manifest: [dependencies] names moss-mock: $entry" >&2
        status=1
    done < <(awk '
        /^\[/ {
            deps = ($0 ~ /^\[(target\..*\.)?(build-)?dependencies\]$/)
            if ($0 ~ /^\[(target\..*\.)?(build-)?dependencies\.moss-mock\]$/) print
            next
        }
        deps && /^moss-mock[ .=]/ { print }
    ' "$manifest")
done < <(ls Cargo.toml crates/*/Cargo.toml)

while IFS=: read -r file line text; do
    [[ -z "$file" ]] && continue
    case "$file" in
        crates/mock/*|src/bin/tmdb-stub.rs) continue ;;
        */tests.rs|*_tests.rs|*/tests/*|tests/*|benches/*|examples/*) continue ;;
    esac
    echo "mock boundary: $file:$line uses moss-mock: $text" >&2
    status=1
done < <(grep -rn --include='*.rs' -E '\bmoss_mock\b' src tests benches examples crates 2>/dev/null || true)

if [[ $status -ne 0 ]]; then
    echo "mock boundary: product code may not use moss-mock (see scripts/check-mock-boundary.sh)" >&2
fi
exit $status
