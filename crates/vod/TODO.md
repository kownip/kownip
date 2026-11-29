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
