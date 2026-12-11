#!/usr/bin/env bash
#
# Cuts the real-world fixture from a user file that lives outside this repo.
#
#   bash tests/corpus/make_real_fixture.sh [SOURCE]
#   REAL_SOURCE=/path/to/video.mkv bash tests/corpus/make_real_fixture.sh
#
# Why a separate directory (tests/corpus/real, not tests/corpus/files):
#   * tests/corpus/files is COPYed into both reference Docker images at build
#     time, so adding 277 MB there would force an image rebuild for every
#     consumer - and the Matroska ground truth is the ffmpeg oracle anyway;
#   * the media is a third-party film/series excerpt and must not be committed
#     (tests/corpus/real/ is gitignored). Only this script and the two hashes
#     below are tracked.
#
# Provenance of the current fixture:
#   source  7.7 GB, 1560 s, 1080p H.264, 2x FLAC 48 kHz stereo (jpn), ASS + PGS
#   cut     first 60 s, STREAM COPY (-c copy), video + audio only
#   why no subtitles: the MKV reader drops non-A/V tracks, and leaving the ASS
#           track in made the container declare 90 s for a 60 s cut (measured)
#
# A hash mismatch is a hard failure: the fixture the goldens/measurements were
# taken from must be identifiable, and a different ffmpeg build can change the
# remuxed bytes even with -c copy.
set -euo pipefail

HERE="$(cd "$(dirname "$0")" && pwd)"
OUT_DIR="${OUT_DIR:-$HERE/real}"
OUT="$OUT_DIR/real_world_1min.mkv"
SOURCE="${1:-${REAL_SOURCE:-/Users/littlerandom/development/learning/hls-player/videos/video.mkv}}"

SRC_SHA256="0797a1e63a59025d7904e1e8c269dae599c6c45de3068ae600f976f58f199eb6"
OUT_SHA256="c8d167d02578d8d77c0e8301a7619405a1585d22988cac48b7f231315edae864"

if [ ! -f "$SOURCE" ]; then
  echo "make_real_fixture: source not found: $SOURCE" >&2
  echo "  the fixture cannot be regenerated without it; skipping (visible)." >&2
  echo "  the rest of the suite does not depend on this fixture." >&2
  exit 3
fi
if ! command -v ffmpeg >/dev/null; then
  echo "make_real_fixture: ffmpeg not found" >&2
  exit 2
fi

echo "verifying source hash (7.7 GB, ~30 s)..."
got="$(shasum -a 256 "$SOURCE" | cut -d' ' -f1)"
if [ "$got" != "$SRC_SHA256" ]; then
  echo "make_real_fixture: SOURCE HASH MISMATCH" >&2
  echo "  want $SRC_SHA256" >&2
  echo "  got  $got" >&2
  echo "  the pinned fixture was cut from a different file; refusing." >&2
  exit 4
fi

mkdir -p "$OUT_DIR"
echo "cutting 60 s (stream copy, video + audio)..."
ffmpeg -v error -i "$SOURCE" -map 0:v -map 0:a -c copy -t 60 -y "$OUT"

got="$(shasum -a 256 "$OUT" | cut -d' ' -f1)"
if [ "$got" != "$OUT_SHA256" ]; then
  echo "make_real_fixture: OUTPUT HASH MISMATCH" >&2
  echo "  want $OUT_SHA256" >&2
  echo "  got  $got" >&2
  echo "  a different ffmpeg/remux changed the bytes; measurements would drift." >&2
  exit 5
fi

dur="$(ffprobe -v error -show_entries format=duration -of csv=p=0 "$OUT")"
echo "ok: $OUT"
echo "  bytes=$(( $(wc -c < "$OUT") )) duration=${dur}s sha256=$got"
