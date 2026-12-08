# TODO

The queue of work that needs doing, in the order to take it. When an item is
done, verified (its gate passes), committed and merged, **delete it from this
file**. Nothing here is history; `git log` is. Not-yet-important work lives in
`docs/backlog.md`. An item needs its gate written before it starts.

## 1. Failing or unproven gates

- [ ] **vod-test suite is not green**: 15 failures, identical on Go and Rust
  (`test_q1`, `test_q2` x6, `test_q7/q10/q11/q12/q14/q17/q18`, one Chrome-version
  test). Cause per the handoff: the suite lags the server (the B8 startup probe
  counts as a viewer run in the fake ffmpeg; `hlsfmp4` transcode master now
  serves 200). Gate: suite green.
- [ ] **`make ci-server` is red** (`hls`/`hlsfmp4 hevc_aac.mp4`, 3000-tick PTS gap)
  and stops before `verify_grammar.py`. Decide fix or registered allowance;
  the target is now `ci-server`.
- [ ] **Parity matrix drift**: `make check-parity` reports 44 differences of 177
  (39 relative vs absolute manifest URIs, 1 `hevc_aac.mp4` fragment body, 5
  subtitle rows). Fix or register each; refresh the stale "128/128" claim in the
  README and `docs/parity-report.md`.
- [ ] **Postgres index store**: run the contract test with `VOD_TEST_POSTGRES_DSN`
  locally; assess the single mutexed connection against moss's workloads.
- [ ] **CI sets no corpus**: `rust.yml` sets neither `VOD_TEST_CORPUS` nor the
  corpus restore, so corpus tests may skip. Make them run and fail loudly.
- [ ] **Corpus reproducibility**: run `corpus-verify`, `corpus-restore` and
  `make ci` from a fresh worktree.
- [ ] **TS byte-equality policy** (D, open since M4): write the decision, add an
  allow-list entry if "sample".

- [ ] **Port the transcode end-to-end gates to Rust**: the Go `tests/api`
  gates TG2-TG11 and HG11 (real ffmpeg, `check-transcode`, `check-transcode-hw`)
  were deleted with the Go code; they were the only real-ffmpeg end-to-end
  transcode tests. Source at git tag `go-final`. Gate: Rust integration tests
  with the same assertions, run by `make -C tests check-transcode`.

- [ ] Read a Cues-path MKV segment once. The segment builder parses the cue window (whole clusters, all tracks),
  then seeks back and reads the frame data again; over a streamed file that is two downloads (NOTLD: 100 MB read
  for a 43 MB segment). Keep the window bytes, or a small byte cache on `FrameWindowReader`. Gate: a counting-reader
  test (bytes read <= window size plus slack); goldens unchanged; `make -C tests ci`.

- [ ] Cue window planner waits on subtitle cues. For a file whose Cues list subtitle tracks, a window's planned read size can reach GBs (NOTLD: ~2.8 GB) because the planner waits for every cued track to reach the end time. Parsing stops early, so only needed bytes are read, but the planner should ignore subtitle cues. Gate: a planner test; goldens unchanged.

## 2. Known defects

- [ ] **Chrome rejects MKV AAC init (`mp4a` samplesize 0)**: an MKV AAC track has no BitDepth, `mkv/reader.rs` `audio_params` takes `bits = 0`, and `mp4/stsd_synth.rs` `write_audio_entry` writes it (as nginx-vod-module does); Chrome's MSE accepts only 8/16/24/32 and fails with `CHUNK_DEMUXER_ERROR_APPEND_FAILED` (S01E24 of The Apothecary Diaries; Safari and ffprobe accept 0). Fix: write 16 when the bit depth is absent (ISO 14496-12 template); DTS keeps its derive path. Gate: a stsd test; Chrome plays the init (MSE); goldens that copy the reference's 0 updated or registered as a deliberate difference.

- [ ] **MKV open-GOP window lead** (branch `fix/mkv-open-gop-lead`, worktree `../kownip-worktrees/mkv-open-gop-lead/vod`; also the cue-mode "video ~83 ms behind audio" after the first GOP): a ranged/window parse (`parse_all` with a range, `read_frames_window`) that starts at an open-GOP key shows the whole window one lead (~83 ms on the real fixture, e.g. 12000/24000/40000 ms) later than the full parse: the window's dts origin is the key's pts, but its leading frames present before it. The raw cue path is not affected. Gate: extend `c1_tests::real_fixture_windows_on_file_timeline` to those starts; goldens unchanged; `make -C tests ci`.



- [ ] **K1 Subtitle-only DASH (G8)**: MPD reports `PT0.000S`, init URL is 500.
  Gate: valid MPD with a working init, or a documented refusal (vod-test xfail G8).
- [ ] **K2 Capability table drift**: a test walks the capability matrix; every
  "ok" cell is served, every refusal refused.
- [ ] **K3 Hooks do not fire for a malformed route.**
- [ ] **K4 QuickTime video sample entries copied raw**: add a QuickTime fixture and
  a Chrome/hls.js playback check.
- [ ] **K6 MKV HEVC parameter sets**: verify the branch
  `fix/hevc-hvcc-parameter-sets` state against the tree; bumps
  `IndexParserVersion` to 3 (clear stale `vod_index` rows when it lands).
- [ ] **Probe empty fields H3-H7**: edit-list durations (MP4), MKV per-track
  duration, MKV without Duration fails Probe, VP9 RFC 6381 string, MKV language
  `und` and estimated bitrates.
- [ ] **moss integration (O28)**: remove the process-lifetime keep-alive in moss;
  update moss gates and docs.

## 3. Missing reference features

Each is optional and each needs its gate written first. Neither the Go code nor
the Rust port has them. Do these after sections 1-3.

- [ ] **TTML (`smpte-tt`)**: the reference serves
  `dash/subs_en.vtt/fragment-N-x3.ttml` as 200 `video/mp4`; the port answers 404
  (`crates/vod/src/httpx/server.rs:472`, route `KindDASHTTML`). Gate: cue timing
  from the verifier and byte-identical to the reference (9 rows in
  `SUBTITLE_SHAPES`, `tests/parity/probe_matrix.py`; H2 stops skipping the form).
- [ ] **AES-128 HLS**: key route and TS encryption (`hls/index.rs:28` refuses
  today). Gate: decrypt-and-compare against the reference, which first needs a
  reference container configured with a key.
- [ ] **Thumbnails (JPEG GOP)**: needs a decoder and a decision whether vod owns
  them (the ffmpeg route from transcode, or the I-frame playlist for scrub
  previews). The reference has it disabled. Gate once decided: a frame at T matches
  an ffmpeg extract within a stated tolerance for H.264 and HEVC, with bounded
  `ReadAt` bytes.
- [ ] **ABR / multi-sequence (`-s`)**: reverse the `CONTEXT.md` §8 non-goal in
  writing first, and design how renditions are produced and chosen. Gate:
  multi-sequence playlists byte-identical to the reference.

## 4. Optimization report items (agreed 2026-12-08)

Spec: the section with the same id in `optimizations.md`, or in `optimizations-ext.md` for the `-X` ids (local files). Read
the decision line under its heading first. Each item also gets its entry in `kownip/docs/`. Take the items in this order.
"Playback gate": goldens byte-identical, `make -C tests ci`, and moss `make check` when the API that moss uses changes.

**After these items, vod becomes part of moss.** How is decided in a design review first: item **VM1** in `moss/TODO.md`. Until
then vod stays its own repo. Do not add features for stand-alone use.

- [ ] **V-C1. Enforce seven limits that nothing reads** (Opus). Compare each with nginx-vod-module in `reference/`: enforce it
  where nginx does, or delete it if nginx does not use it. Gate: one test just over each enforced limit; `make -C tests ci`;
  if a golden breaks, stop and report.
  Branch: perf/optimization-high, worktree: /Users/littlerandom/development/kownip-worktrees/optimization-high/vod
  Status: committed on the branch (f00ad2e) and reviewed, 2026-12-08. One constant is used now and six are deleted: they belong
  to nginx features that vod does not have. Before the merge: `make -C tests ci` with the Docker
  reference servers, a Linux build, and moss `make check` against this branch.
- [ ] **V-P1-1. Stop checking on ffmpeg 200 times a second** (Opus). `poll` with a wake pipe in `read_stderr`. Gate:
  `cargo test transcode::proc`, with a new test that counts the wake-ups of a silent helper; `make -C tests ci`.
  Branch: perf/optimization-high, worktree: /Users/littlerandom/development/kownip-worktrees/optimization-high/vod
  Status: committed on the branch (12d0d89) and reviewed, 2026-12-08. Before the merge: `make -C tests ci` with the Docker
  reference servers, a Linux build, and moss `make check` against this branch.
- [ ] **V-P1-2. Wait for ffmpeg in one way, not three** (Opus). One `run_child` helper. Gate:
  `cargo test` for `transcode::hw`, `transcode::ffargs` and `transcode::proc`; a helper that never ends, cancelled after 50 ms,
  returns within 500 ms and leaves no zombie.
  Branch: perf/optimization-high, worktree: /Users/littlerandom/development/kownip-worktrees/optimization-high/vod
  Status: committed on the branch (f08484f) and reviewed, 2026-12-08. Before the merge: `make -C tests ci` with the Docker
  reference servers, a Linux build, and moss `make check` against this branch.
- [ ] **V-P1-3. One writer for MKV indexes** (Opus). One queue and one thread per engine, not one or two threads per file. Gate:
  `cargo test` for `httpx::index` and `httpx::event`; a test that shutdown waits for every save; `make -C tests ci`.
  Branch: perf/optimization-high, worktree: /Users/littlerandom/development/kownip-worktrees/optimization-high/vod
  Status: committed on the branch (6eebf9d) and reviewed, 2026-12-08. Before the merge: `make -C tests ci` with the Docker
  reference servers, a Linux build, and moss `make check` against this branch.
- [ ] **V-L1. Long files do not play** (Opus). Found 2026-12-08 during V-C1; approved the same day, with V-X5. vod refuses a file when one track has
  more than 1,048,576 frames (`httpx/container.rs`, `max_frame_count`). A generated 10-hour MP4 with normal 48 kHz AAC sound got a
  404 for its playlists; the limit is about 6 h 12 min for such sound. MKV files under 256 MiB or without an index have the same
  limit per track (read in the code, not tested). `main` has it too. nginx-vod-module has the same default, but there it is a
  setting (`vod_max_frame_count`). Proposal: limit by the memory a file needs, or by what its size can hold, not by a fixed
  count. This touches V-X5, which limits allocations by the remaining file size. Gate: a 10-hour MP4 plays; memory for it
  measured; a broken file that claims billions of frames is still refused; playback gate.
- [ ] **V-L2. Compressed MKV tracks come out broken** (Opus). Found 2026-12-08 during V-C3; approved the same day, after V-C3. vod never reads an MKV
  track's ContentEncodings. Video with zlib or header stripping does not decode when it is copied (tested), and a zlib SRT subtitle
  is sent as raw zlib bytes (tested). A transcode of the same file works. `main` has it too. Proposal: undo both kinds of
  compression for video, audio and subtitles, and raise `INDEX_PARSER_VERSION`. Gate: tests for each kind and track type, PGS and
  VobSub too; a size limit for the unpacked data; playback gate. Test files: see V-C3 in `optimizations.md`.
- [ ] **V-X7. Replace the stand-alone server with a small test server** (Opus). Changed 2026-12-08: vod has no use without moss, so
  this is a test tool, not a product. It turns each request into the `api::Engine` call that moss makes, and keeps only the
  options that the goldens and `vod-test` need. Delete the old request handling in `main.rs` and `transport.rs`, and the tests
  that check only the stand-alone product (signals, usage text, pprof, log level). V-P2-1 and V-P2-4 are dropped with it.
  Gate: goldens byte-identical on the old and the new server before the old one goes; `vod-test` gives the same results, apart
  from a written list of deleted stand-alone tests.
- [ ] **V-P1-4, first part. Delete the reader for web addresses** (Sonnet). `source/httpfile/`, `api::open_url` and the
  dependencies only they use. moss never calls them. Its `gourl` step in V-X1 goes too. Gate: playback gate; moss `make check`.
  Branch: perf/optimization-high, worktree: /Users/littlerandom/development/kownip-worktrees/optimization-high/vod
  Status: committed on the branch (9c4e08f) and reviewed, 2026-12-08: 10,163 lines and 77 packages gone, the program is 12% smaller.
  Before the merge: `make -C tests ci` with the Docker reference servers, a Linux build, and moss `make check` against this branch.
- [ ] **V-X1. Retire the Go-emulation layer** (Opus). Approved 2026-12-04. One sub-module per commit, each with its paired
  moss commit. The server and `gourl` steps are gone (V-X7, V-P1-4). Gate: the gate of each step in the report; playback gate.
- [ ] **V-P2-3. Turn overflow checks on** (Opus). Part of V-X5, after V-X1. It must be done before vod can be a module of
  moss: Cargo sets overflow checks per package. An intended wrap becomes `wrapping_*`; a real fault on bad input becomes a
  parse error. Remove the setting from vod's profiles and from moss's profile for vod. Gate: playback gate; `cargo test` in
  moss.
- [ ] **V-X5. Protect vod against broken video files** (Opus). After V-X1. V-P2-3 is its first step, above. Fuzz targets for
  the `cmvd` inflate, the request path and WebVTT/SRT; allocations limited by the remaining file size; a CI job that runs
  every target for 60 s. Gate: every target runs with no panic inside `-rss_limit_mb=512`; playback gate.
- [ ] **V-X2. Use moss's background threads, and pass the request explicitly** (Opus). After V-X1. Includes V-P2-5 (no
  thread-local) and the second part of V-P1-4 (the loopback server for ffmpeg runs on moss's runtime). Parsers stay
  synchronous. Gate: the cancel and source-failure tests; a viewer that closes in the middle of a read stops the read;
  playback gate.
- [ ] **V-X6. moss stores the MKV indexes** (Opus). One change with the index part of moss M-X2. After V-X1. Implement `IndexStore`
  on moss's `Db`, delete `database.rs` and vod's own SQLite and Postgres code, use standard compression, and remove the indexes
  of deleted files. Gate: the index store tests on SQLite and Postgres; cold start and seek times before and after; playback
  gate.
- [ ] **V-P2-7. Build each segment with less work** (Opus). Gate: playback gate; one TS segment timed before and after.
- [ ] **V-X4. Send a segment while it is still being built** (Opus). After V-P2-7, paired with moss M-X9. For every video that plays
  without conversion, not only Usenet. An error after the first bytes ends the connection. Gate: playback gate; range requests
  still work; time to the first byte before and after.
  The code and the checks with files on disk can go ahead. The Usenet measurement waits until the user is home (2026-12-08).
- [ ] **V-P2-2. Find converted segments faster** (Sonnet). With **V-P2-6**, which uses the same method for the noted file types.
  Gate: `cargo test` for `transcode::store`, `transcode::initcache` and `httpx::index`; the eviction order does not change.
  Branch: perf/optimization-high, worktree: /Users/littlerandom/development/kownip-worktrees/optimization-high/vod
  Status: committed on the branch (ee4936b, with V-P2-6) and reviewed, 2026-12-08. Before the merge: `make -C tests ci` with the
  Docker reference servers, a Linux build, and moss `make check` against this branch.
- [ ] **V-C3. Check what vod does with copy-protected video** (Opus). Also delete the fields that nothing reads. If vod serves a
  protected track as if it were clear, report it. Gate: compared with nginx-vod-module; playback gate.
  Branch: perf/optimization-high, worktree: /Users/littlerandom/development/kownip-worktrees/optimization-high/vod
  Status: checked 2026-12-08. vod does serve some protected tracks as if they were clear (some MP4, every encrypted MKV). The findings and
  the fix plan are in `optimizations.md`, V-C3. Approved 2026-12-08: refuse the whole file with a clear error. The fix is not started.
- [ ] **V-C4. Check 42 functions that only tests use** (Opus). Connect each one where nginx-vod-module uses it, or delete it. Look at
  the limit checks in `media/limits.rs` first. Gate: a test for each one connected; report any golden that changes; playback
  gate.
- [ ] **V-C2. Delete the unused parts** (Sonnet). With **V-P3-1** (compiler warnings back on). After V-X1 and V-C4; count the
  77 again first, because earlier items delete some. Gate: clippy with `-D warnings` and no allows for all of vod; playback
  gate.
- [ ] **V-P3-4. Small tidy-ups** (Sonnet). Its `database.rs` point is done by V-X6. Gate: playback gate.
- [ ] **V-P3-3. Split the longest files** (Sonnet). Only three are left: `transcode/session.rs`, `httpx/bodies.rs` and
  `transcode/loopback.rs`. Moves only. Gate: playback gate after each file.
- [ ] **V-P3-2. Remove needless comments** (Sonnet). Last. Gate: `cargo doc --no-deps` has no broken links; a review of every change;
  playback gate.
- [ ] **V-X3. One supervisor for helper programs** (Opus). Waits for the design of VM1, which decides where the shared code
  lives. Also after moss M-X1, V-P1-1 and V-P1-2. vod and intro detection both use it. Keep one long-lived thread that starts
  the programs (Linux `PDEATHSIG`). Gate: tests with a program that hangs, one that ignores a stop, one that starts others and
  one that prints a lot; playback gate.
