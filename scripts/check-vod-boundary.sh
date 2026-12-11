#!/usr/bin/env bash
# The vod boundary check.
#
# The vod crate's API is provisional. All moss code goes through the
# moss-vodengine crate (handoff O4 and section 6) so that a vod change lands in
# one crate. This script fails when:
#   - a workspace package other than moss-vodengine depends on vod, in any
#     dependency kind or target, or under another name (vod's own
#     dev-dependency on itself, which turns on its test features, is fine);
#   - vod's `test-support` or `test-server` feature (unsafe test helpers, the
#     test HTTP server) is turned on outside [dev-dependencies]: by a
#     dependency's `features`, or by a feature that names one of them.
# It reads Cargo's own view of the manifests (`cargo metadata`), so no manifest
# form gets past it.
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

TEST_FEATURES = ("test-support", "test-server")
status = 0

def fail(message):
    global status
    print("vod boundary: " + message)
    status = 1

for package in json.load(sys.stdin)["packages"]:
    name = package["name"]
    vod_names = set()
    for dep in package["dependencies"]:
        if dep["name"] != "vod":
            continue
        kind = dep["kind"] or "normal"
        rename = dep.get("rename")
        vod_names.add(rename or "vod")
        if name != "moss-vodengine" and not (name == "vod" and kind == "dev"):
            fail("%s depends on vod (%s%s); go through moss_vodengine, not vod directly"
                 % (name, kind, " as " + rename if rename else ""))
        turned_on = [f for f in dep["features"] if f in TEST_FEATURES]
        if turned_on and kind != "dev":
            fail("%s turns on %s of vod in a %s dependency; only [dev-dependencies] may"
                 % (name, ", ".join(turned_on), kind))
    # A feature reaches a dependency as "vod/test-support" or
    # "vod?/test-support", and inside vod by its plain name.
    naming = {dep + sep + f for dep in vod_names for sep in ("/", "?/") for f in TEST_FEATURES}
    if name == "vod":
        naming.update(TEST_FEATURES)
    for feature, enables in package["features"].items():
        for entry in enables:
            if entry in naming:
                fail("the feature %s of %s turns on %s" % (feature, name, entry))
sys.exit(status)
'
