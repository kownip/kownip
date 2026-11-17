#!/usr/bin/env bash
# The vod boundary check.
#
# The vod crate's API is provisional while it is itself being ported. All moss
# code goes through `crate::vodengine` (handoff O4 and section 6) so that a vod
# change lands in one module. This script fails when any other module imports
# vod directly, or when a `vod::` path is used outside the boundary module.
#
# Allowed:
#   crates/moss/src/vodengine/**   the boundary itself
#   crates/moss/src/storage/local  implements vod's Source/File traits, which
#                                  only exist in vod
#   crates/moss/tests/vod_link.rs  the test that proves the dependency links
#
# Usage: scripts/check-vod-boundary.sh

set -euo pipefail

root=$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)
cd "$root"

status=0
while IFS=: read -r file line text; do
    [[ -z "$file" ]] && continue
    case "$file" in
        crates/moss/src/vodengine/*|crates/moss/src/vodengine.rs) continue ;;
        crates/moss/src/storage/local/*) continue ;;
        crates/moss/tests/vod_link.rs) continue ;;
        crates/moss/src/lib.rs)
            # Re-exporting the crate is what makes `moss::vod` exist for tests;
            # the module itself must not call into it.
            continue
            ;;
    esac
    echo "vod boundary: $file:$line: $text"
    status=1
done < <(grep -rn --include='*.rs' -E '\bvod::|(^|[^[:alnum:]_])use vod\b|extern crate vod' crates/ \
    | grep -v '^crates/moss/src/vodengine' || true)

if [[ $status -ne 0 ]]; then
    echo "vod boundary: import vod through crate::vodengine, not directly" >&2
fi
exit $status
