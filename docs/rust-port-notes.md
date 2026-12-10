> **Historical.** Written while the Rust server was ported from Go. The Go code and the `parity/` harness are gone (git tag `go-final`); the crate layout and commands below predate the single-package layout. Read the code and `README.md` for the current state.

# moss Rust port notes

Kept current by the implementation agents. One line per item.

## Go bugs ported as they are

- `catalog.StampFiles` writes the `scan_id` column (migration 0015) in one
  statement per 500 ids, not one statement per id: the first port used the
  `version` column and bumped the library stamp per id and measured 12.6
  µs/row against Go's 2.5. Fixed; see the benchmark in the handoff.
- The Postgres `SUM(size)` in `libraryCounts` is NUMERIC; `db::Row::get::<i64>`
  falls back to BigDecimal for it, which is what Go's driver did silently.
- `catalog` ids are UUIDv4 (the Go code formats 16 random bytes with the
  version/variant bits set), so the string shape and alphabet match.

## Go tests not ported

Two `platform/metrics` tests cannot be reached in the Rust HTTP stack: it has
no `ResponseWriter` to wrap (see the two rows below). Everything else that is
not ported yet is deferred to its step, below.

| Go test | Package | Reason |
|---|---|---|
| `TestMiddlewareKeepsRangeResponses` | `platform/metrics` | The behaviour under test is `http.ServeContent`'s range handling behind Go's `ResponseWriter` wrapper. axum/hyper handle ranges on the real server; covered by the step 9 HTTP checks, not by a middleware unit test. |
| `TestMiddlewareUnwrapsForResponseController` | `platform/metrics` | There is no `ResponseWriter` wrapper in axum to unwrap; flushing is hyper's. The in-flight and route labelling tests cover the middleware itself. |
| `TestRecovererTurnsPanicsIntoJSON` | `server` | Go's `recoverer` is a `net/http` wrapper: it turns a panicking handler into a JSON 500 and passes `http.ErrAbortHandler` through. axum/hyper has no equivalent point to recover into, and `crates/moss` is `#![forbid(unsafe_code)]` with no `unwrap` outside tests, so a handler cannot panic on the ported paths. The 500 envelope itself is covered by `internal_errors_do_not_leak`. |

## Step 4 (tasks, scheduler, jobs API)

Every Go test in `internal/platform/tasks` (101) is ported under its Go name:
the store, scheduler-dispatcher and observe tests in
`platform/tasks/tests.rs`, and the 62 behaviour tests (ordering, aging,
preemption, failure steers, pause/cancel/restart/shutdown, flush cadence,
observers, prune, concurrent enqueue, log batching) in
`platform/tasks/dispatch_tests.rs`, which is a port of `scheduler_test.go`,
`priority_test.go` and the scheduler-driven half of `observe_test.go`. The
fake clock they drive is `platform/tasks/clock.rs`'s test-only `FakeClock`.

`internal/admin/jobsapi` has 33 of its 34 tests ported. The last one exercises
a route that exists only when its collaborator is set (as Go's handler does):

| Go test | Step | Why it is not ported yet |
|---|---|---|
| `TestSummaryCountsJobsByStateAndListsTheNewest` | 8 | Needs the dashboard route. |

The step-5 collaborator routes are ported: the scan start/latest routes, the
metadata refresh start/latest routes, the library file list (both pages, the
failed state, a failure of a changed file being ignored, bad input), and the
metadata result's failed-task errors. They run in
`admin/jobsapi/tests.rs`'s `collab_env`, which supplies the collaborators the
way the scan and metadata packages do (the scan starter and the metadata
starter create real jobs; the library, title and failed-probe readers are
fakes). `TestRefreshTitleQueuesOneTaskPerLinkedMovieAndSeries` and
`TestRefreshTitleUnknownIs404AndUnlinkedIs409` are ported too, and step 6 added
`TestReindexReturnsLocationOfTheJob` (a real `search::Starter` behind the
route). 33 of the 34 Go tests are ported; the step-8 one remains.

`internal/server`'s step-4 tests moved with their real owners:

| Go test | Moved to | Why |
|---|---|---|
| `TestContractJobRoutesMatchTheSpec` | step 8 | It needs the whole server's route table mounted (scan, metadata, reindex and files routes arrive with their collaborators). The jobsapi route list is pinned by `optional_routes_are_registered_only_for_their_collaborators` today. |
| `TestJobRoutesNeedAnAdministrator` | step 8 | It drives the server's gate, not the handler: the jobsapi tests inject an admin identity. |
| `TestScanJobIsListedOnTheDashboard` | step 8 | It starts a scan job and reads the dashboard route. |
| `TestActivityEndpoint` | step 7 | `/api/v1/activity` is `internal/playback/activity`, not the job queue (handoff O14). |

### Scheduler test harness (step 4)

`platform/tasks/dispatch_tests.rs` starts the real dispatcher (`run()`) over a
fresh `dbtest` database and a `FakeClock`, and holds every handler on a `Gate`
(an unbounded channel of starts plus a semaphore of releases) so the test
decides the order and the timing. Every wait is on an event with a five-second
failing deadline: a started handler, a store poll, or an armed fake timer.
`FakeClock` fires due timers in time order, reading each timer's own due instant
as it fires, which is Go's `fakeClock.Advance`.

Two test-side details the port had to get right:

- Go's `flush()` writes every job buffer first, then the running tasks'
  checkpoints, then the logs. `TestProgressResultWarningsAndCheckpointFlushOncePerTick`
  waits for *both* the job's progress and the task's checkpoint, because on a
  slower driver the job write is visible first. The Rust test does the same;
  the production order is unchanged (it is Go's).
- `run_prune` (as in Go) finishes its first pass and only then arms the hourly
  timer, so a test that observes the pass's effect and advances immediately can
  move the clock past the not-yet-armed due time. Go's test wins that race
  because its pass is fast; on Postgres it lost it and timed out.
  `run_prune_applies_the_policy_now_and_every_hour` now waits for the timer to
  be armed (`Harness::wait_armed`) before advancing.

## Step 5 (scan, metadata, tmdb)

Ported 2026-11-15, all tests included. `catalog::scan` (parse, walk with
checkpoints, probe through `vodengine`, the sharing `Starter`, `JobResult`,
`FailedProbes`, the 30-second `Timer`), `catalog::metadata` (provider model,
matching, merging, image downloads, movie and series refreshes,
`titles_metadata` and the sweep, the task kinds and the scan's hand-off),
`catalog::metadata::tmdb` (the client, the hand-ported limiter, changes feeds,
credits, the fixture-driven test server `tmdbstub` as test support), the
catalog writes both packages drive, the O13 locator, and the jobsapi
collaborators.

Counts (Go / ported / deferred / not portable): `catalog/scan` 42 / 42 / 0 / 0;
`catalog/metadata` 79 / 79 / 0 / 0; `catalog/metadata/tmdb` 50 / 50 / 0 / 0;
`catalog/metadata/tmdb/tmdbstub` 2 / 2 / 0 / 0; `catalog` 58 / 58 / 0 / 0;
`admin/jobsapi` 34 / 32 / 2 / 0 at the end of step 5 (step 6 ported the
reindex test; one remains for step 8).
No step-5 test is deferred.

### Test infrastructure built for step 5

- **The scan harness** (`catalog/scan/tests.rs`): a real scheduler over the
  test database, a `FakeClock` (the scheduler's, so time moves only on
  `advance`), a fake engine over the catalog that can fail, panic or block a
  probe on a gate, and an `AfterDir` hook that holds a walk at a directory
  until the walk is cancelled. Calling the fixture's `run_scheduler` again
  after `shutdown` is a restart; `pause_job`/`resume_job` and a restart both
  resume from the saved checkpoint. `Fixture::finish` advances the clock past a
  retry backoff when the job has nothing running.
- **A failure-injecting fake store** (`catalog/metadata/fake.rs`): an
  in-memory `metadata::Store` following the catalog's documented semantics
  (locked fields kept, per-method failure injection, writes and replaces
  counted), plus a scripted provider with runtime failure toggling and a
  local media server for image downloads. The service, series and image tests
  drive the real `Service` over it, as the Go package tests did.
- **The metadata task harness** (`catalog/metadata/tasks_tests.rs`): a real
  scheduler, catalog store, scripted provider and scripted changes feed. It
  uses the fake clock's `armed_at` to wait for `run_timed`'s timer and the
  scheduler's pending rows to wait for each retry step (Q20).
- **Cancellation through providers.** Go passed `context.Context` into every
  provider call. The port scopes the refresh's `CancellationToken` in a
  `metadata` task-local (`with_cancel`/`current_cancel`), which the TMDB client
  observes: a cancelled refresh stops its limiter wait, its in-flight request
  and its `Retry-After`/5xx sleeps. The metadata kinds install it from the
  task's token.
- **TMDB response variants.** The client tests edit the parsed fixtures in
  memory (title logos, a language-preference image set) and override single
  paths; `tmdbstub`'s default catalogue now matches Go's (Batman Returns, The
  Bat Whisperer, Spider-Man, Ocean's Eleven, Dune Part Two, Game of Thrones,
  and Breaking Bad's third episode).
- **Test databases close their own connections.** `#[tokio::test]` drops its
  runtime the moment the test returns, and a Postgres pool's connections
  outlived it (sqlx closes them from spawned tasks), so a full run against the
  shared hundred-connection container exhausted it before the scan tests:
  `PoolTimedOut` in a test's own pool. `TestDb::drop` now hands the pool close
  and the `DROP SCHEMA` to a one-worker runtime of the harness's own, and the
  test pools are sized 4 (app) and 2 (schema housekeeping). The Postgres suite
  peaks well under the limit at the default thread count; this is harness-only,
  no production pool changed.

### What is checked, and how

- **Scan parity against Go.** `crates/moss/tests/scan_parity.rs` copies four
  corpus files (an MP4, an MKV, an MKV with subtitles, an MP4 with two audio
  tracks) into a temp library, scans it through the *real* `VodAdapter` over a
  real vod engine and the O13 `DbLocator`, and compares the catalog rows with
  `crates/moss/tests/fixtures/scan_rows_go.json`, which is the Go server's
  `moss.db` dumped by `parity/dump_scan.py` after the same scan (4 files, 4
  movies, 12 tracks). The dumps drop random ids, timestamps and the file
  version (a copy has its own inode and mtime), and the library root path. The
  two dumps are equal. Run it with `KOWNIP_TEST_CORPUS=<vod>/tests/corpus/files`;
  without it the test says so and passes.
- The scan tests run against a real dispatcher and a fake engine over a
  `dbtest` database: the lifecycle, an unchanged rescan, a changed file, a
  removed file, a restore by rename, a partial probe failure, a failed probe
  blocking the next scan and then being idle-retried, the capped failure list,
  an unavailable root, an unreadable directory, a watching probe panic, a
  show library's lifecycle and multi-episode files, purge after the grace
  period for movies and shows, `probe_now` and the handler's rechecks, probe
  retries and permanent failures, version supersession mid-probe, the walk's
  checkpoint/resume after a pause and after a restart, the removed-files pass
  across a resume, batch sizing, walk progress, the timer's due rules, start
  throttling and warning sink, and the job result/failed-probe readers.
- The metadata service tests use the in-memory store with the scripted
  provider: every field applied, fallbacks and nil ratings, locked fields,
  stored-id reuse, a vanished stored id, manual and unmatched titles, not
  configured and unavailable providers, unsafe ids, provider priority and gap
  filling, and the library refresh's counters, cap and cancellation (including
  a title that was written and then cancelled). The image tests cover bytes,
  content types and extensions, logos, cancellation, re-download rules, an old
  record kept when a new download fails, extension replacement, and paths that
  escape the data directory. The series tests mirror them and add seasons,
  episodes, images, season errors and both library loops.
- The TMDB tests serve `internal/catalog/metadata/tmdb/testdata/` in place and
  assert the mappings field by field: search (with and without a year), movie
  details, certification per region, image preference and size fallback,
  series and season mappings and images, logos, credits (including roles and
  jobs), episode credits, the configuration fetched once under concurrency,
  not-found and not-configured, auth styles, the API key never leaking into an
  error, 429 and 5xx retries with their limits, other 4xx not retried,
  `Retry-After` parsing, cancellation during a `Retry-After` sleep, the
  collection overview's cache and its failure being optional, outages mapped
  to unavailable, the changes feed's pages, window and bad bodies, and an
  opt-in live search. The limiter has nine tests over a fake clock and sleeper
  (burst, rate, task share, room for users, user-before-task order, refill,
  runtime rate change, defaults, and cancellation).

### Step 9: the vod integration, the regression suite, performance, the quality pass

- **The parity scenario no longer races the oracle (9.3/B).** The startup
  `metadata.changes` task runs in a goroutine in Go, so whether the first
  `/metrics` scrape saw it (its task histograms, its `moss_tasks_total`
  counter, `queue`'s `running`, the dashboard's job section, the jobs list) was
  a race in the *recording*, not a port difference: Go's own replay differed
  once in five. The scenario now has `wait for the startup metadata changes
  task` before the first scrape: `/metrics` is public, so it waits on the
  task's outcome line with the new `body_contains` predicate, because the jobs
  API needs a session and there is none before setup. A second
  `wait_jobs {kind: metadata, key: "changes:tmdb"}` sits before the second
  scrape. The sampler had a second race: `metrics history` averages whichever
  ticks fall in its bucket, and the recording's sample carried
  `streams: 5` only because its first tick landed after the five playback
  sessions opened (`streams: 0` before). The wait now requires
  `samples[0].streams == 5` (sessions never close during a run), so every later
  tick carries 5 too. Both recordings were re-recorded from Go
  (`recordings/sqlite`, `recordings/postgres`) and proved: **Go replay strictly
  (`--no-allowances`) 5/5 clean per database, Rust replay 3/3 clean per
  database with the unchanged allowances.**
- **The Go-vs-recording proof uses `--no-allowances`.** On Postgres the O12
  allowance substitutes the SQLite recording, so Go's own 500s can never match
  under the allowances; the strict mode is what proves a recording is the
  oracle's answer. `parity/README.md` says so.
- **9.3.1, the vod tree** (after `89bb202`, uncommitted httpfile proxy and
  redirect work): **no public API change**. `vod::api::{Request, Response,
  Headers}`, `Options`/`new`, `Database::{from_postgres, from_sqlite}`,
  `Context` and the error values are all still exported, and `Cargo.lock`
  still resolves one `libsqlite3-sys 0.35.0` for sqlx 0.9. R1-R11 in handoff
  section 6 are marked holds/measured/satisfied; R12 stays an open request
  (a vod-side `Database` drop that moves the postgres client off the runtime
  would let moss drop the process-lifetime keep-alive).
- **9.3.2, the corpus tests** re-ran green against the current vod tree:
  `scan_rows_match_go`, `playback_answers_match_go`, and the five
  `app::contract_tests` (including `transcode_contract` and
  `real_engine_serves_scanned_files`).
- **9.3.3, the transcode path** (`parity/transcode_check.py`): Go and Rust
  moss, `KOWNIP_TRANSCODE_FFMPEG_PATH` set, one 12 s movie scanned and played at
  `quality: 720p` (a forced transcode). Both answer 200, `mode: transcode`,
  `packager: fmp4`, both tracks transcoded; the master and media playlist
  texts are identical (ids and `EXTINF` normalised), the fMP4 init segment is
  1346 bytes on both, and the first two segments are 511892 and 502494 bytes on
  both, decoding as `h264 640x360` plus `aac`. Encoder bytes are not compared.
- **9.4, the regression suite.** The kownip_regression Playwright suite passes
  against both binaries from a `/tmp` copy whose `stack.ts` takes prebuilt
  binaries (`KOWNIP_BIN`, `STUB_BIN`) instead of running `go build` (the copy's
  spawn `cwd` had to be the temp dir: a non-existent cwd is reported as
  `ENOENT` on the binary). `kow/api/moss-openapi.yaml` is byte-identical to
  `api/openapi.yaml`, so `gen:api` cannot change.
- **9.5, performance** (same machine, release builds, one catalog seeded by
  `parity/gotools/seedcatalog`: 10k movies, 2k series, 100k episodes, 110k
  titles, 271 MB SQLite, every file marked probed as a scan leaves it; one real
  12 s file scanned in so playback works). `ab -k`, session cookie, 2000
  requests per line at concurrency 1/16/64, five interleaved repetitions at
  concurrency 1 for the medians below:

  | request | Go rps (c1) | Rust rps (c1) | Rust/Go | Go p99 | Rust p99 |
  |---|---|---|---|---|---|
  | `GET /api/v1/titles?limit=50` (default sort) — **re-measured by step 10** | 0.09 (11.4 s p50) | 0.21 (4.8 s p50) → **337.5 (3 ms p50)** | 2.3× → **3375×** | 11.5 s | 5.1 s → **9 ms** |
  | `GET /api/v1/libraries/{id}/titles?limit=50` | 2950 | 2744 | 0.93 | 0 ms | 0 ms |
  | `GET /api/v1/search?q=the` | 877 | 1676 | 1.91 | 3 ms | 1 ms |
  | `GET /api/v1/movies/{id}` | 2233 | 2099 | 0.94 | 1 ms | 1 ms |
  | `POST /api/v1/items/{id}/playback` (remux) — **re-measured by step 10** | 2583 | 2066 → **2090** | 0.80 → **0.79** | 1 ms | 1 ms |
  | `GET /video/.../master.m3u8` | 12028 | 11835 | 0.98 | 0 ms | 0 ms |
  | `GET /video/.../seg-1.m4s` | 815 | 1650 | 2.02 | 4 ms | 2 ms |

  At concurrency 16/64 Rust leads every line except the master playlist (parity
  at 53.7k/58.8k rps): library titles 3827/4177 against Go's 3112/3104,
  search 1616/1576 against 1392/1486, movie 3246/3460 against 2544/2629,
  playback 7639/8964 against 6169/7153, segment 3539/3624 against 2273/2668.
  **Peak RSS** over the whole suite: Go 324.6 MB, Rust 333.2 MB.
  **Already measured, unchanged:** `BenchmarkStampFiles500k` Go 2.52 µs/row
  (1.267 s) against Rust 1.4 µs/row (0.714 s), and `BenchmarkSearch` Go
  930 µs/op against Rust 692 µs/op (Go p50 726 µs / p95 2.17 ms against Rust
  p50 378 µs / p95 881 µs at 110k titles).
  **No performance change was made to moss** in step 9, so the replay was re-run
  after the quality-pass edits instead (clean on both databases). The three
  lines where Rust is behind at concurrency 1 are sub-millisecond routes; the
  attribution to the O4 boundary recorded here was **replaced by a measurement
  in step 10** (see below): the three hops cost 29 µs, not 160 µs. The c1
  differences on `movie` and library titles (6-7%) invert at concurrency 16 and
  64.
  **The default titles sort was a Go problem the port inherited**: its
  correlated `playable` EXISTS is planned from `video_files_owner(owner_kind)`,
  so it scans all 100k episode rows once per series (a c16 batch of 32 did not
  finish in 120 s). Rust was 2.3× faster on it but both were unusable at this
  catalog size; in step 9 the endpoint was measured at concurrency 1 only. A Go
  fix would be an index or a rewritten subquery; **step 10 rewrote the Rust
  query (O30, below)** and left the Go text alone.
- **9.6, the quality pass.** `rg 'unwrap\(\)|expect\('` in non-test code leaves
  54 hits in 16 files: 35 are `Mutex::lock().expect("<area>: lock")` (a poisoned
  lock is a panic in code that held it; Go has no poisoning and no way to
  recover a consistent state, and the message names the lock), and the rest now
  all carry a proof comment: the regex literals in `scan/parse.rs` and
  `search/normalize.rs` (a typo fails the ported Go tests), group 0 of a match,
  the setting keys in `config`'s literal loops, the built 204 status, HMAC's
  any-length key, and the two `Option` fields whose `with_*` builders always set
  them together. **Dead code removed:** `storage::local::version::version_of`
  (a duplicate; `local::version_of` is the live one), `moss-server`'s unused
  `note` helper and its now-unused `std::io::Write` import, and
  `progress::http`'s unused `guard_item`. All 19 remaining `#[allow]`s are
  justified in a comment (test constructors, `clippy::type_complexity` on test
  tables, `too_many_arguments` where Go had that shape, `should_implement_trait`
  on Go's `Add`/`Sub` names, and one serde field Go decodes and ignores). No
  `TODO`/`FIXME`/`unimplemented!` remains. `cargo +nightly udeps` is not
  installed; every dependency of both crates is referenced by name in its
  source. Every public item has a doc comment (one `BoxFuture` alias gained
  one). `scripts/test-accounting.sh`: clean, every Go package ported with
  counts (`mediabytes` 7/11 with four `ResponseWriter`-only cases).
- **A load-dependent test flake, fixed deterministically.**
  `retention_setting_drives_prune_of_finished_jobs` failed 2 of 5 full
  workspace runs (`left: 1, right: 2`): the app's startup `metadata.changes`
  job finishes a few milliseconds into the test and, if it finished before the
  prune, took one of the two slots `KOWNIP_JOBS_KEEP=2` keeps. The test now waits
  for the scheduler to settle, prunes the history empty, asserts it is empty,
  and only then seeds its five canceled jobs. The assertions are unchanged.

### Step 10: the two performance gaps (plan 10.1 and 10.2)

Both are **performance only**: no answer, status, header or row differs, and
the replay stayed 317/317 clean on both databases after each.

- **10.1, the default titles sort (O30).** Go's join-shaped "has a playable
  episode file" EXISTS is now a nested EXISTS in the series branch of the
  titles list and in the shows listing (`catalog/titles.rs`,
  `catalog/store.rs::list_series_page`; those are the only two occurrences of
  the shape under `crates/moss/src`). No migration, no new index.
  **Proof of equal results:** `catalog::tests::titles_equality` (always on,
  both databases through `dbtest`) keeps Go's text as a constant, rewrites the
  production query back into it and requires the same rows for every sort on
  the four edge cases (only-removed file, only-unprobed file, no episodes, one
  probed file of twenty), for both the titles branch and `list_series_page`.
  `crates/moss/tests/titles_equality.rs` does the same over the 9.5 catalog —
  `KOWNIP_TEST_PERF_DB=/tmp/perf/seed/moss.db` for the SQLite copy (110k titles
  plus the edge rows, 589.6 s in release) and `KOWNIP_TEST_PERF_PG=1` with
  `KOWNIP_TEST_POSTGRES_DSN` for a Postgres schema generated with
  `generate_series` in the same shape (49.2 s, seeding included) — comparing,
  for every sort and for a bare query, a library filter, a genre, a tag, a
  search term and a cursor: the row count, every value of every row in order,
  and that each scenario returns rows at all.
  **Re-measured** (`perf_check.py`, same catalog and machine; the harness now
  waits for the scan's metadata job before timing, which is what made `ab`
  report length failures on the titles line, and Go's titles line is 20
  requests at c1 because at 16/64 its answers exceed `ab`'s socket timeout):

  | `GET /api/v1/titles?limit=50` | before (9.5) | after (step 10) |
  |---|---|---|
  | Rust, c1 | 0.21 rps, p50 4.8 s, p99 5.1 s | **337.5 rps, p50 3 ms, p99 9 ms** |
  | Rust, c16 | not measured (unusable) | **608.8 rps, p50 25 ms, p99 48 ms** |
  | Rust, c64 | not measured (unusable) | **589.4 rps, p50 108 ms, p99 146 ms** |
  | Go, c1 | 0.09 rps, p50 11.4 s | 0.1 rps, p50 12.0 s, p99 12.5 s |
  | Go, c16/c64 | — | not measurable (120 s socket timeout) |

  So the line went from 4.8 s to 3 ms at concurrency 1 — about 1600× faster
  than it was, 4000× faster than Go on the same box — and from "never finishes"
  to 600 rps at 16 and 64. Postgres was never slow: it plans Go's join-shaped
  form as a semi-join, which is why the equality run there is fast and the gain
  is SQLite's alone.
- **10.2, one blocking vod hop per playback start (O31).**
  `vodengine::Engine::with_engine` runs a caller's synchronous closure against
  a `&dyn SyncEngine` on one `spawn_blocking`; `playback::start` asks for
  capabilities, the verdict per target selection tries and the manifest
  location inside it (`start::Engine::plan` → `run_on_engine` → `plan_on`), so
  the request makes one hop instead of three. Same calls, order, inputs,
  results and errors. Selection stays async and is driven with a first-poll
  `block_on` that panics if any of its futures ever stops being ready; a new
  `start_asks_the_engine_once` test pins one plan, one verdict and one location
  per start.
  **Measured** (`vodengine::tests::benchmark_engine_hop`, release, ignored by
  default): three hops 29.2 µs, one hop 16.4 µs — **13 µs saved per start**.
  9.5's "about 160 µs" estimate was not reproducible; the hop is ~10 µs.
  On the route (`perf_check.py`): Rust `POST /playback` c1 2090 rps (9.5:
  2066), Go 2645 (9.5: 2583) — still 0.79× at c1, and five interleaved
  repetitions give Go median 2432 against Rust 1931 (0.79×). 13 µs of a 478 µs
  request is 2.7%, below this route's run-to-run spread, so O31 does not move
  the ratio; the remaining c1 gap is the port's general per-request overhead on
  engine-free routes too (movie 0.90×, library titles 0.88×), recorded as a
  residual. At 16/64 Rust leads: 7737/9393 rps against Go's 6698/7339.
  **Peak RSS** over the whole check: Go 280.7 MB, Rust 354.7 MB (9.5: 324.6 /
  333.2). RSS is not compared (O20) and the port now answers 2000 fast titles
  requests per concurrency instead of 5 slow ones, so the shape of the run
  differs; the number is recorded, not explained.
- **Verification.** `cargo fmt -p moss -p moss-server`; clippy
  (`--workspace --all-targets -D warnings`) clean; `cargo test --workspace`
  **3× on SQLite (1088 passed, 3 ignored, 35.7-36.5 s) and 2× with
  `KOWNIP_TEST_POSTGRES_DSN` (1088 passed, 96.1 s and 105.2 s)**; the corpus
  tests (`scan_parity`, `playback_parity`, `app::contract_tests`); both scripts;
  the parity replay **clean twice per database** (317/317); `uv run pytest` 36
  passed, 4 skipped. Every server was stopped. The vod tree briefly failed to
  compile mid-session (its agent was editing `source/httpfile`); the final builds
  and runs were made after it compiled again (handoff R9).

### Step 11: request-path efficiency (plan P1-P7, decisions O33-O36)

Driven by the 2026-11-16 profile (`/tmp/moss-profile/analysis.txt`), which ran
17,000 requests per route against the step-10 release binary at concurrency 1.
Its finding: the request thread spent most of a request waiting on the SQLite
worker, because every statement took a pooled connection and sqlx pings a
connection **on release** (unconditionally) and again on acquire (its
`test_before_acquire`, with no option to turn the release one off). Movie
detail is seven statements, so it made seven acquire/release round trips.

- **P1, no acquire ping (O33).** `test_before_acquire(false)` on both pools.
  Go's `database/sql` never pinged before handing a connection out; a
  connection that died surfaces as the query's own error, which is also Go's
  behaviour. sqlx's release ping has no option and stays, but a request that
  holds one connection now pays it once instead of once per statement.
- **P2, one connection per request on the hot paths (O34).** `Db` gained
  `acquire()` (and a counter of the connections it has handed out); `DbConn`
  is a held pooled connection and `DbRef<'_>` is what a `Query` can target:
  `DbRef::Db(&db)` keeps the old one-connection-per-statement behaviour, and
  `DbRef::Conn(&mut conn)` runs on the held one. Each converted store method
  gained an `_on` sibling that takes `&mut DbRef`; the old signature delegates
  to it with `DbRef::Db(&self.db)`, so the dozens of other call sites did not
  change. Converted: `get_movie`, `get_series`, `get_season`, `get_episode`,
  `external_ids`, `list_images`, `list_movie_files`, `list_episode_files`,
  `list_tracks`, `list_credits`, `list_seasons`, `list_episodes`,
  `list_season_episode_files`, `list_season_tracks`, `get_library`,
  `library_stamps`, `list_titles`, the progress store's `get`, `revision` and
  `list_for_owners`, and the preferences store's `get` and `get_many` — with
  the browse handlers, the three titles routes, the two progress reads and
  playback start holding the connection.
  **Two rules keep the pool from starving:** a held connection is never nested
  with a second acquire, and it never spans engine work. The first is why
  `identity::Access` gained `libraries_on` (implemented by
  `accounts::access::Service` over the held connection, since the access check
  runs between two reads), and why the default on the trait still takes its own
  connection for a service that has no such form (every test double). The
  second is why playback start releases its connection before the probe and the
  vod hop and takes a second one after them — and none at all when it has
  nothing left to read. Without the first rule, eight concurrent non-admin
  detail requests would each hold a pool slot and wait for a second one.
  `identity::{visible_on, can_see_on, visible_libraries_on}` take the
  `Option<&mut DbRef>` so a caller either passes the held connection or `None`.
  **Proof:** `catalog::tests::browse::a_detail_request_holds_one_connection`
  and `a_titles_page_holds_one_connection` assert exactly one acquire per
  request (movie detail, series detail, all titles, a library's titles, a row —
  the last two of which used to be two acquires each, the stamps and the page);
  `playback::start::tests::a_start_holds_one_connection_per_section` asserts two
  for an episode start with saved preferences and a saved position. The counter
  is `Db::acquires()`.
- **P3, no duplicate stamps query (O34's paths).** `browse::revalidate` returns
  the ETag it computed (`Revalidated::Fresh`, or `NotModified` with the response)
  and the three titles routes pass it to `with_cache`, as Go's `cache.go` does.
  A library's titles page is **4 statements before, 3 after**
  (`sqlcount.py`: 3.00 per request); the second SHA-256 is gone with it, and
  `title_etag` now feeds the hash its parts without formatting a `String` per
  stamp.
- **P4, allocation-free column lookup.** `Row::column_index` compares column
  names in place instead of collecting a `Vec<String>` of every column name per
  column read — 400 small allocations per movie row before, none now
  (`Row::columns()` stays for callers that want the names).
- **P5, the session registry stops sweeping everything on every start (O35).**
  `Registry::start` ran a `retain` over every open session on every playback
  (14.4 µs/req in the profile's self time). The sweep now runs at most once a
  second (`SWEEP_INTERVAL_MS`), and **every reader hides an expired session
  itself** — `snapshot` and `counts` go through `gone()` (expired or dropped),
  `touch` already checked expiry, `add_bytes` for an expired session is as
  invisible as for an unknown one. The sweep is then only housekeeping: it
  bounds the map, and no answer depends on when it ran.
  `playback::sessions::tests::readers_hide_expired_sessions_without_a_sweep`
  pins that (it asserts the expired session is still in the map when the
  readers are asked, and that a later pass drops it without changing an
  answer). The id is built once: it is the registry's key, and a listed copy
  takes it from the key in `snapshot` instead of every `start` cloning it twice.
- **P6, middleware and JSON trims.** The mux resolves each route's metrics label
  once at registration (`Arc<str>`, `Route::label`), so `RoutePattern` clones a
  reference and `platform::api::routes::require` no longer copies a `String`
  per request; the request counters' status label comes from a static table (`status_label`,
  every status moss answers); `access_log` builds its method/path `String`s only
  when `RequestLog::wants_api_log()` says the line would be recorded (a new
  defaulted method: `tracing::enabled!` for the tracing log, `Log::enabled` for
  the app's log, `true` for a test double); and `json::GoFormatter` writes
  integers with `itoa`/`utoa` — the same bytes serde_json's own formatter
  writes, without `core::fmt` (serde_json 1.0.150 already used `itoa` there, so
  this is explicit rather than a change; `itoa` is now a direct dependency).
- **P7, playback preferences in one statement (O36).** `user_choices` read the
  playback document, then the audio-language key, then the subtitle-language
  key — three statements (and each only when the previous left a field empty).
  They are one `SELECT key, value FROM user_preferences WHERE user_id = ? AND
  key IN (?, ?, ?)` (`preferences::Store::get_many`, `UserPreferences::get_many`
  with a per-key default for test doubles), mapped back to the same three
  values with the same fallbacks: the playback document's fields first, then
  the legacy language keys where it left a field empty, and the same three
  `ignoring stored preference` lines when the read fails. A playback start is
  **7 statements before, 5 after**. Tests:
  `user_defaults_tests::the_three_preference_reads_are_one_statement` (one
  acquire and equal bytes for all eight subsets of the three keys present, on
  the real store) and `merged_read_keeps_the_same_choices` (the choices for
  nothing stored, each key alone, and all three).

**Nothing about an answer changed**: the replay stayed 317/317 clean twice per
database, and every test that pins a body, a status or a header is unchanged.


  `os.ReadDir`/`os.Stat` inline in its goroutine; the port batches a
  directory's entries and a batch of stats into `spawn_blocking` calls so the
  tokio worker never blocks. The order and the decisions are Go's.
- **The probe uses the task's cancellation token.** `Engine::probe` takes a
  `CancellationToken`; the probe handler passes `Runtime::cancel_token()`, so a
  canceled or preempted probe stops vod. `probe_now` (no task) passes a fresh
  token.
- **The walk's after-directory hook is async and takes the token.** Go's
  `afterDir` func field took the context; the Rust `AfterDir` trait is the same
  seam, so a test can hold a walk and release it by cancelling.
- **`metadata::Store` has capability methods.** Go type-asserts the store to
  `titleStore`/`staleStore`/the credits-backfill interface; the Rust trait has
  `titles()`, `stale()` and `credits_backfill()` returning the capability or
  `None`.
- **A partial write returns Go's `(matched, err)` pair (O15).** `refresh_movie`
  and `refresh_series` return `(Option<Outcome>, Option<Error>)`: an error
  before the metadata is applied carries no outcome, an error after it carries
  `Matched`, and a cancelled refresh ends with `Canceled`. The library loops
  count a cancelled-but-matched title as matched, per Go.
- **Cancellation is a task-local the provider reads.** Go passed a
  `context.Context`; the port scopes the token with `metadata::with_cancel`,
  and the TMDB client stops its limiter wait, request and retry sleeps when it
  fires. The limiter's `wait_cancelled` is that path; `wait` is the
  never-cancelled form.
- **``sweep_titles` takes the token.** Go's `SweepTitles(ctx, …)`;
  the port passes it to each refresh.
- **Task traffic is a `tokio::task_local`.** Go marks the context; the port
  scopes `metadata::task_traffic`, which the TMDB limiter reads through
  `is_task_traffic`.
- **The TMDB `Retry-After` parser accepts seconds only.** Go also parses an
  HTTP date; TMDB sends seconds. A missing or malformed value waits a second,
  as Go does.
- **Image content types are parsed by hand.** `mime.ParseMediaType` becomes a
  split on `;` and a lowercase compare; the accepted types (JPEG, PNG, WebP)
  and the 20 MiB cap are Go's.
- **`engine_over_source` in `vodengine::adapter`.** The parity test needs a real
  engine; the constructor lives in the boundary module (not in the test) so
  `scripts/check-vod-boundary.sh` stays strict.
- **The jobsapi collaborator harness keeps its `TestDb`.** On Postgres,
  dropping the guard drops the schema; a harness that only hands the `Db` on
  sees `relation "jobs" does not exist`. Every fixture keeps the guard alive.
- **O13 is implemented.** `storage::local::DbLocator` keeps up to four
  connections of its own (`rusqlite` on the SQLite file in WAL with
  `busy_timeout` 5000, or `postgres` clients), hands them out through a mutex
  and a condition variable, and never touches the sqlx pool or vod's index
  connection. The scan parity test opens vod's `Source` through it.
- **`Starter` keeps `NotFound`.** Go wraps the library lookup with `%w`, so
  `errors.Is(err, catalog.ErrNotFound)` holds; the first port flattened it to a
  message. The unknown-library test found it.
- **The changes gap warning compared milliseconds to nanoseconds.** The port
  compared `now - last` (ms) with the feed's window (ns), so the warning never
  fired and the clamped `since` was only reached by accident. Fixed: the
  elapsed time is converted to a duration first. Found by
  `timed_refresh_gap_warning`.
- **`tmdbstub`'s catalogue matched Go's.** The port's default catalogue was a
  subset (no Game of Thrones, two Breaking Bad episodes); the stub's own client
  test exposed it and it now matches Go's.
- **The stub's variant endpoint reads any content type.** Go's stub decoded
  the PUT body whatever its `Content-Type`; the Rust stub's JSON extractor
  answered 415 to a plain body, so it now parses the bytes itself.

### Go bugs ported as they are (step 5)

- **The limiter can starve task traffic.** Both buckets are capped at
  `burst*share` for tasks, so a configuration with `burst*share < 1` never
  gives a task a token (`task` refills to less than 1 and the wait loop
  repeats). Ported as is; no moss configuration reaches it (the defaults are
  40 and 0.8) and Go's own test uses `share: 1` for that case.

## Step 6 (search)

Ported 2026-11-15, all tests included. `catalog::search` is the index
(`search_docs` plus FTS5 on SQLite or a weighted tsvector on Postgres, created
in code with `SCHEMA_VERSION`), the folding, parsing and snippeting, the
phased query, the search cursor, indexing and reindexing, the rebuild job
(`reindex`/`search.reindex`), `GET /api/v1/search`, `GET /api/v1/search/online`,
`GET /api/v1/metadata/{id}` and `GET /api/v1/admin/search`
(`admin::adminsearch`, with `catalog::Store::search_files`).

Counts (Go / ported / deferred / not portable): `catalog/search` 25 / 25 / 0 /
0, plus `BenchmarkSearch` and `TestSearchLatency` (`benchmark_search`,
`search_latency`); `admin/adminsearch` 0 / 0 / 0 / 0 — Go has no package tests,
so the port adds five of its own (kinds and order, files/roles/jobs, filters and
limits, bad requests, the `path.Dir`/`path.Base` helpers); `admin/jobsapi` 34 /
33 / 1 / 0 (the step-8 dashboard test remains); `server` 58 / 21 / 37 / 1 — the
four step-6 server tests are ported (`online_search`,
`online_search_without_providers`, `admin_search`, `user_settings_registry`).

### What is checked, and how

- **Folding, for every scalar value.** `search/fold_parity.rs` rebuilds Go's
  full fold table from the Rust `fold` for all 1,112,064 scalar values and
  checks the SHA-256 in `parity/fixtures/search-fold.txt.sha256` and every
  differing entry in `parity/fixtures/search-fold.txt`. It takes about three
  seconds and is part of the normal suite.
- **A Go-built index.** `search/parity.rs` copies
  `parity/fixtures/sqlite/moss.db` (never writing to the fixture), opens it with
  the Rust code — `ensure_schema` must report *no* rebuild — and replays Go's
  recorded answers from `browse-search.json` byte for byte: the seven
  `/api/v1/search` requests and the admin search request (8 answers).
- **Result order** is Go's, ties included: `run_phase` compares the full
  `(grp, tier, disc, kind_rank, year_miss, rank, sort_title, kind, ref_id)`
  tuple, so paging walks the same order the unpaged query returns
  (`paging_is_stable`, `discovery`, `access`).

### Differences from Go (step 6)

- **Go's Unicode category table is embedded.** `search/categories.rs` is
  generated from Go's own `unicode` package (Go 1.26 ships Unicode 15.0.0):
  1,932 ranges of separator/`Mn`/letter/`Nd`. `fold` must agree with Go, not
  with the newest Unicode, and characters assigned in Unicode 16-18 (22,158 of
  them: CJK extensions, new scripts, Latin additions) are letters to Rust's
  crates and separators to Go. Using the crates' categories produced exactly
  those differences; the table makes both agree by construction, and the
  full-table test proves it. `strings.EqualFold` becomes a lowercase
  comparison, which is the same answer for every value moss stores.
- **The search cursor is base64url JSON, as Go writes it.** The brief for this
  step said "raw JSON, no base64"; Go's `encodeCursor` is
  `base64.RawURLEncoding` of the short-key JSON, and the port follows the Go
  code (handoff ground rule). A raw-JSON cursor would not decode a cursor a Go
  server produced, or the other way round.
- **`search::Index` is an `Arc<dyn catalog::Indexer>`.** Go's store held a
  concrete `*search.Index`; the port's store holds the trait, so the index is
  reached through it. `title_match` stays synchronous (it only builds SQL), as
  Go's did.
- **One `Querier` type for the write path.** Go's `querier` interface (pool or
  transaction) is a single `&mut Tx` in the port: every index write already ran
  in the caller's transaction, and the schema/rebuild paths open their own.
- **Online provider calls run one after another.** Go fired one goroutine per
  (provider, kind); the port awaits them in order. The answers, their order and
  the cache are Go's; only the latency with several providers differs, and moss
  configures one.
- **`OnlineStore`, `OnlineProvider` and `Titles` are traits** (Go used
  `*catalog.Store` and an interface it type-asserted). `ProviderError` stands in
  for Go's `ErrProviderNotConfigured` sentinel: `NotConfigured` is skipped,
  `Failed` is counted.
- **The admin search's sources are callbacks with a boxed future**, including
  `library_name` (Go passed a `context.Context` and blocked). Go's
  `internal/server` never wires a `Jobs` source, so production admin search has
  no job hits; the port keeps that (`Sources::jobs` stays `None` in the server
  test too).
- **`adminsearch::pages()` is a function, not a package variable**, to keep the
  `registry::Entry` list out of mutable statics.
- **The in-app search is mounted only for a signed-in user.** Go's package test
  mounted the handler alone, so `TestHTTPAccess`'s anonymous case answered 200
  with no hits; the ported test asserts the route's `user` gate instead (401),
  the same difference already recorded for the catalog handlers in step 3.
- **Seeding the 110k-title benchmark corpus is slower than Go's.** The rows go
  in one `INSERT` at a time through sqlx (Go did the same through
  `database/sql`); Rust takes about 60 s against Go's 21 s for the seed and
  index, while the index itself builds faster (12.3 s against 17.1 s). Query
  times are below.
- **The benchmark corpus uses a from-scratch PCG64.** `math/rand/v2`'s exact
  stream is not reproduced, so the two corpora differ in their random words;
  both are 10k movies, 2k series and 100k episodes with the same query list, so
  the comparison is like for like in shape, not in bytes.

### Go quirks ported as they are (step 6)

- **The Postgres cursor comparison does not use `COLLATE "C"`.** `ORDER BY`
  sorts `sort_title`/`kind`/`ref_id` with `COLLATE "C"`, but the keyset
  comparison `(h.sort_title, ...) > (?, ...)` uses the database's default
  collation. On a database whose default collation orders text differently from
  byte order, a page boundary could repeat or skip a row. Ported verbatim; the
  test container's collation agrees with `C` for the titles the tests use.
- **A rebuild reports progress from a second task.** The rebuild holds the write
  transaction, so the progress flush (which needs the database) would block it;
  Go used a goroutine with a 250 ms ticker and the port uses a `tokio::spawn`
  with the same cadence.
- **The scan fixture's `finish()` deadline is 90 s, not 20 s.** That test walks
  a library and retries probes; on Postgres it takes 16-18 s on an idle machine,
  so a full suite on a busy one pushed it past 20 s and failed
  `scan_failed_list_is_capped`. The harness, not the behaviour, changed.
- **An SxxEyy query drops the series title from the episode's fields.** It is
  matched through the parent column, so `explain` reports `series` only when
  `HasSxE` is set.

## Step 7 (playback, `/video/`)

Ported 2026-11-15. `playback` (the shared user id and next-episode rule),
`playback::signedlink`, `playback::sessions`, `playback::admission`,
`playback::mediabytes`, `playback::activity`, `playback::selection` (+ defaults),
`playback::start` (+ facts and user defaults), `playback::progress` (store,
thresholds, resume, items, HTTP, series) and the `/video/` mount
(`server::video`, with `server::playback`'s session adapter).

Counts (Go / ported / deferred / not portable): `internal/playback` 4 / 4 / 0 / 0;
`playback/selection` 44 / 44 / 0 / 0; `playback/start` 80 / 80 / 0 / 0;
`playback/progress` 26 / 26 / 0 / 0; `playback/sessions` 13 / 13 / 0 / 0;
`playback/signedlink` 8 / 8 / 0 / 0 (plus Go's `FuzzVerify`, ported as a seeded
`fuzz_verify`); `playback/admission` 12 / 12 / 0 / 0; `playback/activity` 11 / 11
/ 0 / 0; `playback/mediabytes` 11 / 7 / 0 / 4.

### The Go tests that cannot be ported (mediabytes)

Go wrapped an `http.ResponseWriter`. axum has no writer to wrap, so the port
counts the response *body* as it streams; the four tests that assert writer
interfaces have no counterpart.

| Go test | Package | Reason |
|---|---|---|
| `TestWrapReadFromCountsAndDelegates` | `playback/mediabytes` | `io.ReaderFrom` delegation is a `ResponseWriter` interface detail; the body wrapper counts every data frame once, which the streaming tests cover. |
| `TestWrapReadFromWithoutUnderlyingReaderFrom` | `playback/mediabytes` | Same: there is no `ReadFrom` to fall back from. |
| `TestWrapFlushReachesFlusher` | `playback/mediabytes` | `http.Flusher` is net/http's; hyper flushes its own body. |
| `TestWrapUnwrapsForResponseController` | `playback/mediabytes` | `http.ResponseController` and its `Unwrap` chain do not exist in axum. |

### What is checked, and how (step 7)

- **Signed links, against Go's own bytes.** `signedlink/tests.rs` reads
  `parity/fixtures/signed-links.json`: every Go-issued token verifies (file id,
  session claim and expiry), every reject vector reports its recorded reason,
  a token is dead at its expiry second, and `issue_session` reproduces each
  token byte for byte. RFC 4231's HMAC-SHA256 vectors pin the construction
  independently of Go, and `fuzz_verify` runs a seeded corpus of 5,000 malformed
  and truncated tokens through `verify`.
- **`/video/`, end to end through the real vod engine.**
  `crates/moss/tests/playback_parity.rs` (skipped without `KOWNIP_TEST_CORPUS`)
  copies `avc_aac.mkv` and `avc_aac_subs.mkv` from the corpus into a temp
  library, scans them through the real `VodAdapter` and the O13 locator, serves
  a real axum app over TCP, starts playback for hls/fmp4, hls/mpegts, dash/fmp4
  and a subtitle profile, follows the signed links (master or manifest, media
  playlist, init, one segment, the subtitle document) and compares status,
  `Content-Type` and body SHA-256 with `tests/fixtures/playback_go.json`. All
  four cases match. The engine is built by `vodengine::adapter::open_engine`
  (Go's `newVodEngine`) with the activity recorder's hooks installed, and the
  test asserts those hooks saw every served artifact (a successful `segment`
  request among them). The fixture comes from
  `parity/gotools/playbackdump`; see `scripts/playback-parity.md`.
- **Selection against the probe corpus.** `select_probe_corpus` runs every
  `vod/testdata/probe/*.json` through `select`, as Go's test did: a selection or
  a typed refusal, never a panic.
- **Progress against a real store.** The progress handler tests use a real
  `Store` over `dbtest` and a fake catalog, so the SQL (the upsert, the revision
  bump, the batched IN list, the continue-watching order) is exercised on SQLite
  and Postgres alike.

### Differences from Go (step 7)

- **The engine question is synchronous, as Go's is** (O32). Go's
  `selection.Select` took a synchronous
  `canServe func(*vodengine.MediaInfo, vodengine.Target) (Verdict, error)`.
  During step 7 the port made it async (`CanServeFuture`, awaited per attempt)
  because the engine is async (every vod call is in `spawn_blocking`, O4); O31
  then drove it inside one hop with a first-poll `block_on`. Since O32
  `select`/`select_with_defaults` take `&selection::CanServe`, a synchronous
  `Fn(&MediaInfo, &Target) -> vodengine::Result<Verdict>`, and
  `start::plan_on` passes `SyncEngine::can_serve` straight in on the engine's
  blocking thread, so the attempt order and the calls are Go's with no driver
  in between.
- **The start collaborators are async traits.** `start::{Items, Engine, Prober,
  Sessions, Progress, UserPreferences}` are `#[async_trait]` traits (Go's
  interfaces with a `context.Context`). Every [`vodengine::Engine`] is a
  `start::Engine` through one blanket impl, because Go's `*vod.Engine`
  satisfied the subset directly.
- **`start::Progress` takes the user id.** Go's `ResumePosition(ctx, ...)` read
  the identity out of the context; the port passes `user_id` explicitly, as the
  rest of the Rust HTTP layer passes `Option<&User>`.
- **`Sessions::open` and `UserPreferences::get` report a message.** Go returned
  `error`; the port returns `Result<_, String>`, because nothing inspects those
  errors beyond logging them as a 500.
- **`/video/` is one handler, not a middleware chain.** Go mounted
  `StripPrefix("/video", signer.Middleware(trackSessions(reg,
  counter.Wrap(engine.Handler()))))`. `VideoMount::handle` does the same in
  order: verify the token (`Signer::authorize`, which also returns the
  still-escaped rest path), touch the session and install its byte sink, hand
  the request to vod, map the response, count the bytes. A refused link is Go's
  `http.Error` page (status text and a newline, `text/plain`,
  `X-Content-Type-Options: nosniff`).
- **The mount applies net/http's implicit framing.** `vod::api::Response` carries
  Go's handler header map before the transport's framing, so the mount adds the
  `Content-Length` net/http's `chunkWriter` computes for a page that fits its
  2048-byte buffer and nothing for a larger page (chunked) or a HEAD request.
  `Date` is hyper's, as it was net/http's.
- **`mediabytes` wraps the response body, not the writer.** axum has no
  `ResponseWriter`; `Counter::wrap` maps every data frame and counts it as it
  streams. See the not-portable table above for the four writer-interface tests.
- **The activity summary goes through a one-method `Log` trait.** Go took a
  `*slog.Logger`; `activity::Log::info(message, fields)` renders
  `playback activity requests=… bytes=… …` through `tracing` in production and
  into a captured buffer in the tests. The hook queue is a
  `tokio::sync::mpsc` channel with `try_send` (a full queue counts a drop), the
  consumer is a tokio task, and `Recorder::close` is async.
- **HMAC-SHA256 is built in `signedlink`.** The standard RFC 2104 construction
  runs over the crate's one `sha2` (0.10); adding the `hmac` crate would have
  linked a second `sha2` (0.11) or bumped the one every token hash uses. RFC
  4231's vectors and every token in `parity/fixtures/signed-links.json` pin it,
  and `go_issued_links_verify_and_rust_issues_the_same_token` proves the port
  issues byte-identical tokens.
- **`DefaultsHolder` is an `RwLock<Defaults>`** where Go used an
  `atomic.Pointer`; each `get` hands out one consistent copy, as Go's did.
- **The admission caps live in the mutex.** Go kept `maxStreams`/`vodMax`/`ttl`
  on the struct beside the mutex; the port keeps them in the guarded state, so a
  `SetMaxStreams` and an `Admit` cannot see different values.
- **`signer.authorize` splits the escaped and decoded paths.** Go's middleware
  read `r.URL.Path` and rebuilt `RawPath`; the port percent-decodes the path for
  the token and segment checks and keeps the arrival spelling of the rest, so
  vod sees the same escaped path. A path whose decoded and escaped segment
  counts disagree falls back to default-encoding.
- **The series-progress version struct renames its fields.** Go's struct had no
  JSON tags, so the ETag hashes `Format`/`User`/`Revision`/`Episodes`;
  `serde(rename)` reproduces the same key order and bytes.
- **The jobsapi list test moves the store's clock.** Two jobs created back to
  back can share the port's millisecond stamps, and the tie falls to the random
  id; Go kept nanoseconds. `-test-threads=1` caught it once, so the test sets
  the store's clock forward between the two inserts. Harness only.
- **`scripts/check-vod-boundary.sh` needs a delimiter before `use vod`.** Its
  `use vod` alternative matched the prose "beca*use vod* …" in a doc comment;
  the pattern now requires a non-word character before it. Comment-only change
  to the check.
- **Test-harness seams only.** `Handler::start` is `pub(crate)` so the start
  package's "no identity" test can mount the endpoint without the gate, as Go's
  package test mounted it; `progress::testenv` is the shared fixture for the
  progress handler tests (a real store, a fake catalog, an in-process router).

### Step 8 ported the last deferred tests

The playback parts and the admin, `/app/`, app-composition and `cmd/moss` tests
listed here until step 8 are now ported under their Go names, so the lists are
gone. Notes on how they were built:

- `TestStreamSessionMapsFacts` is `server::playback`'s `stream_session_maps_facts`.
  `TestStartFactsReachTheRegistry` and `TestClientNameFlowsToStreamItem` are
  ported against the session registry's snapshot (the facts Go asserts are the
  registry's) and against the streams view's mapping.
- `TestLibraryPatchDeleteAndProgress`'s delete half now runs the real delete
  through the composed route table (busy check, cache invalidation, the
  `watch_progress` cascade).
- The server package's 58 tests run over a real `app::App` and the full route
  table (`server::app_tests*`), as Go's `newEnv` built them: an injected engine,
  a scripted TMDB stand-in for the online-search policy, and an in-process
  request that carries a loopback `ConnectInfo` so the loopback-only routes
  behave as they do over a socket.
- `TestRemovedFileLifecycle` includes the two `Locate` assertions through
  `storage::local::DbLocator` (the locator vod opens files with), on a
  file-backed database because a second connection cannot see `:memory:`.

## Step 8 differences from Go

- **Admin sources are async where the port needs a store read.** Go's
  `streams.Source`/`streams.Positions` and `hardware.Source` are synchronous.
  The port's session view needs the users table (a display name) and the
  progress store, both async, so `streams::body` and
  `hardware::Handler::body` are `async fn`. `/api/v1/admin/streams` and
  `/api/v1/admin/transcode/hardware` answer identically.
- **A web-app directory without `index.html` answers Go's 404, not a directory
  listing.** `http.FileServer` lists a directory; a Vite build always ships
  `index.html`, and the port serves only the behaviours the app uses (the plan's
  list). Recorded here rather than reproduced.
- **The web app's content types are this machine's Go table**, read with
  `parity/gotools/mimetypes`: `.ico` is `image/x-icon`, `.map` and
  `.webmanifest` are unknown to `mime.TypeByExtension` and are sniffed as text,
  as Go's `ServeContent` does.
- **The mux now prefers an exact route over the subtree it sits in** (`GET /app`
  over `GET /app/`), which is Go's `ServeMux` specificity. The old comparison
  picked the longer pattern, so `/app` answered 307 instead of the registered
  308. Pinned by `web_app_redirects`.
- **`settings::Service` serialises patches with a `tokio::sync::Mutex`.** Go's
  `sync.Mutex` cannot be held across an await; the ordering ("a later patch sees
  the earlier one") is the same.
- **The log level is a `platform::logging::Handle`**, with `Memory` as the test
  double; the binary's tracing reload handle is still to come (1.8).
- **The folder import decodes `items` leniently**, as Go's create request does:
  a missing name/kind/root_path is an empty string and the validator names it.
- **`admin::useradmin`/`admin::accessadmin` tests are checked against Go's
  recorded answers** in `parity/recordings/sqlite/recording.json` (status, code,
  message, body fields), since the Go packages have no unit tests. Ids and
  timestamps are compared by shape, not value.
- **Dashboard memory**: `dashboard::resources_source` takes a
  `MemoryStats` trait. `crates/moss-server` installs `tikv-jemallocator` as the
  global allocator and reads `stats.allocated` / `stats.resident` after an epoch
  advance (O20); without the allocator the section is `null`.
- **Live settings share `platform::live::Live<T>`** (`RwLock<Arc<T>>`) instead of the
  plan's `ArcSwap`, because `arc-swap` is not a dependency and adding one for
  three values was not worth it. Readers load on every use, so a PATCH applies
  at the next request, as Go's shared pointers did (O22). The scan interval, the
  link TTL and the metadata max age are `AtomicI64` nanoseconds.
- **`LibraryRoots::root_paths` is async** and reads the catalog on every
  work-dir check, with no cache (O23).
- **`libraries::Busy::busy` is async**: the busy check reads the scheduler's
  store, which is async in the port.
- **A deleted library's vod cache is invalidated before the answer.** Go passed
  the engine (whose `Invalidate` was synchronous) as the invalidator. The port's
  `Invalidator::invalidate` is async (vod's `Engine::invalidate` is) and the
  delete route awaits it, as Go did (O27); the response is written only once
  every removed file id has been invalidated. `delete_awaits_the_vod_invalidation`
  blocks the invalidation and proves the answer waits.
- **An internal 500's cause rides on the response and is logged by the access
  log.** Go's `api.WriteError(w, log, err)` logged it inside the writer. The
  port's `api::write_error` has no logger, so it attaches `api::InternalCause`
  to the response and the server's request-log middleware reports it, which
  keeps it out of the client body exactly as before.
- **The request log is a `RequestLog` trait** on `server::Deps`; the app passes
  one that writes through its `app::Log`, so tests read the log the same way
  they read the app's own lines. The recoverer turns a handler panic into the
  JSON 500 and logs it there.
- **The `moss` binary serves through hyper-util rather than `axum::serve`**:
  HTTP/1 with `header_read_timeout(10s)` (Go's `ReadHeaderTimeout`) and
  `hyper_util::server::graceful::GracefulShutdown` with a 15 s deadline, after
  which the connection tasks are aborted. **Go's 2-minute `IdleTimeout` is not
  reproduced**: hyper 1 has no keep-alive idle timeout, and the plan allows
  recording the difference. A client that keeps a connection open with no
  request will see it stay open until the peer or the OS closes it.
- **`--ephemeral`** creates `$TMPDIR/moss-ephemeral-<pid>-<nanos>` (Go's
  `os.MkdirTemp` naming differs), sets `KOWNIP_SERVER_DATA_DIR`, generates a 32-byte hex
  `KOWNIP_PLAYBACK_SIGNING_KEY` from `/dev/urandom` unless one or its `_FILE` is set, and
  removes the directory on exit including on error.
- **`app::build_version()`** returns `KOWNIP_BUILD_VERSION` when the build sets it
  (`option_env!`; Go used `-ldflags -X`) and `dev` otherwise, which is what the
  recordings hold.

### Step 9: the parity replay is clean on both databases

`cargo build --release -p moss-server`, then from `parity/`:
`uv run moss-parity replay --moss-bin ../target/release/moss --stub-bin
/tmp/tmdb-stub-go --recording recordings/sqlite --out /tmp/replay-sqlite`
(Postgres: `--db postgres --recording recordings/postgres`, after
`uv run moss-parity pg up`). **317 of 317 requests match, three times in a row
on SQLite and three times on Postgres 17**; coverage is 96/96 operations on
both. The step-8 replay had 50 differences; each cause and its fix, with Go as
the oracle and a Rust test pinning it:

1. **JSON object key order** (about 30). A body built as a `serde_json::Value`
   sorts its keys, because `serde_json::Map` is a `BTreeMap`; converting a
   typed struct with `serde_json::to_value` did exactly that. Per O24 every
   such body is now a typed struct in Go's field order (never
   `preserve_order`, which would change vod's output too). The places that
   had gone through a `Value`:
   - `catalog::browse`'s title lists: `TitleListResponse.items` is now an
     untagged enum of the movie and series list structs, not
     `Vec<serde_json::Value>` (`title_items`).
   - a job's `progress` and `result`: the scheduler keeps them as
     `tasks::RawJson` — Go's `json.RawMessage`. The producer serialises its
     struct once with `tasks::to_raw` (Go's field order), the store writes that
     text unchanged, and the API re-emits it; `Runtime::report`/`set_result`
     take and return `RawJson`, and the metadata handlers parse the previous
     result with `from_str(value.get())`. This also fixed the jobs list, the
     job detail and the dashboard's `jobs.recent`.
   - the jobsapi's rendered results (`JobResults::render`,
     `MetadataResultJson`, the scan result) and its conflict `details`.
   - the dashboard's `activity.recent` and `streams` sections
     (`dashboard::ActivityFn`/`StreamsFn` carry raw JSON).
   - the library import response (`ImportResponse`).
   - error `details`: `api::Error.details` is raw JSON, serialised at
     `with_details` time, so the playback refusal's `reasons` keep the
     `UnavailableTrack` field order (Go's map has one key).
2. **`Content-Length` on bodies over net/http's 2048-byte buffer** (20 in
   Rust, 17 in the step-8 run). Approved by O25 and relaxed by the
   `o25-content-length` allowance, not changed: Rust computes the length from
   the buffered body. `/metrics`, `/openapi.yaml`, `/openapi.json`,
   `/api/v1/admin/config` (all three calls), the title lists and the two
   `invalid_json` answers.
3. **`invalid_json` message text** (`#37`, `#38`, `#229`). The approved
   difference in handoff section 2; the `approved-invalid-json-message`
   allowance ignores only `error.message` (and the `Content-Length` that is its
   length). Code, status and every other key must match.
4. **The web app's 404 carried `Cache-Control: no-cache`** (`#17`). Go's
   `serveError` deletes `Cache-Control`, `Content-Encoding`, `ETag` and
   `Last-Modified` before `http.Error` writes the body, because `webAppHeaders`
   set the policy on the way in. The port's `not_found` marks the response and
   the cache wrapper skips it (`webapp::ServeError`).
5. **The queue log stream wrote an extra `: keepalive`** (`#79`). Go's
   `time.NewTicker` first fires after one whole interval; `tokio::time::interval`
   fires immediately. Both SSE streams now use `tokio::time::interval_at(now +
   interval, interval)` (the log stream for its poll ticker too), and
   `queue_log_stream_keeps_alive_when_quiet` asserts nothing arrives before the
   interval.
6. **The session cookie's `Max-Age`** (`#19`, found by the fixed replay):
   `2591999` in Go against `2592000` in the port. Go computes
   `int(time.Until(expiresAt).Seconds())` on a nanosecond clock, so a 720 h
   session written a moment later reads one second short; the port's
   millisecond `Timestamp::now()` read exactly 720 h. `auth::max_age` now
   divides a nanosecond wall-clock reading (Go's formula, `max_age_at` pins
   the truncation).
7. **The admin user message** (`#221`): Go answers
   `users: invalid password: at least 12 characters` (it passes `err.Error()`),
   the port only the reason. `useradmin::map_error` passes the whole error.
8. **Postgres: the binary could not start.** Found by the first Postgres
   replay. `postgres::Client` drives a small runtime of its own, so creating
   or dropping one on an async thread panics ("Cannot start a runtime from
   within a runtime"), and the vod index (O5) and the locator (O13) are
   synchronous clients. `App::new` now builds the engine in
   `spawn_blocking` (as every other vod call already was), the index
   connection is opened on a thread with no runtime, and one reference to it
   was kept for the life of the process because vod drops its own clone
   wherever the engine dies (**superseded 2026-11-16**: vod notes V6 makes
   `Database` create and drop safe off the runtime, so the engine owns the
   index and releases it; pinned by
   `indexdb::tests::a_postgres_index_connection_lives_and_dies_inside_the_runtime`,
   which counts `pg_stat_activity` connections); the locator's idle
   connections are closed on a plain thread. All vod use stays on blocking
   threads, where the crate is happy.
9. **The timed metadata refresh started twice at startup.** The step-8 replay
   was sometimes missing the `metadata.changes` metrics (`#4`) because the
   spawned `RunTimed` had not run when the first scrape was taken. Running its
   first pass in `App::new` before the listener starts fixed that, but
   `RunTimed` then started a *second* changes job, whose feed answered 404 and
   retried, holding the only worker (the replay's title refresh timed out).
   `Tasks::start_changes_now` marks the first pass done and `run_timed` skips
   only that one; later passes run as before.
10. **O12's consequence in the metrics** (`#283`): the two metrics scrapes
    record the statuses the five library answers got, so on Postgres Go's
    recording holds `code="500"` counters that Rust does not have. The O12
    entry therefore names the two metrics scrapes too: on Postgres they are
    compared against the SQLite recording, whose only difference from the
    Postgres one is exactly those lines.
11. **A test flake, fixed in the test.** `retention_setting_drives_prune...`
    counted *every* canceled job after pruning to `KOWNIP_JOBS_KEEP`, so the
    startup `metadata.changes` job (now always created before the test body)
    could take one of the two kept slots. It counts the `reindex` jobs it
    seeded; the per-id assertions are unchanged. It still failed 2 of 5 runs
    under full-workspace load (the job finishing *after* the seeds), so step 9
    made it settle the scheduler and clear the history before seeding (see
    "Step 9: the vod integration ...").

### Step 9's data checks (9.2)

- **Passwords.** `accounts::users::tests::go_password_fixtures_verify_or_are_refused`
  reads `parity/fixtures/passwords.json`: 29 candidates over the 10 hashes Go
  wrote (each right password verifies, each wrong one is refused) and 8 damaged
  or foreign hashes, all refused exactly as Go's `verifyPassword` refuses them.
- **The real database.** `parity/tests/test_realdb.py` copies the developer's
  `.data/moss.db` and `images/`, seeds a parity administrator through Go's
  users store (`parity/gotools/seedadmin`), and runs Go moss and Rust moss over
  two copies of it. **Every answer compared is equal**: `/healthz`,
  `/api/v1/server`, the libraries, the first two title pages of every library,
  a movie, a series with its seasons and episodes, three searches that exist,
  continue-watching, and the admin dashboard without its process resources
  (18 answers, no difference). The session Go's store created works on both
  servers.
- **Hand-over.** `parity/tests/test_handover.py` writes with one server and
  reads with the other, in both directions, on SQLite and on Postgres 17:
  setup, the user, a library and its scan, a progress write, then libraries,
  titles, the movie, progress, continue-watching, the session cookie and a
  fresh sign-in with the password the first server stored. The
  `schema_migrations` rows are identical before and after the second server
  starts, so **neither re-runs a migration** (Go after Rust, and Rust after
  Go).

## Differences from Go

- **No ping before a pooled connection is handed out, and one connection per
  request on the read paths** (handoff O33/O34, plan P1/P2). Go's
  `database/sql` never pinged before use either, so the first is not a
  behaviour difference at all; the second changes *when* a connection is
  released, not what a statement answers. The rules a future request path must
  follow: a held connection is never nested with a second acquire (pass it
  through `identity::{visible_on, can_see_on, visible_libraries_on}` and the
  `_on` store/trait methods instead of letting a collaborator open its own),
  and it never spans vod work.
- **The session registry's sweep is rate-limited** (handoff O35): Go swept on
  every start, snapshot and count. Readers filter expired sessions themselves,
  so the answers are identical; only the map's size between passes differs.
- **A playback start reads its three preference documents in one statement**
  (handoff O36). Same values, same fallbacks, same log lines; the SQL text
  changes and the port's output does not.
- **The series listings ask "has a playable episode file" with a nested EXISTS**
  (handoff O30, plan 10.1): where Go writes `EXISTS (SELECT 1 FROM episodes e
  JOIN video_files f ON f.owner_id = e.id WHERE e.series_id = series.id AND
  f.owner_kind = ? ...)`, the port writes `EXISTS (SELECT 1 FROM episodes e
  WHERE e.series_id = series.id AND EXISTS (SELECT 1 FROM video_files f WHERE
  f.owner_kind = ? AND f.owner_id = e.id ...))`. This is **performance only**:
  the same rows, the same order, the same columns, proved by
  `catalog::tests::titles_equality` (always on) and `tests/titles_equality.rs`
  (the seeded 110k-title catalog, gated by `KOWNIP_TEST_PERF_DB` /
  `KOWNIP_TEST_PERF_PG`). SQLite planned Go's shape from
  `video_files_owner (owner_kind, owner_id)` with only `owner_kind` bound and
  scanned every episode file once per series; the nested form drives from
  `episodes_series (series_id, number)`. Postgres planned the old shape fine, so
  the gain is SQLite's.
- **The scheduler is async, one task per worker.** Go starts a goroutine per
  claimed task and a dispatcher goroutine. The port spawns a tokio task per
  claim and one dispatcher task; the state they share is behind the same single
  `Mutex` Go's `mu` is, and the store's transaction lock still serialises the
  database. The claim is not made with the scheduler's lock held (Go held it
  across the claim); the index entry is removed first and re-added on a stale
  or failed claim, which is the same outcome without holding a `MutexGuard`
  across an await.
- **Cancellation carries a cause.** Go's `context.WithCancelCause` is a
  `CancellationToken` plus a `Mutex<Option<Cause>>` on the run; `Cause` is
  Go's `errShutdown`/`errPaused`/`errPreempted`/`errCanceled`/`errTimeout`/
  `errNoProgress` set. Handlers see the token (`Runtime::cancel_token`) instead
  of `ctx.Done()`.
- **The index scans; Go uses heaps.** `index.rs` holds one `BTreeMap` of
  entries and compares the ready ones at each pick instead of three
  cross-referenced heaps per lane-set bucket. Same order (effective priority,
  boost, created, id), same "skip a lane-set whose lanes are full", same aging
  rule; O(n) per pick instead of O(log n), which moss's tens of tasks do not
  notice. Aging is recomputed from `since`/`now` rather than baked into a heap,
  so a comparison still never reads the clock.
- **`Store::claim` returns `Option<Task>`.** Go's `(Task, ok, error)` becomes
  `Ok(None)` for "no longer pending"; every caller distinguished exactly those
  two cases.
- **`Store::insert_job` returns the active job as a value.** Go returns the job
  *and* `ErrJobActive`; Rust returns `(Job, EnqueueResult, Option<Error>)` so
  the job is not lost with the error.
- **A panicking handler fails the task.** Go's `recover()` turns a handler
  panic into an error that is logged and retried. The port runs the handler in
  its own tokio task and maps a join error to `panic: ...`, which the same
  outcome path retries. A `panic = "abort"` build would not catch it; nothing
  in moss sets that. `TestPanicIsRecoveredAndLogged` is ported and checks the
  same `panic: boom` last error, the `task panicked` job-log line and its
  `kind`/`key`/`task`/`panic` attributes.
- **An unknown stored job or task state is an error.** Go casts the column to
  a named string and carries on with a value that matches nothing; the port's
  `JobState::parse`/`TaskState::parse` return `tasks: unknown ... state`,
  which only a hand-edited database can reach.
- **`tasks` timestamps are milliseconds.** Go keeps `time.Time` for
  `created_at`/`run_after` and converts to epoch milliseconds at the SQL
  boundary; the port uses `gotime::Timestamp` throughout, so two tasks created
  in the same millisecond tie and are ordered by id — the same tiebreak Go
  applies after its sub-millisecond comparison.
- **`Runtime` is a struct, not an interface.** Go's `Runtime` interface with
  one implementation becomes a cloneable struct; its methods are the same
  (`enqueue`, `enqueue_into`, `report`, `checkpoint`, `save_checkpoint`,
  `set_result`, `warn`) plus `log(level, message, attrs)`, which replaces
  `Logger() *slog.Logger` and writes through `tracing`.
- **A poisoned lock panics; Go has no equivalent.** Every shared structure is
  guarded by `Mutex`/`RwLock` and unlocked with `.lock().expect("<area>: lock")`
  (35 places in non-test code). A poison means a panic happened while the lock
  was held; the message names the lock, and there is no consistent state to
  carry on with (Go's `sync.Mutex` cannot be poisoned, so Go would have
  continued on whatever the panicking goroutine left). Test code uses the same
  form.
- **The vod boundary.** Go aliases vod's types and `*vod.Engine` satisfies
  `vodengine.Engine` directly. Rust's vod is synchronous, so
  `vodengine::Engine` is async and `VodAdapter` runs every call in
  `spawn_blocking` (handoff O4). `Engine::with_engine` (O31) runs a
  caller-supplied task against a `&dyn SyncEngine` on **one** hop instead of
  one hop per call; `vodengine::run_on_engine` is its generic front, and
  `playback::start` asks its whole engine conversation through it. A playback
  start therefore costs one blocking hop (12.0 µs measured; three separate
  hops cost 28.4 µs). `vodengine::stub` implements the trait for tests.
  `storage::local` implements vod's `Source`/`File` over the catalog.
- **`local::File::close` marks the handle closed.** Go closes the `*os.File` at
  once, so a later read is EBADF. The Rust file keeps the handle and records
  the close, so a later read fails with `file already closed` and the fd is
  released when the value drops.
- **The jobsapi job payloads are raw JSON (`tasks::RawJson`).** Go keeps
  `json.RawMessage` and re-emits the stored bytes; a `serde_json::Value` would
  sort the object keys, so `progress`, `result` and the rendered results are
  carried as Go's raw-message equivalent (O24): serialised once in struct
  order, stored as that text, re-emitted unchanged. The task *payload* stays a
  `serde_json::Value` (it is read, not re-emitted byte for byte) and the task
  label is read from `payload.path`, as Go does.
- **SSE is written on an axum streaming body.** The event framing is Go's
  (`id:` line when there is one, `event:`, `data:`, blank line; `": keepalive"`),
  and both streams keep Go's heartbeat (15 s) and poll (500 ms) intervals,
  which the jobsapi tests shorten through `with_stream_timings`. A ticker's
  first tick comes after one whole interval, as Go's `time.NewTicker` does
  (`interval_at(now + interval, interval)`); `tokio::time::interval` fires at
  once and wrote an extra keepalive into the recording's window.
- **Postgres clients are only used on blocking threads.** The `postgres`
  crate's synchronous `Client` drives a runtime of its own, so using one on a
  task thread panics, and so did creating or dropping one before vod V6; a
  destructor panic aborts the process. `App::new` builds the vod engine (which
  runs vod's setup queries) in `spawn_blocking`, and the locator's connections
  (O13) are opened through `db::connect_postgres_sync` on a thread with no
  runtime; the locator closes idle connections on a plain thread. SQLite is
  unaffected (rusqlite is runtime-agnostic). **The index connection (O5) is no
  longer special:** vod's `Database::postgres` connects on a plain thread and
  `Drop`/`close` move the client to a plain thread (vod notes V6, R12), so moss
  creates and drops it normally and the engine releases it; the
  process-lifetime keep-alive that O28 used to need is gone (superseded). The
  binary started nowhere on Postgres before all this: it panicked in
  `vod::api::engine::new` dropping `Options`.
- **The timed metadata refresh's first pass runs in `App::new`.** Go's
  `RunTimed` goroutine starts during construction, so the `metadata.changes`
  job exists before the first request; a spawned task in the port could still
  be pending when the replay's first metrics scrape ran, which made that one
  step flaky. `Tasks::start_changes_now` runs the pass before the listener
  starts and `run_timed` skips only its own first pass, so later passes still
  start their job.


- `invalid_json` error message text (code and status match). Approved.
- `libraries.can_delete_files` calls `rustix::fs::access(path, WRITE_OK |
  EXEC_OK)` on the cleaned root and requires `safe_root`: the same check as
  Go's `syscall.Access` + `safeRoot`, without `unsafe`. (Step 3's first version
  read the mode bits and accepted a relative root; `TestSafeRoot` and
  `TestCanDeleteFiles` caught it.)
- The catalog handler tests drive the real routes, which carry the `user`
  level gate Go's server puts in front of them. Go's package tests mounted a
  handler alone, so a case Go wrote as "anonymous gets an empty list" is 401
  here (`titles_access_is_applied_before_the_page`). The served behaviour is
  the same as Go's server for the same request.
- JSON: a NaN or infinite float becomes `null`; Go's `Encoder` fails with
  `json: unsupported value: NaN`. `serde_json` checks for non-finite floats
  before the custom formatter is reached, so the writer cannot intercept it.
  Only reachable from a moss bug; recorded here rather than building a
  serializer wrapper.
- Go's `errors.Join` has no Rust equivalent. `api::Failure` carries the API
  error directly (`Failure::Api`), so status, code and message match; a
  context-wrapped error in Go (`errors.As`) becomes whichever `Failure`
  variant the handler builds.
- SQLite transactions: Go sets `_txlock=immediate` in the DSN. sqlx has no
  per-connection equivalent, so `Db::begin` starts SQLite transactions with
  `BEGIN IMMEDIATE` via sqlx's `Transaction::begin(conn, Some(...))`. Visible
  behaviour matches (the concurrent read-then-write test passes).
- Postgres pool is capped at 10 connections (`PgPoolOptions`); Go's
  `database/sql` left Postgres unlimited. Nothing in moss depends on the cap;
  revisit with the load checks.
- `sqlx::Any` was tried first and rejected (handoff O2): it refuses SQLite
  `BOOLEAN` columns (`Any driver does not support the SQLite type
  SqliteTypeInfo(Bool)`), and the schema has seven of them. `db::Db` is a thin
  enum over `SqlitePool`/`PgPool` with `Query`/`Row`/`Tx` helpers.
- Config reads the environment through the `Env` trait so tests can present an
  exact environment without mutating the process's (`t.Setenv` has no safe Rust
  equivalent while tests run in parallel). `load()` is the same entry point.
- Go's `Config` integer fields are `int` (64-bit); the port uses `i64` for the
  same fields, and `u64` only for `SegmentDurationMS`.
- `identity` carries `Option<&User>` into `visible`/`can_see`/
  `visible_libraries` instead of reading a `context.Context`, and offers
  `with_user`/`user_from` over request extensions for the middleware.
- JSON map keys: Go sorts them. The writer keeps that for `BTreeMap` and
  `serde_json::Map`/`Value` (both sorted by construction); a `HashMap`
  serialises in iteration order, so handler code must not put one in a
  response. Step 2 onwards: use `BTreeMap`.
- `registry.words`: Go's `unicode.IsLetter`/`IsDigit` are compared with Rust's
  `char::is_alphabetic`/`is_numeric`, which also accept letter-number and
  numeric categories. Identical for every setting name and label moss has.
  `unicode.ToLower` is applied per rune as the first char of Rust's full
  lowercase mapping (the same simple mapping for these characters).
- `languagecode`: the embedded table is generated from x/text v0.43.0, so every
  two- and three-letter code (309 + 7 entries), language-region, language-script
  and language-variant tag matches Go exactly. Not reproduced: sign-language
  and collection-code extlang combinations (`sgn-BE-FR` is `sfb` in Go,
  `sgn` here; `cel-gaulish` is `xtg` in Go, `cel` here) and grandfathered tags
  other than `i-klingon` (which is ported). No moss call site reaches them:
  track languages come from ffprobe as 2/3-letter codes.
- The Go `ServeMux` clean-path and trailing-slash redirect is `307 Temporary
  Redirect` in Go 1.26, not the `301` in `docs/rust-port.md`. The Rust mux pins
  307, verified with a Go probe; the handoff now records 307.
- `http::Mux` reproduces Go's routing, not axum's: method patterns with
  `GET`-serves-`HEAD`, `{$}`, `{name}`, `{name...}`, most-specific match,
  405 + sorted `Allow` (union over every pattern matching the path, and over
  `path+"/"`), the trailing-slash and clean-path 307s, and Go's 404/405 bodies
  with `X-Content-Type-Options: nosniff`. axum's own router is not used for
  matching.
- Test database cleanup: `TestDb`'s `Drop` hands the Postgres `DROP SCHEMA`
  and the pool close to the harness's own cleanup runtime, so a test's
  connections do not outlive it. If a process is killed the last few schemas
  can still outlive it; the first Postgres test in the next process sweeps
  every leftover `moss_t_*` schema. Run one suite at a time against
  `KOWNIP_TEST_POSTGRES_DSN`.
- `Store` takes a clock (`set_clock`), as Go's unexported `Store.now` field
  let its tests. Every write that stamps a row (`create_library`,
  `create_movie`, `create_series`, `create_season`, `save_episode`,
  `save_video_file`, `create_shortcut`, `save_shortcut`) reads it, so a test
  can make `added_at` order deterministic without sleeping. The first port
  read `Timestamp::now()` directly in those writes.
- `sqlx`'s query decoder does not reject a lone `%` in a query string, Go's
  `url.ParseQuery` does. The browse query decoder checks the escapes itself,
  so `?cursor=%%%` answers `invalid_query_string` as Go does (found by
  `list_movies_malformed_query_string`).
- `libraries::clean_path` kept a relative path relative (Go's
  `filepath.Clean`); the first port forced a leading `/`, which made
  `safe_root("media")` answer true. Found by `safe_root`.
- A library create body with no `kind` answers `invalid_kind`, not
  `invalid_json`: the request struct's strings default to empty, as Go's
  decode leaves them, so the validator names the field. Found by
  `create_and_read_libraries`.
- `Store::list_movies` (Go's `ListMovies`) is ported with `TestListMovies`;
  step 3 had only the paged listing, which needs a live file.

## Requirements for vod

See `docs/rust-port-handoff.md` section 6.

## Go bugs fixed in Rust (approved by the orchestrator)

- `catalog.libraryCounts` missing `db.Rebind`: Go returns 500 for `GET`/`PATCH /api/v1/libraries/{id}` on Postgres. Rust rebinds (handoff O12). Parity replay on Postgres must treat those requests as "same as SQLite", not Go's 500.
