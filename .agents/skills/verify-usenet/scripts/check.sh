#!/usr/bin/env bash
# Run TLC on all Usenet engine and downloader TLA+ models (~5s total).
#
# Usage:
#   bash .agents/skills/verify-usenet/scripts/check.sh              # all models
#   bash .agents/skills/verify-usenet/scripts/check.sh UsenetPoolAdmission
#
# Environment overrides:
#   TLA2TOOLS  path to tla2tools.jar (default: ~/.local/lib/tla/tla2tools.jar)
#   JAVA       path to java >= 11 (default: java on PATH)

set -euo pipefail

root=$(cd "$(dirname "${BASH_SOURCE[0]}")/../../../.." && pwd)
cd "$root"

jar="${TLA2TOOLS:-$HOME/.local/lib/tla/tla2tools.jar}"
java_bin="${JAVA:-java}"

if ! command -v "$java_bin" >/dev/null 2>&1; then
    echo "verify-usenet: java not found (set JAVA or install OpenJDK 11+)" >&2
    exit 2
fi
if [[ ! -f "$jar" ]]; then
    echo "verify-usenet: tla2tools.jar not found at $jar (set TLA2TOOLS)" >&2
    exit 2
fi

# Each entry: "<name>:<tla>:<cfg>"
models=(
    "UsenetPoolAdmission:docs/tla/UsenetPoolAdmission.tla:docs/tla/UsenetPoolAdmission.cfg"
    "SegmentCache:docs/tla/SegmentCache.tla:docs/tla/SegmentCache.cfg"
    "UsenetDownloaderJobs:docs/tla/UsenetDownloaderJobs.tla:docs/tla/UsenetDownloaderJobs.cfg"
    "UsenetRuntimeSync:docs/tla/UsenetRuntimeSync.tla:docs/tla/UsenetRuntimeSync.cfg"
    "UsenetHealthFirstCheck:docs/tla/UsenetHealthFirstCheck.tla:docs/tla/UsenetHealthFirstCheck.cfg"
)


filter="${1:-}"
tmpdir=$(mktemp -d)
trap 'rm -rf "$tmpdir"' EXIT

status=0
matched=0

for entry in "${models[@]}"; do
    IFS=: read -r name tla cfg <<<"$entry"
    if [[ -n "$filter" && "$name" != "$filter" ]]; then
        continue
    fi
    matched=1
    meta="$tmpdir/$name"
    mkdir -p "$meta"
    echo "=== verify-usenet: $name ($cfg) ==="
    if "$java_bin" -XX:+UseParallelGC -cp "$jar" tlc2.TLC \
        -workers auto -cleanup -noGenerateSpecTE \
        -metadir "$meta" -config "$cfg" "$tla" >"$tmpdir/$name.out" 2>&1; then
        grep -E "Model checking completed|states found|Finished in" "$tmpdir/$name.out" || true
        echo "PASS: $name"
    else
        grep -E "Error:|Invariant|State [0-9]+:|states found|Finished in" "$tmpdir/$name.out" | head -n 40 || true
        echo "FAIL: $name"
        status=1
    fi
done

if [[ $matched -eq 0 ]]; then
    echo "verify-usenet: unknown model '$filter' (expected one of: UsenetPoolAdmission, SegmentCache, UsenetDownloaderJobs, UsenetRuntimeSync, UsenetHealthFirstCheck)" >&2
    exit 2
fi

exit "$status"
