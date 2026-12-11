# TODO

The queue of work that needs doing, in the order to take it. When an item is
done, verified (its gate passes), committed and merged, **delete it from this
file**. Nothing here is history; `git log` is. Not-yet-important work lives in
`docs/backlog.md`. An item needs its gate written before it starts.

## 1. Failing or unproven gates

- [ ] **Manual checks owed (from merged work, collected 2026-12-10).**
  - MKV open-GOP window lead: the owner checks Night of the Living Dead in Safari by hand. The old `fix/mkv-open-gop-lead`
    worktree stays until the owner says it may go (its `frames.rs` part was taken over; V09 still waits on the check).
  - V-C1, V-P1-1, V-P1-2, V-P1-3, V-P1-4 (first part), V-P2-2 (with V-P2-6): `make -C tests ci` with the Docker reference
    servers, a Linux build, and moss `make check` against the merged branch.
  - V-L1: a real 24 h file, Linux, Postgres.
  - V-L2: the checks of V-P1-4, and a compressed file from a real library in a browser.
  - V-X7: one green `make -C tests ci` on a quiet machine (`test_orphan_holding_stderr_ends_after_wait_delay` has a 2 s limit and
    fails at a load of 50 or more, also before this change); the 4 Safari timeline tests; a Linux build.
  - V-X5: moss built against it; Linux.
  - V-C3: the checks of V-P1-4.

- [ ] **MR2. Green vod tests before vod moves into moss** (owner, 2026-12-10). Unit U2 of `kownip/docs/monorepo-plan.md` (local).
  Covers the next two items (the vod-test suite and `make ci-server`) and the vod-test half of V-X7. Gate: both suites pass with
  no skipped or loosened test. Branch: fix/vod-tests-green (in vod and in vod-test, the latter from perf/vod-test-server),
  worktrees: /Users/littlerandom/development/kownip-worktrees/vod-tests-green/vod and .../vod-tests-green/vod-test

- [ ] **vod-test suite is not green**: 15 failures, identical on Go and Rust
  (2026-12-09, on perf/vod-test-server: 9 remain: q1, q2 x6, q18, the Chrome-version table; q7, q10, q11, q12, q14, q17 pass after
  V-T1. The Safari test r2 needs Safari quit first: never run it while the owner's Safari is open.)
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
- [x] **TS byte-equality policy** (D, open since M4). Decided 2026-12-09 (owner, decision session):
  parity with nginx-vod-module is no longer a goal, for TS or anything else. Owner's words: "I think VOD is
  in a position where it no longer needs to match the nginx-vod-module byte for byte, nor does it really
  even need to have 100% parity with the project anymore, I think we've matured it enough that we can call
  it our own and start iterating upon it ourselves." No allow-list entry. What it changes: items P1-P5
  below (proposals, not started). Delete this item when P1-P5 are accepted or rejected.
- [ ] **P1. Goldens become vod's own snapshots** (proposal from the 2026-12-09 parity decision). Today
  `tests/goldens/reference/` is captured from nginx (`tests/capture_goldens.sh`) and read by
  `src/hls/golden_tests.rs` and `src/dash/golden_tests.rs`. Re-capture them from vod, keep the frame-level
  form (per frame: dts, pts, size, key flag, payload hash; TS framing, PCR, counters and filler stay
  unchecked), rename to `tests/goldens/vod/`, and allow updates only on purpose: a capture command run
  from vod, with the reason in the commit. `check-goldens` (the reference against its own goldens) leaves
  `ci`. Gate: goldens captured from vod, `make -C tests ci` green with no reference container.
- [ ] **P2. Retire the vod-vs-reference differential as a gate.** `tests/differential/compare_servers.py`,
  `make check-parity`/`record-parity` (`tests/parity/`) and `make scoreboard` become optional and
  informative (run by hand, never in `ci`, never red-or-green for vod), or are deleted. `ci-guard` stops
  requiring the reference containers. Gate: `make -C tests ci` runs without docker.
- [ ] **P3. Fold the two deviation registers.** `tests/differential/allow.json` and `ALLOWED_DEVIATIONS` /
  `TIMING_TOLERANT_INPUTS` in `tests/verifier/verify_goldens.py` excuse differences from nginx; with P1
  there is nothing to excuse. Retire them, and keep the D-numbered reasons (D1, D4, D7, D9/D10, the AC-3
  PES grouping) as a short "why vod differs from nginx" history in `docs/`. Gate: neither file is read by
  any gate.
- [ ] **P4. What replaces parity as the gate** (write each gate first). (a) Frame-level goldens of vod's
  own output (P1). (b) A spec structure check for TS: continuity counters run in order per PID, PCR present
  and rising, PAT/PMT valid, PES headers parse; and for fMP4/WebM the box/EBML grammar check
  (`verify_grammar.py`) on every fixture. (c) Decoder validation: ffmpeg decodes every fixture's output
  with frame accounting (`tests/player/validate_playback.py`), plus `verify_timing.py`. (d) vod-test's
  byte baseline (`test_d_baseline.py`), which already snapshots vod's own output. Gate: `make -C tests ci`
  runs (a)-(c).
- [ ] **P5. Re-scope the parity-shaped items and text.** Items "Parity matrix drift" and "`make ci-server`
  is red" (section 1) and section 3 "Missing reference features" were framed as matching nginx: re-word
  each as a vod feature or bug, or drop it. `reference/` stays pinned and read-only as a source to read
  when porting or checking behaviour; nothing runs it in a gate. README, AGENTS.md, `CONTEXT.md`,
  `docs/parity-report.md`, `tests/README.md` and `tests/differential/README.md` lose the parity claims
  (AGENTS.md wording needs the owner's OK). Gate: no doc states parity as a rule.

- [ ] **Port the transcode end-to-end gates to Rust**: the Go `tests/api`
  gates TG2-TG11 and HG11 (real ffmpeg, `check-transcode`, `check-transcode-hw`)
  were deleted with the Go code; they were the only real-ffmpeg end-to-end
  transcode tests. Source at git tag `go-final`. Gate: Rust integration tests
  with the same assertions, run by `make -C tests check-transcode`.


## 2. Known defects


- [ ] **K1 Subtitle-only DASH (G8)**: MPD reports `PT0.000S`, init URL is 500.
  Gate: valid MPD with a working init, or a documented refusal (vod-test xfail G8).
- [ ] **K2 Capability table drift**: a test walks the capability matrix; every
  "ok" cell is served, every refusal refused.
- [ ] **K3 Hooks do not fire for a malformed route.**
- [ ] **K4 QuickTime video sample entries copied raw**: add a QuickTime fixture and
  a Chrome/hls.js playback check.
- [ ] **Probe empty fields H3-H7**: edit-list durations (MP4), MKV per-track
  duration, MKV without Duration fails Probe, VP9 RFC 6381 string, MKV language
  `und` and estimated bitrates.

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
- [x] **Thumbnails (JPEG GOP)**: closed, not vod's job. Decided 2026-12-09
  (owner, option C): seek-bar previews are made ahead of time by a moss background
  job (sprite sheets plus a WebVTT index), see TP1 in `moss/TODO.md`. vod gets no
  decoder and no per-time JPEG route. TP1 also writes BIF (option D, added the
  same day). An I-frame playlist (Safari native trick play) was not chosen.
- [x] **ABR / multi-sequence (`-s`)**: reverse the `CONTEXT.md` §8 non-goal in
  writing first, and design how renditions are produced and chosen. Gate:
  multi-sequence playlists byte-identical to the reference.
  Decided 2026-12-09: **not done; the non-goal stays.** One quality per playback: the viewer chooses Original (when the
  file can be remuxed) or a preset (1080p/720p/480p), as moss does now (`moss/src/playback/selection/mod.rs`). No ABR
  ladder, no multi-sequence. Reason: keep it simple; from one file per title, ABR would be a transcode ladder with
  aligned segment cuts, and manual presets cover weak links. Choosing resolution and bitrate separately (Plex-style) is
  a low-priority GitHub issue in kownip/moss, "Playback: choose resolution and bitrate separately". Places that
  mention an "Auto" quality, left as they are (no code change): kow `apps/app/src/preferences/plan.tsx:172` (Preferences
  "Auto" choice) and the moss `parse_quality` comment ("`auto` is not a value yet").
  `CONTEXT.md` §8 is unchanged in substance (a note records this decision).

## 4. Optimization report items (agreed 2026-12-08)

Spec: the section with the same id in `optimizations.md`, or in `optimizations-ext.md` for the `-X` ids (local files). Read
the decision line under its heading first. Each item also gets its entry in `kownip/docs/`. Take the items in this order.
"Playback gate": goldens byte-identical, `make -C tests ci`, and moss `make check` when the API that moss uses changes.

**After these items, vod becomes part of moss.** How is decided in a design review first: item **VM1** in `moss/TODO.md`. Until
then vod stays its own repo. Do not add features for stand-alone use.

- [ ] **V-X7 (vod-test half). Test server: merge the vod-test branch.** vod-test branch perf/vod-test-server (commits `b03e20d` and
  `15203ef`) is not merged into vod-test main. `b03e20d` also took over the uncommitted test changes of vod-test's main checkout: drop
  them there at the merge. Worktree: /Users/littlerandom/development/kownip-worktrees/vod-test-server/vod-test.
- [ ] **V-X1 (second part). Retire the Go-emulation layer** (Opus). `gotime` with `localtime`, then `context`, with paired moss
  commits, when the moss worktree is free. Plan: `docs/vod-engine-library.md` and the agent's report. Pin the version string and the
  transcode cache keys with tests first (a wrong zero time would re-index every file). vod's log lines go through `tracing`, like
  moss's own, so `localtime` can go. Gate: the gate of each step in the report; playback gate.
  Branch: perf/vod-test-server (goes back into perf/optimization-high), worktree: /Users/littlerandom/development/kownip-worktrees/vod-test-server/vod
- [ ] **Cues playlist skips a segment for mkvmerge-muxed raw HEVC** (found 2026-12-09 with the open-GOP fix, not investigated). Keys
  at 0, 4, 8 and 12 s: the whole-file playlist makes seg-1 8 s long and has no seg-2; the same content muxed by ffmpeg is cut every
  4 s. Find whether this is the reference's key alignment or a grid bug. Gate: a test on both muxes; compare with nginx-vod-module.
- [ ] **V-T1. vod-test q13 counted one encoder run too many once** (found 2026-12-09). `test_q13_failed_encode_is_502_and_memoised_for_ten_seconds`
  counted 7 runs instead of 6 in one run at load 36; it passed 3 of 3 alone. Gate: the cause is known; no retry, no longer limit.
  Branch: perf/vod-test-server (goes back into perf/optimization-high), worktree: /Users/littlerandom/development/kownip-worktrees/vod-test-server/vod
  Status (2026-12-09): done (vod-test `3b37f6c`): the test counted vod's six background ffmpeg probes as encoder runs; it now counts only
  runs on the loopback `/in/<token>` input. q7 and q10, which failed every time for the same reason, pass too.
- [ ] **V-S2 (rest). MKV FRAME-RATE follow-ups** (Sonnet). (1) The vod-test part (`6a2d218`) is not merged into vod-test main
  (branch perf/vod-test-server). (2) DASH `frameRate` for MKV still comes from ticks, not DefaultDuration.
- [ ] **V-S1. Small findings from V-X5** (Sonnet). A webm whose cues are all in one cluster, read through its Cues below 256 MiB,
  answers 404 "end cue pos is less than start cue pos" for a middle segment (the same check as the reference: decide match or fix);
  the last audio-only tail segment is 404 on a whole load but 200 with an empty body on a Cues load; `Asset.frame_window` is dead;
  docs/request-flow.md says the iframe playlist returns 404; `httpx::engine::tests::a_shared_load_stops_when_every_request_left`
  asserts right after cancel and failed once at load 275.
- [ ] **V-X2. Use moss's background threads, and pass the request explicitly** (Opus). After V-X1. Waits for the VM1 design in
  `moss/TODO.md` and becomes one of its steps (decided 2026-12-09). Includes V-P2-5 (no
  thread-local) and the second part of V-P1-4 (the loopback server for ffmpeg runs on moss's runtime). Parsers stay
  synchronous. Gate: the cancel and source-failure tests; a viewer that closes in the middle of a read stops the read;
  playback gate.
- [ ] **V-X6. moss stores the MKV indexes** (Opus). One change with the index part of moss M-X2. After V-X1. Waits for the VM1
  design and becomes one of its steps (decided 2026-12-09). Implement `IndexStore`
  on moss's `Db`, delete `database.rs` and vod's own SQLite and Postgres code, use standard compression, and remove the indexes
  of deleted files. Gate: the index store tests on SQLite and Postgres; cold start and seek times before and after; playback
  gate.
- [ ] **V-X4. Send a segment while it is still being built** (Opus). After V-P2-7, paired with moss M-X9. Waits for the VM1 design
  and becomes one of its steps (decided 2026-12-09). For every video that plays
  without conversion, not only Usenet. An error after the first bytes ends the connection. Gate: playback gate; range requests
  still work; time to the first byte before and after.
- [ ] **V-C3 (rest). Copy-protected tracks: moss and kow.** vod refuses protected video and audio (merged). Still to do in moss
  and kow: step 6 of the plan in `optimizations.md` (clear error text, and a new probe for files that moss already probed).
- [ ] **V-C2. Delete the unused parts** (Sonnet). With **V-P3-1** (compiler warnings back on). After V-X1 and V-C4; count the
  77 again first, because earlier items delete some. Gate: clippy with `-D warnings` and no allows for all of vod; playback
  gate.
- [ ] **V-P3-4. Small tidy-ups** (Sonnet). Its `database.rs` point is done by V-X6. Gate: playback gate.
- [ ] **V-P3-3. Split the longest files** (Sonnet). Only three are left: `transcode/session.rs`, `httpx/bodies.rs` and
  `transcode/loopback.rs`. Moves only. Gate: playback gate after each file.
- [ ] **V-P3-2. Remove needless comments** (Sonnet). Last. Gate: `cargo doc --no-deps` has no broken links; a review of every change;
  playback gate.
- [ ] **V-X3. One supervisor for helper programs** (Opus). Waits for the design of VM1, which decides where the shared code
  lives, and becomes one of its steps (decided 2026-12-09). Also after moss M-X1, V-P1-1 and V-P1-2. vod and intro detection both use it. Keep one long-lived thread that starts
  the programs (Linux `PDEATHSIG`). Gate: tests with a program that hangs, one that ignores a stop, one that starts others and
  one that prints a lot; playback gate.
