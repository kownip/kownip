#!/usr/bin/env bash
# The mock boundary check.
#
# The moss-mock crate (crates/mock) holds stand-ins for testing and offline
# development (the fake TMDB API, the canned vod engine). Product code must
# never use it. This script fails when
#   - a crate's [dependencies] or [build-dependencies] (target sections,
#     `[dependencies.moss-mock]` tables and renamed entries included) name
#     moss-mock, except moss's optional one behind its `mock` feature (for the
#     tmdb-stub binary);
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

# Only [dev-dependencies] may name moss-mock, under its own name or renamed
# (`package = "moss-mock"`). The one exception is moss's
# `moss-mock = { workspace = true, optional = true }` in [dependencies], and
# only while the `mock` feature is the one feature that enables it
# (`mock = ["dep:moss-mock"]`). A section header may carry trailing spaces or
# a `# comment`.
deps_scan() {
    awk '
        function hdr(re) { return $0 ~ ("^\\[" re "\\][ \t]*(#.*)?$") }
        /^\[/ {
            sect = ""; table = 0
            if (hdr("dependencies")) sect = "deps"
            else if (hdr("(target\\..*\\.)?(build-)?dependencies")) sect = "other"
            else if (hdr("(target\\..*\\.)?(build-)?dependencies\\.[A-Za-z0-9_-]+")) {
                table = 1
                if ($0 ~ /dependencies\.moss-mock\]/) print "bad\t" $0
            } else if (hdr("features")) sect = "features"
            next
        }
        /^[ \t]*#/ { next }
        sect == "features" && /moss-mock/ {
            if ($0 ~ /^mock[ \t]*=[ \t]*\[[ \t]*"dep:moss-mock"[ \t]*\]/) print "feature\t" $0
            else print "bad\t" $0
            next
        }
        table && /^package[ \t]*=[ \t]*"moss-mock"/ { print "bad\t" $0; next }
        (sect == "deps" || sect == "other") && /package[ \t]*=[ \t]*"moss-mock"/ { print "bad\t" $0; next }
        sect == "deps" && /^moss-mock[ \t]*=[ \t]*\{.*optional[ \t]*=[ \t]*true/ { print "optional\t" $0; next }
        (sect == "deps" || sect == "other") && /^moss-mock[ .=]/ { print "bad\t" $0 }
    ' "$1"
}
while IFS= read -r manifest; do
    scan=$(deps_scan "$manifest")
    optional=$(grep -c $'^optional\t' <<<"$scan" || true)
    feature=$(grep -c $'^feature\t' <<<"$scan" || true)
    while IFS=$'\t' read -r kind entry; do
        [[ -z "$kind" ]] && continue
        case "$kind" in
            bad) ;;
            optional)
                [[ "$manifest" == Cargo.toml && $feature -eq 1 ]] && continue ;;
            feature)
                [[ "$manifest" == Cargo.toml && $optional -eq 1 ]] && continue ;;
        esac
        echo "mock boundary: $manifest: moss-mock outside [dev-dependencies]: $entry" >&2
        status=1
    done <<<"$scan"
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
