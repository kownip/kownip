#!/usr/bin/env bash
# The vod boundary check.
#
# The vod crate's API is provisional while it is itself being ported. All moss
# code goes through the moss-vodengine crate (handoff O4 and section 6) so that
# a vod change lands in one crate. This script fails when any other crate
# depends on vod or names a `vod::` path.
#
# Allowed: crates/vodengine/** (the boundary, with the storage that implements
# vod's Source/File traits). `//` comments and doc text are not paths.
#
# Usage: scripts/check-vod-boundary.sh

set -euo pipefail

root=$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)
cd "$root"

status=0

# Only the boundary crate's manifest may depend on vod: a `vod = ...` or
# `vod.workspace = ...` entry, a renamed one (`package = "vod"`), or a
# `[dependencies.vod]` table, in any
# [dependencies] / [dev-dependencies] / [build-dependencies] section, target
# sections included; a header may carry trailing spaces or a `# comment`.
# (The root manifest's [workspace.dependencies] only declares it.)
while IFS= read -r manifest; do
    [[ "$manifest" == crates/vodengine/Cargo.toml ]] && continue
    while IFS= read -r entry; do
        [[ -z "$entry" ]] && continue
        echo "vod boundary: $manifest depends on vod: $entry"
        status=1
    done < <(awk '
        function hdr(re) { return $0 ~ ("^\\[" re "\\][ \t]*(#.*)?$") }
        /^\[/ {
            deps = hdr("(target\\..*\\.)?(dev-|build-)?dependencies")
            table = hdr("(target\\..*\\.)?(dev-|build-)?dependencies\\.[A-Za-z0-9_-]+")
            if (table && $0 ~ /dependencies\.vod\]/) print
            next
        }
        /^[ \t]*#/ { next }
        table && /^package[ \t]*=[ \t]*"vod"/ { print }
        deps && (/^vod[ .=]/ || /package[ \t]*=[ \t]*"vod"/) { print }
    ' "$manifest")
done < <(ls Cargo.toml crates/*/Cargo.toml)

while IFS=: read -r file line text; do
    [[ -z "$file" ]] && continue
    echo "vod boundary: $file:$line: $text"
    status=1
done < <(find src tests benches examples crates -name '*.rs' -not -path 'crates/vodengine/*' 2>/dev/null \
    | sort | xargs perl -ne '
        # Drop `//` comments (line, doc and inner doc) so prose that names vod
        # is not a path; code before a comment still counts.
        (my $code = $_) =~ s{//.*}{};
        print "$ARGV:$.:$_" if $code =~ /\bvod::|(^|[^\w])use vod\b|extern crate vod/;
        close ARGV if eof;
    ' || true)

if [[ $status -ne 0 ]]; then
    echo "vod boundary: go through moss_vodengine, not vod directly" >&2
fi
exit $status
