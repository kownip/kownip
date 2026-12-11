#!/usr/bin/env bash
#
# Generates reference outputs with ffmpeg from the corpus files.
#
# Why: ffmpeg is a mature, independent implementation of the same job. Running
# the verifier against ffmpeg's output proves the VERIFIER is correct before we
# ever point it at our own code. It also gives us a second oracle to diff
# against later ("do we agree with ffmpeg?").
#
# Usage: tests/corpus/make_oracle.sh [corpus_dir] [out_dir]
set -euo pipefail

HERE="$(cd "$(dirname "$0")" && pwd)"
CORPUS="${1:-$HERE/files}"
OUT="${2:-$HERE/../oracle/ffmpeg}"

mkdir -p "$OUT"

say() { printf '  %-24s' "$1"; }

for f in "$CORPUS"/*.mp4 "$CORPUS"/*.mkv; do
  [ -e "$f" ] || continue
  # Keep the container extension in the directory name. Without it, inputs that
  # share a basename (avc_aac.mp4 + avc_aac.mkv, vp9_opus.mp4 + vp9_opus.mkv)
  # silently overwrite each other's oracle output.
  name="$(basename "$f")"
  dir="$OUT/$name"
  mkdir -p "$dir/ts" "$dir/fmp4" "$dir/dash"

  # --- HLS / MPEG-TS ---
  say "$name hls-ts"
  ffmpeg -hide_banner -loglevel error -y -i "$f" -c copy \
    -f hls -hls_time 4 -hls_playlist_type vod -hls_list_size 0 \
    -hls_segment_type mpegts -hls_segment_filename "$dir/ts/seg%03d.ts" \
    "$dir/ts/index.m3u8" 2>/dev/null || echo "skipped"

  # --- HLS / fMP4 ---
  say "$name hls-fmp4"
  ffmpeg -hide_banner -loglevel error -y -i "$f" -c copy \
    -f hls -hls_time 4 -hls_playlist_type vod -hls_list_size 0 \
    -hls_segment_type fmp4 -hls_fmp4_init_filename "init.mp4" \
    -hls_segment_filename "$dir/fmp4/seg%03d.m4s" \
    "$dir/fmp4/index.m3u8" 2>/dev/null || echo "skipped"

  # --- DASH (SegmentTemplate + SegmentTimeline) ---
  say "$name dash"
  ffmpeg -hide_banner -loglevel error -y -i "$f" -c copy \
    -f dash -seg_duration 4 -use_template 1 -use_timeline 1 \
    -init_seg_name 'init-$RepresentationID$.mp4' \
    -media_seg_name 'chunk-$RepresentationID$-$Number%05d$.m4s' \
    "$dir/dash/manifest.mpd" 2>/dev/null || echo "skipped"
  echo
done

echo "oracle outputs in $OUT"
find "$OUT" -name '*.m3u8' | wc -l | xargs printf '  %s HLS playlists\n'
find "$OUT" -name '*.mpd' | wc -l | xargs printf '  %s MPDs\n'