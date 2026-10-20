#!/usr/bin/env bash
#
# Runs the timing verifier over every manifest found under a base URL.
#
#   ./run_checks.sh http://127.0.0.1:18080     # our ffmpeg oracle
#   ./run_checks.sh http://localhost:8001/     # a server under test
#
# Environment:
#   MAX_SEGMENTS  how many segments per variant to check (default 8)
#   THRESHOLD     max allowed gap in 90kHz ticks (default 10)
#   STRICT        set to 0 to keep going after the first failure
#   MANIFEST_LIST path to a file of manifest URLs, checked instead of crawling
set -uo pipefail

HERE="$(cd "$(dirname "$0")" && pwd)"
BASE="${1:-}"
URL="${2:-}"

MAX_SEGMENTS="${MAX_SEGMENTS:-8}"
THRESHOLD="${THRESHOLD:-10}"
STRICT="${STRICT:-1}"
PYTHON="${PYTHON:-python3}"

if [ -z "$BASE" ] && [ -z "${MANIFEST_LIST:-}" ] && [ -z "${MANIFEST_LIST_ONLY:-}" ]; then
  echo "usage: run_checks.sh <base-url-or-dir> [url]   (or set MANIFEST_LIST)" >&2
  exit 2
fi

if [ -n "${MANIFEST_LIST:-}" ]; then
  # Explicit list of manifest URLs (one per line, # comments allowed). Use this
  # against a server that serves no directory listing - e.g. the Go server.
  MANIFESTS=$(grep -v '^[[:space:]]*#' "$MANIFEST_LIST" | grep -v '^[[:space:]]*$')
elif [ -n "$URL" ]; then
  MANIFESTS=("$URL")
else
  # discover manifests: http base urls are crawled, local paths are walked
  if [[ "$BASE" =~ ^http ]]; then
    MANIFESTS=$(curl -s "$BASE" | grep -oE 'href="[^"]+\.(m3u8|mpd)"' \
                | sed 's/href="//;s/"//' \
                | while read -r p; do echo "${BASE%/}/$p"; done)
  else
    MANIFESTS=$(find "$BASE" \( -name '*.m3u8' -o -name '*.mpd' \) | sort)
  fi
fi

if [ -z "$MANIFESTS" ]; then
  echo "no manifests found under $BASE"
  exit 2
fi

pass=0
fail=0
skip=0
declare -a FAILED SKIPPED

for m in $MANIFESTS; do
  name="${m#$BASE/}"
  printf '\n=== %s\n' "$name"
  out="$("$PYTHON" "$HERE/verifier/verify_timing.py" "$m" \
           --max-segments "$MAX_SEGMENTS" --threshold "$THRESHOLD" --quiet 2>&1)"
  rc=$?
  printf '%s\n' "$out"
  if [ $rc -ne 0 ]; then
    fail=$((fail + 1))
    FAILED+=("$m")
    [ "$STRICT" = "1" ] && break
  elif printf '%s' "$out" | grep -qE '^[[:space:]]*PASSED:'; then
    pass=$((pass + 1))
  elif printf '%s' "$out" | grep -q 'SKIPPED'; then
    skip=$((skip + 1))
    SKIPPED+=("$name (container not verifiable yet)")
  else
    # rc=0 without a PASSED verdict means nothing was verified. Never a pass
    # (same rule, and the same measured incident, as run_reference.sh).
    skip=$((skip + 1))
    reason="$(printf '%s\n' "$out" | grep -vE '^[[:space:]]*$' | tail -1)"
    SKIPPED+=("$name (no verdict: ${reason})")
  fi
done

printf '\n---------------------------------------------\n'
printf 'passed %d, failed %d, skipped %d\n' "$pass" "$fail" "$skip"
if [ "$skip" -gt 0 ]; then
  printf 'skipped (not passes):\n'
  for s in "${SKIPPED[@]}"; do printf '  %s\n' "$s"; done
fi
if [ "$fail" -gt 0 ]; then
  printf 'failed manifests:\n'
  for f in "${FAILED[@]}"; do printf '  %s\n' "$f"; done
  exit 1
fi