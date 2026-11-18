# TODO

The queue of work that needs doing, in the order to take it. When an item is
done, verified (its gate passes), committed and merged, **delete it from this
file**. Nothing here is history; `git log` is. Not-yet-important work lives in
`docs/backlog.md`. An item needs its gate written before it starts.

## 1. Remove Go, one Rust package (plan: `docs/PLAN-rust-only.md`)

Go stays at git tag `go-final`. Go-oracle tests are deleted, not frozen.

- [ ] **V0 Baseline.** Record green results of `cargo test`, the `make -C tests`
  targets that need no Go, and the vod-test suite. Gate: the numbers written down.
- [ ] **V1 Collapse the workspace** (`crates/vod`, `vod-cli`, `vod-test-support`)
  into one package (`src/lib.rs`, `src/main.rs`, `tests/`, `benches/`,
  `examples/`). Update `moss/Cargo.toml` (`../vod`), `rust.yml`, `fuzz/`.
  Gate: V0 numbers unchanged.
- [ ] **V2 Delete the Go-oracle tests** (`VOD_REQUIRE_GO_ORACLE`) and Go-only
  helpers; drop the variable from Makefiles and workflows.
- [ ] **V3 Delete Go**: `cmd/`, `internal/`, root `*.go`, `go.mod`, `go.sum`,
  `tests/api/*.go`, `tests/corpus/pgsgen` (keep the pinned corpus file),
  `ci.yml` Go jobs. Rewrite `make ci`, `go-test`, `ci-go`, `check-transcode*`
  to use cargo and the Rust binary. Gate: all green with `go` off `PATH`.
- [ ] **V4 Rewire consumers**: `vod-test` (`--vod-bin`, spawn mode via cargo),
  `tests/player/run.sh`, `tests/real/run.sh`, `moss/src/app/mod.rs:240`
  comment, README, AGENTS.md, CONTEXT.md, docs.
- [ ] **V5 Tidy**: `benches/`, `examples/`, stale comments (`T9`, the `.ts`
  note in the Makefile).

## 2. Failing or unproven gates

- [ ] **vod-test suite is not green**: 15 failures, identical on Go and Rust
  (`test_q1`, `test_q2` x6, `test_q7/q10/q11/q12/q14/q17/q18`, one Chrome-version
  test). Cause per the handoff: the suite lags the server (the B8 startup probe
  counts as a viewer run in the fake ffmpeg; `hlsfmp4` transcode master now
  serves 200). Gate: suite green.
- [ ] **`make ci-go` is red** (`hls`/`hlsfmp4 hevc_aac.mp4`, 3000-tick PTS gap)
  and stops before `verify_grammar.py`. Decide fix or registered allowance;
  rename the target after V3.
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

## 3. Known defects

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

## 4. Missing reference features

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
