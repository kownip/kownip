# Plan: vod is Rust only, one package

Written 2026-11-18. Intent and order only; the code is the source of truth.

## Decisions (owner, 2026-11-18)

- Collapse `crates/{vod,vod-cli,vod-test-support}` into one package (like moss):
  `src/lib.rs`, `src/main.rs` (the `vod` CLI), `src/bin/` if needed, `tests/`,
  `benches/`, `examples/`. Test-support code goes under `tests/common/` or a
  `testsupport` module behind a feature; no code outside tests may use it.
- Tests that compare Rust to a live Go build (`VOD_REQUIRE_GO_ORACLE`) are
  deleted, not frozen. The gates are the nginx-vod-module reference goldens,
  the ffmpeg oracle and the Rust unit tests.
- The missing reference features (TTML, AES-128, thumbnails, ABR/multi-sequence,
  multi-clip) are in scope, after Go is gone. Each needs its gate first
  (`docs/backlog.md`).
- Go source stays reachable at git tag `go-final`.

## Phases (each leaves the repo green; one commit per phase)

0. Baseline: clean tree, tag `go-final`, record green results of the Rust tests,
   `make -C tests` targets that do not need Go, and the vod-test suite.
1. Collapse the workspace into one package. Mechanical, path-only. Update
   `moss/Cargo.toml` (`../vod`), `moss/AGENTS.md`, `rust.yml`, `fuzz/`.
   Gate: baseline matches.
2. Delete Go-oracle tests and the Go-only helpers in `vod-test-support`; drop
   `VOD_REQUIRE_GO_ORACLE` from Makefiles and workflows.
3. Delete Go: `cmd/`, `internal/`, root `*.go`, `go.mod`, `go.sum`,
   `tests/api/*.go`, `tests/corpus/pgsgen` (commit the pinned corpus file it made),
   `ci.yml` Go jobs. Rewrite `make ci` and `tests/Makefile` (`go-test`,
   `ci-go`, `check-transcode*`) to run cargo and the Rust binary.
   Gate: everything passes with `go` off `PATH`.
4. Rewire consumers: `vod-test` (`--vod-bin` prebuilt Rust binary, spawn mode
   uses cargo), `tests/player` and `tests/real` run scripts, root `AGENTS.md`,
   `moss/src/app/mod.rs:240` comment, vod README/AGENTS/CONTEXT/docs.
5. Tidy: `benches/`, `examples/`, fix stale comments (T9, `.ts` Makefile note).
6+. Features, one at a time, gate written first, each its own commit:
   TTML (A3), AES-128 HLS, thumbnails (B5; owner decision "does vod own
   them" is recorded in the backlog), multi-clip, ABR (CONTEXT §8 non-goal
   must be reversed in writing first).

## Risks

- Phase 3 deletes the oracle the Rust port was checked against; the only checks
  left are reference/ffmpeg goldens and Rust tests, so phase 0 must record them.
- The reference goldens need Docker (nginx-vod-module image).
- Phase 6+ feature work is large and open-ended; do it after the Go removal lands.

## Baseline (V0, 2026-11-18, at 78c1267 + tag go-final)

- `cargo test --locked --workspace` with `VOD_REQUIRE_GO_ORACLE=1` and
  `VOD_TEST_CORPUS`: 937 passed, 0 failed, 1 ignored.
- `cargo fmt --check`, `cargo clippy -D warnings --all-targets`: clean.
- `make -C tests ci`: green ("all reference-facing gates passed"; differential
  33/33).
- vod-test v2 suite: not recorded (15 failures are known and identical on Go).
