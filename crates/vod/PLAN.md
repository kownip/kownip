# Port plan: nginx-vod-module → Go

Status: **plan, not started.** Baseline commit: `1baed12`.
Reference under port: `reference/nginx-vod-module` @ `26f0687` (1.33-13, 2024-03-18) —
pinned in `reference/PINNED-COMMIT.txt`.

---

## 0. How to read this

Three documents together define the work:

| Document | Role | Authority |
|---|---|---|
| `CONTEXT.md` | porting map of the C implementation, with every claim measured or corrected | **descriptive** — what the reference does |
| `tests/` | the acceptance gate: verifier, corpus, oracles, goldens, mutations, self-test | **normative** — what "correct" means |
| `docs/port-map.md` | file/function inventory, dependency DAG, per-package function list, fidelity contract | **work breakdown** — what to port, in what order |

If this plan and `docs/port-map.md` disagree, the code and the tests win; fix the plan.

---

## 1. Objective and definition of done

**Objective.** A Go VOD server that remuxes `.mp4`/`.mkv` sources into HLS (fMP4, and
optionally MPEG-TS) and DASH, with zero re-encoding, matching the reference's output
where the fidelity contract requires it and matching *correctness* (not bugs) everywhere
else.

**Definition of done is per milestone and is defined by tests, not by features:**

| Milestone | Exit criterion (all must hold, evidence = command output) |
|---|---|
| **M1** | `run_checks.sh` against the Go server: 0 failed, 0 skipped, for `avc_aac.mp4` and `avc_aac.mkv` × {hls-fMP4, index m3u8}; `verify_grammar.py` green; `verify_goldens.py` MATCH for those fixtures |
| **M2** | M1 + multi-track muxed fMP4 (audio+video in one moof), Cues-based seeking (segment N must not parse from 0), MP4-demuxer golden frame tables green, mutation table green |
| **M3** | M2 + DASH MPD (SegmentTimeline/Template/List), WebM output for VP9/AV1/Opus (requires the WebM verifier gap to be closed first, §7), HLS subtitles `.vtt` (requires the subtitle verifier) |
| **M4** | M3 + MPEG-TS output, AES-128 HLS encryption, thumbnails, ABR ladder — each independently optional |

**Non-goals (v1).** `mss`, `hds`, DRM/CENC/cbcs, `media_set_parser` (JSON mappings),
filters (rate/gain/mix), dynamic clips, live/EVENT playlists, discontinuity and
multi-sequence handling, remote/mapped modes. See `CONTEXT.md` §8 for the reasoning.
Each non-goal gets a `SKIP` entry in `docs/port-map.md`; none may be half-implemented.

---

## 2. The acceptance gate (the holy grail)

Everything below is enforced by `tests/`. Nothing in the port merges without it.

### 2.1 Three oracles, current baselines

```
ffmpeg oracle       42 passed / 0 failed / 0 skipped            (14 inputs × 3 protocols)
faithful reference  28 passed / 0 failed / 6 skipped / 0 known defects
MKV reference       29 passed / 0 failed / 5 skipped / 6 known reference defects
Go server           35 passed / 0 failed / 5 skipped / 0 known defects
                    (M4 landed: the nine `hls` rows now serve real MPEG-TS and the
                     manifest goldens are 28/0 - every container the reference can
                     produce is byte-identical; the 5 skips are the codec-mask and
                     no-Cues limitations)
player validation   8/8 manifests decoded by ffmpeg (oracle, reference, Go server),
                    plus the VP9/Opus DASH fixtures decode on OUR server while the
                    reference's own WebM does not (D9/D10)
subtitles           56/58 checks, 2 skipped (reference side-file assets)
goldens             28 matched / 0 failed;  HTTP 22/22;  selftest 26/26
differential        19/30 pass + 11 allowed (registered deviations D7/D9/D10 and the
                    documented multi-track interleave split), 0 unexplained differences
parity              128/128 request shapes (fixtures x protocols x artifacts) match the
                    reference; the iframe playlist closed the last 12 on 2026-10-20

T10 hardening: limits are enforced by the readers (end-to-end tests prove
over-limit rejected / exact-limit accepted for track count, frame size, duration,
frame count, read size and GOP size in both demuxers); FuzzMP4/FuzzMKV/FuzzEBML
exist and run clean; a -race concurrency test and a pinned memory ceiling exist.
Its two findings are fixed: MAX_TRACK_COUNT was off by one and returned 404 where
the C returns 400 (65 admitted, 66th refused), and a 16-byte malformed input
panicked the mp4 reader through an overflowing 64-bit atom size - a remote-DoS
class bug, now guarded by atomWithin() with the crasher kept as a fuzz seed.

NOTE (measured 2026-10-20): every "MKV reference" baseline recorded before this
entry was WRONG. REFERENCE_MKV=1 only un-skipped the .mkv fixtures; it never
pointed the sweep at the MKV-enabled container on :8002, so those runs measured
the FAITHFUL image 404ing every .mkv, and a blanket "any *.mkv failure is a known
reference defect" rule relabelled those 404s as defects. The runner now derives
BASE from REFERENCE_MKV (8002 vs 8001), and the exemption requires the failure to
carry the last-GOP signature.
```

The **Go server** is the fourth target: same corpus, same checks, same thresholds.

**Deferred work lives in `docs/backlog.md`** — parity gaps, reference features not
ported, and the performance/operational items we decided not to touch yet. Every
entry is numbered, carries its measured evidence, and names the gate that would
close it. Register D11 (C6 there) before starting any of the performance items.
A green run must mean the same thing for it as for the reference.

### 2.2 The seven rules

1. **The harness decides.** A workstream is done when the relevant sweep is green, not
   when the code "looks right". Evidence is a pasted command output, never an assertion.
2. **Never tune a threshold to pass.** Every tolerance must be derived from something
   measurable (frame duration from ADTS/AC-3/Opus/trun, timestamp granularity from the
   GCD of decode deltas, reorder depth, container quantisation). If a check and the port
   disagree, first establish which models the container wrongly — and change the *model*
   with the evidence recorded in `tests/README.md`.
3. **The harness is under test.** Before blaming the port, re-run a reference sweep. If
   the reference is not green, you are debugging the harness. (This session produced two
   false "everything failed" results from harness bugs — a `}` terminating a bash default,
   and a silent no-op patch. Both looked exactly like server bugs.)
4. **A skip is a promise.** If the port ships WebM or subtitles, the corresponding
   `SKIPPED` line must become a real check in the same change. A skip may not be used to
   claim a feature works.
5. **Deviations are registered, not smuggled.** Any intentional difference from the
   reference needs an entry in §9 with evidence and a test that pins the deviation.
6. **Provenance in code.** Every ported function carries
   `// port of mkv_get_file_layout (vod/mkv/mkv_format.c:1042)`. This makes drift
   detectable: re-read the C and diff the behaviour.
7. **No refactoring during a port.** Ported code keeps the C's structure and field order
   first; Go idiom is layered afterwards, only where the fidelity contract allows it.

### 2.3 The verification ladder

```
L0  timeline + transport + manifest consistency (have it, 3 oracles)
L1  URL grammar assertions + malformed-input table            (subagent A/B, in flight)
L2  golden comparison, offline, no docker                     (subagent A, in flight)
L3  byte-differential vs the reference (MP4 inputs)
L4  decoder validation of the output (ffprobe on init+segments)
L5  WebM + subtitle verification, limits, load, fuzz
```

Known harness gaps, which the port inherits as **work, not as excuses**:
WebM/EBML timing parser; subtitle timing; HTTP-semantics checks (status, content-type,
`HEAD`, `Range`, conditional, caching); byte-differential tooling. Each is an explicit
workstream item (§7, §8), because a feature that cannot be verified cannot be claimed.

---

## 3. Architecture and frozen interfaces

Go module `vodserver` (path changeable), layout mirroring `CONTEXT.md` §9:

```
cmd/vod/                     main, config load, route table
internal/
  ebml/     VInt, spec-driven parser            (port of vod/mkv/ebml.c)
  mkv/      layout, tracks, cues, clusters      (vod/mkv/mkv_format.c)
  mp4/      box tree, moov, sample tables, fMP4 writer
  codec/    avcC/hvcC/esds/dOps parse, RFC-6381 names
  segment/  count policies, alignment, ranges, segment_durations
  media/    MediaSet/Clip/Sequence/Track/Frame/MediaInfo model
  dash/     MPD writer, fragment header, init segment
  hls/      m3u8 writer, container selection, TS muxer (M4)
  subtitles/ WebVTT reader + builders
  httpx/    router, request descriptor grammar, range/HEAD, caching
  cache/    LRU keyed on md5(host+mapped_uri)
tests/      (python harness - unchanged, extended only via its own workstreams)
```

**Freeze these interfaces in W0 before any parser is written** (full signatures in
`docs/port-map.md` §3): the data model (`Frame`, `MediaInfo`, `Track`, `Clip`,
`Sequence`, `MediaSet`), the demuxer interface (a 1:1 mirror of `media_format_t`:
`InitMetadataReader / ReadMetadata / ParseMetadata / ReadFrames`, with the `VOD_AGAIN`
continue-contract made explicit as a Go error sentinel), the frame-reader abstraction
(`frames_source_t` equivalent), the segment-writer chain (`segment_writer_t`),
`RequestDesc`, and the `VOD_*` status-code → HTTP mapping.

Rationale: with these frozen, the demuxers, segmenter and writers can be ported in
parallel by different workstreams without touching each other's files.

---

## 4. Workstreams

Each workstream is written to be handed to a subagent as-is: **scope, owned files,
interface, gate, evidence**. Ownership is exclusive while a workstream is active.

| # | Workstream | Owns | Depends on | Gate |
|---|---|---|---|---|
| **W0** | Foundation: module, data model, demo interfaces, status/error model, router skeleton, config | `go.mod`, `internal/media`, `internal/httpx` (skeleton) | — | model unit tests; router grammar table from `verify_grammar.py` |
| **W1** | MP4 demuxer | `internal/mp4` (reader) | W0 | MP4 golden frame tables; MP4 mutation cases; fMP4/DASH from `.mp4` = reference |
| **W2** | MKV demuxer | `internal/ebml`, `internal/mkv` (reader) | W0 | MKV golden frame tables (source truth, not the buggy reference); `avc_aac.mkv` TS+fMP4 green; Cues-less file rejected with the documented error |
| **W3** | Segmenter | `internal/segment` | W0 | the reference's own config matrix (432 combinations) transcribed as table tests; coverage/continuity green end-to-end |
| **W4** | fMP4 writer (init + fragments) | `internal/mp4` (writer), `internal/dash` (fragment part) | W1/W3 | byte-differential vs reference on MP4 inputs; goldens MATCH |
| **W5** | HLS (m3u8 + container selection + URL scheme) | `internal/hls` (m3u8) | W0, W4 | grammar green; goldens MATCH; A/V coverage across segments |
| **W6** | DASH (MPD, 3 manifest formats, grouping, dedup) | `internal/dash` (MPD) | W4 | goldens MATCH; differential |
| **W7** | WebM writer + WebM DASH path | `internal/mkv` (writer) | W2 | **requires a new WebM/EBML timing verifier** (harness work, §7) — no gate until that exists |
| **W8** | HTTP layer: `Range`, `HEAD`, conditional, caching, content types | `internal/httpx` | W5/W6 | new HTTP-semantics test suite (§8) |
| **W9** | Subtitles: WebVTT reader, HLS `.vtt`, DASH vtt/smpte-tt | `internal/subtitles` | W5/W6 | **requires a subtitle verifier** (§7) |
| **W10** | Hardening: limits, concurrency, fuzz, load | all (review only) | M2 | mutation table + fuzz corpus; `MAX_TRACK_COUNT`/`MAX_FRAME_SIZE`/`MAX_DURATION_SEC` enforced; race detector clean |
| **W11** | (M4) MPEG-TS muxer, AES-128, thumbnails, ABR | `internal/hls` (ts) | M3 | TS goldens; CC/PAT/PMT invariants (already asserted by the harness) |

**Parallelism at each stage:** after W0, {W1, W2, W3} run concurrently. Then {W4}, then
{W5, W6} concurrently, then {W7, W9} (each blocked on a harness addition), with W8 in
parallel. W10 is a hardening pass after M2. Cap concurrent writers at 3–4 workstreams to
keep review honest.

### 4.1 Subagent protocol (every workstream)

Every subagent brief must contain, and its result must satisfy:

- **Scope + owned files** (exclusive). It may not edit `CONTEXT.md`, `tests/verifier/**`,
  `tests/run_*.sh`, `tests/Makefile`, `tests/reference/**`, or another workstream's files.
- **Interfaces it consumes/produces**, quoted from the frozen definitions.
- **The gate, as a command**, e.g.
  `bash tests/run_checks.sh http://localhost:8080` must print `failed 0`.
- **Evidence requirement**: pasted commands + observed output; the before/after numbers of
  a reference sweep to prove it did not break the harness.
- **Prohibitions**: no threshold tuning, no test weakening, no git commands, no invented
  expectations (cite `file:line`).
- **Uncertainty reporting**: anything it could not verify must be listed explicitly.

---

## 5. Porting method (mechanical discipline)

1. **Order.** Port in dependency order from the DAG in `docs/port-map.md`: `media` model →
   parsers → segmenter → writers → protocols → HTTP. Never start a consumer before its
   producer has a green gate.
2. **1:1 first.** Port function-by-function, keeping names, argument order and control flow.
   Add `// port of <fn> (<file>:<line>)`. Only after the equivalence gate passes may Go
   idiom replace a construct.
3. **Data structures mirror the C.** Keep field order and integer widths (`uint32` where
   the C is `uint32_t`) so the layout arithmetic ports literally. Where a C field is reused
   as scratch (e.g. `key_frame` holding a chunk index), rename it in Go and note the C fact
   in a comment — this was a real source of porting bugs.
4. **Binary output is computed, not guessed.** All sizes are analytic (as the reference
   does) so `Content-Length` and `HEAD` work and so the writers stay allocation-free.
5. **Two-phase metadata.** Implement the `read_metadata`/`parse_metadata` split and the
   request-descriptor model (`RequestDesc`) from Stage 0, not a direct "open file and parse"
   path: it is what makes manifest requests cheap and segment requests range-bounded.
6. **Partial reads are the normal case.** Everything that can `VOD_AGAIN` must be modelled
   explicitly; the reference's whole performance story depends on it.
7. **Trace with the reference's own vocabulary** in logs (`vod_*` names) so a Go trace can
   be compared line-by-line with an nginx debug log for the same request.

---

## 6. Testing strategy while porting

Each layer has an owner-visible test, ordered by how early it can run:

| Layer | Test | Runs when | Artifact |
|---|---|---|---|
| Data model | Go unit tests (invariants, mask helpers, timescale rescale incl. negatives) | W0 | `internal/media/*_test.go` |
| Router | table test: URI → `RequestDesc`; bad indices/stream types → the reference's status codes | W0 | `internal/httpx/router_test.go` |
| Demuxers | **golden frame tables**: per fixture, expected `[]Frame{offset,size,key,duration,pts_delay}` + track metadata, captured from the reference *or* from source truth where the reference is broken | W1/W2 | `tests/goldens/frames/*.json` |
| Demuxers (negative) | the mutation table (`tests/mutations/cases.json`): expected status/error class per corrupted input | W1/W2 | Go table test + `make_mutations.py` |
| Segmenter | the reference's config matrix (6×2×3×2×3×2 = 432 combinations) as expected segment counts/durations | W3 | `internal/segment/matrix_test.go` |
| Muxers | **byte-differential** vs the reference for MP4 inputs (`L3`), plus goldens | W4 | `tests/differential/` |
| Manifests | `verify_grammar.py` (exact URL grammar) + goldens | W5/W6 | harness (subagent A) |
| End-to-end | `verify_timing.py` sweeps: timeline, A/V, coverage, transport | W4+ | harness |
| Playability | `ffprobe` on init+segments must report the expected streams; a decode pass over the first segment (`L4`) | W4+ | `tests/player/` |
| HTTP | status/content-type/`Range`/`HEAD`/conditional/cache behaviour | W8 | `tests/http_semantics/` |
| Robustness | fuzz the demuxers (mutation corpus + randomised truncation/patching), `-race`, load | W10 | `tests/fuzz/`, CI |

**Golden discipline.** A golden is a claim about correctness, so it is captured *and
self-validated* (segments exist; Σ durations ≈ media duration). Goldens taken from the
reference must be marked `"source": "reference"`, and **never** taken from a path the
reference gets wrong (currently: Matroska input, where its last-GOP estimate yields a
0.99 s final frame). Where the reference is wrong, goldens come from source truth
(`ffprobe`/ffmpeg) and the deviation is registered in §9.

---

## 7. Harness work that the port requires (blocking)

These are not optional; a feature whose verifier does not exist cannot be gated.

| Harness gap | Blocks | Deliverable |
|---|---|---|
| WebM/EBML timing parser | W7 (WebM output) | `tests/verifier/webmparse.py` + timing extraction + coverage in `verify_timing.py`; then the `vp9_opus` DASH skip becomes a check |
| Subtitle verification | W9 | parse `.vtt` segments (cue times, `X-TIMESTAMP-MAP`), assert coverage against the media timeline; `#EXT-X-MEDIA` group consistency |
| HTTP semantics suite | W8 | `tests/http_semantics/` |
| Byte-differential runner | W4 | `tests/differential/compare_bytes.py` (reference vs Go, ignoring the documented ignore-list) |
| Player validation | W4+ | ffprobe-based check (`tests/player/`) |
| Progress scoreboard | reporting | `tests/progress.py` → `progress.json`: fixture × protocol × gate status |

Already in flight (subagents, this session): URL grammar + goldens (A), mutation corpus
(B), port inventory (C), verifier fault-injection self-test (D).

---

## 8. CI

`make -C tests ci` (to be added) runs, in order, with a fail-fast:

1. `make corpus && make oracle` — regenerate media and ffmpeg oracles; then verify
   `tests/corpus/files.sha256` matches (media drift is a real hazard: a different ffmpeg
   build produces different bytes and invalidates goldens).
2. `make check-oracle` — proves the verifier is sound before it is pointed at our code.
3. `make reference && make check-reference` — the faithful reference sweep at its baseline.
4. `make reference-mkv && make check-reference-mkv` — the MKV oracle, with its 5 known
   reference defects asserted (a change in that count is a finding, not noise).
5. `go test ./... -race` — unit/table tests.
6. `go run ./cmd/vod &` + `run_checks.sh` + `verify_grammar.py` + `verify_goldens.py` —
   the port's own gate (0 failed, 0 skipped).
7. `tests/selftest/run.sh` — proves the gate still detects injected faults.

Docker is needed for steps 3–4; steps 1–2, 5–7 must run without it (goldens exist exactly
so the port's daily loop needs no containers).

---

## 9. Deviations register

Places where we deliberately do **not** reproduce the reference. Each entry needs evidence
and a test that pins the deviation.

| # | Deviation | Evidence | Pinned by |
|---|---|---|---|
| D1 | MKV last-frame duration: derive from the next cluster's timecode / frame default duration, **not** `mkv_estimate_next_frame_timecode` | reference emits an 89100-tick (0.99 s) final frame, making the last fragment ~1 s long and the last segment 404 (`tests/README.md` 1b) | golden frame table for `avc_aac.mkv`; the harness checks that fired |
| D2 | Accept Matroska input at all (the reference does not) | `media_formats[]:253` comments out `&mkv_format` | W2 gate; MKV goldens |
| D3 | *(open)* any behaviour where the reference and ffmpeg disagree and the spec is ambiguous | to be filled per case | per-case test |
| D4 | `elst`: fail **closed** on >2 entries / bad 2-entry list / negative time; the reference logs "unsupported edit" and continues with a wrong timeline (`mp4_parser.c:363-471`) | docs/port-map.md §5 | a mutation case per shape |
| D6 | MKV: **keep** the in-window frames of non-first tracks; the reference discards them. `mkv_format.c:1744-1749` returns early for *any* frame while `FRS_WAIT_START_KEY_FRAME` is set unless the track is the first one (video), so audio frames that appear in the byte stream before video's first key frame are thrown away — measured as 563 vs ffprobe's 564 packets for `avc_aac.mkv` (one audio frame lost per file, and per segment when aligning) | verified by reading `mkv_format.c:1744`; harness sees the reference's audio start ~21ms late (fMP4 `audio dts 1890` vs `video dts 0`) while ffprobe has both at 0 | MP4/MKV frame-table goldens (from ffprobe, which keeps the frame) + the A/V alignment checks |
| D7 | MP4: an **absent `stss` means all-key** (ISO/ffprobe); the reference clears every key flag and returns early, so an all-intra file has *no* sync samples (`mp4_parser.c:1914-1922`). Measured live: all 120 video samples in the `allkey` fMP4 segment carry `sample_is_non_sync` | live segment trun flags `0x01010000`; ffprobe reports every sample as a key frame | `TestAbsentStssAllKey` + the ffprobe goldens |
| D8 | **DASH: a representation's segment accounting uses its own frame extent when that is shorter than the container-declared duration** (adopted). Matroska declares one duration for the whole file and the reader assigns it to every track, so a 12.000 s video track is declared 12.021 s; using the declared value made the MPD advertise a 21 ms fourth video segment that cannot be served (`fragment-4-v1-x3.m4s` → 404, measured on the MKV reference `:8002` exactly as on us). The declared value stays authoritative whenever the frames are not shorter, so no MP4 output moved | measured: avc_aac.mkv video declared 12021 / extent 12000, audio declared 12021 / extent 12031; avc_aac.mp4 video 12000/12000, audio 12021/12021, hevc_aac.mp4 and vp9_opus.mp4 agree on both tracks. After the fix the MKV video timeline is `<S d="4000" r="2"/>` (3 segments) and audio stays 4; the Go-server sweep returns to 35/0/5 and the golden set is unchanged at 19 matched / 9 failed (the `.ts` and WebM cases) | `internal/dash.TestManifestDurationPrefersFrameExtent` (proven to fire without the fix), the fixture sweep for `dash avc_aac.mkv`, and the golden set for every MP4 fixture |
| D5 | **Metadata cache invalidation: faithful by default, validation opt-in** (decided 2026-10-20, closing the open item T8 was told to defer). The cache is keyed on `md5(host+mapped_uri)` and validates nothing, because that staleness is observable reference behaviour that the byte-identical gates must keep measuring (measured live: a replacement of `hevc_aac.mp4` left two containers serving the old metadata; every timing matched, only `stcS` differed). Operators who replace media in place can pass `-cache-validate`, which compares size+mtime against the parsed bytes and reparses on a mismatch (`Engine.SetCacheValidation`, `assetMatchesFile`). | pinned by `internal/httpx.TestCacheValidationOptIn`, which asserts BOTH directions: with validation off the replacement is invisible (the cached pointer is returned), with it on the file is reparsed, including an mtime-only change at constant size | no baseline moves: the default is unchanged, so the reference and Go-server sweeps measure exactly what they measured before |
| D9 | **WebM video output: decodable, not byte-identical** (adopted 2026-10-20). The reference's own WebM VIDEO does not decode: concatenating its advertised `init-v1-x3.webm` + `fragment-1-v1-x3.webm` from `:8001` and handing it to ffmpeg gives `Cannot determine format of input 0:1 after EOF` (rc=183), while its WebM audio pair decodes cleanly. Its timing tables are internally consistent, which is why the timing verifier passes it - so byte-equality would encode the defect. W7 therefore targets spec-correct bytes that pass the H1 timing verifier and decode under H5's player validation; the differential runner reports WebM at sample level so the difference is visible rather than assumed | measured rc=183 (video) on the reference, and the root cause: its init's `Segment` carries a CONCRETE size (168 bytes, verified by walking the EBML), so appending a bare-Cluster fragment puts those clusters outside the Segment - ffmpeg then invents an empty second stream or fails. The working DASH-WebM form is an unknown-size Segment (0x01FFFFFFFFFFFFFF). The oracle's WebM decodes cleanly; H4 now parses WebM via webmparse and the 8001-vs-8002 positive control stays 30/30 | H1 + H5 on the `vp9_opus` fixtures, and `dash vp9_opus.*` moving off the 501 path |
| D10 | **WebM construction (adopted 2026-10-20, W7)**: (a) the init `Segment` uses an UNKNOWN size (`01 FF FF FF FF FF FF FF`) so appended fragment clusters stay inside it - the reference writes a concrete size (130 video / 168 audio, measured), which makes ffmpeg invent an empty second stream or fail rc=183; patching the reference's own bytes to unknown size makes the same bytes decode. (b) no video CodecPrivate (the reference writes none). (c) audio CodecPrivate is always a valid OpusHead: MP4 extra data passes through verbatim; the MKV-source 11-byte dOps that ffmpeg rejects is rebuilt from channels/rate/CodecDelay. (d) no DefaultDuration or SeekPreRoll - the C contains zero mentions of either (the T7 brief suggested them; the C is the authority). Everything else is byte-identical: for the .mp4 source the fragments are 7/7 raw-identical to the reference and the init differs in exactly the 7-byte Segment size field at offset 41 and nothing else | measured byte-diff of the init segments (7/178 and 7/216 bytes, range 41..47), the reference's own bytes patched to unknown size decoding cleanly, H5 player validation passing on both fixtures where the reference fails, and H1 timing passing both | H1 + H5 + `dash vp9_opus.*` in the fixture sweep, plus the reference-vs-ours differential at sample level |
| D11 | **(MP4 half resolved 2026-10-20 by C1 stage 1: metadata + per-segment span reads; MKV still whole-file until stage 2)** **Whole-file read + one full parse (v1 simplification).** `LoadAsset` reads the entire source with `os.ReadFile` and parses every frame once; the metadata cache is entry-keyed (64 assets) rather than the reference's byte budget (`vod_metadata_cache 256m` in tests/reference/nginx.conf) plus its range-based `read_cache` planner. Output bytes are unaffected - the same frame tables drive the same segments - but resident memory scales with the size of recently served files | engine.go and cache.go document the simplification at the call sites; the reference's byte-sized caches are visible in its config | docs/library.md §6; the fix (byte-budgeted cache + range reads) is backlog C6 and changes no output |
| D12 | **(fixed 2026-10-20, `internal/dash` `dashLang`; MP4 goldens unchanged)** **DASH `lang` for a track that declares no language:** we emit `lang=""`, the reference emits `lang="und"` (ISO 639-2 "undetermined"). Measured on `avc_aac.mkv`, where ffprobe reports no language tag on either track; MKV-only in practice because ffmpeg writes `und` into MP4's `mdhd`, which is why no MP4 golden moved | measured 2026-10-20: MPD diff `lang=""` vs `lang="und"`; the HLS master carries no LANGUAGE attribute on either side, so the difference is DASH-only | **open** - the intended fix is to default to `und` at the DASH emission point and prove the MP4 golden set stays byte-identical |

| D13 | **MKV presentation intervals are re-tiled globally** (fixes A5). After a track's block walk, `retimePresentations` sorts blocks by presentation timecode and differences them, instead of the C's GOP-local `duration = next - current` (`mkv_format.c:1305-1308`). The C's rule double-counts every open-GOP boundary: leading B-frames present before the keyframe that closed the previous GOP, so the GOP close stretches the previous frame and the next GOP counts the interval again. Measured: 77 boundaries, +3.214 s on the real fixture (63.398 s for 60.184 s of media) | ffprobe on `real_world_1min.mkv`: 1443 frames, last PTS 60.143 + 0.041 = 60.184 s; after the fix the parsed table is 60.185 s (the 1-tick gap is D1's last-frame quantization), min duration 41, no wrapped values. The C computes the same wrong totals, but Matroska input is disabled upstream (D2), so no reference output exists to match | `TestRetimeOpenGOPBoundary` (asserts the per-GOP rule overcounts 278 vs the true 252), `TestRetimeOrderedUnchanged` (ordered tracks are bit-identical), plus the unchanged synthetic corpus tables and `make check-real` 10/10 |

---

## 10. Risks and mitigations

| Risk | Impact | Mitigation |
|---|---|---|
| MKV reader is unvalidated dead code upstream | bugs inherited silently | goldens from source truth (not the reference); fault-injection self-test; the divergence test D1 |
| Corpus drift between ffmpeg versions | goldens invalidated silently | `files.sha256` check in CI; pin the ffmpeg version used to build the corpus |
| A verifier bug misread as a port bug (happened twice) | wasted days | rule 3 (harness-under-test); reference sweep before blame; fault-injection suite proves each check fires |
| Byte-equality not achievable for some artifact | "port" becomes "similar" | the fidelity contract is explicit per artifact; anything unproven is listed as unproven in `docs/port-map.md` §4 |
| Go map iteration order reaching output | silent nondeterminism in byte-comparable artifacts (HEVC extradata was concatenated from a `map[uint8][][]byte`, so the bytes changed per call) | never let map order drive output: keep an explicit order (`HVCNDecoderConfig.Order`) and pin it with a determinism regression test; grep for `range` over maps on any output path |
| A derived field can be wrong while every frame is right | happened: the reader read the ctts entry's COUNT instead of its composition OFFSET, so `initial_pts_delay` was 1 instead of 1024 and every fMP4 fragment's composition offsets were out by a frame - the frame-list goldens could not see it | closed: `initial_pts_delay` is now derived independently from the ctts bytes by the capture script and compared by `testutil.CompareVideoInitialPTSDelay`; the gate was proven to fire by re-introducing the bug |
| Corpus fixture did not test what its name claims | `avc_aac_negcts.mp4` was built with `-movflags +negative_cts_offsets` but libx264's `ultrafast` disables B-frames, so the file had **no `ctts` at all**; `avc_aac.mp4`'s "B-frames" description was wrong for the same reason. Negative composition offsets were covered only incidentally by `hevc_aac.mp4` (x265 uses B-frames at ultrafast) | **fixed 2026-10-20**: rebuilt with `-bf 3 -preset veryfast`; measured ctts v1, 332 entries, 156 negative offsets, min -1024, dts_shift 1024, initial_pts_delay 1024. Frame goldens, oracle, container copies and manifest goldens regenerated; the reader matches the new golden including the domain-derived initial_pts_delay | `internal/mp4` golden for the fixture, the reference sweep (28/0/6/0) and the Go-server sweep (35/0/5) |
| Golden corpus silently untracked | `.gitignore` had `tests/goldens/**/*.mp4` (meant for media dumps); gitignore matches directories, and every fixture's golden dir is `<file>.mp4/`, so all 28 reference goldens were ignored and a fresh clone would have had none | **fixed 2026-10-20**: rule removed with a comment explaining why extension-based ignores are unsafe here; 28 goldens added (188 KB). Found only because a corpus regeneration changed a golden and `git status` stayed clean | `git ls-files tests/goldens` (37 files), and the goldens baseline 28/0 |
| Frame table cannot express "no stss" vs "all key" | the HLS I-frame-variant decision needs to know whether `stss` was present (the reference computes `key_frame_bitrate = 0` for absent `stss`, so it emits no I-frame playlist — while D7 treats absent as all-key) | expose `stss`-presence (or `KeyFramesFromStss`) on the track from the MP4 reader and thread it into the HLS/`key_frame_bitrate` path; until then T5 pins the decision with a documented test override |
| The reference's metadata cache hides media changes | **happened**: stale hvcC contaminated 3 goldens; every timing matched, only `stsd_sha256` differed | `tests/tools/check_freshness.py` (rc=2 when a corpus file is newer than the container), wired into `make capture-goldens`/`check-goldens`; restart the reference after any corpus change |
| Harness tolerances encode ffmpeg-isms | false failures on valid Go output | thresholds derived per rule 2; validated against both oracles; the first integration is expected to surface 1–2 modelling gaps — treat them as model fixes, documented |
| Scope creep into M4 features (TS, DRM, ABR) | M1 never ships | milestones are gated by tests, non-goals are explicit (§1) |
| Concurrency bugs in a shared-`ReaderAt` design | corruption under load | `-race` in CI; W10 load pass |
| Docker dependency slows the loop | dev friction | offline goldens + `go test` path require no containers |

---

## 11. Immediate next steps

1. Land the four in-flight subagent deliverables (grammar/goldens, mutations, port map,
   self-test) — each gets reviewed against the source before it is trusted, then committed.
2. Freeze the W0 interfaces (this is the only truly serial step) from `docs/port-map.md` §3.
3. Add the CI target (`make -C tests ci`) and the `progress.py` scoreboard.
4. Spawn W1, W2, W3 in parallel — the three independent ports with the clearest gates.
5. Treat `tests/` as append-only during the port: extend it (new checks, new goldens) but
   never weaken it, and re-run a reference sweep after every harness change.

---

# 12. Task briefs

One brief per workstream. Each is written to be handed to a subagent **verbatim**
(the brief *is* the prompt). Ownership is exclusive while a brief is active.

Every brief inherits these standing rules, not repeated below:
`R1` the harness decides; `R2` never tune a threshold; `R3` re-run a reference sweep
before blaming the port; `R4` a skip is a promise; `R5` register deviations;
`R6` provenance comments on ported functions; `R7` no refactoring during a port.
Every brief must end with: files created, exact commands run, observed output lines,
what it could not verify, and before/after reference-sweep numbers.

## 12.0 Frozen interfaces (delivered by W0, consumed by everything)

These are the contracts the rest of the port compiles against. They live in
`internal/media` and `internal/httpx` and are frozen once W0 lands; changes require a
plan amendment and a note in §9.

```go
// internal/media — data model, mirroring CONTEXT.md §2. Field order and integer
// widths mirror the C so layout arithmetic ports literally.
type MediaType uint32
const (MediaTypeVideo MediaType = iota; MediaTypeAudio; MediaTypeSubtitle; MediaTypeCount; MediaTypeNone)

type CodecID uint32              // order == vod/media_format.h VOD_CODEC_ID_*
const (CodecInvalid CodecID = iota; CodecAVC; CodecHEVC; CodecVP8; CodecVP9; CodecAV1
       CodecAAC; CodecAC3; CodecEAC3; CodecMP3; CodecDTS; CodecVorbis; CodecOpus
       CodecVolumeMap; CodecFLAC; CodecWebVTT)
func CodecFlag(c CodecID) uint64 { return 1 << (uint64(c) - 1) }

type Frame struct {              // port of input_frame_t (media_format.h:266)
    Offset   uint64              // byte offset, or pointer-in-buffer for MKV
    Size     uint32
    KeyFrame uint32
    Duration uint32              // media timescale
    PTSDelay uint32              // pts - dts, non-negative after normalisation
}

type VideoInfo struct { Width, Height uint16; NALPacketSizeLength uint32
    InitialPTSDelay, KeyFrameBitrate uint32; TransferCharacteristics uint8; DoviProfile, DoviLevel uint8 }
type AudioInfo struct { ObjectTypeID uint8; Channels uint16; ChannelLayout uint64
    BitsPerSample, PacketSize uint16; SampleRate uint32 }
type Tags struct { Language LanguageID; LangStr, Label string; IsDefault bool }

type MediaInfo struct {
    MediaType MediaType; Format uint32 /*4CC*/; TrackID uint32
    Timescale, FramesTimescale uint32; FullDuration, Duration uint64
    DurationMillis uint32; Bitrate, AvgBitrate uint32; MinFrameDuration uint32
    CodecID CodecID; CodecName string; ExtraData []byte
    EmptyDuration, StartTime int64; CodecDelay uint64
    Tags Tags; Video *VideoInfo; Audio *AudioInfo
}

type Track struct {              // port of media_track_s (media_format.h:293)
    MediaInfo MediaInfo; URI string; Index uint32
    Frames []Frame               // replaces the C linked list of frame arrays
    FrameCount, KeyFrameCount uint32
    TotalFramesSize, TotalFramesDuration uint64
    FirstFrameIndex uint32; FirstFrameTimeOffset uint64
    ClipStartTime, OriginalClipTime int64; ClipFromFrameOffset int32
    RawStsd []byte               // mp4 only (RTA_STSD)
}

type Range struct { Start, End uint64; Timescale uint32; OriginalClipTime int64 }
type ParseParams struct {        // port of media_parse_params_t (media_format.h:181)
    RequiredTracksMask *[MediaTypeCount]uint64; LangsMask *uint64
    ClipFrom, ClipTo uint32; Range *Range
    MaxFrameCount uint32; MaxFramesSize uint64
    ParseType uint32; CodecsMask uint64
}
type ClipTiming struct { Durations []uint32; Times, OriginalTimes []uint64
    SegmentBaseTime, TotalDuration, FirstTime, OriginalFirstTime uint64 }

// internal/media — the demuxer contract: a 1:1 mirror of media_format_t.
type Demuxer interface {
    InitMetadataReader(buf []byte, maxMetadataSize uint64) (MetadataReader, error)
    ParseMetadata(p ParseParams, parts [][]byte) (BaseMetadata, error)
    ReadFrames(p ParseParams, base BaseMetadata, seg SegmenterConf,
               cache ReadCacheState, frameData []byte) (TrackArray, ReadRequest, error)
}
type MetadataReader interface {  // ReadMetadata returns ErrAgain + the next ReadRequest
    ReadMetadata(offset uint64, buf []byte) (parts [][]byte, req ReadRequest, err error)
}
var ErrAgain = errors.New("vod: need more data")   // the C VOD_AGAIN contract

// internal/media — frame IO. frame reads answer ErrAgain until the host has read.
type FrameReader interface {
    StartFrame(f *Frame, cacheHint int)
    Read() (buf []byte, frameDone bool, err error)
    DisableBufferReuse()
    SkipFrames(n uint32)
}
type SegmentWriter struct{ WriteHead, WriteTail func(p []byte) error; Context any }

// internal/httpx — request descriptor (CONTEXT.md §3 Stage 0), values from
// ngx_http_vod_submodule.h:24-27 and vod/media_format.h:77-83.
type RequestClass uint32
const (ClassManifest RequestClass = 0x01; ClassSegment = 0x02
       ClassThumb = 0x04; ClassOther = 0x08)

type RequestDesc struct {
    Flags      uint32; ParseType uint32; Class RequestClass
    CodecsMask uint64; Timescale uint32
    HandleMeta func(*Ctx) (body []byte, contentType string, err error)
    InitFrames func(*Ctx, *SegmentWriter) (FrameProcessor, error)
}
```

Constants that must be transcribed exactly (source cited so drift is detectable):
`ParseFlag*` (`vod/media_format.h:46-74`, including `ParseFlagRelativeTimestamps 0x00800000`),
`MAX_TRACK_COUNT 64`, `MAX_FRAME_SIZE 10<<20`, `MAX_DURATION_SEC 1_000_000`,
`MAX_MOOV_START_READS 4`, `VOD_BUFFER_PADDING_SIZE 32`,
`SegmentDuration [500, 600000]`, `DASH_TIMESCALE 90000`, `HLS_TIMESCALE 90000`.

---

## T0 — Foundation (W0) · owns `go.mod`, `internal/media`, `internal/httpx`

**Objective** freeze the interfaces above and make them compile and test.
**Steps** (1) `go.mod` (`module vodserver`, go 1.26). (2) `internal/media/model.go` with
the model, exact constants and `// port of` provenance. (3) `internal/media/demuxer.go`
with `Demuxer`, `MetadataReader`, `ErrAgain`, `ReadRequest`, `BaseMetadata`, `TrackArray`.
(4) `internal/media/framereader.go` with `FrameReader`, `SegmentWriter`,
`ReadCacheState`, `SegmenterConf` (interface only). (5) `internal/media/rescale.go` with
`RescaleTime`/`RescaleTimeNeg` transcribing the C macros' **rounding**
(`(t*new + cur/2)/cur`, negatives handled sign-first). (6) `internal/httpx/descriptor.go`
with `RequestClass`, `RequestDesc`, `Ctx`, `FrameProcessor`. (7) unit tests.
**Gate** `go build ./... && go test ./...` green; `RescaleTime` tests cover exact
division, rounding up/down, zero, and negative values; mask helpers match the C's
bit-order (`1<<(id-1)`).
**Gotchas** the codec-ID order is load-bearing (`CodecFlag` math); `Frame.KeyFrame` is
reused as scratch for a chunk index during MP4 `stsc` parsing — keep it a number, not a
bool; `Track.Frames` replaces the C's `frame_list_part_t` chain but the "partial range"
semantics (`clip_to`) must survive.
**Size** ~450 LOC + tests. **Serial** — everything waits on this.

## T1 — MP4 demuxer (W1) · owns `internal/mp4/*_reader*.go`

**Objective** port `vod/mp4/mp4_format.c` + `mp4_parser.c` + `mp4_parser_base.c` (3.5k LOC)
so `.mp4` sources produce a frame table.
**Steps** (1) box walker (8/16-byte sizes, size==0, validate vs best-effort modes,
`file:line` provenance). (2) moov discovery: ftyp capture, probe loop with
`MAX_MOOV_START_READS`, `cmov`/zlib. (3) `relevant_atoms` tree equivalent. (4) per-trak
metadata: `hdlr`, `stsd` 4CC table incl. `mp4a` object-type split, `tkhd`, `mdhd`,
`elst` (empty-edit only), `mp42` ftyp quirk. (5) frame walk in the reference's parser
order: `stts` (range-limited, key-frame aligned first track rewrites `clip_from` for
audio), `ctts` (+`dts_shift` fixup, `initial_pts_delay`), `stsc` (run-length, chunk index
in `KeyFrame` scratch), `stsz` (uniform fast path; 8/16/32-bit), `stco`/`co64`,
`stss` (binary search; absent ⇒ all key).
**Gate** golden frame tables for `avc_aac.mp4`, `avc_aac_negcts.mp4`, `avc_aac_vfr.mp4`,
`avc_aac_allkey.mp4`, `avc_aac_2audio.mp4`, `hevc_aac.mp4`, `avc_ac3.mp4`, `tiny_3s.mp4`
(per track: count, first/last dts/pts, Σduration, key count) — captured as JSON under
`tests/goldens/frames/mp4/`; `go test ./internal/mp4/...` green; MP4 mutation cases from
`tests/mutations/cases.json` return the expected status class.
**Gotchas** `tfhd.track_ID` is the FIRST field (§2.3); **no fragmented-MP4 input**
(no moof reader) — detect and reject with a clear error; `stz2` 4-bit unimplemented;
`MAX_FRAME_SIZE` 10MB per sample; `stss` absent ⇒ every frame is a key frame.
**Size** ~2.2k LOC.

## T2 — MKV demuxer (W2) · owns `internal/ebml`, `internal/mkv/*_reader*.go`

**Objective** port `vod/mkv/ebml.c` + `mkv_format.c` (2.6k LOC) — the only MKV reference
we have, and **unvalidated upstream** (Matroska input is disabled there).
**Steps** (1) EBML primitives (VInt, unknown sizes, spec-driven master walk, zero-copy
string/binary views). (2) layout: EBML header, doctype, Segment (reject unknown size),
SeekHead → Info/Tracks/Cues positions. (3) metadata → tracks, codec table incl. the
synthesised AC-3/EAC3/dOps blobs and CodecPrivate requirements. (4) frames: clusters,
SimpleBlock/BlockGroup, lacing (Xiph/fixed/EBML), key rules, `pts_delay` from the GOP
sort, last-GOP duration per `D1`. (5) Cues range selection with the two extra-read forms.
**Gate** frame-table goldens captured from **source truth** (`ffprobe`), not the
reference, for `avc_aac.mkv`/`vp9_opus.mkv`/`avc_flac.mkv`; the Cues-less fixture must be
rejected with an error class matching `segment size is unknown`; `verify_goldens.py`
MATCH for `avc_aac.mkv`; a test asserting **D1** (final frame duration within one frame
duration of the next cluster's timecode).
**Gotchas** the reference's last-GOP estimate is wrong (89100-tick final frame) — do not
copy it; MKV offsets are pointers into the parsed buffer, not file offsets; ms-precision
timecodes legitimately rescale to 2970/3060 ticks at 90 kHz; laced frames become separate
`Frame`s but only the first is recorded in the GOP array.
**Size** ~1.6k LOC.

## T3 — Segmenter (W3) · owns `internal/segment`

**Objective** port `vod/segmenter.c` (2.1k LOC) — pure functions, no I/O.
**Steps** config validation; `last_short`/`last_long`/`last_rounded`; bootstrap offsets;
`align_to_key_frames`; the three range variants (`gop`, `no_discontinuity`,
`discontinuity`); `segment_durations_t` run-length form + `estimate`/`accurate`;
live window trimming.
**Gate** a table test transcribing the reference's own matrix
(`reference/nginx-vod-module/test/segmenter_test.py` + `segmenter_test_backend.php`:
6×2×3×2×3×2 config combinations, VOD/playlist/live, disc no/yes/gap, kf on/off, csmi on/off)
→ expected segment counts and per-segment durations; plus end-to-end coverage/continuity
green once W4 lands.
**Gotchas** `segment_duration` ∈ [500, 600000]; live ⇒ `last_short` only; aligned
segments + *estimated* durations produce a manifest that disagrees with the fragments
(measured, §2.1) — if you align, use accurate durations and test HEVC boundaries.
**Size** ~900 LOC + the matrix table.

## T4 — fMP4 writer (W4) · owns `internal/mp4/*_writer*.go`, `internal/dash/fragment.go`

**Objective** port the init-segment builder (`mp4_init_segment.c`) and the fragment writer
(`mp4_fragment.c`, `dash_packager.c` fragment parts) with analytic sizing.
**Steps** init: ftyp/moov/mvhd(64)/mvex/trex/trak/tkhd/mdia/mdhd(64)/hdlr/minf/vmhd|smhd|
sthd/dinf/dref/stbl/stsd(+avcC/hvcC/esds) with **empty sample tables**; fragments:
styp/sidx(44/52)/moof(mfhd/tfhd/tfdt/trun×N)/mdat, `data_offset = moof_size + 8`,
`default-base-is-moof`, multi-`trun` interleaving, one-frame decode pre-roll,
per-fragment composition-offset rebasing, `trun` v1 for video; `SAVE_RAW_ATOMS` reuse of
the source `stsd` with `sinf` stripped.
**Gate** `verify_goldens.py` MATCH for MP4 inputs; byte-differential vs the reference
(§7) on `avc_aac.mp4`; `verify_timing.py` green including the pre-roll/rebasing checks.
**Gotchas** `data_offset` is relative to the **start of moof**; `sidx` sizes are 44/52
bytes; `mvhd.timescale` is the **first track's** media timescale; the muxer emits several
`trun` per `traf` — a writer that emits one trun is not a port.
**Size** ~1.8k LOC.

## T5 — HLS (W5) · owns `internal/hls/m3u8*.go`, `internal/hls/container.go`

**Steps** index/master/iframe builders with the exact tag order and integer-only `EXTINF`
formatting; container selection (first filtered track semantics); the URL naming scheme
(track spec, clip spec, index shift, `.ts`/`.m4s`/`.mp4`/`.vtt`); subtitle renditions.
**Gate** `verify_grammar.py` green; goldens MATCH; coverage/continuity green.
**Gotchas** `#EXT-X-ALLOW-CACHE:YES` always; `EXT-X-VERSION` 6 for fMP4 (5 for
byterange, else 3); `TARGETDURATION` computed by rescaling to ms then seconds and floored
by `ceil(max_segment_duration/1000)`; no `EXT-X-DISCONTINUITY-SEQUENCE`/`PROGRAM-DATE-TIME`
/`INDEPENDENT-SEGMENTS` anywhere in this codebase; I-frame variants only for AVC with a
non-zero `key_frame_bitrate`; `CLOSED-CAPTIONS` is **conditional** — the `cc<N>` group
only when a captions list exists and is non-empty, `CLOSED-CAPTIONS=NONE` only when the
list exists but is empty, and nothing at all for an ordinary file (m3u8_builder.c:1192-1198);
there is **no `i<N>-` index shift on the HLS side** — that token is DASH-only, HLS
discontinuity is `#EXT-X-DISCONTINUITY` plus per-clip `init-cN-...` URIs.
**Size** ~900 LOC.

## T6 — DASH (W6) · owns `internal/dash/mpd*.go`

**Steps** the three manifest formats (SegmentTimeline default, SegmentTemplate,
SegmentList), period/adaptation-set grouping per (media type, codec), `SegmentTimeline`
run-length `<S>`, `$RepresentationID$`/`$Number%05d$` templates, dedup by bitrate
threshold (default 4096 — the comparison is **strict**: `mi1->bitrate + threshold
<= mi2->bitrate` bails out of the duplicate test, so a difference exactly equal to
the threshold is KEPT, dash_packager.c:306-312), video=`last`/audio=`first`
reference-track rule, WebVTT representations.
**Gate** goldens MATCH; differential; `verify_grammar.py` green for MPD + fragments.
**Gotchas** `timescale="1000"` is hardcoded in every template; there is no
`presentationTimeOffset`; `i<N>-` is emitted only in discontinuity mode when
`start_number > clip_relative_index`; no mixing MP4 and WebM representations in one
AdaptationSet.
**Size** ~1.1k LOC.

## T7 — WebM writer + WebM DASH (W7) · owns `internal/mkv/*_builder*.go`

**Blocked on H1** (WebM timing verifier) — do not start until H1's parser exists, or the
work cannot be verified. Reachable only from VP9/AV1/Opus **MP4** sources (MKV input is
disabled upstream; with our W2 the MKV case also opens up).
**Steps** EBML writer helpers, init segment (track UID = first 8 bytes of
`md5(request_uri)`), cluster/SimpleBlock fragments, the DASH WebM request descriptors.
**Gate** H1's timing checks green for the `vp9_opus` fixtures; goldens MATCH with
`"container": "webm"`.
**Size** ~700 LOC.

## T8 — HTTP layer (W8) · owns `internal/httpx/*` (router, ranges, cache)

**Steps** the URI→`RequestDesc` grammar (prefix+extension, `-v/-a/-s/-f/-c/-i` tokens),
`Range`/`HEAD`/conditional requests, content types, the metadata LRU keyed on
`md5(host + mapped_uri)`, error→status mapping (`VOD_BAD_DATA`→404 etc.), path
sanitisation.
**Gate** new `tests/http_semantics/` suite (§7) green; the router table test asserting
the reference's status codes for malformed requests.
**Gotchas** `file_key` hashes the **Host header** in front of the path; `mapped_uri` is a
raw path join — sanitise it; `VOD_AGAIN` must never surface as a 5xx.
**Size** ~1.2k LOC.

## T9 — Subtitles (W9) · owns `internal/subtitles`, HLS/DASH subtitle outputs

**Blocked on H2** (subtitle verifier). **Steps** WebVTT reader (cue → `Frame`: offset =
blob, key_frame = cue-id length, pts_delay = cue end − start, duration = next cue start),
the per-segment HLS `.vtt` builder with `X-TIMESTAMP-MAP` and the 10-byte minimum, the
DASH whole-file `<BaseURL>` and `smpte-tt` forms.
**Gate** H2's checks green for `subs_en.vtt` against both oracles.
**Size** ~600 LOC.

## T10 — Hardening (W10) · review-only across packages

**Steps** enforce `MAX_TRACK_COUNT`/`MAX_FRAME_SIZE`/`MAX_DURATION_SEC`; fuzz the two
demuxers with the mutation corpus plus randomised truncation/patching; `-race` under
concurrent range requests; memory ceiling check for a full-length file.
**Gate** fuzz corpus produces no panic and no unbounded allocation; `-race` clean; limits
return the reference's error classes.
**Size** ~300 LOC of tests.

## T11 — M4 bundle (W11) · TS muxer, AES-128, thumbnails, ABR

Each independently optional, each with its own gate (TS: goldens + the harness's PAT/PMT/
continuity assertions; AES-128: decrypt-and-compare like the reference's
`decrypt_ts_segment.py`; thumbnails: JPEG GOP snapshots; ABR: multi-sequence handling).

### Harness briefs (blocking; own `tests/**` only)

- **H1 WebM/EBML timing verifier** — `tests/verifier/webmparse.py` + timing extraction +
  coverage in `verify_timing.py`; unblocks T7. Gate: the `vp9_opus` DASH rows move from
  SKIPPED to PASS against the reference, and the skip disappears from `run_reference.sh`.
- **H2 Subtitle verifier** — parse `.vtt` segments, assert cue timing vs the media
  timeline and `#EXT-X-MEDIA` group consistency; unblocks T9.
- **H3 HTTP semantics suite** — status/content-type/`Range`/`HEAD`/conditional/cache;
  unblocks T8's gate.
- **H4 Byte-differential runner** — reference vs Go with the documented ignore-list;
  improves T4/T5/T6 gates from golden-match to byte-equality.
- **H5 Player validation** — ffprobe on init+segments (streams, codecs, durations) and a
  decode pass; adds L4.
- **H6 Progress scoreboard** — `tests/progress.py` → `progress.json`
  (fixture × protocol × gate), so "how far is the port" is one command.
- **H7 Mutation table → Go tests** — consume `tests/mutations/cases.json` as a Go table
  test once T1 lands.

---

# 13. Resource index

Everything a task needs, with the path or the command. Briefs reference this
section by number; **R0 is the standing rule that keeps subagents honest.**

**R0 — subagents get fresh context.** A brief must be self-contained: it names the
files to read, the reference lines to consult, the commands to run and the
expected output. A subagent that has to rediscover the environment is wasting the
budget we spent building it.

| # | Resource | Location / command |
|---|---|---|
| **R1** | The C reference (read-only) | `reference/nginx-vod-module/` @ `26f0687`. Fetch instructions in `reference/PINNED-COMMIT.txt`. Key entry points per area: MKV `vod/mkv/{ebml,mkv_format,mkv_defs}.c`; MP4 `vod/mp4/{mp4_format,mp4_parser,mp4_parser_base,mp4_defs}.c/h`; codec `vod/codec_config.c`, `vod/avc_parser.c`, `vod/hevc_parser.c`; segmenter `vod/segmenter.c`; writers `vod/mp4/{mp4_init_segment,mp4_fragment,mp4_muxer}.c`, `vod/dash/dash_packager.c`, `vod/mkv/mkv_builder.c`; HLS `vod/hls/m3u8_builder.c`, `ngx_http_vod_hls.c`; glue `ngx_http_vod_{module,request_parse}.c` |
| **R2** | The porting map | `CONTEXT.md`. Per-area reading for the parser work: §2 (data model), §2.1 (MKV), §2.3 (MP4), §6 (parse flags), §9 (milestones), §11 (test strategy) |
| **R3** | The frozen Go interfaces (W0, committed `1bbe357`) | `internal/media/{model,demuxer,framereader,rescale}.go`, `internal/httpx/descriptor.go`, `internal/codec/codec.go` (API frozen, bodies stubbed) |
| **R4** | File/function inventory + dependency DAG + proposed signatures | `docs/port-map.md` (written by the inventory task). Authoritative for "what functions exist and where"; its §5 deviations and §6 uncertainties must be read before touching a package |
| **R5** | Test harness | `tests/README.md`. Commands: `bash tests/run_checks.sh tests/oracle/ffmpeg` (expect `passed 42, failed 0`), `bash tests/run_reference.sh` (expect `passed 28, failed 0, skipped 6, known reference defects 0`), `REFERENCE_MKV=1 KNOWN_REFERENCE_DEFECTS=1 BASE=http://127.0.0.1:8002 bash tests/run_reference.sh` (expect `28 / 0 / 5 / 7`; the seven are reference defects our server passes), `python3 tests/verifier/verify_timing.py <url>` for one manifest |
| **R6** | Live oracles (already running; **do not restart or remove**) | faithful reference `http://127.0.0.1:8001` (paths `/local/{hls,hlsfmp4,dash}/content/<file>/<manifest>`, `index.m3u8` for hls/hlsfmp4, `manifest.mpd` for dash); MKV-enabled reference `http://127.0.0.1:8002` (same paths, reads `.mkv`); ffmpeg oracle files `tests/oracle/ffmpeg/<file>.<ext>/{ts,fmp4,dash}/`, also served at `http://127.0.0.1:18080/<file>.<ext>/{ts,fmp4,dash}/index.m3u8\|manifest.mpd` |
| **R7** | Corpus | `tests/corpus/files/` (15 fixtures, regenerate with `tests/corpus/make_corpus.sh`; byte-pinned by `tests/corpus/files.sha256`) |
| **R8** | Generated inputs already produced | `tests/mutations/cases.json` (47 malformed-INPUT cases) + `tests/mutations/make_mutations.py` (materialises 40 of them locally); `tests/selftest/` (verifier fault injection, in flight); `tests/goldens/` (manifest goldens, in flight) |
| **R9** | Environment | Go 1.26 (`go build ./... / go vet ./... / go test ./...`), python3 (stdlib only, no third-party imports anywhere in `tests/`), docker (for the reference images), ffmpeg 8.1 + ffprobe (corpus + goldens), module path `vodserver` |
| **R10** | Provenance rule | every ported function carries `// port of <c_fn> (<file>:<line>)`; a reviewer must be able to re-read the C and diff behaviour |

## 13.1 Golden frame tables (the equivalence test for both demuxers)

Frame-table goldens are **per package**, in that package's own testdata, so the
parser workstreams own them exclusively:

```
internal/mp4/testdata/frames/<fixture>.json
internal/mkv/testdata/frames/<fixture>.json
```

Ground truth is **ffprobe**, not the reference: it is an independent demuxer, it
gives a packet-level view, and it is correct for Matroska where the reference is
measurably wrong (§9 D1).

Recipe (per fixture, per track):

```bash
# stream parameters (timescale = time_base denominator)
ffprobe -v error -select_streams v:0 -show_entries stream=time_base,codec_name,width,height,start_time,nb_frames -of json <file>
# the frame table: one entry per packet, in decode order
ffprobe -v error -select_streams v:0 -show_entries packet=pts,dts,size,flags,duration -of json <file>
```

Schema (one file per fixture; `tracks[]` in the reference's track order —
video tracks first when key-frame alignment sorts them, `mp4_parser.c:3232`):

```json
{"fixture": "avc_aac.mp4", "input_sha256": "...", "source": "ffprobe",
 "tracks": [{"index":0, "media_type":"video", "codec":"h264", "time_base":"1/15360",
   "packet_count":360, "key_frames":12, "first_dts":0, "first_pts":0,
   "total_duration":184320, "total_size":12345678,
   "frames":[{"dts":0,"pts":0,"size":1234,"key":1,"duration":512,"pts_delay":0}, ...],
   "frames_sha256":"..."}]}
```

Comparison rules (so the golden is a fair test, not a trap):

* **dts / pts / size / key** — exact.
* **duration** — exact for MP4 (`stts` states it). For MKV, which has no per-frame
  duration, compare every frame *except the last of the file* exactly, and for
  that one assert `D1`: within one frame duration of the next cluster's timecode,
  and **not** the reference's bogus 89100-tick value.
* **pts_delay** — compare after the demuxer's own normalisation (non-negative),
  i.e. the value the frame table actually carries.
* **offset** — not compared field-by-field (it is a buffer pointer for MKV and a
  file position for MP4); it is validated indirectly by the byte-differential and
  by every segment the harness verifies.
* A mismatch reports the **first differing frame index** with expected/actual, not
  just a count.

Capture + comparison live in `internal/testutil/goldens.go` (shared, written by
T-CODEC so both demuxers use one implementation) with a `-update-goldens` flag;
the flag is never used in CI.

## 13.2 Reconciliation with `docs/port-map.md`

The inventory corrected two things this plan had wrong, and they are adopted:

1. **`tfhd track_ID = 1` is not universal.** Hardcoding 1 is correct only for the
   single-track DASH fragment path (`dash_packager.c:1883`, the path HLS fMP4 also
   reuses for a single stream). The multi-track muxer writes `index + 1`
   (`mp4_muxer.c:671`). CONTEXT.md §5.1 gains a note; T4 must implement both.
2. **`elst` fails open.** `mp4_parser.c:363-471` logs "unsupported edit" for more
   than two entries, a bad two-entry list, or a negative time, and then returns
   `VOD_OK` — i.e. the reference keeps going with a wrong timeline. Registered as
   **D4**: we fail closed (reject the file) and pin it with a mutation case.

The inventory's workstream ordering (media → {ebml, codec, segment, cache} → mkv →
mp4 → {hls, dash} → httpx) is compatible with §4; the difference is only that this
plan runs the two demuxers in parallel with the segmenter and treats `codec` as a
shared seam (T-CODEC) rather than a stage. Both are acyclic; the parallel variant
is faster and the gates are independent.

## T-CODEC — codec config (foundation) · owns `internal/codec`, `internal/testutil`

**Deliverables** `internal/codec/codec.go` implementations; `internal/testutil/goldens.go`
(the golden capture/compare shared by both demuxers, per §13.1).
**Steps** avcC (NAL length size, SPS/PPS arrays, flattened Annex-B form); hvcC
(bit-reader per CONTEXT.md §2.2); AudioSpecificConfig (5-bit object type with the
31-escape, 4-bit sample-rate index with the 15-explicit case, 4-bit channels);
esds descriptor walk (tag/length varints, DecSpecificDescr); `dOps`→`OpusHead` +
`codecDelay = padding*1e9/48000`; RFC 6381 names; transfer characteristics.
**Gate** `go test ./internal/codec/...` green with table tests built from **bytes
taken out of the corpus files** (extract avcC/hvcC/esds/dOps with a small python
one-liner, paste as hex into the test); `CodecName` reproduces the exact CODECS
strings the reference emits (get them from `curl http://127.0.0.1:8001/local/hls/content/avc_aac.mp4/master-v1-a1.m3u8`,
`.../hevc_aac.mp4/master-v1-a1.m3u8`, `.../avc_ac3.mp4/master-v1-a1.m3u8` — quote the
observed strings in the test as the expectation).
**Size** ~450 LOC + tests. Unblocks T1/T2's stsd/CodecPrivate work.

## T-SEGMENTER — segmenter · owns `internal/segment`

As §4 W3/T3, with the matrix gate. Independent of the demuxers: build the frame
tables for the matrix by hand (the reference's own backend does exactly this -
`keyFrameDurations` injected into JSON), so this task needs no media at all.

## T-MP4 — MP4 reader · owns `internal/mp4/*_reader*.go`, `internal/mp4/testdata/frames/`

As §4 W1/T1. Additional resources: the reference's box names and structs are in
`vod/mp4/mp4_defs.h`; the mutated inputs for the negative tests are produced by
`python3 tests/mutations/make_mutations.py --seed tests/corpus/files/avc_aac.mp4 --out /tmp/mutants`
(40 mutants; the 7 skips are listed in its manifest). Goldens per §13.1.
**Note** the mutation expectations in `tests/mutations/cases.json` are transcribed
from the reference's test table, not oracle-confirmed; assert on **status class**
(mapping `VOD_BAD_DATA`→404 etc.), and where a case's expectation looks stale
(`CTTS_*` are 5-tuples in the source), say so instead of coding around it.

## T-MKV — EBML + MKV reader · owns `internal/ebml`, `internal/mkv/*_reader*.go`, `internal/mkv/testdata/frames/`

As §4 W2/T2. Extra resources: `vod/mkv/mkv_defs.{h,c}` for element IDs and the
codec table; the synthesized-blob constants are already implemented in
`internal/codec`; the Cues-less fixture (`avc_aac_nocues.mkv`) must be rejected
with the reference's error class (`segment size is unknown`).

---

# 14. Frozen writer API (W0.5)

`internal/mp4/writer.go` freezes the fMP4 writer contract so **T4** (writer) and
**T8** (HTTP/router) can be built in parallel. Signatures: `BuildInitSegment`,
`BuildFragmentHeader`, `WriteFragment`, `FragmentParams/FragmentTrack`,
`InitSegmentParams` + `InitSegmentMode`, and `SampleReader`.

Rules:
* T4 implements the bodies; the signatures do not change without a plan amendment.
* T8 wires `SampleReader` to the frame source / read cache and the
  `media.SegmentWriter` chain; it never builds moof/sidx bytes itself.
* The single-stream path (`len(Tracks) == 1`) and the multi-track path
  (`len(Tracks) > 1`, interleaved multi-`trun`) are the same entry point, because
  that is how the reference reuses one writer for HLS-fMP4 and DASH.
* HLS MPEG-TS output is NOT part of this API (it is M4/W11).
