#!/usr/bin/env bash
# The vod boundary check.
#
# The vod crate's API is provisional while it is itself being ported. All moss
# code goes through the moss-vodengine crate (handoff O4 and section 6) so that
# a vod change lands in one crate. This script fails when a workspace package
# other than moss-vodengine depends on vod, in any dependency kind or target,
# or under another name. It reads Cargo's own view of the manifests
# (`cargo metadata`), so no manifest form gets past it.
#
# A crate that does not depend on vod cannot name it: the compiler enforces
# that, so the source is not scanned.
#
# Usage: scripts/check-vod-boundary.sh

set -euo pipefail

root=$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)
cd "$root"

cargo metadata --no-deps --format-version 1 --offline --locked | python3 -c '
import json, sys

status = 0
for package in json.load(sys.stdin)["packages"]:
    if package["name"] == "moss-vodengine":
        continue
    for dep in package["dependencies"]:
        if dep["name"] != "vod":
            continue
        kind = dep["kind"] or "normal"
        rename = dep.get("rename")
        print("vod boundary: %s depends on vod (%s%s); go through moss_vodengine, not vod directly"
              % (package["name"], kind, " as " + rename if rename else ""))
        status = 1
sys.exit(status)
'
