#!/usr/bin/env bash
#
# Runs the verifier against a running REFERENCE nginx-vod-module instance
# (tests/reference/Dockerfile) for every corpus file and every protocol.
#
#   bash tests/run_reference.sh                        # http://127.0.0.1:8001
#   BASE=http://host:8001 bash tests/run_reference.sh
#   PROTOCOLS="hls dash" bash tests/run_reference.sh
#
# Comparing this with `make check-oracle` (ffmpeg) is the point: the two
# implementations make different-but-valid choices, and any place where the
# verifier accepts one and rejects the other is a verifier bug, not a server
# bug.
#
# KNOWN reference limitations are skipped explicitly (never silently):
#   * Codec masks. HLS accepts AVC/HEVC/AV1/AAC/AC-3/E-AC-3/MP3/DTS/FLAC for
#     fMP4 and the same minus AV1/FLAC for MPEG-TS (ngx_http_vod_hls.c:19-37).
#     VP8/VP9/Vorbis/Opus are only in the DASH WebM mask, so a VP9-in-MP4 source
#     legitimately returns 400 "no matching streams were found" for HLS.
#   * Matroska INPUT is disabled in the reference build: media_formats[] in
#     ngx_http_vod_module.c has "// XXXXX add &mkv_format," - upstream commit
#     73a7249 "leave mkv disabled" turned it off in 2016 and it is still off.
#     So the faithful reference 404s on every .mkv source. Set REFERENCE_MKV=1
#     when pointing at the MKV-enabled image (tests/reference/Dockerfile,
#     ENABLE_MKV=1), which does read .mkv and is the oracle for our MKV reader.
#   * Known REFERENCE defects (set KNOWN_REFERENCE_DEFECTS=1) - only meaningful
#     when sweeping the reference itself; leave unset for any other server.
#   * A Matroska file written through a pipe has an UNKNOWN Segment size and no
#     Cues; mkv_get_file_layout rejects unknown sizes outright
#     ("segment size is unknown"), so *_nocues.mkv is unsupported by design.
#   * WebM output cannot be verified yet: the verifier has no EBML/WebM timing
#     parser (see tests/README.md "Known gaps").
set -uo pipefail

HERE="$(cd "$(dirname "$0")" && pwd)"
BASE="${BASE:-http://127.0.0.1:8001}"
PROTOCOLS="${PROTOCOLS:-hls hlsfmp4 dash}"
MAX_SEGMENTS="${MAX_SEGMENTS:-8}"
THRESHOLD="${THRESHOLD:-10}"
PYTHON="${PYTHON:-python3}"
CORPUS="${CORPUS:-$HERE/corpus/files}"

# URL construction is a template so this runner can also drive the Go server.
# Placeholders: {base} {proto} {file} {manifest}
# Default = the reference's own local-mode paths.
# NOTE: set in an if-block, not ${VAR:-default}: a '}' inside the default would
# terminate the parameter expansion early and silently corrupt the template.
if [ -z "${URL_TEMPLATE:-}" ]; then
  URL_TEMPLATE='{base}/{proto_path}/{file}/{manifest}'
fi

proto_prefix() {
  case "$1" in
    hls)     echo "local/hls/content" ;;
    hlsfmp4) echo "local/hlsfmp4/content" ;;
    dash)    echo "local/dash/content" ;;
    raw)     echo "local/raw/content" ;;
    ts)      echo "ts" ;;
    fmp4)    echo "fmp4" ;;
  esac
}
# Video/audio codecs the reference's HLS request descriptors accept.
hls_accepts_video() {
  case "$1" in
    h264|hevc|av1) return 0 ;;
    *) return 1 ;;
  esac
}
hls_accepts_audio() {
  case "$1" in
    aac|ac3|eac3|mp3|dts|flac) return 0 ;;
    *) return 1 ;;
  esac
}

probe_codecs() {
  # prints "video_codec audio_codec"; ffprobe's csv output can carry a
  # trailing comma, and the first stream's name can have a ",0" style suffix
  local v a
  v="$(ffprobe -v error -select_streams v:0 -show_entries stream=codec_name -of csv=p=0 "$1" 2>/dev/null | head -1)"
  a="$(ffprobe -v error -select_streams a:0 -show_entries stream=codec_name -of csv=p=0 "$1" 2>/dev/null | head -1)"
  v="${v%%,*}"; a="${a%%,*}"
  v="${v//[[:space:]]/}"; a="${a//[[:space:]]/}"
  echo "${v:-none} ${a:-none}"
}

proto_manifest() {
  case "$1" in
    hls|hlsfmp4|ts|fmp4) echo "index.m3u8" ;;
    dash)                echo "manifest.mpd" ;;
    raw)                 echo "a.mp4" ;;
  esac
}

pass=0
fail=0
skip=0
known=0
declare -a FAILED
declare -a SKIPPED
declare -a KNOWN

# Measured defects IN THE REFERENCE. These are not harness gaps and not passes:
# they are things the reference gets wrong, which our own server must get
# right. Reproduced with the MKV-enabled image (ENABLE_MKV=1): the MKV reader
# estimates the final frame's duration as 89100 ticks (0.99s) instead of ~3000,
# so the last fragment is ~1s too long, the playlist advertises a segment that
# does not exist (404), and the A/V end check fails by ~0.93s. The identical
# code path fed an .mp4 is clean. See tests/README.md finding 1b.
is_known_reference_defect() {
  local proto="$1" file="$2"
  # Any protocol fed from a Matroska source inherits the reader's bad final
  # frame duration; it surfaces as an over-long last fragment (fMP4/DASH) or as
  # a last advertised segment that 404s (TS and fMP4 alike).
  if [ "${KNOWN_REFERENCE_DEFECTS:-0}" = "1" ] && [[ "$file" == *.mkv ]]; then
    return 0
  fi
  return 1
}

for f in "$CORPUS"/*.mp4 "$CORPUS"/*.mkv; do
  [ -e "$f" ] || continue
  file="$(basename "$f")"

  # Known reference limitation: files with no seekable Segment element.
  if [[ "$file" == *nocues* ]]; then
    skip=$((skip + 1))
    SKIPPED+=("$file (unknown Segment size: needs a seekable Matroska file)")
    printf '\n=== %-8s %-22s SKIPPED (unknown Segment size)\n' "-" "$file"
    continue
  fi

  # Known reference limitation: no Matroska input format is compiled in.
  if [[ "$file" == *.mkv ]] && [ "${REFERENCE_MKV:-0}" != "1" ]; then
    skip=$((skip + 1))
    SKIPPED+=("$file (Matroska input disabled in the reference build)")
    printf '\n=== %-8s %-22s SKIPPED (Matroska input disabled in reference)\n' "-" "$file"
    continue
  fi

  read -r vcodec acodec <<<"$(probe_codecs "$f")"

  for proto in $PROTOCOLS; do
    # Known reference limitation: the request's codec mask decides. Skipping
    # these is honest - the reference is not broken, it is answering "this
    # protocol does not carry this codec".
    if [ "$proto" = "hls" ] || [ "$proto" = "hlsfmp4" ]; then
      if ! hls_accepts_video "$vcodec" || ! hls_accepts_audio "$acodec"; then
        skip=$((skip + 1))
        SKIPPED+=("$proto $file ($vcodec/$acodec not in the HLS codec mask)")
        printf '\n=== %-8s %-22s SKIPPED (codec mask: %s/%s)\n' "$proto" "$file" "$vcodec" "$acodec"
        continue
      fi
    fi

    url="${URL_TEMPLATE}"
    url="${url//\{base\}/$BASE}"
    url="${url//\{proto\}/$proto}"
    url="${url//\{proto_path\}/$(proto_prefix "$proto")}"
    url="${url//\{file\}/$file}"
    url="${url//\{manifest\}/$(proto_manifest "$proto")}"
    printf '\n=== %-8s %s\n' "$proto" "$file"
    out="$("$PYTHON" "$HERE/verifier/verify_timing.py" "$url" \
             --max-segments "$MAX_SEGMENTS" --threshold "$THRESHOLD" --quiet 2>&1)"
    rc=$?
    if [ $rc -eq 0 ]; then
      if printf '%s' "$out" | grep -q '^SKIPPED'; then
        skip=$((skip + 1))
        printf '%s\n' "$out" | sed 's/^/    /'
        SKIPPED+=("$proto $file (container not verifiable yet)")
      else
        pass=$((pass + 1))
        printf '    ok\n'
      fi
    elif is_known_reference_defect "$proto" "$file"; then
      known=$((known + 1))
      KNOWN+=("$proto $file (last-GOP duration estimate: playlist/segment mismatch)")
      printf '    KNOWN REFERENCE DEFECT (see tests/README.md finding 1b)\n'
    else
      fail=$((fail + 1))
      FAILED+=("$proto $file")
      printf '%s\n' "$out" | tail -n 20
    fi
  done
done

printf '\n---------------------------------------------\n'
printf 'reference: passed %d, failed %d, skipped %d, known reference defects %d\n' \
  "$pass" "$fail" "$skip" "$known"
if [ "${#KNOWN[@]:-0}" -gt 0 ]; then
  printf 'known reference defects (our server is expected to PASS these):\n'
  for k in "${KNOWN[@]}"; do printf '  %s\n' "$k"; done
fi
if [ "${#SKIPPED[@]:-0}" -gt 0 ]; then
  printf 'skipped (documented limitations, not passes):\n'
  for s in "${SKIPPED[@]}"; do printf '  %s\n' "$s"; done
fi
if [ "$fail" -gt 0 ]; then
  printf 'failures:\n'
  for f in "${FAILED[@]}"; do printf '  %s\n' "$f"; done
  exit 1
fi