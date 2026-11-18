#!/usr/bin/env bash
# The mock boundary check.
#
# `src/mock/` holds stand-ins for testing and offline development (the fake
# TMDB API, the canned vod engine). It is compiled only for tests or with the
# `mock` feature, so product code must never use it. This script fails when a
# source file outside the allowed places names the `mock` module.
#
# Allowed:
#   src/mock/**                 the module itself
#   src/bin/tmdb-stub.rs        the stub's binary
#   src/lib.rs                  declares the module
#   unit-test files in src/     tests.rs, *_tests.rs, anything under a tests/ dir
#   tests/, benches/, examples/ test, bench and example targets
#
# Usage: scripts/check-mock-boundary.sh

set -euo pipefail

root=$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)
cd "$root"

status=0
while IFS=: read -r file line text; do
    [[ -z "$file" ]] && continue
    case "$file" in
        src/mock/*|src/bin/tmdb-stub.rs|src/lib.rs) continue ;;
        */tests.rs|*_tests.rs|*/tests/*) continue ;;
    esac
    echo "mock boundary: $file:$line uses the mock module: $text" >&2
    status=1
done < <(grep -rn --include='*.rs' -E '\bmock::|(^|[^[:alnum:]_])mod mock\b|crate::mock\b' src || true)

if [[ $status -ne 0 ]]; then
    echo "mock boundary: product code may not use src/mock/ (see scripts/check-mock-boundary.sh)" >&2
fi
exit $status
