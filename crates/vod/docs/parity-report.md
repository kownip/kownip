# Parity report — port vs the original

**Date:** 2026-10-20 · **Subject:** functional parity between this Go port and the
Kaltura nginx-vod-module reference (`1.33-13-g26f0687`), measured rather than
argued.

**Note (2026-11-10):** a snapshot of 2026-10-20. The probe matrix has since grown and `make check-parity` now reports 44 differences out of 177 requests (backlog A3), mostly the deliberate relative-URL change. Numbers below are the original baseline.

**Headline:** every request shape the harness can express now behaves like the
reference — **128/128 parity probes**, **28/28 manifest goldens**, **22/22 HTTP
semantics cases**, **byte-identical** segments in every container the reference can
produce, and **5/5 verification rungs** on the project's ladder. The remaining
differences are deliberate, enumerated in §6, and each has a reason and a test.

---

## 1. What "parity" means here

Four separate questions, each with its own tool. A port can pass one and fail
another, so they are reported separately:

| Level | Question | Tool |
|---|---|---|
| **Acceptance** | does the port answer every request shape the reference answers, with the same status and content type? | `tests/parity/probe_matrix.py` (128 probes) |
| **Bytes** | are the artifacts identical, or *deliberately* different? | `tests/differential/compare_servers.py` + goldens |
| **Timing** | do the segments describe the same media timeline? | `tests/verifier/verify_timing.py` |
| **Playability** | does a real decoder consume the output? | `tests/player/validate_playback.py` |

Explicitly **not** part of parity: speed, memory, and the reference's own defects
(§6). Those are tracked separately in `docs/backlog.md`.

## 2. Method

Three oracles, all pinned and reproducible:

- **faithful reference** `:8001` — upstream behaviour, Matroska input disabled;
- **MKV-enabled reference** `:8002` — the same code with one compile-time patch, used
  only where Matroska input matters;
- **ffmpeg oracle** `:18080` — the ground truth for *container* semantics, used to
  decide what is correct when the reference is wrong.

The corpus is 15 fixtures chosen for awkward cases (no `stss`, negative `ctts`,
VFR, AC-3, FLAC, VP9/Opus, no-Cues Matroska, 3-second tail). Goldens are recorded
from the reference, never hand-written; the parity matrix is recorded the same way.

## 3. Results

### 3.1 Request-shape parity — 128/128

4 fixtures × 3 protocols × 10–15 request shapes. Shapes include the valid ones
(`index`, `master`, `iframes`, `init`, `seg-*`, `fragment-*`, `manifest`,
`sub-.vtt`, single-track and token variants) and the **invalid** ones, because
behaviour on bad requests is part of parity: segment index 0, a non-existent track,
an unknown manifest name, a clip token on a single file, the AES-128 key route, a
thumbnail route.

All 128 now match on status, content type, length and body hash (manifests
origin-normalised, error bodies compared by status only — the reference serves
nginx HTML, we serve short text, and H3 already decided that policy).

Progression: **116/128** before the iframe playlist, **128/128** after.

### 3.2 Byte-level identity

| Artifact | Result |
|---|---|
| HLS-fMP4 init + single-track fragments | **byte-identical** |
| MPEG-TS segments (`avc_aac`, `avc_ac3`, `tiny_3s`, **`hevc_aac`**) | **byte-identical** |
| HLS manifests (index, master) and DASH MPDs | **byte-identical** (28/28 goldens) |
| Iframe playlists (`avc_aac`, `avc_ac3`, both token forms) | **byte-identical** |
| Subtitle artifacts (index, MPD, `sub-.vtt`, `seg-N.vtt`) | **byte-identical** |
| DASH fMP4 fragments | **byte-identical** |
| WebM fragments | **byte-identical**; init differs in **7 bytes** (the `Segment` size — see D10) |
| Multi-track fMP4 fragments | **sample-equivalent**, raw bytes differ in one fragment's interleave split (see §6) |

### 3.3 Timing and playability

- `verify_timing`: passes every manifest the port serves, across TS, fMP4 and WebM,
  for all fixtures the sweep covers (35 passed / 0 failed / 5 documented skips).
- Player validation: ffmpeg decodes **8/8** sweep manifests with frame accounting,
  **plus** the VP9/Opus DASH fixtures — which the *reference* fails (its WebM video
  does not decode at all; see D9).
- Subtitles: **56/58** checks, the same two skips as the reference.

### 3.4 The ladder

`L0` timeline · `L1` grammar · `L2` goldens · `L3` byte-differential · `L4` decoder
validation · `L5` WebM/subtitles/limits — **all six covered** as of this report,
with L3's 11 allowance rows carrying reasons.

## 4. Gaps found by this work, and how they closed

Parity testing found things no timing check could see. In order of discovery:

1. **Iframe playlist missing** — reference 200, port 404. Closed by a size-only TS
   simulation plus `EXT-X-I-FRAMES-ONLY` / `EXT-X-BYTERANGE` with relative URIs.
2. **Single-track DASH duration** — `PT12.021S` vs the reference's `PT12.000S`: the
   handler used the whole asset instead of the served tracks.
3. **The same bug in HLS** — a video-only playlist advertised a phantom 0.021 s
   fourth segment because the grid came from the asset. Now per request.
4. **`hls` subtitles 500** — introduced by fix 3 (a subtitle "track" has no frame
   extent) and caught by the scoreboard, not by CI. Fixed with an explicit branch.
5. **A stale server on the test port** produced one false "full regression" reading.
   Since then every measurement is confirmed by the process's own `listening on`
   log line.

## 5. What the reference gets wrong (we deliberately do not copy it)

| Reference defect | Evidence | Our behaviour |
|---|---|---|
| Matroska last-frame duration (89100 ticks / 0.99 s) | measured on `:8002` | derived from the next cluster / default duration (**D1**) |
| DASH advertises a last segment that 404s for MKV sources | `fragment-4-v1-x3.m4s` 404 on `:8002` | per-representation segment count from the frame extent (**D8**) |
| Absent `stss` marks every frame non-sync | fMP4 trun flags `0x01010000` | absent `stss` = all-key per ISO, SPS/PPS inlined (**D7**) |
| WebM video does not decode (rc=183) | ffmpeg on its init+fragment | spec-correct, decodable WebM; unknown-size `Segment` (**D9/D10**) |
| `elst` failures fail open | measured | fail closed (**D4**) |
| Metadata cache serves stale bytes | reproduced twice | faithful by default, `-cache-validate` opt-in (**D5**) |
| An audio track without a bit depth (Matroska AAC has no `BitDepth`) gets `samplesize` 0 in the synthesised `mp4a`/`fLaC`/`ac-3` entry | Chrome's MSE refuses the init (`CHUNK_DEMUXER_ERROR_APPEND_FAILED`; it accepts 8, 16, 24 and 32) | `samplesize` 16, the ISO 14496-12 template value (2026-12-09). Only synthesised entries (MKV sources); no golden or parity row has one |
| HLS `FRAME-RATE` for an MKV source is the 1 ms timescale divided by the rounded duration, so 23.976 fps reads 23.809 and 30 fps reads 30.303 | ffprobe reports 23.976 and 30 | `FRAME-RATE` from `DefaultDuration` in nanoseconds (`MediaInfo::frame_duration_ns`): 23.976 says 23.976 and 30 fps says 30.000; ffprobe agrees (2026-12-09). MKV sources only |

## 6. Deliberate divergences in byte output

Only two families remain, both registered, both justified by correctness rather than
convenience:

1. **Multi-track fMP4 interleave** — one fragment per fixture groups runs
   differently (same samples, same `tfdt`/durations). 7 differential rows.
2. **`avc_aac_allkey`** — because of D7 our TS (and therefore its iframe playlist)
   contains inline SPS/PPS: identical timestamps, +36 bytes per unit, decodable.
   3 rows. The iframe playlist is self-consistent against our own segments.
3. **WebM init** — the 7-byte `Segment` size (D10). 1 row.

Everything else is byte-identical. The differential excuses these through
`tests/differential/allow.json`, which is *conditioned*: the multi-track rule
requires `samples` to pass, so if samples stop matching the row fails again.

## 7. Not proven (visible, not hidden)

| Shape | Why unproven |
|---|---|
| Iframes for MKV sources | the parity matrix is `.mp4`-only |
| Iframes for audio-only / subtitle assets / `-c` clips | not in the matrix; follows the same path by construction |
| AV1 output | no AV1 fixture exists; the path handles it generically |
| TTML (`smpte-tt`) subtitles | no fixture; H2 skips the form |
| AES-128, thumbnails, ABR sequences, multi-clip | not implemented; both servers refuse them in this configuration, so parity holds |
| `verify_timing` on `iframes.m3u8` | the harness does not model `I-FRAMES-ONLY`; fails identically on the reference |

Each is an entry in `docs/backlog.md`.

## 8. Reproducing this

```bash
# oracles (assumed running): :8001 reference, :8002 MKV reference, :18080 ffmpeg
make test-server
target/release/vod-test-server -root tests/corpus/files -listen 127.0.0.1:8004 -ignore-edit-list   # the port

make -C tests record-parity                       # re-record from :8001 (only after corpus changes)
make -C tests check-parity BASE=http://127.0.0.1:8004
python3 tests/differential/compare_servers.py --a http://127.0.0.1:8001 \
    --b http://127.0.0.1:8004 --allow tests/differential/allow.json
make -C tests ci                                  # the full reference-facing gate
make -C tests scoreboard GO_BASE=http://127.0.0.1:8004
```

## 9. Maintenance

- Re-record the parity goldens and the manifest goldens **after any corpus change**,
  and restart both reference containers: the reference caches metadata by path with
  no mtime check (`-cache-validate` is our opt-in mitigation, not its behaviour).
- Never pass `--allow` to the reference-vs-reference positive control: there,
  everything must match.
- A new allowance requires a written reason and a `requires` condition; an allowance
  that cannot name its failing columns is a regression with a nicer message.
