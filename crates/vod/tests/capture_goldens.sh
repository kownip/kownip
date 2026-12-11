#!/usr/bin/env bash
#
# Capture golden manifests + segment timing into tests/goldens/.
#
#   bash tests/capture_goldens.sh
#
# Layout: tests/goldens/<oracle>/<input-file>/<protocol>.json
# (commit-able small JSON; no media bytes are stored).
#
# Oracle selection (deliberate, see tests/README.md finding 1b):
#   * .mp4 inputs are captured from the FAITHFUL reference (container vod-ref,
#     default http://127.0.0.1:8001, paths /local/{hls,hlsfmp4,dash}/content/).
#   * .mkv inputs are captured from the ffmpeg oracle (default
#     http://127.0.0.1:18080 serving tests/oracle/ffmpeg, paths
#     /<file>/{ts,fmp4,dash}/), NEVER from the MKV-enabled reference: its MKV
#     reader has a measured defect (last-GOP duration estimate emits a 0.99s
#     final frame, making the last fragment ~1s too long and the last
#     advertised segment 404).
#
# Every golden self-validates before it is written (sum of declared durations
# within 5% of the media duration; every advertised segment served). A golden
# that fails validation is NOT written - a loud warning names the
# input/protocol instead.
#
# Env overrides: REF_BASE, FF_BASE, CORPUS, GOLDENS, PYTHON, EXTS (default "mp4 mkv"),
# NO_DURATION_CHECK (non-empty disables the duration self-check).
set -uo pipefail

HERE="$(cd "$(dirname "$0")" && pwd)"
REF_BASE="${REF_BASE:-http://127.0.0.1:8001}"
FF_BASE="${FF_BASE:-http://127.0.0.1:18080}"
CORPUS="${CORPUS:-$HERE/corpus/files}"
FF_ORACLE_DIR="${FF_ORACLE_DIR:-$HERE/oracle/ffmpeg}"
GOLDENS="${GOLDENS:-$HERE/goldens}"
PYTHON="${PYTHON:-python3}"

ref_path() { # <proto> -> local/<hls|hlsfmp4|dash>/content
  case "$1" in
    hls)     echo "local/hls/content" ;;
    hlsfmp4) echo "local/hlsfmp4/content" ;;
    dash)    echo "local/dash/content" ;;
  esac
}
ff_path() { # <proto> -> ts|fmp4|dash
  case "$1" in
    hls)     echo "ts" ;;
    hlsfmp4) echo "fmp4" ;;
    dash)    echo "dash" ;;
  esac
}
manifest_name() {
  case "$1" in
    dash) echo "manifest.mpd" ;;
    *)    echo "index.m3u8" ;;
  esac
}

ok=0
warned=0
declare -a WARNINGS

EXTS="${EXTS:-mp4 mkv}"
files=()
for ext in $EXTS; do files+=("$CORPUS"/*."$ext"); done
for f in "${files[@]}"; do
  [ -e "$f" ] || continue
  file="$(basename "$f")"
  sha="$(shasum -a 256 "$f" | awk '{print $1}')"
  dur="$(ffprobe -v error -show_entries format=duration -of csv=p=0 "$f" 2>/dev/null || true)"
  if [ -z "${dur:-}" ] || [ "$dur" = "N/A" ]; then
    warned=$((warned + 1))
    WARNINGS+=("$file (all protocols: cannot probe media duration)")
    printf 'WARNING: NOT capturing %s - ffprobe gives no duration\n' "$file"
    continue
  fi

  # The edit-list reference (vod_ignore_edit_list off) legitimately serves a
  # timeline whose length differs from the file's container duration (an empty
  # edit adds time, an offset media_time can add pre-roll), so the 5% duration
  # self-check is switched off for that capture (0 disables it).
  [ -n "${NO_DURATION_CHECK:-}" ] && dur=0

  for proto in hls hlsfmp4 dash; do
    if [[ "$file" == *.mp4 ]]; then
      source="reference"
      base="$REF_BASE"
      url="$base/$(ref_path "$proto")/$file/$(manifest_name "$proto")"
    else
      source="ffmpeg"
      base="$FF_BASE"
      url="$base/$file/$(ff_path "$proto")/$(manifest_name "$proto")"
    fi
    out="$GOLDENS/$source/$file/$proto.json"
    printf -- '--- %s %s <- %s\n' "$file" "$proto" "$url"
    if "$PYTHON" "$HERE/verifier/verify_goldens.py" capture-one \
         --url "$url" --protocol "$proto" --source "$source" \
         --input-file "$file" --input-sha256 "$sha" \
         --media-duration "$dur" --captured-from "$base" --out "$out"; then
      ok=$((ok + 1))
    else
      warned=$((warned + 1))
      WARNINGS+=("$proto $file (self-validation failed - no golden written)")
    fi
  done
done

printf '\n---------------------------------------------\n'
printf 'goldens: captured %d, warnings %d\n' "$ok" "$warned"
if [ "${#WARNINGS[@]}" -gt 0 ]; then
  printf 'warnings (no golden written for these):\n'
  for w in "${WARNINGS[@]}"; do printf '  %s\n' "$w"; done
fi
