# Player validation (harness gap H5)

The verifier in `tests/verifier/` proves *structure* (box parsing, timing
tables, manifests). This directory proves a real player can **play** what we
serve: it drives **ffmpeg as the player** over served manifest URLs and
asserts end-to-end decodability plus frame-accurate accounting.

## Tools

| File | Role |
|---|---|
| `validate_playback.py` | the check: decode + frame accounting + A/V sync for one manifest URL |
| `run.sh` | canonical sweep: same `avc_aac.mp4` manifests on oracle, reference, Go server |

```bash
python3 tests/player/validate_playback.py http://127.0.0.1:18080/avc_aac.mp4/fmp4/index.m3u8
python3 tests/player/validate_playback.py http://127.0.0.1:8001/local/dash/content/avc_aac.mp4/manifest.mpd --json report.json
bash tests/player/run.sh   # all three servers, 8 manifests (starts/stops Go on :18091)
```

Single verdict line (`PASSED: ...` / `FAILED: ...`), non-zero exit on
failure, `--json` (atomic write, same convention as `verify_timing.py`).
Stdlib only. Imports `tests/verifier/manifests.py` read-only for HLS/DASH
parsing (owned by another workstream; not modified).

## How it works

1. **Fetch the manifest**, detect HLS (`.m3u8`, master or media) vs DASH (`.mpd`).
2. **Decode with ffmpeg**, `-v error -map 0 -f null -`:
   - HLS (TS or fMP4): ffmpeg consumes the served media-playlist URL
     natively over HTTP. Master playlists validate every non-iframe variant.
   - DASH: this ffmpeg build (8.1, Homebrew) has **no MPD demuxer**
     (`ffmpeg -demuxers | grep dash` shows only `webm_dash_manifest`), so the
     tool expands the manifest's own `SegmentTimeline`, downloads exactly the
     segments it advertises (init + media, per representation), concatenates
     them to a temp file, and decodes that with the same `-map 0` pass.
     ffmpeg is still the decoder; the manifest still drives the segment list.
   - Verdict requires exit 0 **and** empty stderr, so an undecodable audio
     track cannot hide behind a good video track.
3. **Frame accounting**: `ffprobe -count_frames -show_streams` on the served
   output gives per-stream `nb_read_frames`; packet dumps give the decoded
   span (HLS playlists report `duration=N/A`, so the span is computed from
   first `pts_time` to last `pts_time + duration_time`). Both are compared
   against the SOURCE file (`tests/corpus/files/<file>`, auto-discovered
   from the URL layout, or `--source`; `--no-source` gives a decode-only run
   with a visible SKIP). Table columns: track, expected/decoded frames,
   delta, expected/decoded span, span delta, verdict.
4. **A/V sync**: for fixtures with video+audio, decoded start times and end
   times must agree within `AV_SYNC_TOLERANCE`. HLS checks within the muxed
   output; DASH checks the spread across representations (one track per file).

## Tolerances (measured on the oracle, not tuned)

Source truth for `avc_aac.mp4` (ffprobe): video 360 packets, span
0.000–12.000 s; audio 564 packets, first pts **−0.021333 s** (one AAC
priming frame of encoder delay), span −0.021–12.000 s. Note the container
declares `nb_frames=564` while a decode-count yields 563 — the negative-pts
priming packet is the ±1 edge the tolerance exists for.

| Tolerance | Value | Justification (oracle measurement) |
|---|---|---|
| `FRAME_TOLERANCE` | 1 frame/track | Oracle agrees exactly (0) on HLS TS/fMP4; oracle **DASH audio decodes 563 vs 564** (segmentation drops the priming packet). 1 is the smallest value the oracle itself needs. |
| `DURATION_TOLERANCE` | 0.05 s | Max oracle span delta: 0.011 s (TS audio padding). 0.05 s ≈ 2 AAC frames (2×1024/48000 = 42.7 ms), covering encoder priming + padding with headroom. |
| `AV_SYNC_TOLERANCE` | 0.05 s | Max oracle skew: video leads audio by 0.021 s (one AAC priming frame, fMP4 + TS alike); reference/Go measure ≤0.032 s (TS end). Same 2-frame basis. |

## What is SKIPPED (visibly, never silently)

- **WebM DASH representations** (`mimeType="video/webm"`): ffmpeg's matroska
  demuxer cannot consume an init+fragment concat as one stream — measured:
  even a healthy single fragment (`init + fragment-1`) yields ghost streams
  and `Cannot determine format of input after EOF`, while a control
  (one whole WebM file split at a Cluster boundary and re-concatenated)
  decodes RC=0, proving concat-as-delivery is valid and the failure is in
  the fragments' segment structure, not the method. So no decode verdict is
  possible; the tool fetches every advertised segment and asserts HTTP 200.
  This becomes a FAIL (not a SKIP) when an advertised segment is missing —
  which is exactly what fires on the MKV-fed reference (see finding below).
  Closes when the H1 EBML parser exists.
- **Non-A/V streams** (e.g. the reference TS `timed_id3` data stream): no
  source counterpart; decode is still covered by the `-map 0` pass.
- **Decode-only runs** (`--no-source`, or undiscoverable source): accounting
  SKIPPED with the reason.

## Findings

1. **Reference WebM from MKV advertises a segment it cannot serve.**
   `vp9_opus.mkv` DASH on `:8002`: the MPD advertises 4 segments per
   representation, `fragment-4-*.webm` returns **HTTP 404** — the same
   last-segment defect family as `tests/README.md` finding 1b (MKV
   last-GOP duration estimate), here on the WebM path. The tool reports it
   as `segment 4 ... -> HTTP 404 (advertised by the manifest)`.
2. **Reference WebM audio init is not OpusHead-shaped.** Concatenating the
   audio rep yields `Invalid extradata size: 11` / `Error parsing Ogg
   extradata` from ffmpeg — observation only (WebM is SKIP), recorded so
   the H1 workstream knows the fixtures are hostile.
3. **Go server output matches the reference's decode profile exactly** on
   `avc_aac.mp4` (360/564 frames, same spans, same segment counts/sizes —
   DASH audio segment bytes identical: 65795/65528/65848/457).

## Negative controls (prove the tool fires)

1. **Truncated segment**: `seg000.ts` cut to 1/3, hand-written 1-entry
   playlist over `python3 -m http.server`. Tool: `FAILED`, exit 1, naming
   the track and error —
   `[hls:media] ffmpeg stderr not empty: [h264 ...] corrupted macroblock 1 15 ...`.
2. **Advertised-but-missing segment**: playlist with a full segment plus
   `seg-missing.ts` (404). ffmpeg's HLS demuxer silently skips it (rc=0,
   empty stderr), but frame accounting catches it:
   `track hls:media#0/h264: frames 120 vs 360 (delta -240, tol 1)`.

## Results (2026-10-20, `bash tests/player/run.sh` → `player: passed 8, failed 0`)

Oracle HLS-fMP4 / HLS-TS / DASH, reference HLS-fMP4 / HLS-TS (+1 timed_id3
SKIP) / DASH, Go HLS-fMP4 / DASH: all `PASSED: 2 track(s) decoded and
accounted`, every frame delta +0 except oracle DASH audio −1 (within the
measured tolerance), every A/V skew ≤0.032 s. Full per-manifest tables are
in the workstream report; re-run `bash tests/player/run.sh` for the live
output.

Regression (same day): `bash tests/run_checks.sh tests/oracle/ffmpeg` →
`passed 42, failed 0` (unchanged; this workstream touches no verifier code).
