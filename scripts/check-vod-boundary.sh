#!/usr/bin/env bash
# The vod boundary check.
#
# The vod crate's API is provisional while it is itself being ported. All moss
# code goes through the moss-vodengine crate (handoff O4 and section 6) so that
# a vod change lands in one crate. This script fails when any other crate
# depends on vod or names a `vod::` path.
#
# Allowed: crates/vodengine/** (the boundary, with the storage that implements
# vod's Source/File traits). Comments and doc text are not paths.
#
# Usage: scripts/check-vod-boundary.sh

set -euo pipefail

root=$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)
cd "$root"

status=0

# Only the boundary crate's manifest may depend on vod.
while IFS= read -r manifest; do
    [[ "$manifest" == crates/vodengine/Cargo.toml ]] && continue
    pkg=$(sed -n '/^\[package\]/,$p' "$manifest")
    if grep -qE '^vod(\.workspace)? *=' <<<"$pkg"; then
        echo "vod boundary: $manifest depends on vod"
        status=1
    fi
done < <(ls Cargo.toml crates/*/Cargo.toml)

while IFS=: read -r file line text; do
    [[ -z "$file" ]] && continue
    echo "vod boundary: $file:$line: $text"
    status=1
done < <(grep -rn --include='*.rs' -E '^[^/]*(\bvod::|(^|[^[:alnum:]_])use vod\b|extern crate vod)' \
    src tests benches examples crates 2>/dev/null | grep -v '^crates/vodengine/' || true)

if [[ $status -ne 0 ]]; then
    echo "vod boundary: go through moss_vodengine, not vod directly" >&2
fi
exit $status
