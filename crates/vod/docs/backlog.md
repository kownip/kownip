# Backlog — work deliberately deferred

Everything here is known, measured and **not being worked on**. Each item carries
why it matters, what evidence exists, roughly what it costs, and the gate that
would let us call it done. Nothing in this file is a wish — every entry traces to
something we ran.

Rules that apply to every entry:

- **No item starts without its gate.** A backlog item that cannot be verified is
  not ready to start; write the gate first.
- **Performance work starts only after D11 is registered.** D11 is registered (PLAN.md §9):
  the port's read strategy contradicts two of the plan's own design principles, and that
  exception is on record before anything is optimised around it.
- **Parity means behaviour, not speed.** Items in §A change what a client can
  fetch or receive; items in §C change only cost.

Status as of 2026-10-28: **the parity audit is 128/128**, **M4 (MPEG-TS) has landed**, and
closed items have been pruned from this file (history: `git log -p docs/backlog.md`).

---

## A. Parity gaps — needed for "works like the original"

### A3. Request surface that has never been probed

The parity matrix covers 128 shapes and is honest about them, but these are absent
and therefore **parity is not yet claimed** for them:

| Shape | Status |
|---|---|
| TTML / `smpte-tt` | **probed 2026-10-29, a real gap**: `dash/subs_en.vtt/fragment-N-x3.ttml` is 200 `video/mp4` on the reference (481 B for fragment 1) and 404 on the port (`subtitles are not implemented yet (T9)`). Recorded as 9 rows (`SUBTITLE_SHAPES` in `tests/parity/probe_matrix.py`). The route exists (`KindDASHTTML`, `internal/httpx/router.go`) and the handler is a stub that answers 404. This is feature work: B table, TTML row. H2 still skips the form |
| `encryption.key` with a key configured | probed only with no key (both 400); untested with encryption enabled. Cannot be probed until a reference container runs with encryption configured |

- **Cost**: small for the probes (add them to `tests/parity/probe_matrix.py`),
  medium for anything that turns out to need real work.
- **Gate**: every row either matches the reference or is explicitly registered as
  a non-goal with a reason.
- **Side finding (2026-10-29)**: `make check-parity` against the current port reports 44
  differences of 177. 39 are on the original rows: the port emits relative URIs in HLS and DASH
  manifests where the reference emits absolute ones, and one `hevc_aac.mp4` fragment
  (`fragment-1-i1-v1-x3.m4s`) differs in body at the same length. The "128/128" figure in
  `docs/parity-report.md` and the README predates this and is stale (the matrix had 168 rows
  before this change). The other 5 differences are new subtitle rows: 3 TTML
  fragments (404 vs 200, see the table), plus the text-only MPD and the HLS subtitle playlist
  (URL style, as above).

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

Landed: `Probe` reports the Matroska extras (title, tags, chapters, attachments), and
`Engine.ReadAttachment` returns attachment bytes by `ReadAt`.

Not done (out of scope by the B1 design): the Colour, Projection and ContentEncodings
elements; MP4 metadata; an mkvmerge-based oracle (mkvtoolnix is not installed, so ffprobe
is the oracle). Tags that target a chapter, edition or attachment keep `TrackNumber` 0 and
are not filed under a track.

### B2. Persistent index cache in a database (added 2026-10-21, **HIGH priority**: goal is one cold parse per .mkv version)

**Done as stage 4b (see the root `docs/vod-engine-library.md`), which holds the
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
  2-4 GB. Decode time is measured below.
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
  were dropped). Both are now 2 (B6 T8, `ContainerIndex`; `internal/httpx/indexblob.go`). Any database that still holds `vod_index` rows from an older build must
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

Landed (see the entries below): standalone WebVTT, MKV text tracks and MP4 `mov_text` are served. The media server
lists subtitle choices on the library page (`api.md` `Track.SubtitleFormat`), so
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
- **Landed** (design: root `docs/vod-embedded-subtitles.md`). MKV text tracks (SRT, ASS, SSA)
  are converted to WebVTT at load (`internal/httpx/subtitles.go`, `internal/mkv/mkv.go`), MP4
  `tx3g`/`mov_text` is converted (`internal/mp4`, fixture `avc_aac_movtext.mp4`), and `Probe`
  reports `SubtitleFormat` (`probe.go`). Checked 2026-10-29 by reading the code only; the oracle
  and fuzz gate above were not re-run.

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
- **Done** (routes, builder, tests; `make ci` green 2026-10-22). Not tested in a real player (JASSUB) yet.

#### B4b. Raw PGS stream for a client-side renderer (requested by moss 2026-10-23; route done 2026-10-28)

Done: `sub-t<N>.sup` serves an MKV PGS track as a standard `.sup` under `/hls/`, `/hlsfmp4/` and
`/dash/` (`docs/api.md` §6; `Track.RawSubtitle` in §3). Its bytes match `mkvextract` output and it
demuxes in ffmpeg's `-f sup` demuxer. It has not been played in a player.

Real consumers not tried:

- mpv (not installed), VLC (installed, not driven), libpgs-js, ExoPlayer.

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
- **Designed 2026-10-23**: `docs/vod-transcoding.md` in the kownip root docs. ffmpeg runs as a subprocess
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
- **Status (2026-10-27): the gate is met and merged to main.** `make ci` and `make check-transcode`
  are green; the design and deviations are in the root `docs/vod-transcoding.md`.
  - **TG1 ran green on 2026-10-27** (vod-test group HT on `/hls/`, hls.js 1.7.3, `-q` streams):
    6 passed, 0 failed.
  - **Gap**: no MPEG-TS test plays `real_world_1min.mkv`, which TG1 lists; HT5 and HT6 are its
    stand-in. The real fixture is covered on `/hlsfmp4/` only (HT7, HT8).
  - B6a, B6b and B6d stay deferred behind their own gates.

#### B6c. HLS+fMP4 transcode output (closed 2026-10-27)

Shipped: `-q` on `/hlsfmp4/` for H.264/AAC, software only, with the init cache (memory, then database,
then generate); gates TG7 to TG11 are green.
Known gap: playback metrics (dropped frames, rebuffering) are not measured.
Details and measurements: root `docs/vod-transcoding.md`.

#### B6d. DASH transcode output (deferred 2026-10-27)

Serve `-q` transcodes over `/dash/`: separate video and audio fMP4 representations from one
ffmpeg process (two `-f hls` outputs, reusing the B6c init cache and movflags),
`presentationTimeOffset` = 10 s × timescale.

- **Open decision**: `/dash/` URLs carry no packager (by design; `CanServe` refuses a mismatch). Decide how the transcode spec
  rides in the URL and how `CanServe`/`Location` name the target.
- **Decided 2026-10-27 (owner): Option A**, the `-q` token on `/dash/` artifacts. When the
  item starts, first read the `/dash/` route parser to confirm its token parsing is not
  entangled with remux; if it is, bring it back to the owner before falling back to B.
- **Proposal for the open decision** (drafted 2026-10-27; the owner picked A):
  the transcode output is always H.264/AAC in fMP4, so the one thing the packager-blind `/dash/` route cannot tell
  apart (`dash+webm` vs `dash+fmp4`) does not exist for a transcode: a `-q` stream has no
  packager choice to make. The question is only where the spec goes.
  - **Option A: the `-q` token on `/dash/` artifacts, as on `/hls/` and `/hlsfmp4/`.**
    `Location` spells `dash/<id>/manifest-v1-a2-qh720r3000.mpd`; the MPD's
    representation URLs (`init-…`, `seg-N-…`) carry the same tokens, so every URL is
    self-describing and cache keys stay the same shape as B6c's. `CanServe` accepts
    `Target{dash, fmp4, Transcode}` and keeps refusing `dash+webm` and `dash+mpegts` with
    a transcode (that packager mismatch stays refused, correct per the mapping). A `-q` token on
    `/dash/` stops being a 404 `ErrUnsupportedFormat` when transcoding is on; with it off
    it stays that 404. Cost: the dash handler grows a token parser and the 404 test in
    TG11 changes; the packager-blind handler is unchanged for remux.
  - **Option B: a separate location for transcodes** (for example `/dashq/<id>/…`, like
    `/hlsfmp4/` next to `/hls/`), so the remux `/dash/` handler never sees a `-q`
    request. Cost: a new route, CORS and content-type tables, a second capability
    spelling, and a `Location` that picks the prefix from `Transcode != nil`; the
    benefit is that a bug in transcode handling cannot reach the remux path.
  - **Recommendation: A.** It follows what B6c did (one token grammar, `api.md` §Transcode
    URLs extended by one column), keeps the no-packager-in-URL design, and adds no route. B only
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

### B7. Audio-only transcode: remux the video, convert one audio track (added 2026-11-09, requested by moss)

Today a file whose selected audio the client cannot decode (DTS, TrueHD, AC-3 outside Safari) can only be served by
`Target.Transcode`, which re-encodes the video to h264 as well (`internal/transcode/ffargs`, always `-c:v libx264`).
That costs CPU and quality to change one track. Wanted: video and subtitles stay on the remux path, and only the
selected audio is converted, served as its own audio rendition in the HLS master (`EXT-X-MEDIA TYPE=AUDIO`).

Evidence (2026-11-09, `docs/audio-only-transcode.md` in the workspace `docs/`): with ffmpeg and AVPlayer, a video-only
remux plus an AAC 5.1 audio playlist cut on its own fixed 6 s grid played, seeked and showed no stalls. A single ffmpeg
run with `-c:v copy` cannot be used: its HLS cut points depend on its start time, so a run restarted at segment K does
not land on the same grid and writes a different `init.mp4`. Audio segments need not line up with the video's.

Status 2026-11-09: slices 1 to 4 are done (`spec/audio.go`, `ffargs/audio.go`, `Target.AudioTranscode` with `CanServe`,
`Location` and `TranscodeCapabilities.AudioOnly`; the `-qa` token in the router, `session.StreamKey.Audio`, and the
server's master, audio index, init and segment handlers in `internal/httpx/server/audio_transcode.go`, with a real-ffmpeg
test on `avc_ac3.mp4`). Still open: the rest of slice 5 (`ffargs/detect.go` requiring the audio encoders), `make -C tests
ci` (not run: it needs the nginx reference in Docker on :8001; `go test ./...` and `go vet ./...` pass), a mid-stream
restart join check, and playback in a real browser. Found on the way: the remux table already refuses DTS on hls+fmp4,
so there is no cheap path today without this item.

Plan, in slices (each lands with its tests; the remux goldens do not change):

1. `internal/transcode/spec`: an `AudioSpec` (codec `aac` or `eac3`, channels, bitrate) with `Validate` and a canonical
   URL token (`qa...`), separate from the video token.
2. `internal/transcode/ffargs`: `BuildAudio`, the argv for an audio-only run (`-vn`, one mapped track, fMP4 HLS).
3. Public API: an audio-transcode field on `Target`, `CanServe` verdicts (the audio track `served` with Mode `transcode`,
   video and subtitles still `remux`), a capabilities row, and `Location`.
4. Serving: a session keyed by the audio token, the router and the master/media playlists that list the rendition.
5. Detection: `ffargs/detect.go` requires the audio encoders it uses.

- **Cost**: medium. Slices 1 to 3 are pure and cheap; slice 4 touches the session manager, router and master builder.
- **Gate (written first)**: (a) token round-trip and rejection tests for `AudioSpec`; (b) ffargs golden tests for the argv at
  start 0 and at start K; (c) `CanServe` for an h264 + DTS file with an audio-transcode target returns OK with video
  `remux` and audio `transcode`, and the same file without it still fails as before; (d) `make -C tests ci` green with the
  remux goldens unchanged; (e) an end-to-end run on an h264 + DTS fixture where the HLS master lists a video playlist and an
  audio rendition and ffprobe of the served segments shows h264 copied and aac with the requested channels; (f) a seek and
  a restart at segment K leave no gap or overlap in the audio timestamps beyond one AAC frame.
- **Open risks**: AAC frame phase differs between a restarted run and a full run, so segments are not byte-identical (the
  init must be); gapless joins are not yet proven with a mid-stream restart; the init cache and fingerprint logic may assume
  video.

**E-AC-3 client compatibility follow-up (2026-11-11).** Add a real E-AC-3 input to the audio-only transcode coverage.
The triggering case is a 4K HDR HEVC file with E-AC-3 5.1 Atmos audio and a client whose profile excludes E-AC-3 but
accepts AAC. In a Chromium-based player, moss returned an E-AC-3 remux after its full-transcode attempt was refused;
HLS.js rejected the manifest. Vod's ability to package E-AC-3 does not mean that the client can decode it. Safari also
failed on this fixture through a master playlist, but the cause of that separate failure has not been established.

- **Gate (written first)**: (a) with a real E-AC-3 source, verify `CanServe` and an end-to-end HLS audio-only transcode
  to AAC, including the served master, init and media segments; probe and decode the result and confirm the video is
  remuxed rather than re-encoded; (b) cover supported channel handling, seek and a mid-stream restart, checking audio
  continuity under B7's existing timestamp gate; (c) exercise E-AC-3 decoder and AAC encoder unavailability and return a
  clear refusal;
  (d) verify actual playback with a client that excludes E-AC-3, recording its profile and result; and (e) pass
  `make -C tests ci` with the required remux goldens intact. Check the current implementation before choosing fixtures or
  changing the existing B7 gates.
- **Moss integration boundary**: vod supplies the audio-only capability and verdict; moss owns client-profile selection.
  Coordinate a moss regression for both successful AAC selection and an unavailable/refused transcode. Moss must not
  silently return E-AC-3 to a client that excluded it. Do not assume the full-video HDR transcode path is available.

Status 2026-11-11 (E-AC-3 follow-up): gate (a) and (b) are covered by `internal/httpx/server/audio_transcode_eac3_test.go`
(HEVC + E-AC-3 5.1 generated with ffmpeg: master has hvc1 and mp4a.40.2 and no ec-3; served init and segments probe as AAC
with 6, 2 and 1 channels and decode clean; the video variant's packets equal the source's; a run restarted at segment 2 has
an init identical to the run from 0 and joins within one AAC frame). Gate (c): `Engine.CanServe` now refuses an audio
conversion as `transcode_unavailable` when the detected ffmpeg lacks the source decoder (`ffargs.Info.CanDecodeAudio`, DTS
is `dca`) or the output encoder; `TranscodeCapabilities.AudioInputs` lists what the build can decode. Moss: `selection`
tries an audio-only AAC target when the profile excludes the selected audio but takes the video, then the full transcode,
and returns `cannot_play` instead of a remux of audio the profile excluded (moss tests in `selection` and `start`).
Gate (d) met 2026-11-12 on Chromium only: real moss (current tree, ffmpeg 8.1) with kow in the Electron Chromium 152
that reports `isTypeSupported` true for HEVC and AAC and false for E-AC-3 and AC-3, on `.content/Cinema 4K/Look Back
(2024)` (4K HDR HEVC, E-AC-3 5.1). Playback start gave `mode: transcode`, `processing: {video: remux, audio:
transcode}` and the `-qaac6r384` URL; the master lists `CODECS="hvc1.2.4.L153.90,mp4a.40.2"` and no `ec-3`; ffprobe saw
AAC LC 6ch plus HEVC Main 10; ffmpeg decoded 20 s of each with no errors; the page's video element played from 7.05 s to
11.05 s with no media error at 3840 px wide. The same file with a profile that lists E-AC-3 stays a remux; with a
profile that excludes HEVC it answers 422 `cannot_play` ("hdr_tonemap_unsupported", this source being HDR). Not
checked: sound actually heard, seeking in the browser, Safari, hls.js alone. The audio rendition keeps the source track's
title ("E-AC-3 Atmos 5.1") although it is AAC now; the separate Safari failure on this fixture is still unexplained. Requesting more channels than the source has is not refused.

Follow-up gaps found 2026-11-12 (audit of other codecs), status 2026-11-12: (i) and (ii) done for the codecs vod can
see: `TestAudioTranscodeSourceCodecs` (`internal/httpx/server/audio_transcode_codecs_test.go`) encodes each source with
real ffmpeg into an H.264 MKV and checks the AAC rendition (probe, clean decode, join within one AAC frame, channels
follow the source) beside a video whose packets are the source's own; AC-3, E-AC-3, DTS (5.1), FLAC, Opus, Vorbis
and MP3 pass. (iii) the `eac3` output codec: `TestAudioTranscodeToEAC3` serves a DTS 5.1 MKV as an E-AC-3 rendition
that probes, decodes and joins within one E-AC-3 frame. Still open: the "video is never audio-converted for non-AAC
outputs" case is untested, and MP4 and WebM sources are covered only for E-AC-3 (MP4).

**Found by that test, done 2026-11-12 (recognise-and-convert): vod's parsers did not recognise TrueHD, PCM, ALAC or MP2
audio.** The MKV codec table had no `A_TRUEHD`, `A_PCM/*`, `A_ALAC` or `A_MPEG/L2`, so such a track was dropped when the
file was opened (404 "the selected audio stream does not exist"; a TrueHD-only Blu-ray remux had no audio track in the
probe). Now the MKV table (and MP4 `alac`, `mlpa`, `ipcm`, `fpcm`) lists them as recognised-only audio: new
`media.CodecTrueHD`, `CodecPCM` (every PCM flavour; probe name `pcm`), `CodecALAC`, `CodecMP2`, appended after
`CodecCEA608` so no existing codec mask changes. No supported-codec mask includes them, so a remux never carries them; the
only way to serve them is the audio-only AAC conversion. `audioConvertInputs` lists `pcm` instead of the `pcm_*` names.
`TestAudioTranscodeSourceCodecs` now converts truehd, pcm_s16le, pcm_s24le, alac, mp2 (MKV) and alac (MP4) like the
other codecs; `make -C tests ci` and `go test ./...` are green with goldens unchanged. `ContainerIndex` counts dropped
tracks too, so `-map 0:<n>` was and stays correct. Packaging these codecs for direct stream is not planned: see
kownip/vod issue 9 (needs research).
Moss-side gaps are in `moss/docs/BACKLOG.md`, "Playback selection".

### B8. Hardware acceleration (decided 2026-11-10; design in `docs/plans/b8-hardware-acceleration.md`)

Encode on the GPU or SoC of the host through ffmpeg, without relaxing the segment grid (B6 D4, TG3). Off by default;
`smart` picks from a probe that really encodes; software is the fallback for every failure; backends we cannot test ship
experimental. The plan has the design, evidence and phases P0 to P7. The encoder is fixed for the life of a stream (mid-stream
switching is GitHub issue #1).

- **Gate (written first)**: HG1 golden argv for every backend x codec x pipeline mode, software goldens unchanged; HG2 probe
  with a fake ffmpeg (usable, failure reasons, `grid_failed`, `New` returns before the probe ends); HG3 per Tier A backend on
  real hardware, TG3 with the backend forced, at 23.976, 25 and 29.97 fps (`make check-transcode-hw HW=<backend>`, fails
  rather than skips); HG4 vod-test HT group with the backend forced, MPEG-TS and fMP4; HG5 fallback (before the first segment:
  one software restart with reason `hw_failed`; after: transcode error and no software run; three failures degrade the
  backend); HG6 `policy.Choose` table tests plus one encoder-sticky-per-stream integration test; HG8 quality (VMAF within 3
  points of libx264 crf 21 at <= 1.3x bytes); HG9 moss settings, report endpoint and session stats; HG10 HDR (P6); HG11 HEVC
  and AV1 output (P7). HG7 is withdrawn. `make -C tests ci` stays green; hardware tests skip in `ci` and fail in
  `check-transcode-hw`.
- **Phases**: P0 measurements, P1 vod plumbing + VideoToolbox, P2 moss, P3 Intel QSV/VAAPI + full pipeline, P4 policy, P5
  experimental backends + `vod hwtest`, P6 HDR, P7 HEVC/AV1.
Status 2026-11-11: P1, P2, P4, P5, P7 built, P3 for VideoToolbox only, P6 built with the positive path unverified (see the plan header). Verified on VideoToolbox only: HG1 to HG3, HG5, HG8 (synthetic clip), HG11 (HEVC). HG4 (HT group, Chrome, backend forced) and HG8 on two real films pass (VideoToolbox default q is now 65); HG10 positive path passes for the zscale chain on jellyfin-ffmpeg. Not met: HG3's 50 ms audio seam on VideoToolbox (plan M5). VAAPI is verified on an Intel Alder Lake host (full gate, HEVC, libplacebo and zscale chains; plan M7). Still unverified: QSV (runtime rejects the encoder on that host), NVENC, AMF, Rockchip, V4L2, AV1, and the OpenCL, QSV and VideoToolbox tone-map chains; `tonemap_vaapi` returns black on that GPU and is rejected by the probe.

## G. Findings from the 2026-10-21 audits (port behaviour, not yet triaged against the reference)

Measured on the 16 corpus files (root `docs/vod-packaging-rules.md`). Resolved rows are pruned
(history in git). No row is open: G7 (MKV embedded subtitle tracks invisible) was closed by B4.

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
- **Stage 1 (MP4) landed 2026-10-20.** The cache keeps the frame tables and `moov`, never `Data`;
  the byte counts are pinned by `TestC1*` in `internal/httpx/c1_reads_test.go`.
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
       the MKV retime (`retimePresentations`) needs the successor past the window end (real fixture frame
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

### C4. Benchmark harness (H8)

Cold/warm x manifest/init/segment x concurrency, ABBA-interleaved, the Go binary in
a container beside `vod-ref` with the same `--cpus`, JSON + table, **no
thresholds, not in CI**. This is what makes C1 measurable and stops the
native-vs-container and path-keyed-cache confounds from producing fiction.

### C5. Large-file / memory envelope test

Even without C1: a test that serves a ~1 h file end to end and records RSS turns
the "files that fit in memory" claim into a measured boundary instead of a comment.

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
- **Landed (2026-10-28)**, merged as `2bb7f44`. One structured `vod: request` line per
  request at the mapped level (`TestRequestLevelMapping`, `TestOneRequestLineAtDebug`,
  `TestDebugLogsOneLinePerSegment`); transcode run lines (`TestTranscodeRunLogLevels`,
  `TestTranscodeErrorEndLogsWarn`, `TestTranscodeBusyLogsInfo`); index and subtitle
  problems are Warn lines through the engine's logger (`SetLogger`, set from
  `Options.Logger`); no non-test `log.Printf` is left; `cmd/vod -log-level`;
  `docs/library.md` has a Logging section. `make ci` and `make check-transcode` green on
  main.
- **Deviations / open**: hook panic lines keep the old text (`TestLoggerIsSlog` pins it);
  the request line carries `id` and `err`, and whether the item id counts as a "storage
  identifier" is the owner's call; the redaction on the transcode stderr tail covers the
  loopback token only, so other paths in ffmpeg output can appear.

### C8. `Engine.Close` times out after a served request (found 2026-10-28; closed 2026-10-29, not a bug)

Reported by the C7 Worker: after one `master` request against a media MKV, `Engine.Close`
waited its full timeout. Reproduced 2026-10-29 and traced to the test, not the library:
`httptest.NewRequest` (and so `httptest.NewRecorder` flows) carries a context that is never
cancelled, so the request's lease is never released and `Close` waits out `CloseTimeout`.
This is the documented behaviour that `TestCloseTimeoutForceCloses` (`tests/api/close_test.go`)
relies on. With a real `httptest.NewServer`, `Close` after the same request took 62 µs and
returned nil.

- **Resolution**: no library change. Tests that call `Close` after a request must use a real
  server or a cancellable request context.

---

## D. Coverage debts (harness, not port)

| Debt | Why it exists | Gate |
|---|---|---|
| AV1 has no fixture | the parser and writers handle AV1 generically; nothing exercises it, so "supports AV1" is untested | one AV1 fixture + frame goldens + a DASH WebM run |
| The corpus is not reproducible, and `make reference` overwrites it (found 2026-10-22) | `make -C tests reference` and `reference-mkv` depend on `corpus`, which re-runs `make_corpus.sh` with the local ffmpeg. ffmpeg does not emit the same bytes twice (muxer timestamps, encoder version), so five fixtures (`avc_aac.mkv`, `avc_aac_nocues.mkv`, `avc_flac.mkv`, `vp9_opus.mkv`, `vp9_opus.mp4`) stopped matching `tests/corpus/files.sha256`. The visible symptoms were a reference container reporting stale files, four `TestHandlerSnapshots` cells (VP9/Opus DASH manifests) and `mkv TestGoldens` failing on sha drift. Building the second image regenerates the corpus again, so the first image never matches the host. Restarting the container does not help | the image builds must not regenerate the corpus: make `reference` and `reference-mkv` depend on the existing files plus a `files.sha256` check (fail if a hash differs), and keep corpus generation an explicit `make corpus`. Then either pin the ffmpeg version and strip nondeterministic metadata (`-fflags +bitexact -flags:v +bitexact`) so regeneration reproduces the hashes, or ship the pinned files. Proof: `make corpus` twice gives identical `shasum -c` results, and `make reference reference-mkv ci` passes from a clean checkout. **Root cause and decision (2026-10-28, orchestrated investigation):** (1) the three `.mkv` files differ only in muxer metadata (random SegmentUID and DateUTC; recipes 9, 10, 11b, 11c and 13 lack `-fflags +bitexact -map_metadata -1`); (2) the two VP9 files differ because libvpx with default threading is not deterministic even on one machine (`-threads 1` makes it so); decoded audio and the other streams are identical. Because the pinned MKVs embed random UIDs, no deterministic recipe can reproduce them, so determinism means changing bytes, re-pinning `files.sha256` and re-capturing every golden and snapshot that records those bytes. That is a hash change and needs the user's approval, so it is **phase 2, not started**. (3) `bunny_qt.mov` is a user-supplied file: no script generates or downloads it, so it can never be regenerated (`0d395e7` only pins it). **Phase 1 (decided, no hash changes): a verified corpus cache. Implemented: `corpus-verify`, `corpus-restore` and `corpus-cache` exist in `tests/Makefile` and `reference` depends on `corpus-verify` (seen 2026-10-29; the fresh-worktree gate was not re-run).** The pinned bytes are the corpus; `tests/corpus/files.sha256` is the contract. A fresh worktree gets them by `make -C tests corpus-restore`, which copies from `$VOD_CORPUS_CACHE` (default `~/.cache/kownip-vod/corpus`) and verifies every hash; `make -C tests corpus-cache` fills the cache from a checkout whose corpus verifies. `make corpus` stays an explicit, labelled "regenerates, will not match 5 pins" step. **Gate (written first, must fail before the fix):** in a fresh worktree with no `tests/corpus/files/`, (a) `make corpus-verify` exits non-zero and names each missing or mismatched file and the step that fixes it (`corpus-restore`; `bunny_qt.mov` is named as user-supplied); (b) after `make corpus-restore` it exits 0 with no file from the main checkout copied by hand; (c) `make reference` and `make reference-mkv` run `corpus-verify` and never regenerate; (d) `ci` runs `corpus-verify` first, so `make ci` goes green from the documented steps (README "Fresh checkout"). Phase 2 gate (after approval): `make corpus` twice gives identical `shasum -c`, with the new pins and re-captured goldens listed in the commit. |
| TS byte-equality policy undecided (open since M4 landed, 2026-10-20) | the differential now compares TS at sample level as well as raw; after M4 we must decide whether raw equality is required or sample equality suffices (as we did for multi-track fMP4) | a written decision + an allow-list entry if the answer is "sample" |
| H2's two skips (`smpte-tt`, mapped-mode master) | the corpus has no such input | fixtures + checks, or a written non-goal |
| H5's `--allow-undecodable-webm` | exists because the *reference's* WebM is broken (D9) | revisit only if the reference is ever fixed |

---

## H. Probe (stage 4) known empty fields

- H1: closed by B4; `Probe` now sets `SubtitleFormat` for embedded tracks (`probe.go`).
- H2: closed; MP4 Title comes from the udta name (`internal/mp4/tracks.go`).
- H3: edit-list durations not applied (MP4 pre-trim values).
- H4: MKV per-track duration = file duration.
- H5: MKV without Duration (`avc_aac_nocues.mkv`) fails Probe.
- H6: VP9 RFC 6381 string is `vp9`, not `vp09.PP.LL.DD`.
- H7: MKV language raw `und`; MKV bitrates are frame-size estimates.

## I. Verified findings (2026-10-22, measured on main)

| # | Finding | Severity | Fix |
|---|---|---|---|
| I1 | **FIXED (found 2026-10-22, verified 2026-10-29)**: MKV HDR read the wrong EBML id (`0x55B9` is *Range*). `IDVideoTransferCharacteristics` is now `0x55BA` (`internal/mkv/mkv.go:51`), and `tests/api/probe_e2e_test.go` builds its fixture from ffmpeg's real muxer output instead of the code's own constant. | was annoying (library metadata) | done |

## J. Reported by the browser tests (vod-test RW10, 2026-10-22; measured in Chrome 156)

- J3: AC-3 is not decodable by this Chrome build in MSE, so `avc_ac3.mp4` plays video-only in dash.js and is refused by hls.js. Not a vod bug; the media server's client profile must not offer AC-3 to browsers (note for moss).

## K. Open items carried over from the retired working plans (2026-11-10)

- K1. **Subtitle-only DASH (G8).** A DASH MPD for a subtitle-only asset reports `PT0.000S` and its init URL is a 500 (`internal/mp4/stsd_synth.go` rejects the subtitle media type; the frame-less track zeroes its duration). Fix it or refuse the manifest. The `vod-test` xfail G8 tracks it. Gate: a subtitle-only DASH request returns either a valid MPD with a working init or a documented refusal.
- K2. **Handler and capability table can drift.** `CanServe` reads one rule table but some handler decisions are made separately. Gate: a test that walks the capability matrix and checks every "ok" cell is served and every refusal is refused by the handler.
- K3. **Hooks do not fire for a malformed route.** A request whose URL fails to parse produces no `RequestEvent`.
- K4. **QuickTime video sample entries are still copied raw** into the init segment (audio was fixed). No corpus fixture exists. Gate: add a QuickTime-flavoured video fixture and a Chrome/hls.js playback check.
- K5. **E1, watch item:** one transient truncated-body failure seen under load, not reproduced in 15+ runs; the server now logs failed body writes.
- K6. **MKV HEVC parameter sets (uncommitted when written).** The tree on branch `fix/hevc-hvcc-parameter-sets` recovers missing HEVC parameter sets from Matroska samples and bumps `IndexParserVersion` to 3. Per B2a, clear stale `vod_index` rows when it lands.
