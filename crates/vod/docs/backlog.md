# Backlog — work deliberately deferred

Everything here is known, measured and **not being worked on**. Each item carries
why it matters, what evidence exists, roughly what it costs, and the gate that
would let us call it done. Nothing in this file is a wish — every entry traces to
something we ran.

Rules that apply to every entry:

- **No item starts without its gate.** A backlog item that cannot be verified is
  not ready to start; write the gate first.
- **Performance work starts only after D11 is registered** (see C6): the port's
  read strategy contradicts two of the plan's own design principles, and that
  exception must be on record before optimising around it.
- **Parity means behaviour, not speed.** Items in §A change what a client can
  fetch or receive; items in §C change only cost.

Status as of 2026-10-20: **M4 (MPEG-TS) has landed** — the port now produces
byte-identical TS for every fixture the reference can serve, the goldens are 28/0
and HTTP is 22/22. The parity audit is **116/128**, and every remaining difference
is the iframe playlist (A2).

---

## A. Parity gaps — needed for "works like the original"

### A1. ~~Single-track DASH manifest reports the wrong duration~~ — **CLOSED 2026-10-20**

`manifest-v1.mpd` (video only) says `PT12.021S`; the reference says `PT12.000S`.
`manifest-a1.mpd` matches on both, because for an audio-only request the audio
track *is* the longest. So the rule is: a manifest's `mediaPresentationDuration`
is the max over the **served** tracks, not over the whole asset.

- **Evidence**: parity probe `dash|avc_aac.mp4|manifest-v1.mpd` — "body differs
  (same length)"; `diff` shows only that one attribute.
- **Where**: `internal/httpx/server/server.go`, `handleDASHManifest` — it passes
  `Timing: media.ClipTiming{TotalDuration: asset.DurationMillis}`.
- **Cost**: one line plus a test; blocked only because M4 owns that file today.
- **Gate**: parity probe matches, and a unit test on a single-track request with
  audio longer than video (12.000 s vs 12.021 s is exactly the corpus case).
- **Fixed**: `manifest-v1.mpd` now says PT12.000S and `manifest-a1.mpd` PT12.021S,
  both matching. The same bug existed in HLS as a phantom fourth segment in a
  video-only playlist; the grid is now computed per request
  (`ManifestDurationsForTracks`) and all three single-track forms match.

### A2. ~~Iframe playlist (HLS)~~ — **CLOSED 2026-10-20**

The reference serves `iframes.m3u8` for the `hls` location — 845 bytes for
`avc_aac.mp4`, a playlist of keyframe-only segments — and answers **400** for
`hlsfmp4` and for codecs outside the TS mask (HEVC, VP9). The port answers
**404** in all three cases.

- **Evidence**: parity probes `hls|*|iframes{,-v1-a1}.m3u8` (200 → 404) and
  `hlsfmp4|*|iframes.m3u8`, `hls|hevc_aac.mp4|iframes.m3u8` (400 → 404).
- **Why it is not "just a playlist"**: the reference derives its sizes from a
  segmenter simulation pass (TS), so the `hls` form needs M4's muxer; the 400
  shapes are a status fix in the same handler.
- **Cost**: medium — the playlist itself is ~200 LOC on top of the segmenter, but
  it needs goldens captured from the reference (the capture script does not cover
  `iframes` yet).
- **Gate**: parity probes green; `iframes.m3u8` byte-identical to the reference;
  `verify_timing` accepts the playlist it produces (its segment list is a subset,
  not a timeline).
- **Fixed**: a size-only muxer simulation
  (`internal/mpegts.SimulateIframes`) records each video keyframe's PES span, and
  `internal/hls.BuildIframePlaylist` renders `EXT-X-I-FRAMES-ONLY` with relative
  URIs and `EXT-X-BYTERANGE`. Verified: parity **128/128**; playlists byte-identical
  for `avc_aac` and `avc_ac3`, both token forms; every advertised range slices our
  own segment exactly (`slice == range`), starts on a TS sync byte and contains an
  AUD; the 400 refusals match for `hlsfmp4` and for HEVC/VP9 over `hls`.
  One measured consequence: `avc_aac_allkey`'s playlist differs from the
  reference's because **D7** changes our TS byte layout (inline SPS/PPS), and the
  playlist is self-consistent against our own segments (sync + AUD + IDR in every
  range) — the matrix does not include that fixture, so it was found by an extra
  check, not by the matrix.
- **Still unprobed**: MKV-source iframes (the matrix is `.mp4`-only), audio-only or
  subtitle-asset iframe requests, and `-c` clip iframes. Each follows the same code
  path by construction, but "follows by construction" is not "measured".

### A2b. ~~DASH `lang` default for a language-less track~~ (D12) — **CLOSED 2026-10-20**

A `.mkv` whose tracks declare no language gets `lang=""` in the MPD where the
reference writes `lang="und"`. Found 2026-10-20 while checking MKV support; the
HLS master is unaffected (neither side emits `LANGUAGE`), and every MP4 fixture
already carries `und` in `mdhd`, so no golden moved.

**Fixed** at the DASH emission layer (`internal/dash`, `dashLang`), not in the
MKV parser: the pipeline resolves `und` to `""` while keeping the `und` label,
so the audio AdaptationSet header printed `lang=""`. The header condition is
untouched, so a track with neither language nor label (every MP4 `und` track)
still takes the no-lang header and the 28 MP4 goldens stay byte-identical.

Evidence: fresh server, `avc_aac.mkv` MPD vs `:8002` now differs only in the
registered items (D1 duration, D8's extra `<S d="21"/>`, the bandwidth values
that follow from the duration); `lang="und"` and `label="und"` are identical.
`TestAudioAdaptationLangDefaultUnd` covers empty→und, a real code untouched, and
the no-language case staying headerless. Goldens 28/28, `make ci` green.

Note: the file does carry `Language: und` on both tracks (ffprobe hides it); the
pipeline-visible state is `("", "und")`, which is what the fix targets.

### A3. Request surface that has never been probed

The parity matrix covers 128 shapes and is honest about them, but these are absent
and therefore **parity is not yet claimed** for them:

| Shape | Status |
|---|---|
| `-i<N>` index shift | **probed 2026-10-20**: `fragment-1-i1`/`i2` → 200 (segments 2/3), `i0` → 400, matching the reference |
| `-c<N>` clip | probed (`index-c1.m3u8`, `init-c1-...`): the reference answers 200 on a single file and so do we |
| `thumb-*.jpg` | probed: both 400 with thumbnails disabled |
| `-s<id>` / `-f<N>` sequence selectors | **fixed and probed 2026-10-20**: the reference validates the syntax and ignores the selection for a single sequence (`s0`/`s2`/`f2` → 200 with identical bytes, `f0` → 400); the port used to reject every selector with 400. Now validated and ignored, with 10 new shapes in the parity matrix (status + bytes) |
| TTML / `smpte-tt` | **still unprobed**: no fixture; H2 skips the form |
| `encryption.key` with a key configured | probed only with no key (both 400); untested with encryption enabled |
| `-s<N>` sequence (ABR) | non-goal (CONTEXT §8); the selector syntax is now accepted like the reference |

- **Cost**: small for the probes (add them to `tests/parity/probe_matrix.py`),
  medium for anything that turns out to need real work.
- **Gate**: every row either matches the reference or is explicitly registered as
  a non-goal with a reason.

---

### A4. ~~FLAC audio in HLS fMP4: the init segment returns 500~~ — **CLOSED 2026-10-20**

Measured on `avc_flac.mkv` (the only FLAC fixture; there is no `.mp4` FLAC one):

| Request | Result |
|---|---|
| `/local/hlsfmp4/.../seg-1-v1-a1.m4s` | **200**, 1,057,951 B, two `traf` (video + audio) - the same size as the reference's segment |
| `/local/hlsfmp4/.../init-v1-a1.mp4` | **500** `mp4: synthesised stsd length 52 differs from allocated 102` |
| reference `init-v1-a1.mp4` + fragment | 1,102 B init with a `fLaC` sample entry; ffmpeg decodes **120 video frames plus audio** |

Consequence: FLAC audio never reaches a player. Over MPEG-TS and DASH the track is
filtered out by the codec masks (correct, and byte-identical to the reference); over
fMP4 the stream is unplayable because its init fails.

Cause: `internal/mp4/stsd_synth.go` `writeAudioEntry` handles `mp4a` (esds), `dac3`,
`dec3` and `dOps`, then falls into `default:` and **returns before writing the FLAC
extradata**, while `audioEntrySize` reserved `8 + len(extra)` for it. The C
(`mp4_init_segment.c:633-648`) has no FLAC case either, but it still copies the
extradata: the entry declares 86 bytes and writes 78, so the following `stts` overlaps
it by 8 bytes. That is malformed, yet ffmpeg tolerates it. Our early return is
stricter and fails the whole init instead.

**Fixed (option b, correctness).** `writeAudioEntry` now emits a real `dfLa` box
(ISO/IEC 14496-3): version/flags followed by the FLAC metadata blocks, with
Matroska's `fLaC` stream marker stripped. Allocation and writer share
`flacDFLaParts`, so their sizes cannot disagree again.

Evidence:
- `avc_flac.mkv` `init-v1-a1.mp4`: **200**, 1,110 B; init+fragment decodes as
  h264 + flac 48 kHz mono, PCM MD5 `26e63049...` - **identical to the
  reference's stream**.
- Our `dfLa` box (50 bytes) is **byte-identical to ffmpeg's own FLAC-in-MP4
  output** for the same source.
- Regression test: `TestFLACSampleEntryHasDFLa` (proven to fire without the fix:
  "synthesised stsd length 52 differs from allocated 102").
- The reference's init remains malformed (declares 86, writes 78); ours is
  well-formed, so this is a small deliberate divergence in the same spirit as
  D9/D10 - ffmpeg accepts both, ours parses cleanly.

Still unverified: the MP4 `fLaC` parse path (`internal/mp4/tracks.go:185`) - no
fixture, and the C does not read `dfLa` either.

### A5. ~~MKV frame durations go negative on real B-frame files~~ — **CLOSED 2026-10-20**

Found by the real-world fixture (`real_world_1min.mkv`, 1080p H.264 23.976 fps,
2x FLAC). The 15 synthetic corpus fixtures never triggered it.

Measured, with the fixture's parsed table:

```
track 0 (video): 1443 frames, timescale 1000
  frame[110]: duration = 4294967255   (= -41 stored as uint32)
  ... 18 such frames across the file
  sum(frame durations) = 77309474726 ticks = 77,309,474 s   (media is 60.184 s)
```

Cause: `updateFrameTimestamps` (internal/mkv/frames.go, port of
`mkv_update_frame_timestamps`, mkv_format.c:1278-1327) computes
`duration = next.timecode - current.timecode` and stores it in a `uint32`. When
the next entry's timecode is *earlier* the subtraction wraps. The C does exactly
the same arithmetic, but the path is untestable upstream because Matroska input
is disabled in the shipped build (PLAN.md D2), so no reference output exists to
compare against.

Consequences measured on the fixture:
- HLS/DASH advertise **63.398 s** where the source is 60.184 s (a 3.2 s phantom
  tail, 16 segments instead of 15);
- the bogus duration exceeds `0xffffffff`, so the init builder takes the 64-bit
  `tkhd` path and emits the malformed box described in A6 - the DASH init is
  unplayable;
- the earliest negative deltas sit in the first GOP (frame 110 of 1443), so this
  is not a cut-boundary artifact.

**Fixed: three defects, not one.**

1. **Reversed bubble sort (the wrap).** `sortGOPFrames` ran its inner loop
   high-to-low while keeping the C's shrinking bound; the C advances forward and
   bubbles the maximum right. A B-frame reorder tail was therefore stranded at
   the top (`P(4671), B(4630)`), producing the -41 deltas. Now low-to-high,
   exactly `mkv_format.c:1210-1217`.
2. **Whole-struct swap (silent).** The C swaps only the timecode and frame
   linkage (`mkv_format.c:1220-1228`), leaving the decode-order fields in place.
   We swapped whole entries, so every `pts_delay` on a B-frame file was zero.
   Fixed; the real fixture now reports 895 non-zero delays.
3. **Open-GOP double counting (the 3.2 s).** The GOP-local
   `duration = next - current` stretches a GOP's last frame to the closing
   keyframe, while the next GOP's leading B-frames reclaim part of that interval.
   77 boundaries, +3.214 s. `retimePresentations` now tiles every presentation
   interval once, globally. This is a deliberate deviation - **D13** in PLAN.md
   §9 - because the C's rule has the same flaw and upstream disables Matroska.

Evidence: real fixture **1443 frames, 60.185 s, min 41 ticks, 0 wrapped** (ffprobe:
60.184 s; the 1-tick difference is the D1 last-frame quantization). All synthetic
corpus tables are bit-identical. HLS index: 16 segments, EXTINF total 60.185 s
(was 63.398); DASH `PT60.185S`. Tests: `TestSortGOPFramesBFrameTail`,
`TestUpdateFrameTimestampsBFrameDurations`, `TestRetimeOpenGOPBoundary`,
`TestRetimeOrderedUnchanged` - each proven to fire against its defect.
`make check-real` 10/10, `make ci` green with unchanged baselines.

### A6. ~~64-bit `tkhd` declares 100 bytes but writes 104~~ — **CLOSED 2026-10-20**

`internal/mp4/init_segment.go` uses `tkhd64Size = 8 + 92 = 100`
(port of `ATOM_HEADER_SIZE + sizeof(tkhd64_atom_t)`), but the writer emits the
ISO v1 layout: 4+4 version/header, 8+8 creation/modification, 4+4 track/reserved,
8 duration, and a 60-byte trailer = **104 bytes**. The next box therefore starts
4 bytes before the declared end.

Reproduced today only through A5 (the bogus 77e9-tick duration is what makes
`duration > 0xffffffff` true). Once A5 is fixed the path becomes latent again;
it will be reached by genuinely long sources (> ~13.2 h at the 90 kHz timescale).

**Fixed - and it was a port typo, not a deviation.** The C's `tkhd64_atom_t`
(`mp4_defs.h:150-167`) is 96 payload bytes, so the atom is 104; the port wrote
`8 + 92 = 100`. The writer already emitted 104, hence the 4-byte overlap.

Corrected to `8 + 96`, with `TestLongDurationInitBoxesWalk` building a >13 h
init and walking every box (proven to fire with the old constant: the walk
desynchronises at offset 100). Latent in normal operation, as intended - the
test, not a real file, is what keeps it honest.

## B. Reference features not ported (each optional, each with its own gate)

These do **not** affect parity in the current configuration — both servers refuse
or ignore them — so they are feature work, not bugs.

| Feature | State | Gate if taken on |
|---|---|---|
| AES-128 (key route + TS encryption) | absent; both servers 400 with no key configured | decrypt-and-compare against the reference, as its own test harness does |
| Thumbnails (JPEG GOP) | absent; reference 400 (disabled in this config) | JPEG bytes + GOP alignment vs the reference |
| ABR / multi-sequence (`-s`) | non-goal (CONTEXT §8) | multi-sequence playlists byte-identical |
| TTML (`smpte-tt`) | absent; H2 skips the form | cue timing from the verifier, byte-identical to the reference |
| Multi-clip / discontinuity (`-c`) | engine is single-clip | playlist + segment boundaries vs the reference |

### B1. Full Matroska element coverage (added 2026-10-21, owner request)

The media server will support chapters, tags and attachments, and vod should
supply everything it could ask for. Today `internal/mkv` reads only the ~42
element ids the remuxer needs (SeekHead, Info timescale/duration, Tracks, Cues,
Cluster/Block). Not read: Tags, Chapters, Attachments, Info Title/MuxingApp/
WritingApp/DateUTC, Track Name flags beyond what packaging uses, ContentEncodings,
Colour/Projection, EditionEntry, and everything else in the Matroska spec.

- **Shape**: exposed through `Probe`/`MediaInfo` (new flat DTOs), not the serving
  path. Extend `internal/ebml` spec tables rather than adding a second parser
  (decision: go-mkvparse is not adopted). Attachment payloads are fetched by
  offset (`ReadAt`), never held in the metadata cache.
- **Constraint**: must not slow or enlarge the serving path; these sections are
  read on `Probe` only. Missing SeekHead entries for Tags/Chapters/Attachments
  must be tolerated (the current layout reader rejects a missing Info/Tracks/Cues).
- **Gate**: for each corpus MKV/WebM, an independent oracle (`mkvmerge -J` or
  go-mkvparse used test-only) agrees on title, tags, chapters and attachment
  names/sizes; fuzz target covers the new parsers; bytes read by `Probe` stay
  bounded by the section sizes.
- **Landed.** `Probe` reports `Extra` (the Info Title, MuxingApp, WritingApp and
  DateUTC; Tags; Chapters; Attachments) for Matroska and WebM, and
  `Engine.ReadAttachment` returns an attachment's bytes by `ReadAt`. Parsing is
  table-driven in `internal/mkv/extras.go` on the `internal/ebml` primitives
  (`ReadElementHeader` is the one addition there). The fallback walk handles a
  SeekHead that omits or misplaces Tags/Chapters/Attachments; attachments are
  listed by header only. The caps are 10000 simple tags, 10000 chapters, 1000
  attachments, 64 KiB per string, depth 8, 16 MiB per section, and 100000
  element headers per read. Corrupt or truncated sections are dropped. The
  Matroska TrackNumber is exposed as `Tag.TrackNumber`, not the per-type
  `Track.Number`.
- **Gate evidence.** Corpus fixture `avc_aac_meta.mkv` (ffmpeg, built by
  `tests/corpus/make_corpus.sh` recipe 11f; sources in `tests/corpus/src`). The
  oracle is **ffprobe**, not mkvmerge, because mkvtoolnix is not installed here:
  `TestProbeMetaMatchesFFprobe` (root package) checks the title, global and
  per-stream tags, chapter times and titles, and attachment names, MIME types and
  sizes, and that `ReadAttachment` returns the source bytes. It also checks every
  other corpus MKV/WebM against ffprobe. `TestExtra*` in `internal/mkv` cover the
  fallback walk, each cap, truncation, garbage, and a counting reader that proves
  an 8 MiB FileData is never read. `FuzzMKVExtra` runs under `go test -fuzz`.
- **Not done (out of scope by the B1 design).** The Colour, Projection and
  ContentEncodings elements; MP4 metadata; an mkvmerge-based oracle (mkvtoolnix
  is not installed, so ffprobe is the oracle). Tags that target a chapter,
  edition or attachment keep `TrackNumber` 0 and are not filed under a track.

### B2. Persistent index cache in a database (added 2026-10-21, **HIGH priority**: goal is one cold parse per .mkv version)

**Now scheduled as stage 4b in `docs/plans/implementation-plan.md`, which holds the
agreed flow and decisions.** Summary:

Serialise the result of a full MKV parse (per-track frame tables, aggregates, codec
extra data, duration) keyed by `ID + File.Version()`, so a warm MKV request does
zero cluster reads. It also closes the read half of C1 (a cold MKV parse reads the
whole file) and avoids that entry's blockers, because the blob is the output of the
same full parse (byte-identical by construction). Matters most for MKV on remote
storage (WebDAV), where the cold cluster scan is expensive (test-plan #12).

- **Shape (owner decisions)**: opt-in `Options.IndexDB *sql.DB`, vod-owned table, no
  driver import, no size cap on the database. Memory LRU in front, database behind;
  read-through; only a cold parse writes; MKV only; `Probe` at ingest warms it.
- **Decided**: memory tier stays at 64 entries for now (see B3); SQL dialects are
  SQLite and Postgres only.
- **Size, measured 2026-10-21** (ffprobe packet data, throwaway delta+varint+zlib
  encoder, not vod's real format): corpus 12 s MKVs 2.4-3.6 KB; 23.7 min anime
  episode (987 MB, 79,255 frames) 227 KB; 26 min REMUX (7.7 GB, 83,654 frames)
  389 KB. Tracks frame count, not file size. A 10,000-episode library is roughly
  2-4 GB. Load/decode time not measured.
- **Decode cost (measured 2026-10-28)**: `go test -run '^$' -bench Index -benchmem
  ./internal/httpx`, one run, Apple M1 Pro. Real `blob_bytes` from the encoder. `Warm`
  is a fresh engine's `ProbeAsset` that hits the store: open, head read, decode. Single-run
  warm numbers swing by 2-3x between runs; the decode column is the stable one.
  `real_world_1min.mkv` is not in `tests/corpus/files`, so it was not measured.

  | fixture | blob | Encode ns/op, B/op | Decode ns/op, B/op | Warm ns/op, B/op |
  |---|---|---|---|---|
  | avc_aac.mkv | 3694 B | 517,856, 850,792 | 76,483, 82,528 | 642,488, 150,446 |
  | avc_aac_meta.mkv | 3720 B | 448,309, 849,435 | 77,785, 82,448 | 452,116, 150,417 |
  | avc_aac_nocues.mkv | 3705 B | 455,278, 849,435 | 78,010, 82,536 | 380,266, 150,473 |
  | avc_aac_pgs.mkv | 4467 B | 595,326, 869,218 | 88,609, 90,480 | 361,427, 158,826 |
  | avc_aac_subs.mkv | 4464 B | 441,589, 867,867 | 93,657, 86,960 | 197,855, 156,355 |
  | avc_flac.mkv | 1987 B | 253,759, 832,355 | 166,593, 63,729 | 174,883, 131,662 |
  | vp9_opus.mkv | 2172 B | 404,633, 848,994 | 268,087, 85,402 | 144,650, 153,383 |

  Decode is 76-268 µs per fixture. Encode runs only on the cold path, off the response
  path. The cold-parse cost was not benchmarked here.
- **Gate**: see stage 4b tests (identical bodies cold vs index, zero cluster bytes
  warm, bad blobs are misses, one parse and one write under concurrency).
- **Postgres contract test (added 2026-10-22)**: `internal/indexstore/store_postgres_test.go`
  runs the shared store-contract suite against a real Postgres when
  `VOD_TEST_POSTGRES_DSN` is set and skips cleanly otherwise; it has never been
  executed locally, so only the CI service-container job can prove it.
- **Done (2026-10-28)**: the store is read only for MKV, a single-flight shares one cold
  parse and one store write between Probe and loads, the decode cost is measured above,
  and the operator note is in `docs/library.md` ("Operating the index").
  - Read gate: `TestIndexStoreQueriedOnlyForMKV` (an MP4 or WebVTT load makes zero store
    Get and Put calls and counts no miss; an MKV load is unchanged).
  - Single-flight: `TestIndexProbeAndLoadShareOneColdParse` (one Probe and eight loads on a
    cold MKV give one cold parse, one store Put and one cache load; passes under
    `go test -race -count=3`).

#### B2a. Stale index blobs after a parser change (found by moss 2026-10-23; must be addressed)

The blob header carries `IndexParserVersion` so that a change to the MKV reader's output
turns stored blobs into misses (`internal/httpx/indexblob.go`). Commit `1af244b` (default
track `Language` to `eng`) changed that output but left `IndexParserVersion` at 2, so every
MKV cached before it keeps serving an empty language from the store. The symptom in moss:
the subtitle track has no language after a rescan, so language selection skips it, and the
HLS master drops the subtitle group (the builder omits a track with an empty label).
Clearing the media server's `probed_at` does not help, because `Probe` reads the same
store. Confirmed on a copy of a real data dir: deleting the file's `vod_index` row
restored `eng` and the `#EXT-X-MEDIA:TYPE=SUBTITLES` line.

- **Fix now — DONE 2026-10-23**: both `IndexFormatVersion` and `IndexParserVersion` were
  reset to 1 (kownip is experimental, no production data; the numbered history comments
  were dropped). Any database that still holds `vod_index` rows from an older build must
  have them deleted, or those blobs match again and serve stale data. Bump
  `IndexParserVersion` whenever the reader's output changes from here on.
- **Prevent (guard test dropped by the owner)**: the test that would fail when the reader's
  output changes without a version bump is not being built. The bump stays a manual
  convention, enforced by review.
- **Operators**: document that a stale blob can be dropped with
  `DELETE FROM vod_index WHERE id = ...` (or the whole table; it is only a cache).
- **Reset done; operator note done (2026-10-28)**: `docs/library.md` ("Operating the index")
  covers the `DELETE FROM vod_index` drop and the two version constants. The guard test was
  dropped by the owner, so this item is closed without it.

### B3. Memory-tier cap by bytes (added 2026-10-21; byte cap implemented 2026-10-22)

The in-memory metadata cache is an LRU of 64 entries (`newMetaCache(64)`,
`internal/httpx/cache.go`), no TTL. Since C1 an entry holds only the MP4 `moov`
(tens to hundreds of KB) or the MKV frame tables (24 B/frame: about 2 MB for a
24 min episode, roughly 10 MB for a 2 h film by extrapolation), so the worst case
is about 130 MB (64 episodes) to 600 MB (64 films). Owner decision: 64 entries is
acceptable for now, and that default is unchanged.

- **Implemented**: an optional byte cap on top of the entry cap. `Options.CacheBytes`
  (public) and `Engine.SetCacheBytes` (`internal/httpx/engine.go`) set it; `0` or
  negative means unlimited, which is the default, so existing behaviour is
  unchanged. Sizes come from `Asset.memBytes()`: `Data`, `FrameWindow` and `Moov`
  bytes, 24 B per frame (`unsafe.Sizeof(media.Frame{})`), codec extra data, and
  subtitle documents at a fixed 64 B per cue plus cue tail text and header.
  Eviction takes the LRU tail while over either cap. The entry just inserted is
  never evicted, so one asset above the cap is still served. Byte evictions are
  counted in the existing `evictions` counter.
- **Estimate, not accounting**: slice and map headers, the held `File`, and
  allocator rounding are not counted. The byte total covers live cache entries
  only; retired entries still held by leases are not included.
- **Tests**: `internal/httpx/cache_bytes_test.go` (estimate growth, cap held,
  LRU order, lone oversized entry, zero cap, no double count on replacement, total
  back to zero after invalidate and close, leased eviction closes only on release).
- **Not done**: the full-library RSS touch test and the hit-rate / decode-cost
  measurements. Without those, no cap value is recommended; the default stays
  unlimited.
- **Gate (open)**: RSS stays under the configured cap in a full-library touch test;
  hit rate and decode cost reported. Only the cap mechanics are in place.

### B4. Subtitle extraction from containers (added 2026-10-21)

Today only standalone WebVTT side files are served (`internal/subtitles`, DASH `sub`
and HLS `seg` `.vtt`). Subtitle tracks inside a video file are not read: the MKV
parser skips them and MP4 has no mapping (`internal/mp4/tracks.go`). The media server
will list subtitle choices on the library page (`api.md` `Track.SubtitleFormat`), so
embedded text subtitles should be servable.

- **Scope**: text formats inside MKV (SRT `S_TEXT/UTF8`, ASS/SSA `S_TEXT/ASS`, WebVTT)
  and MP4 (`tx3g`/`mov_text`) converted to WebVTT and served through the existing
  subtitle path. Image-based formats (PGS, VobSub) stay unservable
  (`subtitle_image_based`) until transcode can burn them in (B5/transcoding).
- **Open**: styling for ASS (drop, or map a subset to WebVTT cue settings); character
  encodings other than UTF-8; whether an extraction API (text out, not just a served
  track) is wanted by the media server.
- **Gate**: for each corpus subtitle fixture, cue count, timings and text match an
  independent oracle (`ffmpeg -i f -map 0:s:N -c:s webvtt`); a track listed in
  `MediaInfo` as servable is served with 200 and one marked unservable is refused with
  the matching `Reason`; fuzz target on the new parsers.
- **Not started.** After `Probe` (stage 4), which supplies the track list.

#### B4a. Raw ASS and font attachments for a client-side renderer (decided 2026-10-22, option A)

The WebVTT path drops ASS styling (`\pos`, `\fn`, `\c`, `[V4+ Styles]`, fonts). Decision:
keep the WebVTT renditions as they are and additionally serve the raw script and the
font attachments, so a player can run a libass-based renderer (JASSUB) itself. Styling
is not mapped onto WebVTT (option B rejected) and the engine does not render.

- **Scope**: MKV only. Two routes, under all three prefixes (`/hls/`, `/hlsfmp4/`, `/dash/`):
  `sub-t<N>.ass` (a complete `.ass` file for the embedded `S_TEXT/ASS` or `S_TEXT/SSA`
  track `N`: `CodecPrivate` header, then `Dialogue:` lines rebuilt from the Matroska
  blocks with start/end times and sorted by ReadOrder) and `attachment-<N>` (the payload
  of `Extra.Attachments[N]`, with `Range`, the Matroska MIME type, `Authorizer` applied).
  Neither is listed in any manifest. `Probe` already reports the attachment list.
- **Not in scope**: PGS/image subtitles; burn-in (later, with transcode); a BCP47 to
  ISO 639 mapping (`LanguageIETF`, see below).
- **Gate**: for each corpus MKV with an ASS track, the served `.ass` has the same
  events (start, end, layer, style, text) as `ffmpeg -i f -map 0:s:N -c:s ass`, and its
  header section equals the track's `CodecPrivate`; each served attachment is
  byte-identical to `mkvextract attachments` output; an SRT track, an MP4, a missing
  track and an out-of-range attachment index give 404; `Range` on an attachment gives
  206; the `Authorizer` runs on both routes; `RequestEvent.Kind` is `"subtitle_ass"` /
  `"attachment"`; fuzz target on the Dialogue rebuild; `make ci` green.
- **Decided (2026-10-22)**: the `.ass` is built on demand from the asset's block table
  and held file, not at extraction time, so nothing new is cached and the byte
  accounting is unchanged. `ReadExtra` still runs per request for attachments (a player
  fetching 5 fonts re-parses the extras 5 times); a memo is deferred until that cost
  shows up.
- **Covered since**: warm start (index blob) for `sub-t<N>.ass` and `attachment-<N>`,
  and the `mkvextract` byte check for a font attachment (`warmstart_test.go`,
  `attachment_mkvextract_test.go`; the latter skips without `mkvextract`).
- **Decided: blocks without a duration.** The Matroska reader cannot tell a missing
  `BlockDuration` from an explicit 0 (and a SimpleBlock never has one), so a block with
  `DurationMs <= 0` ends at the start of the next block in playback order (first start
  strictly later than its own; a block sharing its start is skipped). The last such
  block lasts 5000 ms. Blocks with a duration are unchanged and never clamped. The
  tradeoff: a duration-less sign overlapped by a later speech line is cut at the speech
  line's start. The WebVTT path is not changed (it already ends such blocks at the next
  start, but drops a cue whose next start equals its own, and lasts 2 s at the end).
- **Known gaps, separate items**: `LanguageIETF` is ignored, so a non-English track with
  only `LanguageIETF` is labelled English (default `eng` now applies to audio and video
  too, untested); subtitle burn-in via transcode (for PGS and for clients without JASSUB).
- **Done** (routes, builder, tests; `make ci` green 2026-10-22, before the duration
  rule above). Not tested in a real player (JASSUB) yet.

#### B4b. Raw PGS stream for a client-side renderer (requested by moss 2026-10-23; must be addressed eventually)

The media server wants to hand PGS (`S_HDMV/PGS`) tracks to native players (mpv, VLC,
ExoPlayer) and to browser JS renderers. Today `Probe` reports the track with
`subtitle_format: "pgs"` and every request path refuses it with `subtitle_image_based`
(B4a excludes it). Burn-in via transcode is the other delivery path and stays a
separate, later item; this one does not depend on it.

- **Scope**: MKV only. A per-track route under all three prefixes (`/hls/`, `/hlsfmp4/`,
  `/dash/`), by analogy with `sub-t<N>.ass`: for example `sub-t<N>.sup`, returning the
  track as a standard `.sup` PGS file (segments rebuilt from the Matroska blocks with
  PTS/DTS from the block timestamps). The exact name and container format are vod's
  call; moss builds the URL as `path.Join(path.Dir(location), "sub-t<N>.<ext>")` beside
  the manifest, so tell moss what you pick.
- **Rules to match the ASS route**: 404 for a non-PGS track, a missing track, a
  non-MKV container, or a track over the size caps; `Authorizer` applied;
  `RequestEvent.Kind` of its own (for example `"subtitle_pgs"`); not listed in any
  manifest; built on demand, nothing new cached.
- **Probe change**: a PGS track in an MKV stops being `subtitle_image_based` for the
  purposes of this route (it stays refused for the WebVTT/manifest paths). Document
  how `MediaInfo`/`Reason` tells a caller that the raw route works, since moss selects
  tracks from `MediaInfo`.
- **Gate**: the served `.sup` has the same segments (type, PTS) as
  `mkvextract tracks f N:out.sup`, or an equivalent independent oracle, for each corpus
  MKV with a PGS track (add a fixture if none exists); a non-PGS track, an MP4 and a
  missing track give 404; the `Authorizer` runs; fuzz target on the segment rebuild;
  `make ci` green.
- **Decided (2026-10-28): the standard `.sup` with the `PG` header.** The route is
  `sub-t<N>.sup` (N as in `sub-t<N>.ass`), `Content-Type: application/octet-stream`.
  Each segment is written as `"PG"` + PTS (u32 BE, 90 kHz) + DTS (u32 BE) + segment type
  (u8) + payload size (u16 BE) + payload, which is what `mkvextract` writes and what
  libpgs-js, ffmpeg/mpv (`pgssub` demuxer) and ExoPlayer's `.sup` side-loading parse.
  A bare stream is rejected: the Matroska block carries the segments without `PG`/PTS/DTS
  (the timestamp lives in the block), so a bare stream would lose all timing. PTS is the
  block timestamp in 90 kHz ticks (rounded from ms); DTS is 0, as `mkvextract` writes it.
  One Matroska block is one display set: its segments share the block's PTS. A segment
  whose size field overruns the block is dropped with the rest of that block.
- **Decided: how moss tells.** `CanServe`/`Reason` are unchanged: a PGS track is still
  refused with `subtitle_image_based` for the manifest and WebVTT paths. `Track` gains
  `RawSubtitle string` (`json:"raw_subtitle,omitempty"`), set to `"sub-t<N>.sup"` for an
  MKV PGS track (empty otherwise, including PGS in a container the route 404s), so moss
  builds the URL from that name beside the manifest.
- **Gate (written 2026-10-28)**: fixture `avc_aac_pgs.mkv` already exists (`tests/corpus/pgsgen`,
  six packets: three shows, three clears). The test compares the served `.sup` with
  `mkvextract tracks tests/corpus/files/avc_aac_pgs.mkv N:out.sup` byte for byte (skip
  without `mkvextract`), plus a segment-level (type, PTS) parse check that needs no tool.
  The remaining checks are those listed in **Gate** above.
- **Done (2026-10-28)**: `sub-t<N>.sup` serves an MKV PGS track as a standard
  `.sup` (`PG` + PTS u32 BE at 90 kHz + DTS 0 + type u8 + size u16 BE + payload)
  under `/hls/`, `/hlsfmp4/` and `/dash/`, with N the 1-based per-type subtitle
  number (`Content-Type: application/octet-stream`). One Matroska block is one
  display set, so all its segments share the block's PTS; a segment whose size
  overruns the block is dropped with the rest of that block.
  `subtitles.BuildPGSFile` is the pure rebuild; `httpx.SubtitlePGSBody` owns the
  route, the MKV/PGS checks and the same cue/byte caps as the `.ass` route
  (404 for a non-PGS track, a missing track, a non-MKV container or a cap
  overrun). `KindSubtitlePGS` parses the name, `RequestEvent.Kind` is
  `subtitle_pgs`, and `Probe` sets `Track.RawSubtitle` (`sub-t<N>.sup`) for an
  MKV PGS track while `CanServe`/`Reason` stay `subtitle_image_based` for the
  manifest and WebVTT paths. Nothing new is cached: the stream is rebuilt per
  request from the block table and the held `File`, including on a warm start
  from the index blob; the route is in no manifest.
- **Tests (2026-10-28)**: `TestSubtitlePGSBody` (byte-identical to
  `mkvextract tracks tests/corpus/files/avc_aac_pgs.mkv N:out.sup`, plus the
  tool-free segment type/PTS parse and the six display-set times),
  `TestSubtitlePGSRange`, `TestSubtitlePGS404s`, `TestSubtitlePGSAuthorizer`,
  `TestSubtitlePGSNotInManifests`, `TestWarmStartServesSamePGS`,
  `TestParseSubtitlePGSRoute`/`TestParseSubtitlePGSRouteRejects`,
  `TestProbeRawSubtitle`, `FuzzBuildPGSFile`, and the corpus assertion in
  `TestPGSFixtureProbe`. `make ci` green 2026-10-28.
- **Docs (2026-10-28)**: `docs/api.md` §3 (`Track.RawSubtitle`) and §6 ("Raw
  subtitle files", both `.ass` and `.sup`), `docs/library.md` ("Raw subtitle
  files") and the README curl example.
- **Real consumers (2026-10-28)**: tried: ffprobe/ffmpeg (Homebrew) `-f sup`
  demuxer on `avc_aac_pgs.mkv`'s served `sub-t1.sup`: all 24 segments demux,
  stream is `hdmv_pgs_subtitle` 1920x1080, and the six display-set PTS values
  (225000, 450000, 810000, 990000, 1170000, 1305000 ticks = 2.5, 5, 9, 11, 13,
  14.5 s) match. Pinned by `TestSubtitlePGSFFmpegDemux` (skips without
  ffprobe; runs in `go-test`, so in `make ci`). The ffmpeg `hdmv_pgs_subtitle`
  decoder also renders the caption bitmap (checked once by hand through
  `overlay` on a colour source, on mkvextract's byte-identical file). Not
  tried: caption on/off timing through ffmpeg's `overlay` (sub2video showed the
  first caption early, so it is not a reliable timing oracle), mpv (not
  installed), VLC (installed, not driven), libpgs-js, ExoPlayer, JASSUB-style
  browser renderers. The `.sup` route is therefore verified against ffmpeg's
  parser only, not played in a player.

### B5. Thumbnails (added 2026-10-21; undecided whether it belongs in vod)

No thumbnail support exists: the reference's JPEG-GOP thumbnails are disabled in this
configuration (section B table) and the code has only an unused request-class
constant. Producing an image needs a video decoder, which a remuxer does not have.

- **Decision needed first**: does vod own thumbnails (a thumbnail is a frame from the
  video) or does the media server run its own tool? It depends on the transcoding
  work, which will bring a decoder anyway. Related, cheaper building block that
  already exists: the I-frame playlist (`iframes`) lists keyframe positions, usable
  for scrub previews; keyframe timestamps could be added to `MediaInfo`.
- **Gate (once decided)**: a frame at timestamp T matches an `ffmpeg` extract within
  a stated tolerance, for H.264 and HEVC corpus files; bounded `ReadAt` bytes per
  thumbnail through `File` (the keyframe plus its dependencies, not the file).
- **Not started.**

### B6. Transcoding (decided 2026-10-23, requested by moss; vod owns the encoder)

`Verdict.Mode` already allows `"transcode"` but it is never returned. Decision: vod runs
the encoder itself (ffmpeg or equivalent); the media server decides policy (quality
preset, when to fall back from remux) and never runs an encoder. Software H.264 first;
hardware acceleration (VideoToolbox, VAAPI, NVENC) is a priority but comes after.

- **API**: an optional transcode spec on `Target` (output video codec, max height, max
  bitrate, subtitle track to burn in). `CanServe` returns `Mode "transcode"` with
  per-track reasons, for example a PGS track that is `subtitle_image_based` today and
  OK with burn-in. Capability entries say which transcodes exist, so the media server
  hard-codes none. `Location` encodes the spec in the URL tokens, so cache keys and
  signed links stay consistent; the link token still binds only the file id.
- **Streaming**: segments are produced on demand. The playlist lists every segment up
  front (duration is known), and a seek starts the encoder at that segment.
- **Resources**: idle-session teardown when a client stops fetching; hooks for session
  start and end (the media server enforces a concurrent-transcode cap from them);
  a cache size cap with eviction for transcoded segments.
- **Failure**: an encoder that dies mid-stream returns a 5xx on the next segment and a
  hook event; the client retries. No stream repair.
- **Depends on / unlocks**: B5 thumbnails (a decoder arrives with this), burn-in of
  image-based subtitles (B4b is the non-transcode alternative for PGS).
- **Designed 2026-10-23**: `docs/plans/b6-transcoding.md`. ffmpeg runs as a subprocess
  (no cgo). It reads the source through a loopback Range server backed by `File` and
  uploads each finished segment back to vod over the same loopback server (HTTP PUT);
  vod caches segments on disk or in memory (one server-wide setting), never keeps them. Segments
  sit on a fixed grid with forced keyframes, and output timestamps are media time + 10 s,
  so runs restarted at a seek splice exactly. v1 is H.264/AAC over HLS+MPEG-TS, with PGS
  and VobSub burn-in. HDR sources are refused (this ffmpeg build cannot tone-map). fMP4,
  DASH and hardware encoders come in Phase 3.
- **Gate** (measured details in the plan, §9):
  - TG1: hls.js plays a `-q` stream for avc_aac.mp4, hevc_aac.mp4, avc_ac3.mp4,
    vp9_opus.mkv and the real-world fixture (vod-test group HT).
  - TG2: burned-in PGS against an `ffmpeg` overlay: PSNR ≥ 30 dB on the whole frame
    and ≥ 25 dB on the subtitle box.
  - TG3: a cold seek to segment K: first video PTS = 10 s + K·D ± 1 ms, one keyframe
    and it comes first, first frame PSNR ≥ 35 dB against an `ffmpeg -ss` extract;
    splicing a restarted run matches within 1 ms (video) and 50 ms (audio).
  - TG4: a client that stops fetching gets an `end` event with reason `idle` within
    IdleTimeout + reap interval + 1 s, and its ffmpeg process is gone.
  - TG5: two clients at the same position share one ffmpeg run; two clients far apart
    each keep their own run; a client that seeks 20 times while cancelling ends with
    at most one run, no 502, and one `end` for every `start`.
  - TG6: a run paused for 120 s resumes on the same ffmpeg process (its input
    connection survives) and serves the next segments.
  - `make check-transcode` fails, rather than skips, without ffmpeg.
- **Status (2026-10-27): the gate is met.** Merged to main: T1 spec, T2 ffargs, T3 proc,
  T4 loopback, T4b store, T5 public API and CanServe rules, T6 session manager, T7 PGS
  fixture, T8 integration (piece C `ContainerIndex` f86eb36, piece A router/handlers/
  engine opener 61836ff, piece B wiring/flags/`MPEGTSOffset` 3a8d577; transcoding is
  on when `Options.Transcode` is set and ffmpeg is detected). `make ci` is green.
  T9 end-to-end gate tests TG2 to TG6 merged (0261b4a; `make check-transcode` green,
  143 s, not part of `ci`); docs written on disk. T10 (B6c, fMP4) merged 9a42d1e.
  Deviations are recorded at the end of `docs/plans/b6-transcoding.md` §12.
  - **TG1 ran green on 2026-10-27** (vod-test group HT on `/hls/`, hls.js 1.7.3, `-q`
    streams, against this branch): HT1 to HT4 over `avc_aac.mp4`, `hevc_aac.mp4`,
    `avc_ac3.mp4`, `vp9_opus.mkv` at `qh480r1000`, plus HT5 (plays) and HT6 (50 % seek) on
    the generated 300 s `long_720p.mp4`: 6 passed, 0 failed, 41 s.
  - **Gap**: no MPEG-TS test plays `real_world_1min.mkv`, which TG1 lists; HT5 and HT6 are
    its stand-in. The real fixture is covered on `/hlsfmp4/` only (HT7, HT8, B6c TG8).
  - B6a, B6b and B6d stay deferred behind their own gates.

#### B6c. HLS+fMP4 transcode output (plan T10; gate written 2026-10-27)

Scope: `-q` on `/hlsfmp4/` (master, media playlist, `init-….mp4`, `seg-N-….m4s`, WebVTT).
H.264/AAC only, software only. DASH and hardware encoders stay out (Phase 3).

- **Measured first** (ffmpeg 8.1, `avc_aac.mp4` 360p, `real_world_1min.mkv` 720p, same flags
  as the MPEG-TS path plus `-hls_segment_type fmp4`):
  - Plain ffmpeg output is **not** splice-safe. Its `init.mp4` differs per run start K
    (the track `elst` holds an empty edit of K·D + 10 s), and the mov muxer rebases every
    run to `tfdt = 0`, so the +10 s offset lives only in the init.
  - `-hls_segment_options movflags=+frag_discont+negative_cts_offsets` fixes both:
    `init.mp4` is **byte-identical** for K = 0, 1, 2 (360p) and K = 0, 3, 14 (720p), carries
    only a no-op edit list entry (`media_time` 0, the same for every K; the test refuses any
    other `media_time`), `tfdt` is absolute (K·D + 10 s), and the first video PTS equals `tfdt`
    (cts of the first sample is 0; later B-frames carry negative cts, `trun` version 1).
  - Timestamps match the MPEG-TS path: 30 fps source, first video PTS 10 + K·4 s exactly,
    one sync sample and it is first; splice against the K = 0 run: video 0.000 ms, audio
    42.7 ms. 23.976 fps source: first PTS 14.004 / 66.014 (the 4 s grid is not a frame
    boundary), splice video 29.7 ms, audio 42.5 ms, **the same numbers as MPEG-TS**.
  - Upload mode (`-method PUT`): `init.mp4` is PUT to `<base>/init.mp4` before the first
    segment, segments to `<base>/seg-N.m4s`.
- **Decisions** (owner, 2026-10-27): the init is cached in tiers, apart from the
  segment cache: memory → database (`Options.IndexDB`/`IndexDialect`, vod owns its table) →
  generate (a run at segment 0 that stops once the init is pinned). The first init of a
  stream is **pinned**: never evicted by the segment cache policy, and a later run whose
  init differs byte for byte ends with an error (502 on the next segment plus an `end`
  event with `Err`), like a dead encoder. Key: stream hash (item id, version, spec, tracks,
  grid) + ffmpeg version + hash of the ffmpeg arguments that do not depend on K. Rows are
  bounded by a TTL and a row cap. With `IndexDB == nil` it is memory only; the library
  never requires a database.
- **Gate**:
  - TG7 Timestamps and splice (real ffmpeg, `StorageDisk` and `StorageMemory`). On
    `avc_aac.mp4` (30 fps) for K in {0, 1, N-1}, request the init and segment K cold: first
    video PTS (`tfdt` + first cts) = 10 + K·D ± 1 ms; exactly one sync sample, and it is
    first; video `tfdt` equals that PTS; first decoded frame PSNR ≥ 35 dB against
    `ffmpeg -ss K·D -i src -frames:v 1` (same scale). Splice: segment K+1 of the run
    started at K against the run started at 0: first video PTS ± 1 ms, first audio PTS
    ± 50 ms. On `real_world_1min.mkv` at 720p the video bounds are one frame period
    (41.71 ms) for both the grid position and the splice, audio ± 50 ms.
  - TG8 Plays. vod-test group HT also runs on `/hlsfmp4/`: hls.js plays
    `master-v1-a1-qh480r1000.m3u8` for `avc_aac.mp4`, `hevc_aac.mp4`, `avc_ac3.mp4`,
    `vp9_opus.mkv`, with the driver's "played" definition (clock advanced ≥ target,
    readyState ≥ 3, no fatal error), plus `real_world_1min.mkv` at 720p and one cold
    start at segment N/2. Fallback if hls.js rejects negative cts offsets: drop
    `negative_cts_offsets` and re-measure; record the new numbers here.
  - TG9 Init stability. The init ffmpeg uploads is byte-identical for runs started at
    K = 0, 1 and N-1; the init the server serves is identical on every request; init from
    one run plus segments from runs started at 0 and at K decode through ffmpeg with no
    error and the expected frame count.
  - TG10 Init cache (session tests with a fake process, and `tests/api` with a real
    engine; each runs against SQLite and, with `VOD_TEST_POSTGRES_DSN`, Postgres):
    (a) restart: a second Manager over the same database serves the same init bytes with no
    process started, and a segment fetched through the first Manager still decodes with
    that init; (b) `IndexDB == nil` falls back to memory only and nothing fails; (c) a run
    that uploads a different init ends with Reason `error`, the next segment request is a
    502, an `end` event carries `Err`, and the pinned init is unchanged; (d) the key
    changes with the ffmpeg version and with the K-independent arguments, so an ffmpeg
    upgrade or a preset change misses the old row; (e) pinned init survives a segment
    cache of one byte; (f) a cold init request starts exactly one run at segment 0 and ends
    it with Reason `init` once the init is pinned, unless a segment request is waiting on
    it; (g) rows older than the TTL and rows past the row cap are removed.
  - TG11 Routes and capabilities. `CanServe` accepts transcode on hls+fmp4 and still
    refuses dash; `Location` spells `hlsfmp4/<id>/master-…-q….m3u8`; the capability matrix
    and `Transcode.Targets` list hls+fmp4; `-q` on `/dash/` stays a 404 with
    `ErrUnsupportedFormat`; master, index, init and segment answer 200 with CORS and the
    right content types; the HLS+MPEG-TS gate (TG1 to TG6) stays green unchanged.
  - `make ci` and `make check-transcode` are green.
- **Done 2026-10-27** on branch `b6-t10-fmp4-transcode`: TG7, TG9, TG10 and TG11 are
  green with `make ci` and `make check-transcode`; TG10's Postgres variants skip without
  `VOD_TEST_POSTGRES_DSN`. TG8 lives in the vod-test repo (branch
  `b6-t10-tg8-hlsfmp4-playback`): hls.js 1.7.3 plays the fMP4 transcode with
  `negative_cts_offsets`, so no fallback to `frag_discont` alone was needed.
- **Continuity gate** (added 2026-10-27, `tests/api/transcode_fmp4_continuity_test.go`, on
  `avc_aac.mp4` and the real-world fixture): consecutive segments of one run join exactly
  (video and audio, read from the `tfdt` and cts in the boxes, not from ffprobe, whose
  mov demuxer shifts timestamps per file). Across two runs (a seek) video is off by up to
  half a frame (−8 ms and −20 ms at 23.976 fps, exact at 30 fps) and audio has a hole of
  29 to 43 ms, inside TG7's 50 ms bound and the same as the MPEG-TS path. Playback
  metrics (dropped frames, rebuffering) are not measured.
- **Fixes found by the gate**:
  - A stopping run stores nothing (`9c5dd7e`). ffmpeg treats SIGTERM as a request to
    finish, so it uploaded the segment it was writing, with a few frames, and vod cached
    it. Probably affects the MPEG-TS path too; not reproduced there.
    **Checked 2026-10-27: it did affect MPEG-TS, and the same fix covers it.** The
    `stopping` guard in `segmentUpload` sits above the fMP4 branch, so it is shared.
    `TestSegmentUploadStoppingRunMPEGTS` (session, fake process) and
    `TestTranscodeMPEGTSPartialSegmentDiscarded` (`tests/api/transcode_stop_test.go`, real
    ffmpeg, runs under `make check-transcode`; 1 s grid, `MaxAhead` 1, idle reap) pin it.
    With the guard disabled the real-ffmpeg test failed in 3 of 3 runs (segment 4 held 14,
    15 and 17 video packets against 30, and lasted 0.5 s against 1.0 s); with it, it passes.
  - A segment upload waits for an init upload already in flight (`020311b`). ffmpeg opens
    the first segment's PUT while the init's is still open, and under CPU load the
    segment handler could win and fail the run with "segment before init" (502).
- **Closed 2026-10-27**: TG10's Postgres variants ran against PostgreSQL 16.15 (a throwaway
  `postgres:16` container, `VOD_TEST_POSTGRES_DSN` set), none skipped:
  `TestStoreContract/SQL/Postgres` (7 of 7 subtests) and
  `TestTranscodeTG10InitCacheRestartPostgres`. TG8 ran green against this branch from the
  vod-test branch `b6-t10-tg8-hlsfmp4-playback` (8b47c30, a fast-forward of vod-test
  `main`): HT1F to HT4F, HT5F, HT6F, HT7 and HT8, 8 of 8 passed, including
  `real_world_1min.mkv` at `qh720r0` (HT7 plays, HT8 seeks to 50 %). The vod-test branch
  is still not merged into vod-test `main` (its checkout has uncommitted edits).

#### B6d. DASH transcode output (deferred 2026-10-27)

Serve `-q` transcodes over `/dash/`: separate video and audio fMP4 representations from one
ffmpeg process (two `-f hls` outputs, reusing the B6c init cache and movflags),
`presentationTimeOffset` = 10 s × timescale.

- **Open decision**: `/dash/` URLs carry no packager (G11). Decide how the transcode spec
  rides in the URL and how `CanServe`/`Location` name the target.
- **Decided 2026-10-27 (owner): Option A**, the `-q` token on `/dash/` artifacts. When the
  item starts, first read the `/dash/` route parser to confirm its token parsing is not
  entangled with remux; if it is, bring it back to the owner before falling back to B.
- **Proposal for the open decision** (drafted 2026-10-27; the owner picked A):
  the transcode output is always H.264/AAC in fMP4, so the one thing G11 cannot tell
  apart (`dash+webm` vs `dash+fmp4`) does not exist for a transcode: a `-q` stream has no
  packager choice to make. The question is only where the spec goes.
  - **Option A: the `-q` token on `/dash/` artifacts, as on `/hls/` and `/hlsfmp4/`.**
    `Location` spells `dash/<id>/manifest-v1-a2-qh720r3000.mpd`; the MPD's
    representation URLs (`init-…`, `seg-N-…`) carry the same tokens, so every URL is
    self-describing and cache keys stay the same shape as B6c's. `CanServe` accepts
    `Target{dash, fmp4, Transcode}` and keeps refusing `dash+webm` and `dash+mpegts` with
    a transcode (the G11 cell stays refused, correct per the mapping). A `-q` token on
    `/dash/` stops being a 404 `ErrUnsupportedFormat` when transcoding is on; with it off
    it stays that 404. Cost: the dash handler grows a token parser and the 404 test in
    TG11 changes; the packager-blind handler is unchanged for remux.
  - **Option B: a separate location for transcodes** (for example `/dashq/<id>/…`, like
    `/hlsfmp4/` next to `/hls/`), so the remux `/dash/` handler never sees a `-q`
    request. Cost: a new route, CORS and content-type tables, a second capability
    spelling, and a `Location` that picks the prefix from `Transcode != nil`; the
    benefit is that a bug in transcode handling cannot reach the remux path.
  - **Recommendation: A.** It follows what B6c did (one token grammar, `api.md` §Transcode
    URLs extended by one column), keeps G11 closed by design, and adds no route. B only
    pays off if the dash handler's token parsing turns out to be entangled with remux;
    check that first (read the `/dash/` route parser) before choosing.
  - Either way, TG-D4 below covers the 404s and `CanServe` rows; add one case per
    option's spelling when the item starts. This does not start B6d: the gate below is
    still unwritten as tests.
- **Gate to start**: TG-D1 dash.js plays a `-q` stream for `avc_aac.mp4`, `hevc_aac.mp4` and
  the real-world fixture; TG-D2 seek splice per representation, same tolerances as B6c;
  TG-D3 audio and video representations stay in sync after a seek (presentation offset
  check); TG-D4 `CanServe`, capability rows and 404s for dash+mpegts unchanged.
- **Depends on**: B6c merged.
- **Not started.**

#### B6a. Urgency-based encoder priority (deferred 2026-10-23, decided with the owner)

Give the encoder whose viewer is about to stall more CPU than one that is far ahead:
normal priority while a request waits on it, `nice 10` while it is 20 to 60 s ahead,
paused beyond that (the pause already exists in B6). A time-slicing round-robin
scheduler was considered and rejected: video is real time, so sharing too little CPU
makes every viewer buffer, and the OS already shares CPU between processes.
Admission control (`MaxConcurrent`, 503 when full) is the v1 answer.

- **Why deferred**: priorities only matter when the admitted encoders need more CPU
  than the machine has, which a conservatively set `MaxConcurrent` prevents, and the
  thresholds cannot be tuned without measured encode speeds.
- **Gate to start**: the benchmark harness (C4) shows viewers stalling (a segment
  request waiting longer than its segment duration) while the engine is under
  `MaxConcurrent`.
- **Gate to finish**: in that same benchmark, no stalls at the same load, and no
  regression in the B6 gate.
- **Related, also deferred**: counting only running (not paused) encoders against
  the cap. This lets more viewers in, but paused runs resuming together can
  oversubscribe the CPU; it needs the same measurements.
- **Not started.**

#### B6b. Two-tier transcode segment cache (deferred 2026-10-23)

Keep the newest transcoded segments in RAM and move older ones to disk, instead of
one storage location for all of them. Segments are a cache in both tiers, never kept.

- **Why deferred**: the OS file cache already serves recently written segments from
  RAM, so the gain is only fewer disk writes. That matters on SD cards and slow or
  network disks, and v1's single setting (disk, or RAM for the whole cache) already
  covers those cases.
- **Gate to start**: a measured case where neither single setting works: disk writes
  are a problem, and memory is too small for the whole cache.
- **Not started.**

---

## G. Findings from the 2026-10-21 audits (port behaviour, not yet triaged against the reference)

Measured on the 16 corpus files (`docs/plans/audit-track-selection.md`). None are fixed; each
needs a decision (fix, refuse in `CanServe`, or accept) when stage 5 builds the capability table.

| # | Finding | Evidence | Consequence |
|---|---|---|---|
| G1 | FLAC over HLS/TS: master and `index-a1` advertise `fLaC`, `seg-*.ts` is 404 | `avc_flac.mkv` on `/hls/` | manifest lies; `CanServe` must refuse FLAC for `mpegts` | **FIXED (A1)**: FLAC now selects fMP4 on /hls/ AUTO
| G2 | FLAC over DASH is silently dropped (manifest 200, video only); `manifest-a1.mpd` is 400 | `avc_flac.mkv` on `/dash/` | same | **FIXED (A1)**: DASH serves FLAC
| G3 | DASH masks omit MP3/DTS while `codecInfoFor` supports them | `router.go:177-189` vs `dash/mpd.go:94-108` | table drift | **FIXED (A1)**: DASH masks include MP3/DTS/FLAC
| G4 | `/hls/` is AUTO: HEVC silently becomes fMP4; forced `.ts` HEVC already serves 200 but is not advertised and the iframes playlist is 400 | `hevc_aac.mp4` | `Packager "mpegts"` + HEVC must be refused or TS forced explicitly | **CLOSED BY DESIGN**: CanServe refuses hls+mpegts for HEVC; Location never promises it.
| G5 | Container `IsDefault` is never populated by either demuxer, so HLS `DEFAULT=YES` is always "first audio group" and `MediaInfo.Default` would be wrong | `hls/m3u8.go:67-91`; no assignment to `Tags.IsDefault` | stage 4 (`Default`) and stage 5b (default selection) need it | **FIXED in stage 5b**
| G6 | MKV with an unknown Segment size (pipe-written) is 404 on every protocol | `avc_aac_nocues.mkv`: `mkv_get_file_layout: segment size is unknown` | `Probe` cannot describe such files; the fixture is unservable by design today | **FIXED (a5922dc)**: unknown segment size = to EOF, Duration derived, Cues optional
| G7 | MKV embedded subtitle tracks are invisible (`buildTracks` skips non-A/V) | embedded SRT in MKV: no subtitle in any manifest | B4; `Probe` reports no subtitle track |
| G8 | DASH subtitle MPD says `PT0.000S` and `init-*.mp4` is 500 (`cannot synthesise stsd for media type 2`) | `subs_en.vtt` | **FIXED**: the frameless side-file's duration comes from the last cue end (`PT11.000S`), and DASH init refuses text tracks (400) instead of reaching the MP4 writer. The two remaining conformance cells (`subs_en.vtt\|dash\|fmp4` and `\|webm`) are a **deliberate divergence**, not a bug: `CanServe` refuses them with `ReasonSubtitleOnly` ("the stream target has nothing to play"), while the handler serves a valid subtitle-only MPD. |
| G9 | `master-a2` on a 2-audio file lists a2 only with no `EXT-X-MEDIA`; token order never changes DEFAULT | `avc_aac_2audio.mp4` | per-request default needs the selection plumbed into the master builder (stage 5b) | **FIXED in stage 5b**
| G10 | HEVC fMP4 segments: `baseMediaDecodeTime` steps by 357000 per 4 s of a 90 kHz timebase instead of 360000 (measured tfdt 0, 357000, 717000), so each segment boundary overlaps or leaves a one-frame hole; HLS/DASH repeat a PTS/DTS, hlsfmp4 has a 0.0667 s presentation gap where the source has 0.0333 s | `hevc_aac.mp4` (vod-test `test_c4_segment_timeline`, xfail) | a real timeline defect on HEVC; needs diagnosis (rescale or last-frame duration) before HEVC is advertised in `Capabilities` | **FIXED (c2e16a5)**: tfdt was a presentation time; now the first sample DTS. Verified by vod-test C4 (strict xfail flipped).
| G11 | `/dash/` is packager-blind: it emits the container the file's codecs fit (fMP4 or WebM), so `Target{dash, <other packager>}` still gets a 200 manifest that works; `CanServe` refuses it (correct per the mapping) | any AVC file with `dash`+`webm`; `vp9_opus.*` with `dash`+`fmp4` | decide: make the handler honour the packager (400) or let `Location` choose the packager from the codecs; conformance test lists the 14 cells | **CLOSED BY DESIGN**: no packager in the URL; CanServe refuses a mismatch.

**B4 "handler reads the capability table" (finish-plan) — CLOSED BY DESIGN.** The 21
conformance cells where `CanServe` and the handler disagree are all explained and
accepted, so the handler will not start refusing from the table:

- 17 cells are G11: `/dash/` URLs carry no packager, so the handler cannot tell
  `dash+webm` from `dash+fmp4` for a given file.
- 2 cells are G4: `/hls/` manifest URLs cannot name `mpegts` vs `fmp4`; only the
  `seg-*.ts` vs `seg-*.m4s` names do, so the handler is equally blind.
- 2 cells (`subs_en.vtt|dash|fmp4` and `|webm`) are G8: `CanServe` refuses them
  deliberately with `ReasonSubtitleOnly` ("the stream target has nothing to play"),
  while the handler correctly serves a valid subtitle-only MPD. That is a
  deliberate divergence, not an open bug.

Honouring the table for all of these would require a packager token in the URL (a
URL-grammar change); the owner declined that alternative.

---

## C. Performance and operational cost — deferred by decision (2026-10-20)

Read `docs/request-flow.md` §4 and §10 first; this section is the follow-on.

### C1. Metadata-only cache + range reads (the structural one) — **stage 1 (MP4) DONE 2026-10-20**

Today the port reads the whole file and parses every frame on a cache miss, then
serves samples from RAM. The reference reads metadata only, parses frames bounded
to the request, and pulls bytes through a read-cache planner.

- **Why it matters**: cold-path cost and RSS scale with file size; a file bigger
  than RAM fails on the port where the reference streams it. That is the one
  place where "works the same" can become false (§A is unaffected).
- **Why it is a workstream, not a patch**: the `Asset` shape must split into
  metadata + optional frames; `ReadRequest` must be fed from `os.File.ReadAt`
  instead of a buffer; the MKV reader is the hard half because its frame offsets
  index a parsed buffer (`FrameWindow`), while MP4 offsets are already file
  positions.
- **Seam that makes it possible**: `media.Demuxer.ReadFrames` already returns
  `ErrAgain`/`ReadRequest`; no writer or server API changes.
- **Gate**: all existing byte-level gates unchanged (they must not move), plus a
  large-file test proving service beyond RAM, plus measured cold/warm numbers.
- **Stage 1 (MP4) landed 2026-10-20.** On a cache miss the engine opens the
  file, reads a 64 KiB head and drives `ReadMetadata` with `os.File.ReadAt`
  through its `ReadRequest`s (including the moov-at-end probes), then parses
  frames from `moov` — no media byte is read. The cached asset retains the
  frame tables + the moov (KBs), never `Data`. A segment request opens the
  file, reads one span covering its selected samples (interleaved gaps
  included, the reduced `read_cache` planner) and closes.
  Measured on `avc_aac.mp4` (3,206,152 B, moov at 3,194,382):
  manifest 77,306 B read / 0 sample; cold segment 77,306 + 1,066,308; warm
  segment 0 metadata + 1,074,450 sample; faststart 65,536 head only. Cold
  retained bytes fall from ~3.2 MB to ~34 KB. `TestC1*` in
  `internal/httpx/c1_reads_test.go` pins all four numbers; parity 168/168,
  `check-real` 10/10, `ci` green.
- **Stage 2 (MKV) landed 2026-10-20 for memory, not for reads.** Frames are
  rebased to absolute file positions at parse time (`windowBase + offset`), the
  cached asset holds only the frame tables (`Data`/`FrameWindow` gone), and
  segments serve TS/fMP4/WebM from one span `ReadAt`. Retained bytes fall from
  ~290 MB to KBs on the 277 MB fixture. **A cold MKV parse still reads the whole
  file** (measured: 3,267,053 B for a 3,202,021 B fixture; 290,420,523 B for
  the 290,355,635 B one), so the read objective is not met. Two blockers, each
  with a measured counterexample:
    1. **Per-request small windows change bytes at boundaries.** D1's trailing
       duration falls back to a request-local average when the presentation
       successor is outside the window (tail audio frame tiles 0 vs 21), and
       A5's retime needs the successor past the window end (real fixture frame
       @56952295 tiles 125 vs 42, selection 85 vs 87). The offsets themselves
       are exact; only boundary durations/counts differ.
    2. **Metadata-only manifests change output.** D8's audio extent
       (12031 vs declared 12021) and `BANDWIDTH` (which needs
       `TotalFramesSize`) require Σ aggregates that first-GOP + tail probes
       cannot supply; MKV has no frame-size index outside the clusters.
  Possible ways forward, none free: extend windows with a look-ahead so the
  successor is present and cache the track average/default duration outside the
  window; and either accept a deviation for MKV manifest duration/bitrate or
  keep parsing clusters for manifests. Until one is chosen, a cold MKV request
  reads the file, then serves samples on demand — a memory fix, not a read fix.

### C2. ~~Single-flight parsing~~ — **CLOSED 2026-10-20**

`LoadAsset` parsed outside the cache lock, so N concurrent first-requests parsed
the same file N times. **Fixed** with a hand-rolled single-flight table in
`internal/httpx/engine.go`: the first caller parses, waiters block on the
flight's `done` channel and share its result, errors are shared but never
cached, and entries are removed when the leader finishes. `Engine.LoadCount()`
is the gate instrument; `beforeLoad` is a test-only seam that holds the leader
so error-sharing is deterministic.

`TestSingleFlightOneParse`: 20 concurrent cold loads of one file all receive the
same `*Asset` and `LoadCount()==1`; a warm call leaves it at 1.
`TestSingleFlightErrorShared`: 20 concurrent loads of a missing path all get the
404, `LoadCount()==1`, and a retry re-executes (errors are not cached).
Stable under `go test -race -count=3`.

### C3. ~~`pprof` behind a flag~~ — **DONE 2026-10-20**

`cmd/vod -pprof <addr>` starts the standard `net/http/pprof` endpoints on a
**separate listener**; the content mux never serves them (the server rejects
anything outside `/local/` before routing). Off by default; the main server's
shutdown also stops it.

Evidence: `TestPprofHandlerIsSeparate` (the handler serves `/debug/pprof/` and
`/debug/pprof/cmdline`), `TestPprofNotOnContentMux` (the real serving mux 404s
both), and an end-to-end run: content port 404, pprof port 200.

### C4. Benchmark harness (H8)

Cold/warm x manifest/init/segment x concurrency, ABBA-interleaved, the Go binary in
a container beside `vod-ref` with the same `--cpus`, JSON + table, **no
thresholds, not in CI**. This is what makes C1/C2 measurable and stops the
native-vs-container and path-keyed-cache confounds from producing fiction.

### C5. Large-file / memory envelope test

Even without C1: a test that serves a ~1 h file end to end and records RSS turns
the "files that fit in memory" claim into a measured boundary instead of a comment.

### C6. ~~Register D11~~ — **DONE 2026-10-20**

The whole-file read / single-parse choice contradicts plan principles 5 and 6
("not a direct open-file-and-parse path", "partial reads are the normal case"). It
is documented in `engine.go` and nowhere in the deviation register. One paragraph
in PLAN.md §9: what the deviation is, why it was taken, what it costs, and the
seam that reverses it.

**Done:** D11 is now in PLAN.md §9 with its cost and the C6 pointer, so the
performance workstream starts from the register rather than from memory.

### C7. Logging through the embedder's logger, at levels (added 2026-10-27, owner intent)

Intent (owner): the project that imports vod passes a logger and sets its level, and vod
emits logs according to that logger. Hooks stay for structured events; they are not the
logging channel.

- **Measured gaps** (b6-followups, 2026-10-27):
  - Every per-request line is `Info`. `vod.go` adapts `Options.Logger` with
    `slog.NewLogLogger(handler, slog.LevelInfo)` so the text of the `*log.Logger` lines
    survives, so a 200, a 404 and a failed body write all log at the same level and an
    embedder cannot hide the first and keep the last (`internal/httpx/server/server.go`).
  - Some lines skip the logger: `internal/httpx/engine.go` (a subtitle track dropped over
    the cue or byte cap, or whose cue payloads failed to read) and
    `internal/httpx/indexwire.go` (index read, encode and write errors) call the global
    `log.Printf`, so `Options.Logger` and its level never apply.
  - The transcode manager logs problems only (`internal/transcode/session`, slog). A run
    start, a normal end and the ffmpeg spawn leave no line; only the `OnTranscode` hook
    sees them. An `error` end keeps just the first stderr line, in `Err`.
  - The `Options.Logger` comment says "startup-level diagnostics and panic reports from
    Hooks", which is out of date.
  - `cmd/vod` builds a plain `log.Logger` and has no level flag.
- **Proposed levels** (to confirm when the item starts): 2xx and 304 requests `Debug`; 4xx
  `Info`; 5xx `Error`; a failed body write `Warn`; transcode run start and a normal end
  `Info`, an `error` end `Warn` with the redacted stderr tail, ffmpeg spawn `Debug`; a
  `reject` (busy) `Info`. Attributes are structured (`slog.Attr`), and no line carries a
  URL token, a storage identifier or a full ffmpeg argument list.
- **Open decision**: the per-request text may change when it becomes structured; anything
  that matches the old text (scripts, tests) breaks. Owner to say whether that is fine.
- **Gate to start**: this entry and the gate below, written. **Gate to finish**:
  - with a capture handler at `Warn`, a full playback session (master, index, segments, a
    Range request, a 404) and a transcode run produce no output, except the 5xx and
    failure cases the test provokes on purpose;
  - at `Debug`, each served segment logs exactly one request line and each transcode run
    logs its start and its end;
  - with the global `log` output set to a buffer, nothing is written to it during
    requests, index reads, subtitle caps or a transcode run (this fails today);
  - a test table pins the status-to-level mapping above;
  - `Options.Logger` documents what it receives; `cmd/vod` takes a `-log-level` flag;
  - `make ci` and `make check-transcode` stay green.
- **Not started.**

---

## D. Coverage debts (harness, not port)

| Debt | Why it exists | Gate |
|---|---|---|
| ~~The fixture sweep never fetches `EXT-X-MAP`~~ — **DONE 2026-10-20** | the verifier *did* fetch the init but `init_track_map` logged a non-200 and returned `{}` without recording a structural error, so `hlsfmp4 avc_flac.mkv` passed while its init returned 500 (A4). `parse_init_segment` is also deliberately lenient, so junk came back as an empty structure | now a structural failure: non-200, unparseable, or a body without brands/`moov`/tracks fails the verdict, for MP4 and WebM. `tests/verifier/test_init_gate.py` (4 unit tests, in `ci` as `check-verifier`) plus an end-to-end proof: a synthetic playlist whose init returns 500 yields `FAILED`/exit 1, the same playlist with a valid init yields `PASSED`/exit 0 |
| AV1 has no fixture | the parser and writers handle AV1 generically; nothing exercises it, so "supports AV1" is untested | one AV1 fixture + frame goldens + a DASH WebM run |
| The corpus is not reproducible, and `make reference` overwrites it (found 2026-10-22) | `make -C tests reference` and `reference-mkv` depend on `corpus`, which re-runs `make_corpus.sh` with the local ffmpeg. ffmpeg does not emit the same bytes twice (muxer timestamps, encoder version), so five fixtures (`avc_aac.mkv`, `avc_aac_nocues.mkv`, `avc_flac.mkv`, `vp9_opus.mkv`, `vp9_opus.mp4`) stopped matching `tests/corpus/files.sha256`. The visible symptoms were a reference container reporting stale files, four `TestHandlerSnapshots` cells (VP9/Opus DASH manifests) and `mkv TestGoldens` failing on sha drift. Building the second image regenerates the corpus again, so the first image never matches the host. Restarting the container does not help | the image builds must not regenerate the corpus: make `reference` and `reference-mkv` depend on the existing files plus a `files.sha256` check (fail if a hash differs), and keep corpus generation an explicit `make corpus`. Then either pin the ffmpeg version and strip nondeterministic metadata (`-fflags +bitexact -flags:v +bitexact`) so regeneration reproduces the hashes, or ship the pinned files. Proof: `make corpus` twice gives identical `shasum -c` results, and `make reference reference-mkv ci` passes from a clean checkout. **Root cause and decision (2026-10-28, orchestrated investigation):** (1) the three `.mkv` files differ only in muxer metadata (random SegmentUID and DateUTC; recipes 9, 10, 11b, 11c and 13 lack `-fflags +bitexact -map_metadata -1`); (2) the two VP9 files differ because libvpx with default threading is not deterministic even on one machine (`-threads 1` makes it so); decoded audio and the other streams are identical. Because the pinned MKVs embed random UIDs, no deterministic recipe can reproduce them, so determinism means changing bytes, re-pinning `files.sha256` and re-capturing every golden and snapshot that records those bytes. That is a hash change and needs the user's approval, so it is **phase 2, not started**. (3) `bunny_qt.mov` is a user-supplied file: no script generates or downloads it, so it can never be regenerated (`0d395e7` only pins it). **Phase 1 (decided, no hash changes): a verified corpus cache.** The pinned bytes are the corpus; `tests/corpus/files.sha256` is the contract. A fresh worktree gets them by `make -C tests corpus-restore`, which copies from `$VOD_CORPUS_CACHE` (default `~/.cache/kownip-vod/corpus`) and verifies every hash; `make -C tests corpus-cache` fills the cache from a checkout whose corpus verifies. `make corpus` stays an explicit, labelled "regenerates, will not match 5 pins" step. **Gate (written first, must fail before the fix):** in a fresh worktree with no `tests/corpus/files/`, (a) `make corpus-verify` exits non-zero and names each missing or mismatched file and the step that fixes it (`corpus-restore`; `bunny_qt.mov` is named as user-supplied); (b) after `make corpus-restore` it exits 0 with no file from the main checkout copied by hand; (c) `make reference` and `make reference-mkv` run `corpus-verify` and never regenerate; (d) `ci` runs `corpus-verify` first, so `make ci` goes green from the documented steps (README "Fresh checkout"). Phase 2 gate (after approval): `make corpus` twice gives identical `shasum -c`, with the new pins and re-captured goldens listed in the commit. |
| TS byte-equality policy undecided | the differential now compares TS at sample level as well as raw; after M4 we must decide whether raw equality is required or sample equality suffices (as we did for multi-track fMP4) | a written decision + an allow-list entry if the answer is "sample" |
| H2's two skips (`smpte-tt`, mapped-mode master) | the corpus has no such input | fixtures + checks, or a written non-goal |
| H5's `--allow-undecodable-webm` | exists because the *reference's* WebM is broken (D9) | revisit only if the reference is ever fixed |
| ~~L3's 11 differential rows have no allow-list~~ — **DONE 2026-10-20** | they are *deliberate*: 7 multi-track fMP4 rows (one fragment's interleave split differs; samples equivalent), 3 `allkey` rows (D7: we inline SPS/PPS because absent `stss` means all-key), 1 WebM init (D9/D10: the Segment-size byte that makes it decodable). The scoreboard therefore reports L3 as a gap although nothing unexplained remains | implemented as `--allow tests/differential/allow.json`, conditioned on `requires` columns so it cannot mask a regression; the ladder now reads L0-L5 covered with 11 allowed rows |

---

## E. After M4 lands

1. ~~Re-run the parity audit~~ — **done 2026-10-20: 128/128 match** (A2 closed).
2. ~~Fix A1 immediately~~ — **done**.
3. ~~Re-baseline PLAN.md §2.1 and `tests/progress/baseline.json`~~ — **done**;
   rungs L0-L5 covered, 11 differential allowances.
4. Decide the TS byte-equality policy — **still open**, tracked in section D.

## H. Probe (stage 4) known empty fields

- H1: MP4/MKV subtitle format empty (only WebVTT reports "webvtt"); see B4.
- H2: MP4 Title empty (needs hdlr/udta name probe parse).
- H3: edit-list durations not applied (MP4 pre-trim values).
- H4: MKV per-track duration = file duration.
- H5: MKV without Duration (`avc_aac_nocues.mkv`) fails Probe; same root cause as G5.
- H6: VP9 RFC 6381 string is `vp9`, not `vp09.PP.LL.DD`.
- H7: MKV language raw `und`; MKV bitrates are frame-size estimates.

## I. Verified findings (2026-10-22, `docs/plans/gap-verification.md`, measured on main)

| # | Finding | Severity | Fix |
|---|---|---|---|
| I1 | **MKV HDR reads the wrong EBML id**: `IDVideoTransferCharacteristics = 0x55B9` (that is *Range*); TransferCharacteristics is `0x55BA`. `Probe` reports `hdr:""` for every HDR MKV; the unit test encodes the same wrong constant. (Stage 4 error, from a wrong id in audit A.) | annoying (library metadata) | S |
| I2 | **DTS-in-MKV from ffmpeg is unservable**: `A_DTS` requires CodecPrivate, ffmpeg's muxer writes none, so the whole parse fails (404 on every protocol). The capability table advertises DTS. | annoying (DTS is common in movie MKVs) | M | **FIXED (A3)**
| I3 | **CORS preflight**: `OPTIONS` answers 405 with no `Access-Control-Allow-*`; cross-origin clients sending `Authorization` (bearer-header signing) fail the preflight. | annoying for header-token clients | S | **FIXED**: CORS preflight (OPTIONS + Origin + Access-Control-Request-Method) answers 204 before the Authorizer; bare OPTIONS stays 405.
| I4 | **Cold MKV parse peaks at ~2x file size in allocations** (577 MiB RSS for a 277 MiB file; ~3.5 MB live after GC): garbage, not retention, but a 20 GB remux would try to allocate 40 GB. Ties to backlog C1 / B3. | blocker for big files | M-L | **FIXED (A2)**: 588 MB -> 140 MB RSS on the 290 MB file.
| I5 | FLAC over `/hls/` is *silently dropped* from the muxed TS (the listed URIs are 200; only the unlisted `seg-*-a1.ts` are 404). Corrects G1's wording. Measured drift is 20 of 64 cells (not 19 of 60), all in G1/G2/G4/G8/G11. | | |

## J. Reported by the browser tests (vod-test RW10, 2026-10-22; measured in Chrome 156, NOT yet diagnosed)

- J1: `bunny_qt.mov` over DASH is rejected by Chrome's fMP4 demuxer under dash.js ("refuses" in `regression/browser/expectations.json`; see its `notes`). The bytes pass ffprobe/ffmpeg, so this is an MSE-strictness bug (init/fragment layout, QuickTime-specific boxes). Needs a diagnosis against `chrome://media-internals`-level errors. **FIXED (B2)**
- J2: `hevc_aac.mp4` over HLS (hls.js): one non-fatal `fragParsingError` and a reported duration of 23.99 s for a 12 s file (plays). Possible duplicate timeline/`tfdt` or `EXT-X-MAP` issue left after G10; check the hlsfmp4 init/segment timeline in a browser. **FIXED (B2)**: zero-sample traf in the tail fragment.
- J3: AC-3 is not decodable by this Chrome build in MSE, so `avc_ac3.mp4` plays video-only in dash.js and is refused by hls.js. Not a vod bug; the media server's client profile must not offer AC-3 to browsers (note for moss).
