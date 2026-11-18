#!/usr/bin/env bash
# The vod boundary check.
#
# The vod crate's API is provisional while it is itself being ported. All moss
# code goes through `crate::vodengine` (handoff O4 and section 6) so that a vod
# change lands in one module. This script fails when any other module imports
# vod directly, or when a `vod::` path is used outside the boundary module.
#
# Allowed:
#   src/vodengine/**   the boundary itself
#   src/mock/vod/**    the canned engine, which sits beside the boundary
#   src/storage/local  implements vod's Source/File traits, which
#                                  only exist in vod
#   tests/vod_link.rs  the test that proves the dependency links
#
# Usage: scripts/check-vod-boundary.sh

set -euo pipefail

root=$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)
cd "$root"

status=0
while IFS=: read -r file line text; do
    [[ -z "$file" ]] && continue
    case "$file" in
        src/vodengine/*|src/vodengine.rs) continue ;;
        src/storage/local/*) continue ;;
        src/mock/vod/*) continue ;;
        tests/vod_link.rs) continue ;;
        src/lib.rs)
            # Re-exporting the crate is what makes `moss::vod` exist for tests;
            # the module itself must not call into it.
            continue
            ;;
    esac
    echo "vod boundary: $file:$line: $text"
    status=1
done < <(grep -rn --include='*.rs' -E '\bvod::|(^|[^[:alnum:]_])use vod\b|extern crate vod' src tests \
    | grep -v '^src/vodengine' || true)

if [[ $status -ne 0 ]]; then
    echo "vod boundary: import vod through crate::vodengine, not directly" >&2
fi
exit $status
