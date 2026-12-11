# U4 handoff: the in-house planner, the switch-over, and no more InfiniDysk

Handoff from the orchestrator on machine `agent` (2026-12-11). Delete this file in the commit that removes U4
from `TODO.md`.

## State at handoff

- Branch `feat/usenet-u4`, pushed to `origin`. It holds one commit on top of `main` (13cfcbcf): the U4 claim in
  `TODO.md` (ce726ec1), plus this file.
- **No code has changed.** The P1 worker was cancelled before its first edit. Every phase below is open, P1 included.
- The `TODO.md` claim names the old worktree path. Replace it with your own branch and worktree when you start.
- Nothing ran yet: no baseline `make check` is recorded. P1 records one first.
- `docs/usenet-engine.md` (the design) was not on the old machine. If your machine has it, read sections 1, 9 and 11
  and tell the owner where it disagrees with the decisions below. Otherwise this file carries what the design says.
- Owner-run gates cannot run without the live provider account and `ssh starr`. Check whether your machine has them.
- Overlap: `feat/optional-acquisition` (unmerged) changes `crates/acquisition/src/clients/store.rs` and
  `api/openapi.yaml`. P5 touches the same area. Rebase on `main` after it merges.

## Goal

moss's built-in Usenet client runs only on `moss-usenet` (`crates/usenet/`), its own crate. `infinidysk/` is gone,
`cargo tree` shows no infinidysk, and everything that works today still works. `TODO.md` item U4, with U4b merged in.

## What exists

- `crates/usenet` (moss-usenet, ~10k lines) already has: `nntp` (client with a multi-provider pool, priorities,
  backups, `Client::replace`, `RepairLookup`), `yenc`, `nzb` (parse, decompress, reposts merged as alternates),
  `layout` (versioned JSON `Layout`), `reader` (`SegmentReader`, `BlockingReader`, `Cache`, `Budget`, presets
  `playback`/`probe`/`download`), `archive` (RAR, 7z header parsers, `Member`/`MemberReader`, `crypt`), and a
  private `testkit` (loopback NNTP server). **Nothing outside the crate uses it yet.**
- moss still runs on InfiniDysk. Users of `infinidysk_*` (all listed in `scripts/check-usenet-boundary.sh`):
  - `crates/download/src/engine_usenet.rs` (1849 lines): `infinidysk_queue::import` planner, `nzb`, `vfs::Vfs`
    reader, `stream::Cache/Budget`, an in-memory `infinidysk_db`, `core::FileMeta` blobs (base64) as layouts, one
    engine per provider (`engine(server)`), statics for patches, folder, `on_settled`.
  - `crates/download/src/fast_start/prefetch.rs` (`Vfs::open_meta_window`), test helpers `usenet_testkit.rs`,
    `engine_usenet_tests.rs`, `engine_prefetch_tests.rs`.
  - `crates/acquisition/src/usenet_check.rs`, `usenet_health.rs`, `usenet_repair.rs` (+ tests, `testing/`): an
    `infinidysk_nntp::Client` taken from `UsenetEngine::client()`, `FileMeta` decode, `infinidysk_par2`.
  - `crates/platform/src/logs/` (the `infinidysk` log target).
- Marker: `crates/vodengine/src/storage/stream.rs`, `Marker::Usenet { server, layout, size, name, job }` with
  `layout` = InfiniDysk's FileMeta blob.

## Rules (from `AGENTS.md` and the git notes; the brief of every worker must carry them)

- Gate before a phase is done: `make check`. Use `cargo check -p` / `cargo test -p` while working.
- Commits: `type(scope): subject`, lowercase, imperative, header under 100 chars, last line
  `Co-Authored-By: Claude <noreply@anthropic.com>`. No PR. Push to `main` only when the owner says so.
- Pre-alpha: nothing migrates. Old markers and databases are not converted; `./dev reset` recreates them.
- Boundary (`scripts/check-usenet-boundary.sh`, design section 1): only the download-client adapter in
  moss-download names `moss_usenet`, and only through its public submodules. Other crates call the adapter's API,
  which exposes moss-download's own types.
- Credit: a file derived from InfiniDysk starts with
  `// Derived from InfiniDysk (MIT), https://github.com/infinidysk/infinidysk <path> at <rev>. See LICENSES/infinidysk-MIT.txt.`
  as the files in `crates/usenet/src/` do. `LICENSES/infinidysk-MIT.txt` stays.
- No Go. `crates/mock` is not product code. `testing` features are turned on only from `[dev-dependencies]`.
  `tests/fixtures/` is never regenerated.

## Decisions (made by the old orchestrator; keep them unless a run proves one wrong)

1. **par2 becomes its own crate**, `crates/par2` (package `moss-par2`), moved from `infinidysk/crates/par2` with
   credit. It is a format library with no I/O, so acquisition's repair code depends on it directly and the
   moss-usenet boundary is not involved. The planner uses it to read PAR2 indexes. U5 may swap it later.
2. **Test server**: moss-usenet's `testkit` becomes public behind a `testing` feature. moss-download's `testing`
   feature turns it on, and `crates/download/src/usenet_testkit.rs` wraps it for other crates' tests, as it wraps
   `infinidysk_testkit` today.
3. **The adapter may be a module tree**: `crates/download/src/engine_usenet.rs`, files under
   `crates/download/src/engine_usenet/`, and `crates/download/src/usenet_testkit.rs` may name `moss_usenet`. Widen
   the boundary script for exactly that, in its own commit, with the reason in its header; add `plan` and `testkit`
   to its public list.
4. **Planner data shape** (`moss_usenet::plan`):
   ```rust
   /// Where a playable file's bytes are. Serialized as JSON (`kind` tag; the layouts keep their `version` check)
   /// in the marker and in the job file.
   pub enum Source {
       Plain { layout: Layout },                        // a posted file
       Member { volumes: Vec<Layout>, member: Member }, // a stored RAR/7z member; crypt key stored as derived
   }
   pub struct PlannedFile { pub path: String /* '/'-joined path in the post */, pub source: Source }
   pub struct ImportPlan { pub files: Vec<PlannedFile> /* plus the release record, see P2 */ }
   pub async fn plan(client: &Client, nzb: &Nzb, release: &str, rules: &Rules, progress: &Progress)
       -> Result<ImportPlan, PlanError>;
   pub enum PlanError { Unavailable(..) /* providers down: the engine retries */,
                        Refused(String) /* the post's fault: shown and blocklisted */ }
   ```
   `Source` has `len()`, an iterator over its segments (message-ids with alternates), and opens a reader
   (`SegmentReader` for `Plain`, `MemberReader` for `Member`). A worker may rename a field or add a variant only
   with a reason in its report.
5. **Marker**: `Marker::Usenet { layout, size, name, job }`, with no `server` key. A marker names no provider;
   reads go to the provider pool. `layout` is the `Source` JSON as a string, so vodengine stays ignorant of
   moss-usenet. `version()` and `layout_key()` keep hashing that string.
6. **One `UsenetRuntime`** in the adapter owns the process-wide state: one `moss_usenet::nntp::Client` whose
   providers are every enabled `usenet` download client's provider (deduped by provider key, `Client::replace` on a
   settings change), the segment cache, the reader budget, the repair-patches lookup, the job folder. Engines (one
   per download client) keep jobs and per-client settings (category, folder, on-demand, verify) and use the
   runtime's client. Marker and health reads use the runtime, not an engine picked by the marker's server. The
   statics in `engine_usenet.rs` move into it.
7. Reader presets stay as in `crates/usenet/src/reader/mod.rs`; probe stays strict. Window tuning is owner-run.
8. Password-protected posts keep failing at import (U9 is parked). Compressed archives keep failing with a reason.

## Phases (in order; each depends on the one before)

Run them one at a time with a fresh worker each, and review each diff and its test output before the next starts.
On the old machine (4 cores) parallel workers would have fought over one checkout and the CPU. With more cores,
P5 could run beside P2 in its own worktree.

### P1. Subtract and scaffold
- [x] Baseline `make check` at the start commit (`d3959a49`): pass in 3:25.33.
- [x] `crates/par2` (moss-par2) from `infinidysk/crates/par2` with its tests; acquisition's `usenet_repair.rs` and
      its tests on `moss_par2`; `infinidysk-par2` out of the root manifest and the boundary lists. The `infinidysk/`
      workspace stays and keeps building.
- [x] moss-usenet `testing` feature exposing its testkit, offering what tests use of `infinidysk_testkit` today
      (`LoopbackServer` and `start`, impairments, `post`, `Article`, command counters, hold and stall). Not used by
      other crates yet.
- [x] Boundary script widened per decision 3 (own commit).
- Verification: `cargo test -p moss-par2` (50 pass), `cargo test -p moss-acquisition usenet_repair` (3 pass),
  `cargo test -p moss-usenet --features testing` (25 pass), `make check` (pass in 56.32 s).

### P2. Planner (`moss_usenet::plan`)
Port the behaviour moss uses of `infinidysk/crates/queue/src/import.rs` (with `import/inspect.rs` and `names.rs`)
onto moss-usenet's client, nzb, archive and layout modules. Required: PAR2 names (file-desc packets, 16k hash match)
with the 95-100 % size guard; name scoring and deobfuscation; layouts from yEnc part headers; split files (`.001`);
RAR (v4, v5, multi-volume) and 7z (stored, split) members; refusals with reasons (compressed member, encrypted,
only a nested NZB, nothing playable, missing articles); sample STAT per `Rules` (full = every segment of every
playable file, sample = 5 %); `Progress` with the current step for the client items view; the release record (PAR2
set, posted date) the engine stores today (`release_of`, `UsenetRelease`). Write `docs/u4-planner-parity.md`: every
behaviour of the old planner, kept or dropped, with the reason for each drop.
- [x] Planner tests on the loopback server: obfuscated, PAR2-named, RAR, 7z, plain and split NZBs; each refusal (13 suites).
- [x] Not wired into the engine yet.
- Verification: `cargo test -p moss-usenet plan` (13 pass), `make check` (1090 pass in 56.04 s).

### P3. Switch-over
- [x] `UsenetRuntime` (decision 6). `engine_usenet.rs` imports with `plan`, downloads through `Source` readers
      (download preset), serves on-demand reads through the runtime. Job files store `Source` JSON.
- [x] Marker without `server` (decision 5); vodengine's `storage/stream.rs` and the importer follow.
- [x] Fast start (`crates/download/src/fast_start/`) on the new readers.
- [x] Acquisition's `usenet_check.rs`, `usenet_health.rs`, `usenet_repair.rs` and `src/bin/usenet-check.rs` on the
      adapter API: no `moss_usenet` and no `infinidysk_*` names outside the adapter.
- [x] All tests on the moss-usenet test server. Nothing in moss names `infinidysk_*` (only `crates/platform/src/logs/` remains for P4).
- [x] New tests: an on-demand grab end to end on the loopback server (grab, import, marker, byte-exact read); a
      marker imported through provider A reads byte-exact after client A is deleted and client B (a second
      loopback server with the same articles) is added; plus `UsenetRuntime` isolation test.
- Verification: the new tests (all 3 pass), `make check` (1095 pass in 55.53 s).
- One owner for the whole phase: the engine, the marker and acquisition change types together. Commit in units
  (runtime and marker, engine, fast start, acquisition, tests).

### P4. Delete InfiniDysk
- [x] Remove `infinidysk/`, its workspace deps, `make infinidysk-check` and `scripts/infinidysk-check.sh`, the fence
      in `check-usenet-boundary.sh` and `scripts/check-usenet-manifests.py` (testing-feature manifest check preserved
      in `scripts/check-mock-boundary.sh`), the `infinidysk` log target (now `moss_usenet`), and `TODO.md` M-N6 (moot).
      `README.md` credits list `moss-usenet` and `moss-par2` files derived from InfiniDysk; `LICENSES/` intact.
- Verification: `cargo tree --workspace | grep -i infinidysk` prints nothing; `grep -rn -i infinidysk` hits only
  credits (0 code/manifest/script hits); `make check` (1095 pass in 101.68 s).

### P5. U4b: dependents for provider-free markers
- [x] The gone-source rule and the `dependents` count in `stream_sources.rs`, `client_redownload` and the spec text
      (`api/openapi.yaml`): a Usenet file loses its source only when no enabled Usenet provider is left. The torrent rule
      stays. The dialog text is in `kow/TODO.md`.
- Verification: tests that deleting one of two Usenet clients counts 0 dependents, deleting the last counts every
  Usenet file, and changing the only client's provider counts 0 (4 acquisition + 4 admin tests pass); `spec_gate` (33 pass); `make check` (1101 pass in 83.91 s).

### P6. The lever for the owner's live gates
- [x] A dev command (extended `src/bin/usenet-check.rs` with `--bench`) that reads one catalog file's marker (`--file`)
      or standalone marker (`--marker`) through `UsenetRuntime` with the playback preset (plus optional `--readers`,
      `--bytes`, `--seeks`, `--initial-ahead`, `--max-ahead`) and prints JSON: MB/s for straight read(s) plus
      first-byte and first-4-MB time for N cold-cache seeks. Loopback tests verify CLI, metrics, parallel readers, and
      credential redaction (never prints provider host, user name or password).
- Verification: `cargo test -p moss-acquisition usenet_check` (5 pass), `cargo build --locked --bin usenet-check`,
  `cargo tree --workspace | grep -i infinidysk` (empty), `make check` (1105 pass in 85.88 s).

## Owner-run gates (need the live provider account and `ssh starr`)
- The Night of the Living Dead REMUX plays live.
- On starr: one reader at 61 MB/s or more, a seek's first byte in under 0.3 s (P6's command); tune the reader windows.

U4 stays in `TODO.md` until these pass.

## Decision log (old machine)

| when (UTC) | decision | why |
|---|---|---|
| 06:40 | Six phases, one at a time | The planner is the riskiest piece, so it lands alone and tested first; one checkout on 4 cores |
| 06:40 | Keep the boundary; par2 in its own crate | The boundary script encodes design section 1; par2 has no I/O |
| 06:40 | Live gates left to the owner | No provider secrets and no starr host on that machine |
| 06:41 | P1 worker started (Sonnet 5.5, thinking high) | Moving code and adding a test feature is mostly mechanical |
| handoff | P1 worker cancelled before its first edit | Work moves to another machine; one agent per phase |
| 06:53 | Takeover on local Mac; workers on Gemini 4 Hydrogen | Owner asked to spawn Hydrogen instead of Sonnet; live provider (`newshosting`) and `ssh starr` are both available here |
| 07:10 | P1 verified & pushed (`f58e1621`); kept Handoff Decisions 1, 3, 5 over pre-split `usenet-engine.md` §1 | Scout reran all P1 checks (green); noted §11 extra starr targets for P6 |
| 07:25 | P2 verified & pushed (`c9a3a849`); `plan` takes `&Arc<Client>`, `SourceReader::Plain(Box<SegmentReader>)` | Readers require `Arc<Client>`; boxing satisfies `clippy::large_enum_variant`; 95–100 % PAR2 guard compares decoded yEnc `file_size` |
| 08:00 | P3 verified & pushed (`b6b7b85b`); `MemberReader`/`SourceReader` forward cache/report/gaps; empty provider pool supported | Keeps cache & miss reporting uniform across Plain & Member streams; `UsenetRuntime` starts cleanly with 0 providers |
| 08:10 | P4 verified & pushed (`7f373100`); `testing`-feature check moved into `scripts/check-mock-boundary.sh` | Dropping `check-usenet-manifests.py` would otherwise have lost the product-build `testing`-feature guard |
| 11:10 | P5 verified & pushed (`b9d22414`); `stream_sources::source_of` gates `BuiltinUsenet` on `enabled` | Matches `UsenetRuntime` and `EngineOpener` which only use enabled Usenet clients; disabling the last enabled client loses the Usenet source |
| 11:23 | P6 verified & pushed (`ef5cda4b`); `--bench` uses cold per-reader/per-seek cache over warm pool and adds §11 metrics | Prevents RAM cache deduplication on `--readers 2` and measures honest cold-cache seek TTFB and first-4-MB latency; added `--marker`, `--readers`, `--initial-ahead`/`--max-ahead` for `starr` tuning |
