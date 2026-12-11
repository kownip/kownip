# Test harness for vod

This directory is the quality gate for the port. It exists so that correctness
is decided by evidence from the **reference implementation**, not by reading the
C source and hoping.

## Three oracles

| Oracle | What it is | Command | Status |
|---|---|---|---|
| **Reference** | nginx + nginx-vod-module (the thing we are porting), built from `reference/nginx-vod-module` | `bash tests/run_reference.sh` | 28 pass / 0 fail / 4 documented skips |
| **Reference + MKV** | The same, with Matroska input uncommented (`--build-arg ENABLE_MKV=1`) — the only oracle that reads `.mkv` | `REFERENCE_MKV=1 BASE=http://127.0.0.1:8002 bash tests/run_reference.sh` | 32 pass / 3 fail (all 3 are the MKV→fMP4 bug in finding 1b) |
| **ffmpeg** | A second, independent implementation of the same job. Proves the *verifier* is correct before we point it at our own code, and gives a byte-level diff target later | `make -C tests check-oracle` | 33 pass / 0 fail |
| **vod** | `vod-test-server` over the same corpus, with the same checks. It makes the engine call that moss makes | `make -C tests ci-server BASE=http://127.0.0.1:8004` | known failures: `TODO.md` |

The reference container is deliberately *not* optional: tolerances tuned only
against ffmpeg would encode ffmpeg's quirks as truth. Running both is what makes
"the reference accepts it but we reject it" a *verifier* bug, not a server bug.

## Layout

```
tests/
  Makefile                     corpus / oracle / check-oracle / check-url / dump
  run_checks.sh                verify any base URL or directory (ffmpeg oracle, our server)
  run_reference.sh             verify the running reference container, per file+protocol
  corpus/
    make_corpus.sh             regenerates the corpus (local ffmpeg - NOT the pins)
    corpus_cache.sh            verify / restore / cache the pinned corpus bytes
    files.sha256               the corpus contract (repo-relative paths)
    make_oracle.sh             builds ffmpeg reference outputs
    files/                     the corpus itself (gitignored, ~15MB)
  reference/
    Dockerfile                 builds nginx + nginx-vod-module + the corpus
    nginx.conf                 local-mode HLS/TS, HLS/fMP4, DASH
    docker-entrypoint.sh
  verifier/                    the checks (pure python3, no third-party deps)
    tsparse.py                 TS packets, PAT/PMT, PES, ADTS, AC-3, Opus/Ogg
    mp4parse.py                ISOBMFF boxes, trun/sidx/tfhd/tfdt/stsd
    manifests.py               HLS + DASH parsing, DASH template expansion
    analysis.py                timing extraction + the correctness checks
    verify_timing.py           CLI: timeline correctness of a manifest
    fetch.py                   tiny HTTP client (range requests, cookies)
  tools/mp4dump.py             box-tree dump for debugging
```

## Running it

```bash
make -C tests corpus-restore                # pinned corpus from the local cache

# oracle 1: the real reference
docker build -f tests/reference/Dockerfile -t vod-reference .
docker run -d --name vod-ref -p 8001:8001 vod-reference
bash tests/run_reference.sh                 # 28 pass / 0 fail / 4 skips

# oracle 1b: same reference with Matroska INPUT ENABLED (see finding 1).
# This one reads .mkv and is the oracle for our own MKV reader.
docker build -f tests/reference/Dockerfile --build-arg ENABLE_MKV=1 -t vod-reference-mkv .
docker run -d --name vod-ref-mkv -p 8002:8001 vod-reference-mkv
REFERENCE_MKV=1 BASE=http://127.0.0.1:8002 bash tests/run_reference.sh

# oracle 2: ffmpeg
make -C tests check-oracle

# vod itself. The reference ignores edit lists, so vod must do so here too.
make test-server
../../target/release/vod-test-server -root tests/corpus/files -listen 127.0.0.1:8004 -ignore-edit-list &
make -C tests ci-server BASE=http://127.0.0.1:8004
make -C tests check-parity BASE=http://127.0.0.1:8004
```

## Fresh checkout

The media is not in git. `tests/corpus/files.sha256` pins the exact bytes the
goldens were captured from, and those bytes are the corpus: `make_corpus.sh`
uses the local ffmpeg, which does not reproduce them (five pins differ and
`bunny_qt.mov` is user-supplied). A fresh worktree therefore starts with no
`tests/corpus/files/`, and `make ci` will refuse to run until the pinned bytes
are restored.

Restore is verified and comes from a local cache (`VOD_CORPUS_CACHE`, default
`~/.cache/kownip-vod/corpus`):

```bash
make -C tests corpus-restore   # copy missing/mismatched files from the cache
make -C tests corpus-verify    # optional: check every pin explicitly
```

`corpus-restore` copies a cached file only when the cached copy matches the pin,
then re-runs `corpus-verify`; it never copies an unverified byte. If the cache
is empty, fill it once from a checkout whose corpus verifies:

```bash
make -C tests corpus-verify    # must pass before anything is cached
make -C tests corpus-cache     # copy the pinned files into the cache
```

`bunny_qt.mov` is user-supplied: no script generates or downloads it, so
`corpus-cache` can only cache it when it is already present and correct. Put it
in the cache dir by hand (`~/.cache/kownip-vod/corpus/bunny_qt.mov`) before
seeding from a checkout that lacks it.

`make corpus` still exists for deliberate regeneration, but it prints a warning
that it uses the local ffmpeg and will not match five pins (`avc_aac.mkv`,
`avc_aac_nocues.mkv`, `avc_flac.mkv`, `vp9_opus.mkv`, `vp9_opus.mp4`), and that
`bunny_qt.mov` is not generated at all. After a regeneration, return to the
contract with `corpus-restore`.

The documented route from a fresh checkout to a green `make ci` is:

```bash
make -C tests corpus-restore            # pinned corpus, verified
make -C tests reference                 # depends on corpus-verify, not corpus
make -C tests reference-mkv             # same, MKV input enabled
docker run -d --name vod-ref     -p 8001:8001 vod-reference
docker run -d --name vod-ref-mkv -p 8002:8001 vod-reference-mkv
make -C tests ci                        # corpus-verify runs first
```

Both image builds depend on `corpus-verify`; neither regenerates the corpus, so
the second build cannot invalidate the first image. `make ci` also starts with
`corpus-verify`, which means a missing or drifted corpus is reported by name
(`MISSING` / `MISMATCH`) with the fix (`make -C tests corpus-restore`) instead
of surfacing later as a stale-reference or golden failure.

## What the verifier actually asserts

For every manifest it crawls the segments a player would download, re-parses
them with its **own** parsers, and derives per stream per fragment
`{start_dts, start_pts, min_pts, max_pts, end_dts, end_pts}`. Then:

1. **In-stream DTS continuity** — a *gap* (segment N+1 starts after N ended)
   loses media and is only tolerated up to the timestamp granularity; an
   *overlap* is tolerated as slack only - measured fragments tile exactly in
   decode time, and what looks like an overlap is a negative composition offset
   on the first sample of a fragment (per-fragment rebasing, CONTEXT.md s5.1).
2. **PTS span per fragment** (video) — `max(pts) - min(pts)` must match the
   fragment's decode span within the reorder depth.
3. **Cross-fragment PTS continuity** — only when the muxer keeps PTS absolute
   (it does for MPEG-TS and ffmpeg fMP4; nginx-vod re-bases per fragment).
4. **A/V coverage over time** — the timeline is walked a second at a time and
   every A/V stream must cover each step. This is alignment-agnostic, so it
   works when streams are cut into different numbers of segments (which DASH
   permits and the reference does: 3 video vs 4 audio segments is routine).
5. **Monotonic DTS** — decode time never goes backwards.
6. **Manifest/segment consistency** — every segment the manifest advertises
   must actually be served. A 404 there is a hard failure, not a log line: it is
   how the reference's MKV bug surfaces (playlist promises 4 segments, 3 exist).
7. **Manifest promise vs fragment content** — the fragment's decode span must
   match its declared duration (HLS `EXTINF`, DASH `S@d`). Compared against the
   stream that defines the boundary (video, else audio), frame-aware.
8. **Transport invariants** — TS packet size/sync bytes, a PAT and PMT in every
   segment, continuity-counter errors (asserted, not just printed); fMP4
   `mdat` size == Σ sample sizes, `sidx` size == moof+mdat, etc.

Timestamps are normalised to a common timescale (90000) because tracks carry
different timescales (ffmpeg video 15360, audio 48000; nginx-vod normalises
both to 90000). Comparing raw values without rescaling silently makes every
A/V check meaningless.

## Corpus and why each case exists

| File | Purpose |
|---|---|
| `avc_aac.mp4` | baseline H.264 + AAC. **No B-frames and no ctts**: libx264's `ultrafast` preset disables B-frames (measured 2026-10-20, see the negcts row) |
| `avc_aac_faststart.mp4` | moov before mdat vs the default (moov at end) |
| `avc_aac_allkey.mp4` | every frame a key frame (stss may be absent) |
| `avc_aac_negcts.mp4` | **the only AVC-with-B-frames case**: ctts v1, 332 entries, 156 negative offsets (min −1024), so dts_shift = 1024 and initial_pts_delay = 1024. Rebuilt 2026-10-20 — it previously used `ultrafast` and therefore had **no ctts at all**, testing nothing |
| `avc_aac_vfr.mp4` | non-uniform frame durations (1s PTS jump) |
| `avc_aac_2audio.mp4` | two audio tracks, eng/deu → rendition selection |
| `avc_aac.mkv` | H.264+AAC in Matroska WITH Cues — the canonical MKV case (only readable by the MKV-enabled reference) |
| `avc_aac_nocues.mkv` | Matroska written through a pipe: unknown Segment size, no Cues → rejected by design |
| `avc_aac_meta.mkv` | Matroska metadata for Probe (B1): Info title, a global and a per-stream tag, 2 chapters, 2 attachments (sizes 225 and 1024 bytes). Oracle: ffprobe (`probe_meta_test.go`); not in the reference or the snapshot matrix |
| `hevc_aac.mp4` | HEVC → forces the fMP4 container path. x265 uses B-frames even at `ultrafast`, so this file also has ctts (first offset 1024) |
| `avc_ac3.mp4` | AC-3, which TS carries in private_stream_1 with several sync frames per PES |
| `vp9_opus.mp4` | VP9 + Opus in MP4 → the DASH WebM output path |
| `vp9_opus.mkv` | WebM-in-Matroska (reference cannot read it; see findings) |
| `avc_flac.mkv` | FLAC audio: remuxable, but browsers cannot decode FLAC-in-MP4 |
| `tiny_3s.mp4` | segment-count edge cases (last_short/last_long) |
| `subs_en.vtt` | WebVTT side file (subtitles are always side files) |

## Two harness defects found by auditing the corpus (2026-10-20)

1. **A fixture that tested nothing.** `avc_aac_negcts.mp4` was built with
   `-movflags +negative_cts_offsets` but under libx264 `ultrafast`, which disables
   B-frames: the file contained no `ctts` box, so the dts_shift/negative-offset path
   was never exercised by it. (`avc_aac.mp4`'s description had the same mistake.)
   The fixture is rebuilt with `-bf 3` and now carries 156 negative offsets; the
   capture script's independently derived `initial_pts_delay` for it is 1024.
2. **The golden corpus was not in git.** `.gitignore` contained
   `tests/goldens/**/*.mp4`, intended for media dumps, but gitignore matches
   directories too and every fixture's golden directory is named `<file>.mp4/`.
   All 28 goldens under `tests/goldens/reference/*.mp4/` were therefore ignored, so
   a fresh clone would have had no manifest goldens at all. The rule is removed and
   the goldens are tracked; the file is 188 KB.

## Harness defects found while closing H1/H5/H6 (2026-10-20)

These are defects in the *tests*, found because the tools disagreed with each
other. They mattered more than the features that exposed them.

1. **The MKV baseline was measuring the wrong container.** `REFERENCE_MKV=1` only
   un-skipped the `.mkv` fixtures; it never switched the base URL, which stayed
   `:8001` (the faithful build that cannot read Matroska). Every "MKV reference"
   number in this file and in PLAN.md was therefore the faithful image 404ing
   every `.mkv`, and a blanket rule ("any `*.mkv` failure is a known reference
   defect") relabelled those 404s as six defects. The runner now derives the base
   from the flag (`:8002` vs `:8001`), and the exemption requires the failure to
   carry the last-GOP signature (`PTS span does not match DTS span`,
   `fragment duration disagrees with the manifest`, `advertised segment is not
   served`). Correct baseline: **29/0/5/6**.
2. **`rc=0` without a verdict was counted as a pass.** `verify_timing.py` exits 0
   both when it verified something and when it could extract no timing at all
   (WebM before H1, or a manifest whose segments 501). Both runners counted that
   as green — measured on `dash vp9_opus.mp4`, where vod advertises WebM
   it answers with 501. A case now passes only on an explicit `PASSED:` verdict;
   anything else is a visible skip carrying the tool's own reason, listed under
   "skipped (not passes)".
3. **A skip cannot be exempted into a defect.** `KNOWN_REFERENCE_DEFECTS=1`
   buckets the *reference's* defects. `ci-server` does not set it for vod:
   our failures must stay failures.

## Findings from running against the reference

These changed the plan and are recorded in `../CONTEXT.md`:

1. **Matroska input is disabled in the reference.**
   `ngx_http_vod_module.c:253` reads `// XXXXX add &mkv_format,` — upstream
   commit `73a7249` ("leave mkv disabled", 2016-02-11) turned it off, one week
   after Matroska support landed (`29d5cf2`). The `.mkv` demuxer code in
   `vod/mkv/mkv_format.c` is therefore **dead code as shipped**: unfuzzed,
   untested by the module's own suite, and impossible to validate against the
   faithful reference. Matroska/WebM *writing* (`mkv_builder.c`) is live.

   **It can be turned on, and we do.** `mkv_format.h` is already included and
   `mkv_format.c` is already in the build `config`, so it is literally one
   uncommented array entry. `tests/reference/Dockerfile` applies it behind
   `--build-arg ENABLE_MKV=1` (with a build-time assertion, so the patch can
   never silently not apply). Measured behaviour of that image:

   | Corpus file | HLS/TS | HLS/fMP4 | DASH |
   |---|---|---|---|
   | `avc_aac.mkv` (AVC+AAC, Cues) | 200 | 200 (buggy, see 1b) | buggy |
   | `avc_flac.mkv` (AVC+FLAC) | masked out | 200 | 200 |
   | `vp9_opus.mkv` (VP9+Opus) | masked out | masked out | **200 — WebM output** |
   | `avc_aac_nocues.mkv` (piped) | 404 | 404 | 404 |

   So the design-intent path works: **VP9+Opus in Matroska → DASH WebM**
   (`mimeType="video/webm"`, `init-$RepresentationID$.webm`,
   `fragment-$Number$-$RepresentationID$.webm`). The piped file is rejected by
   design with `mkv_get_file_layout: segment size is unknown` — a Matroska file
   written to a non-seekable sink has an unknown Segment size, which §2.1 of
   CONTEXT.md documents as rejected.

   1b. **The MKV → fMP4 path has a real duration bug**, visible only when you
   measure. In the last fragment, the final sample carries a duration of
   **89100 ticks (0.99 s)** instead of ~3000 (33 ms) — the
   `mkv_estimate_next_frame_timecode` guess from CONTEXT.md §2.1. Effects: the
   last fragment's span is 4.96 s instead of 4.00 s, the playlist still
   advertises 4 segments while only 3 exist (so **segment 4 is 404**), and the
   A/V end check fails by ~0.93 s. The identical code path fed an `.mp4` is
   clean, because MP4 reads `stts` and never estimates. Normal MKV frame
   durations are 2970/3060 ticks — correct, since MKV timecodes are
   milliseconds.
   It affects **every** protocol fed from Matroska: fMP4/DASH fail on the
   fragment span, and HLS/TS fails the "advertised segment is not served" check.
   **Port implication: do not copy that estimate**, and keep these checks —
   they are exactly what caught it (checks 6 and 7 above were wired up as a
   direct result of this finding; before that, a missing last segment was only
   printed, never asserted).

2. **Codec support is per request mask** (`ngx_http_vod_hls.c:19-37`,
   `ngx_http_vod_dash.c:18-20`):
   HLS/fMP4 accepts AVC, HEVC, AV1, AAC, AC-3, E-AC-3, MP3, DTS, FLAC;
   HLS/MPEG-TS the same minus AV1 and FLAC; DASH/MP4 AVC, HEVC, AAC, AC-3,
   E-AC-3; DASH/WebM VP8, VP9, AV1, Vorbis, Opus. So a VP9-in-MP4 source
   returns **400 "no matching streams were found"** for HLS — that is the
   reference working as designed, and the runner skips it explicitly.

3. **fMP4 fragments contain several `trun` boxes per `traf`.** The reference
   splits each track's samples into interleaved runs (14 truns per track for a
   4s segment), and consecutive fragments tile exactly in decode time (the
   apparent overlap is a negative first-sample composition offset, not duplicated
   frames). A verifier that reads only the first trun is wrong; one that asserts
   exact DTS equality is right for this muxer and must still allow slack.

4. **nginx-vod re-bases composition offsets per fragment**
   (`PARSE_FLAG_INITIAL_PTS_DELAY`), so PTS values are *not* comparable across
   its fragments — only DTS is absolute. Verified directly: segment 1 is
   DTS 0..357000/PTS 0..360000, segment 2 is DTS 357000..714000/PTS
   354000..717000 (same DTS twice, different PTS). Cross-fragment PTS
   continuity is therefore checked only for absolute-PTS muxers.

5. **Segmentation settings interact badly in the reference.**
   Measured on the same corpus:
   * default (alignment off) + estimated durations → **clean for every file and
     protocol**; this is what the committed reference config uses;
   * alignment on + accurate durations → clean for AVC, but the reference drops
     one HEVC frame at every segment boundary;
   * alignment on + estimated durations → the playlist advertises 4×4.0s while
     the real fragments are 8.3s plus two empty (120-byte) segments.
   The module's own test matrix treats alignment and duration mode as separate
   axes, which is why this only shows up when you actually measure it.

6. **Edit lists matter for HEVC.** ffmpeg writes an edit list with non-zero
   `media_time` on files with B-frames; honouring it shifts the timeline. The
   module's own test config sets `vod_ignore_edit_list on`
   (`test/segmenter_test.py:132`) and our reference config does the same.

## F1 — the MKV reference's WebM DASH has a phantom tail (2026-10-20)

The MKV-enabled reference advertises `fragment-4-{v1,a1}-x3.webm` for
`vp9_opus.mkv` (a 4000x3 + 8 ms timeline) and answers **404** for both. Measured
video spans are 4.266/4.266/3.467 s against a declared 4.0 s grid: all 360 video
and 600 audio samples are present, but the grid is estimated and the segments do
not tile it. Same family as D8 (estimated manifest grid vs actual tiling), now on
the WebM path; ffmpeg on the same source is self-consistent, so the reference
models the container wrongly. Our port does not reproduce this: it has no WebM
output yet (W7), and `dash vp9_opus.*` fails visibly with a 501 instead.

**Separately, and more important for the fidelity contract:** the reference's own
WebM *video* output does not decode. Concatenating its advertised
`init-v1-x3.webm` + `fragment-1-v1-x3.webm` and handing it to ffmpeg gives
`Cannot determine format of input 0:1 after EOF` (rc=183). Its WebM timing tables
are internally consistent — which is why the timing verifier passes it — so
**byte-equality with the reference cannot be the goal for WebM**. W7 must target
spec-correct, ffmpeg-decodable output (H5's player validation is the gate), and
the reference's bytes are explicitly not the specification there.

**Root cause, measured 2026-10-20** (and the actionable rule for W7): the init
segment's `Segment` element carries a **concrete size** (168 bytes in
`init-a1-x3.webm`, verified by walking the EBML). Appending a bare-Cluster
fragment therefore places its clusters *outside* the declared Segment, and ffmpeg
treats the trailing bytes as a second, empty stream ("ghost stream") or fails
outright. The DASH-WebM construction that works is an **unknown-size Segment**
(0x01FFFFFFFFFFFFFF) in the init, so appended clusters stay inside it. The same
defect explains the audio case: its init declares exactly one track and every
fragment's blocks use track 1, yet ffprobe reports two streams (`#0` with 601
frames, `#1` with no frame count) purely because of the stray trailing data.

## Real-world fixture (opt-in, `make check-real`)

The synthetic corpus is deliberately small and clean; it did not trigger the
problems a real 1080p file does. `tests/corpus/real/real_world_1min.mkv` is a
60 s stream copy of a 7.7 GB H.264 + 2x FLAC Matroska file (1920x1080, 23.976 fps,
jpn audio tracks), cut with `tests/corpus/make_real_fixture.sh`, which pins the
source hash and the output hash. The media is **not committed**: it is a
third-party excerpt and `tests/corpus/real/` is gitignored.

Why it is not in the reference sweeps: both reference images `COPY
tests/corpus/files` at build time, and a Matroska file's ground truth is the
ffmpeg oracle (the shipped reference cannot read Matroska at all). Running the
fixture through `make check-real` keeps `make ci` meaningful instead of 404ing
on a file the images do not contain.

What it found on its first run - all three fixed the same day, with the
evidence in docs/backlog.md:

| Finding | Status |
|---|---|
| MKV frame durations went negative on a real B-frame file (a reversed GOP sort, a whole-struct swap that zeroed every `pts_delay`, and open-GOP double counting); the video track summed to 77,309,474 s for 60.184 s of media | **A5 - closed**; deviation **D13** |
| That bogus duration forced the 64-bit `tkhd` path, whose declared size was 4 bytes short, so the DASH init was malformed | **A6 - closed** |
| FLAC in HLS fMP4 returned 500 for the init | **A4 - closed**; `dfLa` is byte-identical to ffmpeg's |

The check no longer tolerates any known defect: it asserts the fixed behaviour
(60.184 s timeline, decodable fMP4 init with both tracks, decodable DASH
fragments, the real PMT stream types) and currently reports **10 passed, 0
known, 0 failed**.

## Known gaps (deliberately visible, never silently green)

* **WebM output is not verified.** The verifier has no EBML/WebM timing parser,
  so both `vp9_opus.mp4` DASH representations are reported as SKIPPED. This is
  the next verifier task, since the WebM path is a supported output.
* **Subtitle timing is not verified.** The `.vtt` side file exists in the corpus
  and the reference serves `seg-N-v1-a1.vtt`, but only the master playlist's
  `#EXT-X-MEDIA:TYPE=SUBTITLES` line is inspected.
* **Structural checks on `fmp4`/`ts` invariants** (PAT/PMT continuity counters
  across segments, 16-alignment, empty sample tables in the init segment,
  `data_offset == moof_size + 8`) are implemented in the parsers but not yet
  wired into a `verify_structure.py` CLI.
* **No differential byte-compare yet.** `stream_compare.py` equivalent
  (`URL1` = reference, `URL2` = vod) is the next tier; the plumbing
  (same corpus, same config) is already in place.

## Harness addendum (verified 2026-10-16)

New tools, all verified against the live oracles:

| Tool | What it proves | Verified result |
|---|---|---|
| `tests/verifier/verify_grammar.py` | the exact URL filename grammar, instead of following whatever a manifest claims | `PASS 4/4` HLS, `5/5` HLS-fMP4, `11/11` DASH on the reference; and FAILS (rc=1) on a renamed segment token and on `EXT-X-VERSION:3` with an `EXT-X-MAP` |
| `tests/verifier/verify_goldens.py` + `tests/capture_goldens.sh` | offline golden comparison of manifests and init segments (37 goldens) | `matched 28, failed 0` (reference), `matched 9, failed 0` (ffmpeg) |
| `tests/selftest/run.sh` | that each check actually fires: 11 byte-surgical fault injections + controls | **19/19 pass**, both controls clean, a 1-frame overlap correctly NOT flagged |
| `tests/tools/check_freshness.py` | that the reference is not serving **stale metadata** | detects staleness (rc=2) when a corpus file is newer than the container |

### The metadata cache will lie to you (measured)

`nginx-vod-module` caches parsed metadata keyed on `file_key = md5(host + path)`
with **no mtime/etag validation**. Replacing a source file under a running server
(`docker cp` after a re-encode) leaves it serving metadata for the *previous*
bytes. We hit this for real: two containers served byte-different init segments
for a byte-identical `hevc_aac.mp4`, differing in exactly one byte inside `hvcC`.
Restarting the container made them identical again — and 3 goldens had already
been captured from the stale state (only the `stsd_sha256` field differed; every
timing was identical, which is why the duration self-check did not catch it).

Therefore: **after any corpus change, restart the reference container** and run
`tests/tools/check_freshness.py` before capturing. The reference's own harness
warns about the same hazard (`test/verify_test_entries.py:8`).

### Still unproven by injection

`no PMT in TS segment` has no injection, and `in-stream PTS gap`,
`A/V segment start misalignment` and `A/V total duration mismatch` have only been
observed as cascades of other faults, never isolated. `tests/selftest/README.md`
gives a concrete injection for each.

### Fixed while verifying

* `verify_timing.py --json` always crashed (`vars()` on a `__slots__` class) and,
  worse, truncated the target file to 0 bytes first — destroying a previous
  report. Now serialised explicitly (`FragmentTiming.as_dict`) and written
  atomically via a temp file + rename.
* `run_reference.sh` printed `KNOWN: unbound variable` under `set -u` on an empty
  array — a macOS bash 3.2 quirk; the `${#arr[@]:-0}` form is portable.
