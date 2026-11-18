#!/usr/bin/env bash
#
# Builds the media corpus for the Go VOD server test suite.
#
# The corpus is deliberately made of *awkward* files - the kind that break a
# remuxer - not just a happy-path clip. Every recipe below documents WHY it
# exists; see tests/README.md for how each case is consumed by the verifier.
#
# Everything is small (12s, 640x360) so the whole corpus builds in seconds.
#
# Usage: tests/corpus/make_corpus.sh [output_dir]
set -euo pipefail

OUT="${1:-$(cd "$(dirname "$0")" && pwd)/files}"
SRC="$(cd "$(dirname "$0")" && pwd)/src"
mkdir -p "$OUT"

# Source material: a moving test pattern + a tone. Real motion matters because
# key-frame placement and PTS/DTS relations are what we are testing.
VSRC="testsrc2=size=640x360:rate=30:duration=12"
ASRC="sine=frequency=440:sample_rate=48000:duration=12"

x264="-c:v libx264 -preset ultrafast -pix_fmt yuv420p -g 30 -keyint_min 30"
aac="-c:a aac -b:a 128k -ar 48000 -ac 2"

say() { printf '  %-34s %s\n' "$1" "$2"; }

echo "building corpus in $OUT"

# ---------------------------------------------------------------------------
# 1. Baseline: AVC + AAC, B-frames enabled (libx264 default) -> ctts present.
#    This is THE reference case: exercises pts_delay / DTS reordering.
# ---------------------------------------------------------------------------
ffmpeg -hide_banner -loglevel error -y -f lavfi -i "$VSRC" -f lavfi -i "$ASRC" \
  $x264 $aac -shortest "$OUT/avc_aac.mp4"
say avc_aac.mp4 "baseline H.264+AAC with B-frames (ctts)"

# ---------------------------------------------------------------------------
# 2. Same but faststart (moov before mdat) vs the default (moov at the end).
#    The default case exercises the MAX_MOOV_START_READS seek path.
# ---------------------------------------------------------------------------
ffmpeg -hide_banner -loglevel error -y -f lavfi -i "$VSRC" -f lavfi -i "$ASRC" \
  $x264 $aac -shortest -movflags +faststart "$OUT/avc_aac_faststart.mp4"
say avc_aac_faststart.mp4 "moov before mdat (faststart)"

# ---------------------------------------------------------------------------
# 3. All-keyframe stream: every frame is a sync sample, so MP4 should be able
#    to omit stss entirely -> "missing stss means every frame is a key frame".
# ---------------------------------------------------------------------------
ffmpeg -hide_banner -loglevel error -y -f lavfi -i "$VSRC" -f lavfi -i "$ASRC" \
  -c:v libx264 -preset ultrafast -pix_fmt yuv420p -g 1 -keyint_min 1 -x264-params scenecut=0 \
  $aac -shortest "$OUT/avc_aac_allkey.mp4"
say avc_aac_allkey.mp4 "every frame a keyframe (stss may be absent)"

# ---------------------------------------------------------------------------
# 4. ctts with negative composition offsets (PTS < DTS). This is the case where
#    dts_shift must be computed and added back, otherwise the first frames of
#    every segment stall or jump.
#
#    REGRESSION (fixed 2026-10-20): this fixture used $x264, whose ultrafast
#    preset disables B-frames, so the file had NO ctts AT ALL - the flag had
#    nothing to make negative and the fixture tested nothing. It now forces
#    B-frames (-bf 3, veryfast). Measured on the rebuilt file: ctts version 1,
#    332 entries, 156 negative offsets, min -1024, max +1536, so dts_shift is
#    1024 and initial_pts_delay is 1024. Before the fix this path was covered
#    only incidentally by hevc_aac.mp4 (x265 uses B-frames even at ultrafast).
# ---------------------------------------------------------------------------
ffmpeg -hide_banner -loglevel error -y -f lavfi -i "$VSRC" -f lavfi -i "$ASRC" \
  -c:v libx264 -preset veryfast -bf 3 -g 30 -keyint_min 30 -pix_fmt yuv420p \
  $aac -shortest -movflags +negative_cts_offsets "$OUT/avc_aac_negcts.mp4"
say avc_aac_negcts.mp4 "ctts v1 with negative offsets (dts_shift), real B-frames"

# ---------------------------------------------------------------------------
# 5. Variable frame duration: a deliberate 1s PTS jump at frame 60 so stts
#    has non-uniform entries. Catches segmenters that assume CFR.
# ---------------------------------------------------------------------------
ffmpeg -hide_banner -loglevel error -y -f lavfi -i "$VSRC" -f lavfi -i "$ASRC" \
  $x264 $aac -fps_mode vfr \
  -vf "setpts='if(gte(N,60),(N+30)/30/TB,N/30/TB)'" -shortest "$OUT/avc_aac_vfr.mp4"
say avc_aac_vfr.mp4 "VFR: 1s PTS jump mid-stream"

# ---------------------------------------------------------------------------
# 6. Two audio tracks with different languages + different tones -> rendition
#    selection, language tags, and multi-audio stsd entries.
# ---------------------------------------------------------------------------
ffmpeg -hide_banner -loglevel error -y -f lavfi -i "$VSRC" \
  -f lavfi -i "sine=frequency=440:sample_rate=48000:duration=12" \
  -f lavfi -i "sine=frequency=880:sample_rate=48000:duration=12" \
  -map 0:v -map 1:a -map 2:a \
  -metadata:s:a:0 language=eng -metadata:s:a:1 language=deu \
  $x264 -c:a:0 aac -b:a:0 128k -c:a:1 aac -b:a:1 96k -shortest \
  "$OUT/avc_aac_2audio.mp4"
say avc_aac_2audio.mp4 "two audio tracks (eng/deu)"

# ---------------------------------------------------------------------------
# 7. HEVC: forces the fMP4 container path (MPEG-TS HEVC is a different story)
#    and exercises the hvcC parser + 'hvc1'/'hev1' sample entry.
# ---------------------------------------------------------------------------
ffmpeg -hide_banner -loglevel error -y -f lavfi -i "$VSRC" -f lavfi -i "$ASRC" \
  -c:v libx265 -preset ultrafast -x265-params log-level=none:keyint=30:min-keyint=30:scenecut=0 \
  -pix_fmt yuv420p -tag:v hvc1 $aac -shortest "$OUT/hevc_aac.mp4"
say hevc_aac.mp4 "H.265 + AAC (hvcC, hvc1 tag)"

# ---------------------------------------------------------------------------
# 8. AC-3 in MP4: ac-3 sample entry with dac3, no extra data required.
# ---------------------------------------------------------------------------
ffmpeg -hide_banner -loglevel error -y -f lavfi -i "$VSRC" -f lavfi -i "$ASRC" \
  $x264 -c:a ac3 -b:a 192k -shortest "$OUT/avc_ac3.mp4"
say avc_ac3.mp4 "AC-3 audio (dac3)"

# ---------------------------------------------------------------------------
# 9. VP9 + Opus in Matroska: the WebM output path, and a container whose
#    frames need no NAL rewriting at all.
# ---------------------------------------------------------------------------
ffmpeg -hide_banner -loglevel error -y -f lavfi -i "$VSRC" -f lavfi -i "$ASRC" \
  -c:v libvpx-vp9 -b:v 300k -deadline realtime -cpu-used 8 -row-mt 1 \
  -c:a libopus -b:a 96k -shortest "$OUT/vp9_opus.mkv"
say vp9_opus.mkv "VP9 + Opus in MKV (webm output path)"

# ---------------------------------------------------------------------------
# 10. FLAC audio in MKV: structurally fine, but browsers cannot decode
#     FLAC-in-MP4 in a <video> element. Kept as a "known hostile audio" case:
#     the verifier must pass it structurally while player tests must flag it.
# ---------------------------------------------------------------------------
ffmpeg -hide_banner -loglevel error -y -f lavfi -i "$VSRC" -f lavfi -i "$ASRC" \
  $x264 -c:a flac -shortest "$OUT/avc_flac.mkv"
say avc_flac.mkv "FLAC in MKV (players will hate it, remuxer won't)"

# ---------------------------------------------------------------------------
# 11. A very short file - edge cases in segment count (last_short / last_long)
#     and in "segment longer than the file".
# ---------------------------------------------------------------------------
ffmpeg -hide_banner -loglevel error -y -f lavfi -i "testsrc2=size=320x180:rate=25:duration=3" \
  -f lavfi -i "sine=frequency=330:sample_rate=48000:duration=3" \
  -c:v libx264 -preset ultrafast -pix_fmt yuv420p -c:a aac -b:a 96k -shortest \
  "$OUT/tiny_3s.mp4"
say tiny_3s.mp4 "3s file (segment-count edge cases)"

# ---------------------------------------------------------------------------
# 11b. AVC + AAC in Matroska, WITH SeekHead/Cues (the normal case). This is the
#      canonical MKV source the module was designed to read - and the file the
#      MKV-enabled reference image can act as an oracle for. The shipped
#      reference cannot read it (§0 of CONTEXT.md).
# ---------------------------------------------------------------------------
ffmpeg -hide_banner -loglevel error -y -f lavfi -i "$VSRC" -f lavfi -i "$ASRC" \
  $x264 $aac -shortest "$OUT/avc_aac.mkv"
say avc_aac.mkv "H.264 + AAC in MKV, with Cues (canonical case)"

# ---------------------------------------------------------------------------
# 11c. Same stream written through a REAL pipe (| cat), so the muxer cannot
#      seek back and produces Matroska without a SeekHead or Cues. A shell
#      redirect to a file is still seekable, which is why the pipe is needed.
#      Exercises the MKV reader's behaviour when there is no cue index at all.
# ---------------------------------------------------------------------------
ffmpeg -hide_banner -loglevel error -y -f lavfi -i "$VSRC" -f lavfi -i "$ASRC" \
  $x264 $aac -shortest -f matroska - 2>/dev/null | cat > "$OUT/avc_aac_nocues.mkv" || true
if [ -s "$OUT/avc_aac_nocues.mkv" ]; then
  say avc_aac_nocues.mkv "H.264 + AAC in MKV written via pipe (no SeekHead/Cues)"
else
  rm -f "$OUT/avc_aac_nocues.mkv"
  say avc_aac_nocues.mkv "SKIPPED (pipe write failed on this ffmpeg)"
fi

# ---------------------------------------------------------------------------
# 11d. Embedded text subtitles in Matroska (task B1b-2). Same media shape as
#      the other fixtures, plus three subtitle tracks the handler serves as HLS
#      renditions / DASH text sets:
#        s1 SRT  eng         4 cues across the 12 s, the first with <i> and &
#        s2 SRT  jpn forced  2 cues (one jpn cue crosses the 8 s boundary)
#        s3 ASS  eng "SDH"   2 cues, one with {\an8}, \N and {\i1}
#      The first subtitle stream keeps ffmpeg's default disposition, so the
#      Probe golden pins default=true for t1 and the master gets DEFAULT=YES.
#      Sources live in tests/corpus/src/ (tracked); bitexact flags and no
#      metadata dates keep the bytes byte-identical across runs.
# ---------------------------------------------------------------------------
ffmpeg -hide_banner -loglevel error -y \
  -f lavfi -i "$VSRC" -f lavfi -i "$ASRC" \
  -i "$SRC/avc_aac_subs_en.srt" \
  -i "$SRC/avc_aac_subs_jp.srt" \
  -i "$SRC/avc_aac_subs_sdh.ass" \
  -map 0:v -map 1:a -map 2:s -map 3:s -map 4:s \
  -c:v libx264 -preset ultrafast -pix_fmt yuv420p -g 30 -keyint_min 30 -flags:v +bitexact \
  -c:a aac -b:a 128k -ar 48000 -ac 2 -flags:a +bitexact \
  -c:s:0 srt -c:s:1 srt -c:s:2 ass -flags:s +bitexact \
  -disposition:s:0 default -metadata:s:s:0 language=eng \
  -disposition:s:1 forced -metadata:s:s:1 language=jpn \
  -metadata:s:s:2 language=eng -metadata:s:s:2 title=SDH \
  -fflags +bitexact \
  "$OUT/avc_aac_subs.mkv"
say avc_aac_subs.mkv "H.264 + AAC in MKV with SRT/forced-SRT/ASS subtitles"

# ---------------------------------------------------------------------------
# 11e. Embedded mov_text (3GPP timed text) subtitles in MP4 (task B1c). Same
#      12 s media and the same two SRT sources as 11d, muxed as MP4 text
#      tracks (handler sbtl, sample entry tx3g):
#        s1 SRT->mov_text eng      4 cues; tx3g drops the <i> styling and
#                                  keeps the text (the & survives)
#        s2 SRT->mov_text jpn      2 cues, forced (ffmpeg writes the
#                                  urn:mpeg:dash:role "forced-subtitle" kind)
#      Samples are 2-byte length + UTF-8 text + modifier atoms; empty samples
#      carry the gaps between cues. Bitexact output flags and no metadata
#      dates make two builds byte-identical.
# ---------------------------------------------------------------------------
ffmpeg -hide_banner -loglevel error -y \
  -f lavfi -i "$VSRC" -f lavfi -i "$ASRC" \
  -i "$SRC/avc_aac_subs_en.srt" \
  -i "$SRC/avc_aac_subs_jp.srt" \
  -map 0:v -map 1:a -map 2:s -map 3:s \
  -c:v libx264 -preset ultrafast -pix_fmt yuv420p -g 30 -keyint_min 30 -flags:v +bitexact \
  -c:a aac -b:a 128k -ar 48000 -ac 2 -flags:a +bitexact \
  -c:s mov_text -flags:s +bitexact \
  -disposition:s:0 default -metadata:s:s:0 language=eng \
  -disposition:s:1 forced -metadata:s:s:1 language=jpn \
  -fflags +bitexact \
  "$OUT/avc_aac_movtext.mp4"
say avc_aac_movtext.mp4 "H.264 + AAC in MP4 with mov_text subtitles (eng, forced jpn)"

# ---------------------------------------------------------------------------
# 11f. Matroska metadata (task B1): a global title, two chapters, a global tag,
#      a per-stream tag on the audio track, and two attachments. Probe's extras
#      (Info Title, Tags, Chapters, Attachments) have no other fixture, and
#      ffprobe is the oracle for them. The chapters come from an ffmetadata file
#      (ffmpeg writes CHAPTER atoms only from one), so the chapter times are
#      exact integers. Attachments are small committed files: ffmpeg writes
#      them as attachment streams with FileName from the source name and
#      FileMediaType from mimetype=, and the sizes are known from the sources.
#      Probe must report the sizes without reading the FileData bytes.
# ---------------------------------------------------------------------------
ffmpeg -hide_banner -loglevel error -y \
  -f lavfi -i "$VSRC" -f lavfi -i "$ASRC" \
  -f ffmetadata -i "$SRC/avc_aac_meta.ffmeta" \
  -map 0:v -map 1:a -map_chapters 2 \
  $x264 $aac -shortest \
  -metadata title="Corpus metadata fixture" -metadata artist="vod corpus" \
  -metadata:s:a:0 title="Audio note" -metadata:s:a:0 language=eng \
  -metadata:s:a:0 comment="per-stream tag" \
  -attach "$SRC/cover.jpg" -metadata:s:t:0 mimetype=image/jpeg \
  -attach "$SRC/tiny.ttf" -metadata:s:t:1 mimetype=font/ttf \
  -fflags +bitexact \
  "$OUT/avc_aac_meta.mkv"
say avc_aac_meta.mkv "H.264 + AAC in MKV: title, 2 chapters, tags, 2 attachments"

# ---------------------------------------------------------------------------
# 12. WebVTT side file. Subtitles are ALWAYS side files in this architecture -
#     there are no embedded subtitle tracks to read.
# ---------------------------------------------------------------------------
cat > "$OUT/subs_en.vtt" <<'VTT'
WEBVTT
X-TIMESTAMP-MAP=MPEGTS:0,LOCAL:00:00:00.000

00:00:00.000 --> 00:00:02.500
first subtitle line

00:00:03.000 --> 00:00:05.750
second subtitle line
spanning a segment boundary

00:00:09.000 --> 00:00:11.000
third subtitle line
VTT
say subs_en.vtt "WebVTT side file (subtitle source)"

# ---------------------------------------------------------------------------
# 14. PGS (HDMV) subtitles in Matroska (task B6 T7). ffmpeg decodes PGS but
#     cannot encode it, so pgsgen writes the .sup: a 400x80 white box with a
#     black border at (760, 900), shown at 2.5-5.0 s, 9.0-11.0 s and
#     13.0-14.5 s. The source is a 16 s 1080p clip. -copyts keeps the .sup
#     times: without it ffmpeg shifts the subtitle input so its first caption
#     starts at 0. The source mp4 has a 21 ms AAC priming packet at pts < 0;
#     left alone, the muxer shifts video and subtitles 21 ms later (video
#     starts at 0.021). -ss 0.021 on the source drops the priming packet so
#     video and audio start at exactly 0 and captions stay on the .sup times.
#     Keyframes are 2 s apart (-g 50) so an ffmpeg seek into the first caption
#     (-ss 3.5) lands on the 2.0 s keyframe, before the 2.5 s caption packet;
#     with a keyframe at 3.0 s ffmpeg seeks past the packet and shows no box.
# ---------------------------------------------------------------------------
PGS_TMP="$(mktemp -d)"
trap 'rm -rf "$PGS_TMP"' EXIT
ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
(cd "$ROOT" && cargo run -q --example pgsgen -- "$PGS_TMP/subs.sup")
ffmpeg -hide_banner -loglevel error -y \
  -f lavfi -i "testsrc2=size=1920x1080:rate=25:duration=16" \
  -f lavfi -i "sine=frequency=440:sample_rate=48000:duration=16" \
  -c:v libx264 -preset ultrafast -crf 30 -pix_fmt yuv420p -g 50 -keyint_min 50 -flags:v +bitexact \
  -c:a aac -b:a 128k -ar 48000 -ac 2 -flags:a +bitexact \
  -fflags +bitexact "$PGS_TMP/src.mp4"
ffmpeg -hide_banner -loglevel error -y \
  -ss 0.021 -i "$PGS_TMP/src.mp4" -copyts -i "$PGS_TMP/subs.sup" \
  -map 0 -map 1 -c copy -fflags +bitexact \
  "$OUT/avc_aac_pgs.mkv"
say avc_aac_pgs.mkv "H.264 + AAC in MKV with a PGS (hdmv_pgs_subtitle) track"

echo
echo "corpus built. summary:"
ls -la "$OUT" | tail -n +2 | awk '{printf "  %-28s %8.1f KB\n", $9, $5/1024}'
# ---------------------------------------------------------------------------
# 13. VP9 + Opus in MP4 (not MKV).
#     IMPORTANT: this is the only way to reach the module's WebM output path in
#     the reference build, because Matroska INPUT is disabled there
#     (media_formats[] in ngx_http_vod_module.c comments out &mkv_format).
#     A VP9/AV1/Opus MP4 source still selects mimeType=video/webm for DASH.
# ---------------------------------------------------------------------------
ffmpeg -hide_banner -loglevel error -y -f lavfi -i "$VSRC" -f lavfi -i "$ASRC" \
  -c:v libvpx-vp9 -b:v 300k -deadline realtime -cpu-used 8 -row-mt 1 \
  -c:a libopus -b:a 96k -shortest "$OUT/vp9_opus.mp4"
say vp9_opus.mp4 "VP9 + Opus in MP4 (webm DASH output path)"
