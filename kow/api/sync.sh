#!/bin/sh
# Refresh the pinned moss spec from a local moss checkout and rewrite PIN.md.
# Usage: api/sync.sh [path-to-moss]   (default: ../moss relative to this repo)
# Afterwards run `npm run gen:api` in the repo root, then typecheck and test.
set -eu

here=$(cd "$(dirname "$0")" && pwd)
moss=${1:-$here/../../moss}
src=$moss/api/openapi.yaml

[ -f "$src" ] || { echo "no spec at $src" >&2; exit 1; }
if [ -n "$(git -C "$moss" status --porcelain -- api)" ]; then
  echo "moss has uncommitted changes under api/; commit them first" >&2
  exit 1
fi

version=$(awk '/^info:/{i=1} i&&/^  version:/{print $2; exit}' "$src")
commit=$(git -C "$moss" log -1 --format=%H -- api/openapi.yaml)
subject=$(git -C "$moss" log -1 --format=%s -- api/openapi.yaml)

cp "$src" "$here/moss-openapi.yaml"
cat > "$here/PIN.md" <<PIN
# Pinned moss API spec

\`moss-openapi.yaml\` is a copy of \`api/openapi.yaml\` from the moss repo
(\`../moss\`, local checkout). Never edit it here; change it in moss and run
\`api/sync.sh\`.

- \`info.version\`: $version
- moss commit: \`$commit\` (\`$subject\`)
- Copied: $(date +%Y-%m-%d), from a clean working tree (no uncommitted changes under \`api/\`)
- Method: \`api/sync.sh\` copies the file and rewrites this record, as leaned in C2 of \`DISCUSSION.md\`.

To refresh: run \`api/sync.sh\`, then \`npm run gen:api\` in the repo root, check the
build and tests, and commit the three changed files together.
PIN
echo "pinned moss spec $version at $commit"
