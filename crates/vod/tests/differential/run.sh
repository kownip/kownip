#!/usr/bin/env bash
#
# Driver for the byte-differential runner (harness gap H4).
# Runs the two controls that prove the tool works, without needing the Go
# server. Do NOT restart the containers (they are live oracles).
#
#   bash tests/differential/run.sh                  # both controls
#   bash tests/differential/run.sh positive         # 8001 vs 8002 only
#   bash tests/differential/run.sh negative         # ref vs ffmpeg only
#
# Expected: positive exits 0 (all identical); negative exits 0 *of this
# script* while compare_servers.py itself exits 1 (differences detected -
# that is the negative control working).
set -uo pipefail

HERE="$(cd "$(dirname "$0")" && pwd)"
REF_A="${REF_A:-http://127.0.0.1:8001}"
REF_B="${REF_B:-http://127.0.0.1:8002}"
ORACLE="${ORACLE:-http://127.0.0.1:18080}"
CORPUS="${CORPUS:-$HERE/../corpus/files}"
PYTHON="${PYTHON:-python3}"

REF_TEMPLATE='{base}/{proto_path}/{file}/{manifest}'
ORACLE_TEMPLATE='{base}/{file}/{proto_path}/{manifest}'
REF_PATHS='hls=local/hls/content hlsfmp4=local/hlsfmp4/content dash=local/dash/content'
ORACLE_PATHS='hls=ts hlsfmp4=fmp4 dash=dash'
MANIFESTS='hls=index.m3u8 hlsfmp4=index.m3u8 dash=manifest.mpd'

# Guard: the positive control compares two LIVE servers, and the reference caches
# parsed metadata by md5(host+path) with no mtime validation, so a container that
# has been running since before a corpus change serves stale metadata (this has
# already silently corrupted goldens once). Refuse to trust the comparison then.
if command -v docker >/dev/null 2>&1; then
    python3 "$HERE/../tools/check_freshness.py" --container vod-ref --quiet || {
        echo "positive control aborted: restart vod-ref (see tests/tools/check_freshness.py)" >&2
        exit 2
    }
    python3 "$HERE/../tools/check_freshness.py" --container vod-ref-mkv --quiet || {
        echo "positive control aborted: restart vod-ref-mkv" >&2
        exit 2
    }
fi

# .mp4 fixtures only: the two images differ solely by the ENABLE_MKV
# compile-time patch, so every artifact for .mp4 inputs must be byte-identical
# (positive control). .mkv inputs are excluded: the faithful image cannot read
# them at all (404 vs 200 is a build difference, not a tool finding).
MP4_FIXTURES="$(ls "$CORPUS"/*.mp4 | xargs -n1 basename | tr '\n' ',' | sed 's/,$//')"
PROTOS='hls,hlsfmp4,dash'

which="${1:-all}"
rc=0

if [ "$which" = "all" ] || [ "$which" = "positive" ]; then
  echo "### positive control: $REF_A vs $REF_B (.mp4 fixtures, $PROTOS)"
  "$PYTHON" "$HERE/compare_servers.py" \
    --a "$REF_A" --b "$REF_B" \
    --fixtures "$MP4_FIXTURES" --protocols "$PROTOS"
  prc=$?
  echo "positive control compare_servers.py exit: $prc (expected 0)"
  [ $prc -ne 0 ] && rc=1
fi

if [ "$which" = "all" ] || [ "$which" = "negative" ]; then
  echo
  echo "### negative control: $REF_A vs $ORACLE (different implementations)"
  "$PYTHON" "$HERE/compare_servers.py" \
    --a "$REF_A" --b "$ORACLE" \
    --url-template-b "$ORACLE_TEMPLATE" \
    --proto-path-b "$ORACLE_PATHS" \
    --fixtures 'avc_aac.mp4,hevc_aac.mp4' --protocols "$PROTOS"
  nrc=$?
  echo "negative control compare_servers.py exit: $nrc (expected non-zero: differences detected)"
  [ $nrc -eq 0 ] && { echo "WARNING: no differences found - negative control failed"; rc=1; }
fi

exit $rc
