#!/usr/bin/env bash
# The mock boundary check.
#
# The moss-mock crate (crates/mock) holds stand-ins for testing and offline
# development (the fake TMDB API, the canned vod engine). Product code must
# never use it. A dev-dependency is only visible to tests, benches and
# examples, so the compiler keeps it out of product code; this script checks
# what Cargo cannot:
#   - no workspace package depends on moss-mock other than as a
#     dev-dependency (any target, any name), except moss's optional normal
#     dependency, and only while `mock = ["dep:moss-mock"]` is the one feature
#     that names it (for the tmdb-stub binary);
#   - in moss itself, where that feature makes it visible, only
#     src/bin/tmdb-stub.rs and test files (tests.rs, *_tests.rs, anything under
#     a tests/ dir, and tests/, benches/, examples/) name `moss_mock`;
#   - no workspace package turns on any dependency's `testing` feature outside
#     [dev-dependencies], and no feature other than `testing` enables a
#     `testing` feature (so test-helper APIs cannot reach a product build).
# It reads Cargo's own view of the manifests (`cargo metadata`).
#
# Usage: scripts/check-mock-boundary.sh

set -euo pipefail

root=$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)
cd "$root"

status=0

cargo metadata --no-deps --format-version 1 --offline --locked | python3 -c '
import json, re, sys

TESTING_ENTRY = re.compile(r"^(?:[^/?]+\??/)?testing$")
status = 0
for package in json.load(sys.stdin)["packages"]:
    name = package["name"]
    for dep in package["dependencies"]:
        if "testing" in dep.get("features", []) and dep["kind"] != "dev":
            print("mock boundary: %s turns on `testing` of %s in a %s dependency; only [dev-dependencies] may"
                  % (name, dep["name"], dep["kind"] or "normal"))
            status = 1
        if dep["name"] != "moss-mock" or dep["kind"] == "dev":
            continue
        allowed = (
            name == "moss"
            and dep["kind"] is None
            and dep["optional"]
            and dep.get("rename") is None
            and dep.get("target") is None
        )
        if not allowed:
            print("mock boundary: %s depends on moss-mock outside [dev-dependencies] (%s%s)"
                  % (name, dep["kind"] or "normal", ", target " + dep["target"] if dep.get("target") else ""))
            status = 1
    for feature, enables in package["features"].items():
        if feature != "testing" and any(TESTING_ENTRY.match(e) for e in enables):
            print("mock boundary: %s: feature `%s` turns on `testing`; only `testing` may enable `testing`"
                  % (name, feature))
            status = 1
    if name == "moss":
        naming = {f: v for f, v in package["features"].items() if any("moss-mock" in e for e in v)}
        if naming not in ({}, {"mock": ["dep:moss-mock"]}):
            print("mock boundary: moss: only `mock = [\"dep:moss-mock\"]` may turn on moss-mock: %s" % naming)
            status = 1
sys.exit(status)
' || status=1

while IFS=: read -r file line text; do
    [[ -z "$file" ]] && continue
    case "$file" in
        src/bin/tmdb-stub.rs) continue ;;
        */tests.rs|*_tests.rs|*/tests/*|tests/*|benches/*|examples/*) continue ;;
    esac
    echo "mock boundary: $file:$line uses moss-mock: $text" >&2
    status=1
done < <(grep -rn --include='*.rs' -E '(^|[^[:alnum:]_])moss_mock([^[:alnum:]_]|$)' src tests benches examples 2>/dev/null || true)

if [[ $status -ne 0 ]]; then
    echo "mock boundary: product code may not use moss-mock or a testing feature (see scripts/check-mock-boundary.sh)" >&2
fi
exit $status
