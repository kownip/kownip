> **Historical.** Written while the Rust server was ported from Go. The Go code and the `parity/` harness are gone (git tag `go-final`); the crate layout and commands below predate the single-package layout. Read the code and `README.md` for the current state.

# moss Rust port: handoff (living document)

Owner: the moss orchestrator (T3 thread 5fc99b0e-00af-4801-804a-bf6b7ff01adc).
Implementation runs on delegated agents (opencode, `opencode-go/deepseek-v4.1-flash`).
Every agent keeps this file current: append to section 7 at the end of each
work session, and update sections 5 and 6 when they change.

The vod agent reads this file too: section 6 is the moss-to-vod contract.

Read with: `docs/rust-port.md` (the plan; sections 4-7 still apply except where
section 3 below overrides it) and `docs/rust-port-notes.md` (Go bugs ported as
they are, tests not ported, differences from Go).

## 1. Ground rules

- Worktree: `/Users/littlerandom/.t3/worktrees/rust-port/moss`, branch
  `rust-port`. Oracle: Go moss at `a95712f` (the Go code in this worktree).
- **No commits, no pushes** until the user asks. Work stays uncommitted.
- Never modify: any `*.go`, `go.mod`, `go.sum`, `api/openapi.yaml`,
  `internal/platform/db/migrations/*.sql`, `testdata/`, the TMDB JSON fixtures
  under `internal/catalog/metadata/tmdb/testdata/`. Never edit the vod worktree
  (`/Users/littlerandom/.t3/worktrees/rust-port/vod`) or anything else under
  `/Users/littlerandom/development/kownip/`.
- New files allowed: the Rust workspace (`Cargo.toml`, `Cargo.lock`,
  `rust-toolchain.toml`, `crates/`), the parity harness (`parity/`), this
  handoff and the notes file. The untracked `go.work` (needed to build Go moss
  here) is allowed; content in section 4.
- Behaviour, bytes and tests follow the Go code. A Go bug is ported as it is
  and written in the notes file. A test that cannot be ported goes in the notes
  file with a one-line reason. Never weaken an assertion.
- Run builds and tests quietly; read only failures.
- **Never run `cargo fmt --all`**: it also formats the vod path dependency, whose
  tree another agent is editing. Use `cargo fmt -p moss -p moss-server`.
- Every `cargo test` (and any server start) runs under a hard `timeout`; a hang
  is found with `--test-threads=1` and a filter, never by re-running in a loop.
  Kill every server you start before you finish.
- The vod tree changes under you. If moss stops compiling because of a vod
  change, record the exact break in section 6 and adapt in `vodengine` only.

## 2. Scope

In scope (core moss for kownip): the `moss` server binary and everything it
serves: all 96 operations in `api/openapi.yaml`, `/video/` (vod), `/images/`,
`/app/` static files and redirects, `/healthz`, `/metrics`, the two SSE
streams, the task scheduler, scan, metadata (TMDB), search, playback,
accounts, admin. SQLite and Postgres.

Out of scope (decided by the orchestrator):

- `cmd/moss-mock` and `internal/mock/*`: a UI dev tool, not moss
  functionality. The Go mock keeps serving `./dev mock` until replaced.
- `cmd/tmdb-stub` as a binary: the Go binary is used by the parity harness.
  `internal/catalog/metadata/tmdb/tmdbstub` is ported only as test support for
  the Rust TMDB tests.
- Unimplemented doc-only flags (`--speed`, `KOWNIP_MOCK_SPEED`,
  `KOWNIP_JOBS_CONCURRENCY`).
- `invalid_json` message text may differ from Go (code and status must match).

## 3. Decisions (override the plan where they differ)

| # | Decision | Why |
|---|---|---|
| O1 | **sqlx 0.9**, not 0.8. | vod uses `rusqlite 0.37`, which links `libsqlite3-sys 0.35`. Only one crate may link `sqlite3`; sqlx 0.8 needs 0.28-0.30, sqlx 0.9 resolves to 0.35 (verified with a scratch lockfile, 2026-11-14). |
| O2 | **Result: a thin `Db` enum over `SqlitePool`/`PgPool`.** `sqlx::Any` was tried on both databases with all 20 migrations: it reads TEXT, BIGINT, INTEGER, NULL and JSON-as-TEXT, but refuses SQLite `BOOLEAN` columns (`Any driver does not support the SQLite type SqliteTypeInfo(Bool)`), and the schema has seven. Evidence in section 7. | Plan D3. |
| O3 | HTTP: axum 0.8 on tokio. Go `ServeMux` semantics reproduced in a small layer (405 + `Allow`, `HEAD` on `GET`, cleaned-path and trailing-slash **307** — verified against Go 1.26, whose redirect is 307, not the 301 the plan guessed — `{$}` exact root). | Plan D1. |
| O4 | vod is synchronous. Every call into vod (`Engine::probe`, `Handler::handle`, `read_attachment`, `close`) runs in `tokio::task::spawn_blocking`. | Section 6. |
| O5 | vod's persistent index gets its **own connection** on the same database (a `rusqlite::Connection` on the same SQLite file with WAL and `busy_timeout`, or a `postgres::Client` on the same DSN), wrapped with `vod::database::Database::from_sqlite`/`from_postgres`. Go shared one `*sql.DB`. | vod's `Database` is a sync single connection, not a sqlx pool. |
| O6 | Layout: workspace at the worktree root; `crates/moss` (library, modules mirror the Go tree), `crates/moss-server` (binary named `moss`). vod as path dependency `../vod/crates/vod` relative to the workspace root, i.e. `vod = { path = "../vod/crates/vod" }` from the workspace `Cargo.toml` (`/Users/littlerandom/.t3/worktrees/rust-port/vod/crates/vod`). | Plan section 4. |
| O7 | Migrations: `include_str!` the existing `.sql` files from `internal/platform/db/migrations/` in place (no copies). | They must stay byte-identical and single-sourced. |
| O8 | Release profile: `lto = "thin"`, `codegen-units = 1`. Clippy clean with `-D warnings` at each stage end; `cargo fmt`. | "Optimized, good standards". |
| O9 | Parity harness lives in `parity/` inside this worktree (Python, uv, pytest), not in a sibling folder. | Keeps all port work in one worktree. |
| O10 | Clean-path and trailing-slash redirects are **307**, as Go 1.26 answers (the plan's 301 was wrong). | Measured against the Go binary, not the plan. |
| O11 | The Postgres pool is capped at **32** connections (Go's `database/sql` left it unlimited). | Not a parity concern; enough for the load checks. |
| O12 | **Go bug fixed in Rust, not ported:** `catalog.libraryCounts` (Go) runs `libraryCountsSQL + where + " ORDER BY l.name"` without `db.Rebind`, so `GET`/`PATCH /api/v1/libraries/{id}` return 500 on Postgres at `a95712f`. Rust rebinds and answers as on SQLite. The Postgres recording keeps Go's 500 (`expect_status_db` in `parity/scenario.yaml`); those requests are an approved difference: on Postgres, Rust must give the SQLite-equivalent answer. Listed in the notes file. | A 500 on a core route is not behaviour worth preserving; every other Go bug is still ported as is. |
| O13 | `storage::local`'s database-backed `Locator` is called **synchronously from vod's threads** (`Source::locate` → `File`), so it gets its own small synchronous connection pool: about **4** connections, either `rusqlite` connections on the same SQLite file (WAL, `busy_timeout` 5000) or `postgres` clients on the same DSN. It does not share vod's index connection (O5) and does not call `Handle::block_on` on the sqlx pool. | vod's calls are inside `spawn_blocking`; blocking a tokio worker's thread on the pool, or sharing vod's single index connection, deadlocks or serialises under load. A pool of its own keeps the vod boundary off the async runtime. |
| O14 | `TestActivityEndpoint` (`internal/server`) belongs to **step 7**, not step 4: `/api/v1/activity` is `internal/playback/activity`, not the job queue. | It reads playback sessions; nothing in the task scheduler answers it. |
| O15 | **A partially written metadata refresh returns Go's `(Outcome, error)` pair.** `Service::refresh_movie`/`refresh_series` return `metadata::RefreshOutcome` = `(Option<Outcome>, Option<Error>)`: no outcome for a failure before the metadata is applied, `Matched` together with the error after it, and `Canceled` at the end of a cancelled refresh. `refresh_library`/`refresh_series_library` return `(Result, Option<Error>)` and count a cancelled-but-matched title as matched, which is Go's counter. | Rust returned a bare `Err`, so a cancelled refresh that had already applied metadata was counted failed. The Go tests only pin the between-titles case, so `refresh_library_counts_a_matched_title_that_was_canceled` was added for the pair. |
| O16 | **The server mounts the metadata routes when `Deps.metadata` is set**, and `server::tests::test_deps` now passes a metadata `Tasks` in. Step 8's app composition must do the same. The three metadata routes were removed from `PENDING_ROUTES`. | The jobsapi registers each collaborator route only when its collaborator is set (as Go's handler does); the server test now exercises the metadata half instead of listing it as pending. |
| O17 | Search cursor stays Go's `base64.RawURLEncoding` of the short-key JSON (the step-6 brief was wrong; the code is the oracle). | Go's `encodeCursor`. |
| O18 | `search/categories.rs` (Go 1.26 Unicode 15 tables) is a generated file and stays. Its generator must live in the repo: `scripts/gen-search-categories/` (Go program + README line on when to rerun: whenever the oracle's Go version changes). | Reproducibility. |
| O19 | Online search: query providers concurrently (`futures::join_all` over (provider, kind)), as Go's goroutine fan-out does; result order must still match Go. To do in step 8 cleanup. | Latency, and Go parity of timing behaviour. |
| O20 | Dashboard memory: moss-server uses `tikv-jemallocator`; `alloc_bytes` = jemalloc `stats.allocated`, `sys_bytes` = `stats.resident`, behind a `MemoryStats` trait in the library. Go reported `runtime.MemStats` `Alloc`/`Sys`; values are not compared. | No Rust equivalent of Go runtime stats; jemalloc also suits a long-running server. |
| O21 | `signedlink` uses the `hmac` 0.12 crate (with `sha2` 0.10), not a hand-rolled HMAC. | Security code uses the audited crate. |
| O22 | Live settings share one `Arc<LiveSettings>` (server name and search policy as `ArcSwap`; scan interval, link TTL in ns, metadata max age as atomics) held by both `App` and the settings applier; readers load on every use. Selection defaults holder, resume thresholds, admission limiter, task settings and TMDB limiter stay the step 4-7 shared objects, passed by `Arc`. | Go shared pointers between `App` and `settingsApplier`; copies would make PATCH not apply live. |
| O23 | `settings::workdir::LibraryRoots::root_paths` is async (returns a boxed future); it reads the catalog on every work-dir check, with no cache. | The store read is async, and a cache would go stale when libraries change. |
| O24 | JSON key order: every response body built as a `serde_json::Value` map is replaced by a typed `#[derive(Serialize)]` struct in Go's field order (with Go's omitempty/null rules). **Never enable serde_json `preserve_order`**: features unify across the build, so it would also change vod's output. | Go encodes structs in declaration order; typed structs are also faster. |
| O25 | Approved difference: Rust sends `Content-Length` on buffered API bodies where Go's net/http switched to chunked above its 2048-byte buffer. The parity allowance: `Content-Length` may be present in Rust when Go had none; when both have it, it must match. `/video/` keeps its Go-exact framing (step 7). | Transport framing, not behaviour; a length is better for clients. |
| O26 | Approved difference: Go's 2-minute `IdleTimeout` is not reproduced (hyper 1 has no keep-alive idle timeout); the 10 s header-read timeout stays. | Connections are still bounded. |
| O27 | `Live<T>` (instead of `arc-swap`) and async `Busy` are accepted. The vod engine invalidation after a library delete must complete (awaited `spawn_blocking`) **before** the response, as in Go; no background invalidation. | Keeps Go's ordering: a request after the delete never sees stale vod metadata. |
| O28 | **Superseded 2026-11-16 by vod notes V6** (which fixed R12): moss creates, owns and drops vod's Postgres index `Database` normally. `vodengine::indexdb` calls `vod::database::Database::postgres` and keeps no reference; the engine owns the handle and the connection is released when the engine is dropped. The rule that stays: **moss's own synchronous `postgres` clients (O13's locator) are still created and dropped only off the runtime** — `db::connect_postgres_sync` opens one on a thread with no runtime, and the locator closes idle connections on a plain thread. `App::new` still builds the engine inside `spawn_blocking`, which is O4's vod boundary, not an O28 workaround. Pinned by `indexdb::tests::a_postgres_index_connection_lives_and_dies_inside_the_runtime` (create, use and drop inside a runtime, and `pg_stat_activity` shows the connection released on engine shutdown). **Original decision, ratified by the orchestrator (2026-11-16):** all synchronous `postgres` clients (O5's index, O13's locator) were created, used and dropped only on blocking threads, the index connection was kept alive for the process, and the locator closed idle connections on a plain thread. | The crate drives its own runtime, so any of those operations on a tokio thread panics, and a destructor panic aborts the process; the keep-alive existed only because vod's `Database::drop` panicked inside a runtime. V6 moved vod's connect, drop and close to plain threads, so the index workaround is gone. The locator keeps its rules because it holds raw `postgres::Client`s, whose `Drop` still blocks on the client's runtime. SQLite is unaffected. |
| O29 | **O12's metrics consequence is part of the O12 allowance.** The two metrics scrapes' `moss_http_requests_total` counters record the statuses the five O12 answers got, so on Postgres they are compared against the SQLite recording too (the SQLite and Postgres bodies differ in nothing else). **Ratified by the orchestrator (2026-11-16).** | Otherwise the approved fix would still show up as an unapproved difference in the recording of it. |
| O30 | **Rust rewrites Go's join-shaped "has playable episode file" EXISTS as a nested EXISTS** — the series branch of the titles list (`catalog/titles.rs`) and the shows listing (`catalog/store.rs::list_series_page`), the only two occurrences under `crates/moss/src`. Same results (pinned by `catalog::tests::titles_equality` and the env-gated `tests/titles_equality.rs` on the 110k-title catalog), O(episodes of the series) instead of O(all episode files) on SQLite. No migration and no new index. A Go-side fix is the moss team's call after cutover. | 9.5's worst line: `GET /api/v1/titles?limit=50` took 11.4 s on Go and 4.8 s on Rust at 2k series and 100k episodes, and never finished at concurrency 16. Go's plan bound only `owner_kind` of `video_files_owner (owner_kind, owner_id)`. Postgres plans the old shape well, so the gain is SQLite-only. **Measured 2026-11-16 (section 7, step 10): Rust 2.7 ms p50 / 350-373 rps at c1 (Go unchanged at 11.6-11.9 s, 0.08 rps), 567 / 562 rps at c16 / c64 (Go does not finish), results equal on SQLite and Postgres.** |
| O31 | **One blocking vod hop per playback start.** `vodengine::Engine` gained `with_engine`, a single `spawn_blocking` that hands the task a `&dyn SyncEngine` (the synchronous capabilities/can_serve/location); `playback::start` asks for its whole engine conversation through it (`start::Engine::plan` → `run_on_engine` → `plan_on`), same calls, order and inputs, one hop instead of three. The trait method takes a boxed, `Any`-returning task because `Engine` is stored as `dyn`; `run_on_engine` is the generic front and puts the caller's type back. Selection stays async and is driven inside the closure with a first-poll `block_on`, which panics if any of its futures ever stops being immediately ready (**superseded by O32: selection is synchronous now and `block_on_ready` is gone; the hop and its measurements are unchanged**). | 9.5: playback POST was 0.80× Go at concurrency 1. **Measured cost of the boundary** (`vodengine::tests::benchmark_engine_hop`, release): three hops 29.2 µs, one hop 16.4 µs (a second run 28.4 µs and 12.0 µs), so O31 removes ~13-16 µs of a ~470 µs request (3%) — the plan's 160 µs figure was not reproducible. After it the line is still 0.79-0.83× at c1 (two five-pass interleaved runs with `parity/perf_c1.py`, the 9.5 method), which is the port's general c1 API overhead (movie 0.90-0.95×, library titles 0.94-1.03×, both engine-free), not the vod boundary; recorded as a residual. At c16/c64 Rust leads (1.48×, 1.21×). Behaviour, errors and their order are unchanged; a vod panic in the combined hop is now one 500 instead of a swallowed capabilities failure (unreachable in practice, and closer to Go's recover). |
| O32 | `playback::selection` becomes synchronous (as Go's is): it takes a sync `can_serve` closure. `start::block_on_ready` and its panic are deleted, so `plan_on` calls selection directly on the engine's blocking thread. Same calls, order and results; every selection and start test keeps passing. | A no-op-waker poll that panics on `Pending` is a trap for any future edit; selection never needed to be async. |
| O33 | **No ping before a pooled connection is handed out:** `.test_before_acquire(false)` on both pools (SQLite and Postgres). Go's `database/sql` never tested a connection before use; a connection that died is found by the query that uses it, which is Go's behaviour too. sqlx's ping **on release** has no option and stays, so the saving is one round trip per statement, or per request once a path holds one connection (O34). | Step 11 P1: `analysis.txt` showed the request thread waiting on the SQLite worker with an acquire and a release inside every statement. |
| O34 | **One connection per request on the hot read paths.** `Db` (now a struct over the pool) gained `acquire()` and a counter of the connections it hands out (`Db::acquires()`, which the tests read); `DbConn` is a held pooled connection and `DbRef<'_>` is what a `Query` can target — `DbRef::Db(&db)` keeps one connection per statement, `DbRef::Conn(&mut conn)` runs on the held one. Converted store methods have an `_on` sibling taking `&mut DbRef`, and their old signature delegates with `DbRef::Db(&self.db)`, so no other call site changed. Converted: movie/series/season/episode detail, the three titles routes (library titles, all titles, rows) with the ETag stamps, playback start, and the progress reads (item + series progress). **Two rules:** a held connection is never nested with a second acquire (hence `identity::Access::libraries_on` with `visible_on`/`can_see_on`/`visible_libraries_on`, defaulted for a service with no held form — otherwise eight concurrent non-admin detail requests deadlock on the pool), and it never spans engine work (playback start releases before the probe and the vod hop and takes a second connection afterwards, or none when it has nothing left to read). | Step 11 P2: seven statements × (acquire + release) per movie detail. **Measured: movie 2032 → 3375 rps at c1, library titles 2705 → 5649, playback 2081 → 4776** (section 7), and one acquire per request is pinned by three tests. |
| O35 | **The session registry sweeps expired sessions at most once a second** (`SWEEP_INTERVAL_MS`), and **every reader hides an expired session from its own timestamps**, so its answers are identical with the sweep disabled; the sweep only bounds the map. `touch` already checked expiry, `snapshot`/`counts` now go through `gone()` (expired or dropped). The session id is built once: it is the registry's key, and a listed copy takes it from the key instead of `start` cloning it twice. | Step 11 P5: `Registry::start` ran a `retain` over every open session on every playback (14.4 µs of self time per request in the profile). |
| O36 | **Playback start reads its three preference documents in one statement**: `SELECT key, value FROM user_preferences WHERE user_id = ? AND key IN (?, ?, ?)`, mapped back to the same three values, missing keys included, with the same fallbacks and the same log lines when it fails. SQL text changes; the output does not (the moss output is the contract). A start is 7 statements before, 5 after. | Step 11 P7: three reads on the hottest POST route, two of them conditional. |

## 4. How to build and run the Go oracle here

Create the untracked `go.work` at the worktree root if absent:

    go 1.26.2
    use .
    replace github.com/kownip/vod => /Users/littlerandom/development/kownip/vod

Then `go build -o /tmp/moss-go ./cmd/moss` and
`go build -o /tmp/tmdb-stub-go ./cmd/tmdb-stub`. Go moss needs
`KOWNIP_PLAYBACK_SIGNING_KEY`; see `internal/platform/config/config.go` for the rest.

## 5. Status by area

| Step (plan section 7) | Area | Status |
|---|---|---|
| 0 | parity harness + data-check fixtures (`parity/`) | done: 317 recorded requests, 96/96 operations, Go replays clean twice on SQLite and on Postgres 17; fixtures in `parity/fixtures/`; run it per `parity/README.md` |
| 1 | workspace, `platform/*` | done 2026-11-14: workspace + `crates/moss` + `crates/moss-server` (stub), Go-compatible JSON writer, Go `ServeMux` shell, `config`, `db` (+`dbtest`), `api`, `secrets`, `identity`, `metrics`, `registry`, `languagecode`; 92 unit tests + a vod-link test green on SQLite and Postgres. |
| 2 | accounts, server shell | done 2026-11-14: `accounts/{users,auth,access,preferences}`, `server` (route table, gate, sign-in endpoints, spec serving), `api` openapi YAML→JSON; 160 tests green on SQLite and Postgres. |
| 3 | catalog, browse, collections, libraries | mostly done 2026-11-15: catalog store + title lists, browse (all reads, images, rows, shortcuts), collections, libraries (list/get/create/patch/delete). The folder import (`/libraries/import/preview`, `/libraries/import`) is deferred to step 8 because it needs `admin/fs`; it stays in `PENDING_ROUTES`. 281 unit tests + vod-link green on SQLite and Postgres, and every Go test of steps 1-3 is either ported under its Go name or listed in the notes by step (`scripts/test-accounting.sh`). |
| 4 | tasks, jobsapi, SSE | **done for the scheduler, partial for jobsapi**, 2026-11-15: `platform::tasks` (store with the verbatim SQL and both transaction locks, kinds and steers, lanes and governor, the dispatcher index, scheduler, workers, log hub, maintenance, recovery/prune) and `admin::jobsapi` (all routes, both SSE streams with Go's framing and heartbeats, the optional collaborators as traits) are ported and mounted. **`internal/platform/tasks`: 101 Go tests, 101 ported, 0 deferred** — the scheduling behaviour tests run against a real dispatcher with held handlers and a fake clock (`dispatch_tests.rs`). **`internal/admin/jobsapi` (state after step 5): 34 Go tests, 20 ported, 14 deferred** — since then step 5 and step 6 ported all but one, so the package is 34/33/1; the list below is the step-4 picture: **step 5** `TestStartScanReturns202WithJobCreatorAndLocation`, `TestStartingAnActiveJobAgainPromotesItInsteadOfRefusing`, `TestStartRoutesAnswer404ForAnUnknownLibrary`, `TestLatestScanAndMetadataRefreshReturnTheNewestJobOr404`, `TestLibraryFilesListsUnprobedFilesMarkingFailedProbes`, `TestLibraryFilesPagesWithNextAfter`, `TestLibraryFilesFailedStateListsOnlyFailures`, `TestLibraryFilesIgnoreAFailureOfAChangedFile`, `TestLibraryFilesRejectBadInputAndUnknownLibrary`, `TestMetadataResultListsFailedTaskErrors`; **step 5/6** `TestRefreshTitleQueuesOneTaskPerLinkedMovieAndSeries`, `TestRefreshTitleUnknownIs404AndUnlinkedIs409`; **step 6** `TestReindexReturnsLocationOfTheJob` (ported in step 6); **step 8** `TestSummaryCountsJobsByStateAndListsTheNewest` (the one still deferred). The collaborator routes are registered only when the collaborator is set, so the scan/metadata/reindex/files routes wait for their steps. |
| 5 | scan, metadata, tmdb | **done 2026-11-15:** `catalog::scan` (walk with checkpoints, probe through `vodengine`, `Starter`, `JobResult`, `FailedProbes`, the 30 s timer, the kinds), `catalog::metadata` (matching, providers, merging, image downloads, movie/series refreshes, `titles_metadata`, the metadata kinds, `Tasks`, the scan hand-off), `catalog::metadata::tmdb` (client, limiter, changes, credits, `tmdbstub` as test support), the catalog writes both drive, O13's `DbLocator`, and the jobsapi collaborators (scan/metadata start and latest, library files, per-title refresh, job results); the scan parity check against Go passes (4 corpus files, rows equal; fixture in `crates/moss/tests/fixtures/scan_rows_go.json`). **Every Go test of the step-5 packages is ported under its name:** `catalog/scan` 42/42/0/0, `catalog/metadata` 79/79/0/0, `catalog/metadata/tmdb` 50/50/0/0, `tmdbstub` 2/2/0/0, `catalog` 58/58/0/0, `admin/jobsapi` 34/32/2/0 at the time (step 6 ported the reindex test, leaving one for step 8). The test infrastructure Go used was rebuilt rather than skipped: a fake-clock scheduler harness with pause/restart for the scan, a failure-injecting fake store and scripted provider, the task-token cancellation the TMDB client observes, and the missing TMDB response variants. O15 and O16 are implemented. Rust suite 650 unit tests + vod-link + scan-parity, 1 ignored. |
| 6 | search | **done 2026-11-15:** `catalog::search` (the index schema created in code with `search_meta.schema_version` = "2", `search_docs` plus FTS5 `search_fts`/`search_title_fts` with `unicode61 remove_diacritics 2` and prefix indexes on SQLite, or `BIGSERIAL` + generated weighted `tsvector` columns and `COLLATE "C"` indexes on Postgres; folding via Go's own Unicode category table; indexing/reindex/prune/drop; the phased query with Go's SQL verbatim; the base64url short-key cursor; the rebuild job `reindex`/`search.reindex` and its progess reporter; `GET /api/v1/search`, `GET /api/v1/search/online`, `GET /api/v1/metadata/{id}`), `admin::adminsearch` (`GET /api/v1/admin/search`, with `catalog::Store::search_files`), and the reindex starter behind `POST /api/v1/admin/search/reindex`. **Tests: `catalog/search` 25/25/0/0 (`BenchmarkSearch` and `TestSearchLatency` ported too), `admin/adminsearch` 0 Go tests (5 Rust tests added), `admin/jobsapi` 34/33/1/0 (the step-8 dashboard test left), `server` 58/21/37/1 (the four step-6 tests ported).** Folding matches Go for all 1,112,064 scalar values (table SHA-256 equal); the Go-built `moss.db` index is accepted without a rebuild and all 8 recorded search answers match byte for byte. Benchmark at 110k titles: Go p50 726 µs / p95 2.17 ms, Rust p50 378 µs / p95 881 µs (`BenchmarkSearch` 930 µs/op Go against 692 µs/op Rust); the 50 ms p95 target is met on both. Rust suite 688 unit tests + vod-link + scan-parity, 2 ignored. |
| 7 | playback, storage/local, vodengine | **done 2026-11-15.** `vodengine`, `storage::local` and O13 were finished earlier (needed by step 5's probe). This step added the whole playback feature: `playback` (user id, next episode), `playback::signedlink` (HMAC-SHA256 links, the exact payload format, `Signer::authorize` for `/video/`), `playback::sessions` (the in-memory registry, 16-byte hex ids, idle/drop/expiry, the bitrate window), `playback::admission` (the two caps and the TTL fallback), `playback::mediabytes` (a response-*body* counter), `playback::activity` (the hook recorder, the fixed-millisecond time format, `GET /api/v1/activity`), `playback::selection` (+ `Defaults`/`DefaultsHolder`), `playback::start` (+ facts and the user/series preference overlay), `playback::progress` (store, thresholds, resume, catalog items, HTTP, series progress with the revision ETag), and the `/video/` mount (`server::video`) with `server::playback`'s session adapter. `/video/` runs the Go order: verify the signed link, touch the session, install its byte sink, serve through `vodengine::Engine` (O4 `spawn_blocking`), map vod's response back with net/http's implicit framing, count the bytes. `vodengine::adapter::open_engine` (Go's `newVodEngine`) builds a real engine from the moss-side pieces — source, segment length, the O5 index connection, vod's hooks, the transcode options and an optional authorizer (nil: the signed link is `/video/`'s authority) — and the parity test drives the activity recorder through it, so the hooks path is exercised end to end. **Tests: `internal/playback` 4/4, `selection` 44/44, `start` 80/80, `progress` 26/26, `sessions` 13/13, `signedlink` 8/8 (+ `FuzzVerify` as a seeded test), `admission` 12/12, `activity` 11/11, `mediabytes` 7 ported + 4 not portable** (Go `ResponseWriter` interfaces); `server` 58 / 27 / 30 / 1 (the seven step-7 server tests ported; `admin::streams`' three session/view cases and the delete half of `TestLibraryPatchDeleteAndProgress` wait for step 8; the one not-portable test is still Go's `recoverer`). Parity: every Go-issued signed link verifies and Rust issues the identical token; `/video/` answers (master/manifest, media playlist, init, segment, subtitle document) match Go for hls/fmp4, hls/mpegts, dash/fmp4 and a subtitle profile on the corpus files, status/content-type/body-hash included. |
| 8 | admin, `/app/`, app composition, `cmd/moss` | **done 2026-11-16.** `admin::settings` (store contract on both databases, the service's validation order and error codes, the work-dir check with symlinks/library roots/marker adoption, the loopback-only PATCH), `admin::metricshistory`, `admin::dashboard`, `catalog::fs`, the folder import, `admin::streams`, `admin::hardware`, `admin::useradmin`, `admin::accessadmin`, the `/app/` mount, `admin::peer`, `platform::logging`, and then 1.7-1.9: **`app::App`** (`App::new` in Go's 29-step order, `App::close`, `busy`, `server_name`, `library_scan_interval_default`, `playback_link_ttl`, and the settings applier over shared live state: `Live<String>` server name, `Live<OnlinePolicy>` search policy, nanosecond atomics for the link TTL, scan interval and metadata max age, plus the step 4-7 holders), **`server::from_app`** (the Rust `internal/server.New`: every admin route, dashboard sources, jobs with all collaborators, the web dir, `libraries::Handler` with the busy check and the engine invalidator) so `PENDING_ROUTES` is empty and `spec_matches_routes` is strict, the **`moss` binary** (`--ephemeral`, reloadable tracing level, hyper-util HTTP/1 with `header_read_timeout`, connect info for the loopback routes, 15 s graceful shutdown, SIGTERM, jemalloc behind the `MemoryStats` trait), **cleanup**: O18 (`scripts/gen-search-categories` regenerates `categories.rs` byte-identically), O19 (online search queries providers concurrently with Go's result order), O21 (`hmac` 0.12), O22/O23, and the `with_delete` wiring. **Tests: `internal/app` 25/25/0/0 (including the corpus-gated real-engine tests and `TestNewFailsOnMissingFFmpeg`), `cmd/moss` 9/9/0/0 (including `TestBinary`), `internal/server` 58/58/0/0** — the last 30 ported over a real `App` (`server::app_tests*`). Suite **1081 tests**, 2 ignored. **Checked:** `cargo fmt -p moss -p moss-server`; `cargo clippy --workspace --all-targets -- -D warnings` clean; `cargo test --workspace` **five times on SQLite** (1081 passed, 2 ignored, 35.6-66.5 s each), **three times with `--test-threads=1`** (1081 passed, 123-124 s; one earlier serial run failed a jobsapi summary test that 12 isolated reruns and three full reruns did not reproduce), and **twice on Postgres 17** (`moss-port-pg`, 55432; 1081 passed, 57 s and 63 s); `KOWNIP_TEST_CORPUS=<corpus>/files cargo test -p moss --lib app::contract_tests` and `--test playback_parity --test scan_parity` pass; `scripts/test-accounting.sh` clean with `internal/app` and `cmd/moss` added as ported (the script's acronym table needed `TestNewFailsOnMissingFFmpeg`); `scripts/check-vod-boundary.sh` clean; `cargo build --release -p moss-server` produces `target/release/moss`; `TestBinary` starts it, sets it up over HTTP, creates a library and SIGTERMs it. **The first parity replay: 50 of 317 requests differ, no crash, no 5xx, no status difference** — grouped in the notes by cause (serde_json key order ~30, Content-Length over 2048 bytes 17, `invalid_json` text, the web app's 404 cache header, one SSE keepalive line). Step 9 fixes those. |
| 9 | end checks (plan section 6) | **done 2026-11-16: 9.1-9.8.** 9.1: `parity/allowances.yaml` (the three approved differences, applied by the replay and proved narrow by `tests/test_allowances.py`), and every cause of the step-8 replay fixed in the Rust code (see the notes file, "Step 9: the parity replay is clean on both databases"): typed structs in Go's field order for every `serde_json::Value` body, raw-JSON job payloads (`tasks::RawJson`), the web app's 404 cache header, the SSE tickers' first tick (Go's `NewTicker`), the O27 awaited invalidation, the cookie's `Max-Age` truncation, the user-admin message, and the Postgres start defect (O28). 9.2: `passwords.json` fixture test (37 entries), the real dev database compared by `parity/tests/test_realdb.py` (18 answers, no difference), and the hand-over test (`parity/tests/test_handover.py`) in both directions on SQLite and Postgres, with `schema_migrations` unchanged. **The scenario no longer races the oracle:** waits for the startup `metadata.changes` task (a `body_contains` text wait on the public `/metrics`, because the jobs API needs a session) and for a metrics sample taken while the five playback sessions are live; both recordings re-recorded from Go, **Go strict replay 5/5 clean per database and Rust 3/3 clean per database**, coverage 96/96. 9.3: the vod tree re-checked (no public API change; R1-R11 in section 6 marked), the corpus tests green, and `parity/transcode_check.py` clean (status, playlists, init and segment sizes, ffprobe agree). 9.4: kownip_regression passes against both binaries from a `/tmp` copy with prebuilt binaries; `kow/api/moss-openapi.yaml` is byte-identical to `api/openapi.yaml`. 9.5: `parity/gotools/seedcatalog` + `parity/perf_check.py`; Rust faster on search 1.9x, segments 2.0x, the default titles sort 2.3x and at concurrency 16/64 everywhere, Go ahead on playback POST and slightly on movie detail/library titles at concurrency 1 (the O4 blocking hop), peak RSS 324.6 MB Go against 333.2 MB Rust (table in section 7). 9.6: the quality pass (no TODO/FIXME, every `#[allow]` justified, dead code removed, doc comments complete, accounting clean, clippy/fmt clean, **1085 tests green 5x on SQLite and 2x on Postgres**, corpus tests green). 9.7: `docs/rust-port-cutover.md`. |
| 10 | the two 9.5 performance gaps (`docs/rust-port-step10-plan.md`) | **done 2026-11-16.** 10.1 (O30): the series branch of `GET /titles` and the shows listing ask "has a playable episode file" with a nested EXISTS; **same rows** on SQLite and Postgres (proved by the seeded 110k-title equality test and an always-on edge-row test) and the default titles sort went from 4.8 s to **2.75 ms** per request at c1, 567/562 rps at c16/c64 (Go unchanged at 11.1 s and does not finish at c16). 10.2 (O31): playback start makes **one** blocking vod hop instead of three (`Engine::with_engine`); measured saving 16.3 µs of a ~470 µs request, so the c1 ratio stays 0.79-0.83× (residual: general c1 API overhead, not the hop). Verification: fmt/clippy clean, **1088 lib tests 3× on SQLite and 2× on Postgres**, corpus tests, both scripts, parity replay **317/317 clean twice per database**. Table and measurements in section 7. |
| 10 | the two performance gaps (plan section 10) | **done 2026-11-16 (O30, O31).** 10.1: the series listings' "has a playable episode file" EXISTS is a nested EXISTS (titles list and shows listing), equal results pinned always-on (`catalog::tests::titles_equality`) and on the 110k-title catalog on SQLite and Postgres (`tests/titles_equality.rs`, `KOWNIP_TEST_PERF_DB`/`KOWNIP_TEST_PERF_PG`); `GET /api/v1/titles?limit=50` went from 4.8 s p50 to **3 ms p50 at c1 (337.5 rps)** and from unmeasurable to **608.8/589.4 rps at c16/c64** (Go still 12.0 s). 10.2: one blocking vod hop per playback start (`vodengine::Engine::with_engine` + `start::Engine::plan`), measured at **29.2 µs → 16.4 µs** per start (`benchmark_engine_hop`), which is 13 µs of a 478 µs request: the playback line stays **0.79× at c1** (the port's general per-request overhead, seen on engine-free routes too: movie 0.90×, library titles 0.88×) and leads at c16/c64 (7737/9393 against 6698/7339). Parity replay **317/317 clean twice per database**; peak RSS Go 280.7 MB, Rust 354.7 MB. Numbers and the equality evidence are in the notes file, "Step 10". |
| 11 | request-path efficiency (`docs/rust-port-step11-plan.md`) | **done 2026-11-16 (O33-O36).** P1 no acquire ping; P2 one connection per request on the hot read paths (`DbConn`/`DbRef`, the `_on` store methods, `Access::libraries_on` so the access check runs on the held connection, never held across the vod hop); P3 the titles routes reuse the ETag's stamps (4 statements → 3); P4 `Row::column_index` compares in place; P5 the session sweep is at most 1/s with every reader filtering expiry itself; P6 `Arc<str>` route labels, a static status table, lazy `access_log` labels, `itoa` integers; P7 the three preference reads are one statement (a start: 7 → 5 statements). **c1: movie 2032 → 3449 rps, library titles 2705 → 5148, playback 2081 → 4902, search 1677 → 2053, default titles 363.6 → 822 (1.2 ms)**, c16/c64 unchanged-to-better; CPU/req 0.26-0.54× Go. 7 new tests (one acquire per request is asserted); suite 1088 → **1095**; parity replay **317/317 clean twice per database**. Numbers in section 7, the method in the notes file, "Step 11". |

## 6. moss to vod contract (for the vod agent)

Verified against the vod worktree on 2026-11-15 (uncommitted tree after
`89bb202`). moss consumes only `vod::api::*`, `vod::{Source, File, Id}`,
`vod::database::Database`, `vod::context::Context`, `vod::error::Error`, and
only from `crates/moss/src/vodengine/**` plus `crates/moss/src/storage/local`
(which must implement vod's own traits); `scripts/check-vod-boundary.sh` fails
the build on any other `vod::` path.

What moss uses, and therefore asks the vod agent to keep stable or to announce
changes to in `vod/docs/rust-port-notes.md`:

1. `vod::api::{new, Options, TranscodeOptions, Engine, Handler, Hooks,
   RequestEvent, LoadEvent, TranscodeEvent, Authorizer, AuthorizerRequest,
   Request, Response, Headers, MediaInfo, Track, VideoInfo, AudioInfo, Extra,
   Target, TranscodeSpec, AudioTranscodeSpec, Verdict, TrackVerdict,
   Capabilities, TranscodeCapabilities, HWSettings, HWBackendStatus,
   IndexDialect, Revalidate}` and the sentinels `ERR_NOT_FOUND`,
   `ERR_UNAUTHORIZED`, `ERR_FORBIDDEN`, `ERR_UNSUPPORTED_FORMAT`,
   `ERR_UNSUPPORTED_CODEC`. (`Request`/`Response` are re-exported by
   `vodengine` as `VodRequest`/`VodResponse`; `Headers` is how the `/video/`
   mount builds one without naming vod's `httpx`.)
2. `Engine::{handler, probe, capabilities, can_serve, location, invalidate,
   set_hardware, close}`; `Handler::handle(&httpx::Request) -> httpx::Response`.
3. The `Source`/`File` traits (moss implements them over the catalog in
   `storage::local`).
4. `vod::database::Database::{from_sqlite, from_postgres}` for the index (O5).

Requirements and risks moss records for vod (none blocking). **Re-checked
against the vod worktree on 2026-11-16 (after `89bb202`, uncommitted tree with
the httpfile proxy and redirect work, the Task A fixes and the Task B-vod
database interop pass): no public API change, R1-R11 still hold and R12 is
resolved (vod notes V6). Statuses: "holds" = needed and true today,
"measured" = a measurement, "watch" = a standing constraint with nothing to
do.**

- R1 **Keep `rusqlite` on a `libsqlite3-sys` that sqlx 0.9 accepts (0.35 today).**
  A rusqlite bump that changes `libsqlite3-sys` breaks the moss build.
  **Holds:** `Cargo.lock` resolves one `libsqlite3-sys 0.35.0`.
- R2 The vod index `Database` is one connection. Under moss load (many
  concurrent cold probes) it may serialise. Not a parity problem; noted for
  performance review after integration. **Watch:** step 9.5's load checks did
  not find it on the measured routes (see section 7).
- R3 `Handler::handle` buffers the whole body. Fine for segments; moss's
  `mediabytes` counter wraps the body after the fact. **Holds.**
- R4 **Keep `vod::api::{Request, Response, Headers}` re-exported**, and
  `Handler::handle(&Request) -> Response`. That re-export is what lets
  `VodAdapter` build a request without reaching into vod's `httpx` module. If
  it moves, moss must import `vod::httpx`, which the boundary check rejects.
  **Holds** (`vod::api::mod` still re-exports all three; `RequestCompletion`
  and `WireError` were added beside them, which is fine).
- R5 **Keep `vod::database::Database::{from_sqlite, from_postgres, sqlite,
  postgres}` public and `Database: Send + Sync`.** moss's `vodengine::indexdb`
  opens its own connection (O5) and hands it over in `Options::index_db`; the
  `Database` value must be shareable behind an `Arc` across the adapter's
  blocking calls. `Database`'s own query helpers take `pub(crate)` types today,
  so moss cannot (and does not) query through it — that is fine, but it means
  the index schema is only observable by vod's own tests. **Holds** (`from_postgres`/`from_sqlite` unchanged at
  `crates/vod/src/database.rs:60`/`:66`).
- R6 **Keep `vod::context::Context` and `vod::error::{CONTEXT_CANCELED,
  EOF, ERR_CLOSED}` public.** `VodAdapter::probe` bridges moss's
  `CancellationToken` into a vod `Context`, and `storage::local` reports short
  reads with vod's own `EOF`/`ERR_CLOSED` so `File::read_at` obeys the trait's
  contract. (If vod ever accepts a `CancellationToken` directly, R6 shrinks to
  the error values.) **Holds**; the vod notes added `Context::on_done` for the
  cancellation wakeup, which is internal to the context moss already passes.
- R7 Measured, not required: `vod::api::Engine::{probe, capabilities,
  can_serve, location, invalidate, set_hardware, close}` and
  `Engine::handler()` are all safe to call from `spawn_blocking` and the
  engine is `Send + Sync`; `Cargo.lock` still resolves one `libsqlite3-sys
  (0.35)` after moss added `rusqlite 0.37` and `postgres 0.19` as direct
  dependencies for `indexdb`. **Measured, re-confirmed 2026-11-16** by the
  corpus tests and the Postgres replays.
- R8 **Keep `vod::api::{Options, new}` public and `Options::default()`
  usable as a base** (with `source: Some(...)` set by moss).
  `vodengine::adapter::engine_over_source` builds a real engine for the scan
  parity test; it lives in the boundary module so no test imports `vod::`.
  Measured 2026-11-15: a real engine over a `Source` and the O13 locator
  probes an MP4, an MKV, an MKV with subtitles and an MP4 with two audio
  tracks exactly as the Go engine does (the parity dump is equal, 12 tracks
  included), and `vod::context::Context` is not needed for a probe.
  **Satisfied.**
- R10 **The `/video/` mount depends on `Response` staying "Go's handler header
  map before the transport's framing"**: moss copies every header verbatim and
  adds the `Content-Length` net/http's `chunkWriter` would compute for a page
  that fits its 2048-byte buffer (none above it, none for HEAD), which is what
  the vod CLI's transport does too. If vod ever sets that framing itself, moss
  would double it. Measured 2026-11-15: the mount serves the corpus parity cases
  with the same status, `Content-Type` and body SHA-256 as Go moss
  (`crates/moss/tests/playback_parity.rs`). **Holds**; re-run clean on
  2026-11-16.
- R11 `Handler::handle` fires the request hook once, after the buffered body is
  final, which is what `VodAdapter::serve` uses. A streaming transport would
  want `Handler::serve` plus `RequestCompletion`; moss does not need it, and the
  activity recorder's byte count is the body length either way. **Holds**
  (measured by the playback parity test's activity assertions).

- R12 (**resolved 2026-11-16 by vod notes V6.** The problem was that
  `vod::database::Database` over Postgres was not safe to create, use or drop
  on an async thread: it wraps `postgres::Client`, which drives its own
  runtime, so any of those operations inside a tokio runtime panicked ("Cannot
  start a runtime from within a runtime") and a destructor panic aborted the
  process. moss worked around it (O28) by opening it on a thread with no
  runtime and keeping one reference for the life of the process.) V6 makes
  `Database::postgres` connect on a plain thread and join, and `Drop`/`close`
  move the client to a plain thread and join, so **moss now creates, uses and
  drops the index `Database` normally** and the connection is released when
  the engine is dropped: the O28 process-lifetime keep-alive is gone. Its
  statements still drive the client's own runtime, so they stay in
  `spawn_blocking` with every other vod call (O4). V6 also fixed
  `Database::ping` on Postgres (`SELECT 1` is `int4`, which was decoded as
  `int8`). **Pinned by** `indexdb::tests::a_postgres_index_connection_lives_and_dies_inside_the_runtime`
  (create, ping and drop inside a `#[tokio::test]`, with a `pg_stat_activity`
  count that must return to baseline when the engine is dropped — it fails if
  the keep-alive comes back) **and by** the Postgres replay, start and
  shutdown. moss's own locator (O13) still holds raw `postgres::Client`s and
  keeps its off-runtime rules.

- R9 The vod worktree's tree changes under moss. Twice in this session `cargo
  build` failed inside `vod/crates/vod/src/transcode/*` and
  `vod/crates/vod/src/httpx/*` (an `unsafe` deny on `libc::localtime_r`, then
  type errors in `httpx/container.rs` and `httpx/probe.rs`) while its agent
  was editing; nothing in moss needed a change either time. The step-5 test
  port saw two more mid-edit breaks: an unclosed `mod tests` delimiter in
  `transcode/log.rs`, and `RequestEvent`/`RequestCompletion` type changes in
  `httpx/server.rs`, `api/engine.rs` and `httpx/event.rs`. Moss needed no
  change; its builds and the final runs were made when the vod tree compiled.
  Moss should be built and tested when the vod tree compiles.

## 7. Session log

- 2026-11-16, implementation (**step 11: request-path efficiency, P1-P7;
  decisions O33-O36**). Source: the read-only profile in `/tmp/moss-profile/`
  (17,000 requests per route, concurrency 1, the seeded 110k-title catalog).
  **No answer, status, header or row changed**: the parity replay is 317/317
  clean twice per database, and no test that pins a body was touched.
  **P1 (O33).** `test_before_acquire(false)` on both pools. sqlx pinged a
  connection on acquire *and* on release; Go's `database/sql` did neither.
  **P2 (O34).** `Db` is now a struct over the pool with `acquire()` and a
  counter (`Db::acquires()`); `DbConn` holds one pooled connection and
  `DbRef<'_>` is the executor a `Query` targets (`DbRef::Db` = one connection
  per statement, as before; `DbRef::Conn` = the held one). Every converted
  store method gained an `_on` sibling and its old signature delegates, so the
  other call sites are unchanged. Converted: movie/series/season/episode
  detail, the three titles routes with their ETag stamps, playback start, and
  the two progress reads. Two rules are enforced by construction: **never nest
  a second acquire inside a held connection** (that is why
  `identity::Access::libraries_on` and `visible_on`/`can_see_on`/
  `visible_libraries_on` exist — the access check sits between two reads, and
  without it eight concurrent non-admin detail requests would deadlock on the
  pool) and **never hold one across engine work** (playback start releases
  before the probe and the vod hop and takes a second connection after them, or
  none when it has nothing left to read). The user's saved choices are now read
  before the probe rather than after it: same statements, same answers, one
  section.
  **P3.** `browse::revalidate` returns the ETag it computed, so the three
  titles routes no longer re-query the stamps for it; a library's titles page
  is **4 statements → 3** (`sqlcount.py`). `title_etag` also stops formatting a
  `String` per stamp into the hash.
  **P4.** `Row::column_index` compares column names in place instead of
  building a `Vec<String>` of every name per column read.
  **P5 (O35).** The session registry's sweep runs at most once a second and
  every reader hides an expired session from its own timestamps, so the answers
  are the same with the sweep off (pinned by
  `readers_hide_expired_sessions_without_a_sweep`); the id is built once and a
  listed copy takes it from the registry's key.
  **P6.** The mux resolves each route's metrics label once (`Arc<str>`), so
  `RoutePattern` clones a reference and `require` copies nothing; the status
  label is a static table; `access_log` builds its labels only when
  `RequestLog::wants_api_log()` says the line will be recorded; integers are
  written with `itoa` (serde_json already did; now explicit, and `itoa` is a
  direct dependency).
  **P7 (O36).** The three preference reads of a playback start are one
  `SELECT ... WHERE user_id = ? AND key IN (?, ?, ?)`; a start is **7
  statements → 5**.
  **Tests added (7):** `catalog::tests::browse::a_detail_request_holds_one_connection`
  and `a_titles_page_holds_one_connection` (1 acquire per request built on
  `Db::acquires()`), `playback::start::tests::a_start_holds_one_connection_per_section`
  (2), `playback::sessions::tests::readers_hide_expired_sessions_without_a_sweep`,
  `playback::start::user_defaults_tests::the_three_preference_reads_are_one_statement`
  (1 acquire and equal bytes for all 8 subsets of the three keys) and
  `merged_read_keeps_the_same_choices`, and
  `platform::metrics::http::tests::status_labels_are_go_status_text_numbers`.
  Suite: **1088 → 1095 tests, 3 ignored**.
  **Measured (c1, five interleaved passes, `parity/perf_c1.py`, same catalog
  and machine; Go and Rust in one run):**

  | line | Go c1 | Rust c1, step 10 | Rust c1, now | Rust/Go now |
  |---|---|---|---|---|
  | movie | 2246 rps | 2032 | **3449 rps** | 1.54 |
  | library titles | 2909 rps | 2705 | **5148 rps** | 1.77 |
  | default titles | 0.1 rps (11-12 s) | 363.6 (2.75 ms) | **822 rps (1.2 ms)** | 10280× |
  | search | 853 rps | 1677 | **2053 rps** | 2.41 |
  | playback POST | 2660 rps | 2081 | **4902 rps** | 1.84 |
  | master playlist | 11900 rps | 11659 | 12385 rps | 1.04 |
  | segment | 794 rps | 1871 | 1973 rps | 2.49 |

  So the three engine-free API lines the port had been behind on are now
  ahead at concurrency 1: movie **1.70× its own step-10 rate**, library titles
  **1.90×**, playback **2.36×**, search **1.22×**, the default titles sort
  **2.26×**. A second run of the same script gave movie 3375, library titles
  5649, search 1880, playback 4776 — the run-to-run spread on this box is
  ±10%.
  **Measured (c16/c64, `parity/perf_check.py`, one 2000-request pass per
  line):** library titles **4156 / 4395 rps** against Go's 3242 / 3276 (1.28 /
  1.34), movie **2984 / 3024** against 2153 / 2335 (1.39 / 1.30), playback
  **7328 / 8848** against 5228 / 7484 (1.40 / 1.18), search **1644 / 1731**
  against 1328 / 859 (1.24 / 2.02), segment **2973 / 3212** against 2410 /
  2524, master **34281 / 39889** against 37804 / 40098 (0.91 / 0.99, i.e.
  parity), and the default titles sort **613 / 611** where Go does not finish.
  These are where step 10 left them: at 16 and 64 the per-statement handoffs
  overlapped anyway, so the win is the concurrency-1 one this step was for.
  Go's c1 numbers in this pass (movie 1386, playback 1542) are the single-pass
  noise the script's own docstring warns about; the c1 column above is the
  interleaved median.
  **CPU per request** (`/tmp/moss-profile/cpu.py`, `ps -o cputime`, 20,000
  requests per route at c1, both binaries in the same session): movie **310 µs
  Rust against 570 µs Go**, library titles **176 against 362**, playback **215
  against 837**, master 54 against 116, `/server` 23 against 61 — Rust at
  0.26-0.54× Go's CPU per request. The profile's own before-numbers for Rust
  came from samply thread samples (movie 174 µs = 92 request thread + 82 SQLite
  worker, library titles 147, playback 153); that method was not re-run, so no
  CPU delta is claimed against it — the before/after evidence is the throughput
  column above and the hand-off counts (`sqlcount.py`: movie 7 statements on 1
  connection, library titles 4 → 3, playback 7 → 5).
  **Verification.** `cargo fmt -p moss -p moss-server`; clippy
  (`--workspace --all-targets -- -D warnings`) clean; `cargo test --workspace`
  **1095 passed, 3 ignored, three times on SQLite (33.6-34.5 s) and twice on
  Postgres (85.3 s, 103.2 s)**; the corpus tests (`playback_parity`,
  `scan_parity`, `app::contract_tests` 5); `scripts/test-accounting.sh` and
  `scripts/check-vod-boundary.sh` clean; the release binary rebuilt and the
  parity replay **317/317 clean twice on SQLite and twice on Postgres** from
  it (allowances unchanged: 3 invalid-json-message, 20 content-length, and
  Postgres's 7 O12), then once more per database from the final binary (one
  no-op line removed from the series-progress handler). Every server the runs
  or the measurements started was stopped, and the parity Postgres container
  was taken down.
  **Residuals.** At c16/c64 the gains are small (the handoffs overlapped
  there); the default titles sort still costs ~1.2 ms and does not scale with
  concurrency (a per-series probe of episodes, O30); `SELECT 1` in `/healthz`
  and the SQLite re-prepare on rebind stay, as planned; and the held-connection
  rule is a convention the compiler cannot check — a new collaborator that
  queries the database itself inside a held section would nest an acquire, so
  the `_on` pattern (and `libraries_on`) is what a new hot path must follow.

- 2026-11-16, implementation (O32: `playback::selection` synchronous).
  **No behaviour, answer or engine call changed:** the same calls are made in
  the same order with the same inputs, and every selection and start test
  passes unchanged in meaning. **Nothing outside this worktree changed, and
  nothing is committed.**
  `selection::{select, select_with_defaults}`, `Picker::try_transcode` and
  `Picker::try_audio_transcode` lost `async`/`.await`; `CanServeFuture` is
  deleted and `selection::CanServe` is now
  `dyn Fn(&MediaInfo, &Target) -> vodengine::Result<Verdict> + Send + Sync`.
  `start::plan_on` passes `SyncEngine::can_serve` straight to selection, and
  `block_on_ready` (the no-op-waker driver that panicked on `Pending`) is
  deleted. O31's single blocking hop, its measurements and its panic
  behaviour are untouched — only the way selection is driven inside the hop
  changed. In the tests, the thirteen closures that boxed a ready future
  return their verdict directly, the two helpers (`select_ok`,
  `select_with_defaults_ok`) are plain functions, and the selection calls are
  no longer awaited; no assertion changed.
  **Checked:** `cargo fmt -p moss -p moss-server`; `cargo clippy --workspace
  --all-targets -- -D warnings` clean (only the vod path dependency's own
  warnings are printed, as before); `cargo test --workspace` **1088 passed,
  3 ignored** twice on SQLite (30.1 s, 29.5 s) and once with
  `KOWNIP_TEST_POSTGRES_DSN` (55.9 s); the selection and start groups in
  isolation (44 and 81); `KOWNIP_TEST_CORPUS=… cargo test -p moss --test
  playback_parity` green (1 passed); `scripts/test-accounting.sh` and
  `scripts/check-vod-boundary.sh` clean. No server was started; no release
  build was made.

- 2026-11-16, implementation (step 10, continued: the seeded equality runs
  re-run, both routes re-measured with two methods, and the full 10.3
  verification). The implementation of O30 and O31 is the entry below; this
  session adds no moss behaviour, only a test fix, the numbers, and the
  verification from a rebuilt tree. **Nothing outside this worktree changed,
  and nothing is committed.**
  **10.1, the same rows (O30).** The rewrite and its two tests are in place
  from the earlier session; this run re-proves them and supplies the missing
  measurement. `KOWNIP_TEST_PERF_DB=/tmp/perf/seed/moss.db cargo
  test --release -p moss --test titles_equality` (the 110k-title catalog
  `seedcatalog` writes, copied to a temporary directory first) **627 s,
  green**: Go's join-shaped text and production's nested text are compared for
  all four sorts (`added_desc`, `release_desc`, `rating_desc`, `title`), each
  with no filter, a library filter, a genre, a tag, a search term and a
  cursor — row count, every column of every row (`EXCEPT` both ways) and the
  order — after adding plan 10.1's edge rows by hand: a series whose only
  episode file is removed, one whose only file is unprobed, one with no
  episodes, and one whose only probed file is one episode of many; the run
  also re-asserts that the catalog still holds at least 2000 series. The same
  file on **Postgres** (`KOWNIP_TEST_PERF_PG=1` plus `KOWNIP_TEST_POSTGRES_DSN`)
  **51 s, green**; `seedcatalog` writes SQLite only, so that test generates the
  same shape (10k movies, 2k series of 50 episodes, every file probed) in the run's
  own schema with `generate_series`. The always-on edge-row test
  (`catalog::tests::titles_equality`: the titles series branch and the shows
  listing) is green on **both** databases — 0.07 s on SQLite, 1.9 s with the
  Postgres DSN — so the edge rows are pinned in the routine suite on both, not
  only in the env-gated run.
  **10.1, the numbers.** The default titles sort went from 4.8 s to
  **2.75 ms** per request at c1 (0.090 rps Go against 363.6 rps Rust, five
  interleaved passes); at c16/c64 Rust answers **567 / 562 rps** where Go does
  not finish (`ab -n 32` at c16: 1 of 32 completed before the 120 s socket
  timeout). Go is unchanged at 11.1-11.9 s per answer.
  **10.2 (O31).** `Engine::with_engine` and the single hop in
  `playback::start` were in place from the previous session. The hop's cost,
  now measured (`cargo test -p moss --release --lib benchmark_engine_hop --
  --ignored --nocapture`): **three hops 28.4 µs/op, one hop 12.0 µs/op, 16.3 µs
  saved per playback start** (29.2/16.4 on another run) — the plan's ~160 µs
  was 10× too high, and 16 µs of a ~470 µs request is 3%. End to end that
  moves nothing outside the noise: playback c1 is **0.786 and 0.833× Go** on
  the two five-pass runs, against 0.80× at 9.5, while the engine-free lines in
  the same runs are movie 0.90 and library titles 0.94 — the c1 gap is the
  port's general API overhead, not the vod boundary. At c16/c64 Rust leads
  (1.48×, 1.21×).
  **The 9.5 table, re-measured** (`parity/perf_check.py` twice for c16/c64;
  `parity/perf_c1.py`, added here, is 9.5's method for c1: both servers up,
  five passes, every line measured in every round, medians):

  | line | Go c1 | Rust c1 | Rust/Go c1 | Rust/Go c16 | Rust/Go c64 | 9.5 c1 |
  |---|---|---|---|---|---|---|
  | titles (default sort) | 0.09 rps (11.1 s) | 363.6 rps (2.75 ms) | **4040×** | Go n/a, Rust 567 rps | Go n/a, Rust 562 rps | 2.3× (both seconds) |
  | library titles | 2888 rps | 2705 rps | 0.94 | 1.32 | 1.35 | 0.93 |
  | search | 868 rps | 1677 rps | 1.93 | 1.15 | 1.03 | 1.91 |
  | movie | 2255 rps | 2032 rps | 0.90 | 1.28 | 1.27 | 0.94 |
  | playback POST | 2649 rps | 2081 rps | 0.79 | 1.48 | 1.21 | 0.80 |
  | master playlist | 12063 rps | 11659 rps | 0.97 | 1.23 | 1.15 | 0.98 |
  | segment | 820 rps | 1871 rps | 2.28 | 1.39 | 1.16 | 2.02 |

  A single `perf_check` pass is noisier than that at c1 (Go playback 1229-3051
  rps across two passes on the same binary), which is why the c1 column is the
  interleaved median; c16/c64 use one 2000-request pass per line. Peak RSS Go
  287.9-308.4 MB, Rust 330.0-345.0 MB (not compared).
  **Parity replay:** 317/317 clean **twice on SQLite and twice on Postgres**
  from the rebuilt release binary, allowances unchanged (3
  invalid-json-message, 20 content-length; Postgres also 7 O12).
  **Verification:** `cargo fmt -p moss -p moss-server`; clippy
  (`--workspace --all-targets -- -D warnings`) clean; `cargo test --workspace`
  **1088 passed, 3 ignored, three times on SQLite (39.6 s, 44.3 s, 83.6 s) and
  twice on Postgres (89.7 s, 68.3 s)**; the corpus tests (`app::contract_tests`
  5, `playback_parity`, `scan_parity`); `scripts/test-accounting.sh` and
  `scripts/check-vod-boundary.sh` clean. Every server the measurement or
  replay started was stopped (`pg down` removed the parity container; no moss
  process is left).
  **Fixed in this session:** the ignored hop benchmark
  (`vodengine::tests::benchmark_engine_hop`) did not compile at the start of
  this session — its task borrowed `info`/`target` while `run_on_engine` needs a
  `'static` task, so the lib test target could not build at all; it now owns one
  `(MediaInfo, Target)` per round, built before the timer. Every test run
  recorded in this entry is from the fixed tree.
  **Residuals:** playback c1 stays 0.79-0.83× Go (general c1 API overhead, not
  O4/O31); the titles line still costs 2.75 ms (2000 series × a probe of each
  series' episodes) and does not scale with concurrency (567 rps at c16, 562 at
  c64); Postgres's plan for the old shape was not measured, only the results
  proved equal.

- 2026-11-16, implementation (step 10: the two performance gaps; O30, O31).
  **Performance only: no answer, status, header or row changed, and the parity
  replay stayed 317/317 clean on both databases after each fix.**
  **10.1, the default titles sort (O30).** The series "has a playable episode
  file" test is a nested EXISTS in both places it occurs — the titles list's
  series branch (`catalog/titles.rs`) and the shows listing
  (`catalog/store.rs::list_series_page`): the series' episodes through
  `episodes_series (series_id, number)`, then each episode's files with both
  `video_files_owner` columns bound, instead of Go's join that bound only
  `owner_kind` and scanned every episode file per series. No migration, no new
  index. `Store::title_branch_sql_for_test` is now `pub` (an integration test
  only sees public items; Go's `titleBranchSQL` was reachable from its own
  package tests) and the query-plan test is unchanged.
  **Proof of equal results, always on:** `catalog::tests::titles_equality` keeps
  Go's join text as a constant, rewrites the production query back into it
  (asserting the nested form is still there), and requires the same rows, in
  order, for every sort, for the four edge rows of the plan — a series whose
  only file is removed, one whose only file is unprobed, one with no episodes,
  one whose only probed file is one episode of twenty — for the titles branch
  and for `list_series_page`; it also pins the listed set and the `playable`
  flag. It runs on SQLite and Postgres through `dbtest`.
  **Proof on the 9.5 catalog:** `crates/moss/tests/titles_equality.rs` copies
  `/tmp/perf/seed/moss.db` (`KOWNIP_TEST_PERF_DB`, the 110k-title seed), adds the
  same edge rows plus a genre, a tag and a search subject, and compares every
  sort bare and with a library filter, a genre, a tag, a search term and a
  cursor — the row count, every value of every row in order, and that each
  scenario returns rows at all (**589.6 s, release**). `KOWNIP_TEST_PERF_PG=1`
  with `KOWNIP_TEST_POSTGRES_DSN` runs the same matrix on a Postgres schema
  generated with `generate_series` in the seeded shape (**49.2 s, seeding
  included**). Both pass.
  **Re-measured** (`parity/perf_check.py`, same catalog, same machine). Two
  harness notes: the check now waits for the scan's metadata job to settle,
  because a titles page whose length changes mid-run made `ab` report length
  failures (the latencies were right, the run was not clean), and Go's titles
  line is 20 requests at concurrency 1 only, because at 16 and 64 its answers
  exceed `ab`'s 120 s socket timeout. Rust `GET /api/v1/titles?limit=50`: **c1
  4.8 s p50 → 3 ms p50 (337.5 rps, p99 9 ms; Go 12.0 s p50, 0.1 rps), c16
  608.8 rps (p50 25 ms), c64 589.4 rps (p50 108 ms)** — before, c16 never
  finished. Postgres was never slow: it plans Go's join-shaped EXISTS as a
  semi-join, which is why the Postgres equality run is fast and the gain is
  SQLite's.
  **10.2, one blocking vod hop per playback start (O31).**
  `vodengine::Engine::with_engine` runs a caller's synchronous closure against a
  `&dyn SyncEngine` on **one** `spawn_blocking`. The trait keeps object safety
  by boxing the task and erasing its output (`TaskOutput = Box<dyn Any + Send>`);
  `run_on_engine` is the generic front and puts the caller's own type back.
  `playback::start` replaced its three calls (capabilities, the verdict per
  target selection tries, the location) with `start::Engine::plan`: `plan_on`
  runs the same calls in the same order with the same inputs on that one hop,
  and selection — async only because it awaits the engine — is driven there by
  `block_on_ready`, a first-poll driver that **panics** if any of its futures
  ever stops being immediately ready. `StartEngine` in `server::from_app` and
  `start`'s test double implement it; the new `start_asks_the_engine_once` pins
  one plan, one verdict and one location per start.
  **Measured** (`vodengine::tests::benchmark_engine_hop`, release, ignored by
  default): three hops 29.2 µs, one hop 16.4 µs — **13 µs saved per start**.
  9.5's "about 160 µs" estimate was not reproducible; a hop is ~10 µs. The
  route is where it was at concurrency 1: Rust 2090 rps against Go's 2645
  (0.79×), and five interleaved repetitions give Go median 2432 against Rust
  1931 (0.79×). 13 µs of a 478 µs request is 2.7%, below this route's spread,
  and the c1 gap also shows on engine-free routes (movie 0.90×, library titles
  0.88×), so it is recorded as the port's general c1 per-request overhead, not
  the vod boundary. At 16/64 Rust leads: 7737/9393 rps against 6698/7339.
  **Peak RSS:** Go 280.7 MB, Rust 354.7 MB (9.5: 324.6/333.2; not compared —
  the run now sends 2000 fast titles requests per concurrency instead of 5 slow
  ones).
  **Checked:** `cargo fmt -p moss -p moss-server`; clippy
  (`--workspace --all-targets -- -D warnings`) clean; **`cargo test
  --workspace` three times on SQLite (1088 passed, 3 ignored, 35.7-36.5 s) and
  twice with `KOWNIP_TEST_POSTGRES_DSN` (1088 passed, 96.1 s and 105.2 s)**; the
  corpus tests (`app::contract_tests` 5, `playback_parity`, `scan_parity`);
  `scripts/test-accounting.sh` and `scripts/check-vod-boundary.sh` clean;
  `uv run pytest` in `parity/` 36 passed, 4 skipped; the parity replay **clean
  twice per database (317/317)**; the release binary rebuilt. Every server was
  stopped. The vod tree briefly failed to compile mid-session (its agent was
  editing `source/httpfile` and `raw`); moss builds and the final runs were made
  once it compiled again (R9). **Left open:** the concurrency-1 per-request gap
  on the API routes (playback 0.79×, movie 0.90×, library titles 0.88×).

- 2026-11-16, implementation (step 9.3-9.7, and the orchestrator's additions
  A, B and C). **The port is cut over on paper only; nothing outside this
  worktree changed.**
  **B: the parity oracle no longer races itself.** Two waits were added to
  `parity/scenario.yaml`: `wait for the startup metadata changes task` before
  the first scrape (a `body_contains` match on the public `/metrics`, the jobs
  API needing a session that does not exist before setup) and
  `wait_jobs {kind: metadata, key: "changes:tmdb"}` before the second; the
  sampler wait now requires `samples[0].streams == 5`, because the metrics
  history buckets average whichever ticks landed and the recording's sample
  only carried `streams: 5` when its first tick fell after the five playback
  sessions opened. Both recordings were re-recorded from Go (`recordings/sqlite`
  and `recordings/postgres`, the only permitted change to them), then proved:
  **Go-vs-recording strict (`--no-allowances`) 5/5 clean per database, Rust
  3/3 clean per database with the allowances unchanged**, coverage 96/96. The
  strict mode matters on Postgres: the O12 allowance substitutes the SQLite
  recording, so Go's own 500s can only match with the allowances off.
  **A: ratified.** O28 and O29 say so; section 6 marks R1-R11
  holds/measured/satisfied against the vod tree after the httpfile-proxy work
  (no public API change, one `libsqlite3-sys 0.35.0`), and R12 stays an open
  request for a vod-side `Database` drop that moves the postgres client off the
  runtime.
  **9.3:** the corpus tests (`scan_rows_match_go`, `playback_answers_match_go`,
  the five `app::contract_tests`) green against the current vod tree, and the
  transcode path checked with `parity/transcode_check.py`: Go and Rust agree on
  the playback answer (`mode: transcode`, fmp4, both tracks), the master and
  media playlists, the 1346-byte init segment, and the first two segments
  (511892 / 502494 bytes, `h264 640x360` + `aac` by ffprobe). Encoder bytes are
  not compared.
  **9.4:** kownip_regression (Playwright, Chromium) passes against Go moss and
  Rust moss from `/tmp/kownip-regression-rust`, whose `stack.ts` copies
  `KOWNIP_BIN`/`STUB_BIN` instead of running `go build` (its spawn `cwd` also had
  to move to the temp dir: a missing cwd surfaces as `ENOENT` on the binary).
  `kow/api/moss-openapi.yaml` equals `api/openapi.yaml` byte for byte.
  **9.5:** `parity/gotools/seedcatalog` (10k movies, 2k series, 100k episodes,
  110k titles, probed files) and `parity/perf_check.py` (`ab -k`, session
  cookie, 2000 requests per line at concurrency 1/16/64, five interleaved
  repetitions at concurrency 1, peak RSS sampled throughout). At concurrency 1:
  search Rust 1.91x, segments 2.02x, the default titles sort 2.3x (Go 11.4 s
  p50 against Rust 4.8 s), master playlist parity (0.98), movie detail 0.94,
  library titles 0.93, **playback POST 0.80**; at 16/64 Rust leads every line
  except the master playlist. Peak RSS Go 324.6 MB, Rust 333.2 MB. **No moss
  change was made for performance** (addition C): the playback gap is the O4
  boundary (three `spawn_blocking` hops, ~160 us on a 0.31 ms request) and a
  capabilities cache would change behaviour, so it is recorded as a residual;
  the 6-7% c1 gaps on movie detail and library titles invert at 16/64. The
  default titles sort is a Go query-plan problem the port inherits (its
  `playable` EXISTS scans all 100k episode rows per series); it is measured at
  concurrency 1 only. `StampFiles500k` (Go 2.52 us/row, Rust 1.4) and
  `BenchmarkSearch` (Go 930 us/op, Rust 692) are unchanged.
  **9.6:** no `TODO`/`FIXME`/`unimplemented!`; every `#[allow]` justified in a
  comment; dead code removed (`local::version::version_of`, the binary's `note`
  helper, `progress::http::guard_item`); every non-test `unwrap`/`expect` either
  a lock (documented convention) or carrying a proof comment; every public item
  documented; every dependency referenced (`udeps` is not installed);
  `scripts/test-accounting.sh` clean; clippy (`--workspace --all-targets -D
  warnings`) and `cargo fmt -p moss -p moss-server` clean; **`cargo test
  --workspace` 1085 passed, 2 ignored, 5 runs on SQLite (35.1-36.5 s) and 2 with
  `KOWNIP_TEST_POSTGRES_DSN` (68.1 s, 82.3 s)**; the corpus tests green. One
  real flake was found and fixed deterministically:
  `retention_setting_drives_prune_of_finished_jobs` failed 2 of 5 workspace
  runs because the startup `metadata.changes` job could finish before the prune
  and take a kept slot; the test now settles the scheduler, clears the history
  and seeds after that (assertions unchanged).
  **9.7:** `docs/rust-port-cutover.md` (the `./dev` lines 151, 183-189, 278,
  287 and 310, `.dev/bin`, the regression harness, moss-mock staying Go, the doc
  updates, deleting the Go code later, and the rollback).
  **Checked:** `cargo fmt -p moss -p moss-server`; clippy clean; the release
  binary rebuilt; the parity replay clean once per database after the edits
  (the B proof above is the full 5/5 and 3/3); `uv run pytest` in `parity/`
  36 passed, 4 skipped. **Left open:** the playback/movie/library-titles
  concurrency-1 gaps (residual, above) and the Go titles query plan.

- 2026-11-16, implementation (step 9.1 and 9.2: the parity replay made clean,
  and the three data checks). **The replay is clean on both databases.**
  `parity/allowances.yaml` declares exactly the three approved differences and
  `parity/src/moss_parity/allowances.py` applies them in the replay (a request
  match, a database, what it relaxes, a reason citing the decision):
  `substitute-sqlite` for O12 (the five 500 answers and the two metrics
  scrapes whose counters hold them), `ignore-error-message` for `invalid_json`
  (the message and the `Content-Length` that is its length), and
  `header-may-be-added` for O25's `Content-Length`. `--no-allowances` and
  `moss-parity diff` compare strictly, and `tests/test_allowances.py` proves an
  entry relaxes only what it names (other steps, other databases, other
  headers, other error codes and differing `Content-Length`s all still fail).
  **317/317 requests clean, three runs in a row on SQLite and three on
  Postgres 17**; coverage 96/96 on both.
  **Causes fixed** (Go as the oracle, each with a Rust test): JSON key order
  (every `serde_json::Value` body is now a typed struct in Go's order — the
  title lists as an untagged enum, job `progress`/`result` as Go's
  `json.RawMessage` equivalent `tasks::RawJson` end to end, the rendered job
  results, the dashboard's activity and streams sections, the import response,
  and error `details` serialised at `with_details` time); the web app's 404
  cache header (Go's `serveError` deletes the policy `webAppHeaders` set); the
  SSE tickers' first tick (Go's `time.NewTicker` waits one interval, tokio's
  `interval` fires at once — parity #79); O27's awaited invalidation; the
  session cookie's `Max-Age` truncation (Go reads a nanosecond remainder, so
  720 h is `2591999`, not `2592000`); and the user-admin error text (Go passes
  `err.Error()`). **The Postgres replay found the binary could not start
  there at all**: `postgres::Client` drives its own runtime, and the vod index
  (O5) and locator (O13) are synchronous clients, so creating or dropping one
  on an async thread panics (and a destructor panic aborts). The engine is now
  built in `spawn_blocking`, connections are opened on a thread with no
  runtime, the index connection is kept alive for the process, and the locator
  closes idle connections on a plain thread (O28, notes). The timed metadata
  refresh's first pass also runs in `App::new` (Go's goroutine has started by
  the time the server listens), with `run_timed` skipping only that pass.
  **Data checks.** `passwords.json` (29 candidates over 10 Go hashes, 8 damaged
  or foreign hashes) verifies exactly as Go's `verifyPassword` does; the real
  developer database answers identically from both servers (18 answers: health,
  info, libraries, two title pages per library, a movie, a series with seasons,
  three searches, continue-watching and the dashboard minus its resources; the
  original is only ever copied, and `gotools/seedadmin` seeds a session through
  Go's store); the hand-over test writes with one server and reads with the
  other in both directions on SQLite and Postgres 17, with `schema_migrations`
  unchanged, so neither re-runs a migration. **Checked:** `cargo fmt -p moss -p
  moss-server`; clippy clean (`--workspace --all-targets -- -D warnings`);
  `cargo test --workspace` three times on SQLite (1085 passed, 2 ignored,
  34.9-35.6 s) and once with `KOWNIP_TEST_POSTGRES_DSN` (1085 passed, 61.7 s);
  `uv run pytest` 35 passed (the Go-vs-Go replay separately: one run of two
  failed once on a harness timing value, the next passed — see below);
  `scripts/test-accounting.sh` clean; `scripts/check-vod-boundary.sh` clean.
  **Harness note:** the recorded metrics scrape and the Go replay itself are
  mildly timing-dependent (Go's own replay differed once in five), so a single
  failing replay is re-run rather than trusted; the record is three clean runs
  in a row per database. **Next:** step 9.3 onward (vod integration, the
  regression suite, performance, the quality pass, cutover docs).
- 2026-11-16, implementation (step 8 finished: app composition, the binary,
  loopback serving, the cleanup items, the whole of plan section 4).
  **Built.** `app::App`: `new` runs Go's 29 steps in `internal/app/app.go`'s
  order with the same wrapping texts, including the stored-settings load and
  `ignore_unusable_work_dir`, the live log level, the search index and both
  backfills, the transcode info line, the metrics/session/sampler/admission/
  activity chain, the engine (real unless injected), the task settings, TMDB,
  the metadata service, the scheduler and its timers (timed metadata, credits
  backfill, prune, scan timer, title sweep), the signer, the online policy, and
  the settings service with an applier that reaches every group (log level,
  transcode caps, link TTL, playback defaults and resume thresholds, server
  name, scan interval, task settings, search policy/alias/max age, hardware in
  `spawn_blocking`). `close` stops the sampler, sweep, scan timer, metadata
  timers, prune and scheduler, then the engine if owned, the activity recorder
  and the database. `busy` reads the scheduler store for the scan and metadata
  kinds (`Busy` for the delete route). `server::from_app` builds the Rust
  `internal/server.New`: health/info/spec/metrics, the auth service and its
  setup announcement, catalog routes with `RouteOptions` (busy, engine
  invalidator, live default scan interval), the playback stack, progress,
  activity, `/video/`, search (with the user-settings registry), admin search
  (settings, pages, files, users, roles, library names), the jobs handler (all
  collaborators), the admin portal (settings, metrics history, fs, hardware,
  streams with positions, useradmin, accessadmin) and the dashboard (ping,
  libraries, counts, server info with the live name, jobs summary, activity,
  resources with the injectable memory stats, providers, streams). The request
  log and panic recoverer are middleware in Go's order (metrics, recoverer,
  access log, gate); the internal-500 cause travels on the response extension
  so the log gets it without the body. `crates/moss-server`: `main.rs` with
  `--ephemeral` (Go's flag rules and error texts, temp dir, generated signing
  key, removed on exit), a reloadable `tracing` level behind
  `platform::logging::Handle`, `App::new`, a hyper-util HTTP/1 server with a 10 s
  header read timeout, `ConnectInfo` for the loopback-only routes, the verbatim
  non-loopback warning, a 15 s graceful shutdown then abort, and jemalloc as the
  global allocator with `allocated`/`resident` behind `MemoryStats` (O20).
  **Cleanup.** O18: `scripts/gen-search-categories` (Go, its own `go.mod`) writes
  `crates/moss/src/catalog/search/categories.rs`, and its output is
  byte-identical to the committed file; O19: online search fans out over
  (provider, kind) with `join_all` and keeps Go's order; O21: `signedlink` uses
  `hmac` 0.12 over `sha2` 0.10, tokens unchanged; O22: `platform::live::Live<T>` (a small
  `RwLock<Arc<T>>` stand-in for `arc_swap`) plus nanosecond atomics, shared with
  the applier; O23: `LibraryRoots` is async and uncached. `libraries::Busy` is
  async (the store read), and the engine invalidator spawns vod's async
  invalidate.
  **Tests.** `internal/app` 25/25 ported (the corpus tests skip with a clear
  message without `KOWNIP_TEST_CORPUS`; `TestNewFailsOnMissingFFmpeg` needs no
  ffmpeg), `cmd/moss` 9/9 (unit tests in `moss-server/src/tests.rs`, `TestBinary`
  as an integration test against `CARGO_BIN_EXE_moss`), `internal/server` 58/58
  — the last 30 in `server::app_tests*` over a real app, with the access fixtures
  and the online-search policy driven through a local TMDB stand-in. Suite
  1081 tests, 2 ignored (up from 1023).
  **Checked.** `cargo fmt -p moss -p moss-server`; clippy clean
  (`--workspace --all-targets -- -D warnings`, vod's own warnings aside);
  `cargo test --workspace` five times on SQLite (1081 passed, 35.6-66.5 s),
  three times with `--test-threads=1` (123-124 s), twice on Postgres 17 (57 s,
  63 s); the corpus tests; the accounting and vod-boundary scripts; the release
  build. **Flake seen once:** a serial run failed one jobsapi summary test
  (`summary_counts_jobs_by_state_and_lists_the_newest`); 12 isolated reruns and
  three full serial reruns did not reproduce it. Recorded rather than changed:
  the test's own fixture uses the wall clock for its first job, so the cause is
  not obvious.
  **Parity replay (SQLite, first run).** 50 of 317 requests differ, none a crash,
  none a 5xx, no status difference. **Step 9 fixed every cause** (notes file,
  "Step 9: the parity replay is clean on both databases"): the serde_json map
  key order became typed structs in Go's order, and the Content-Length,
  `invalid_json` text, web app 404 header and SSE keepalive differences are
  handled as described there.
- 2026-11-15, implementation (step 8, plan sections 1.1-1.6 and two pieces of
  1.7; 1.7's `App::new` itself and 1.8/1.9's serving half are not done).
  **Built.** `admin::settings` (`store.rs` with the verbatim SQL and one
  transaction, `service.rs` with the sorted validation order, `invalid_setting`/
  `invalid_value` details, the applier trait with every Go group, and one
  hardware call per patch, `workdir.rs` with kernel-style symlink resolution,
  library-root containment, marker adoption, 0700 creation and probe file,
  `http.rs` with Go's `settingJSON` field order; the PATCH is loopback-only).
  `admin::metricshistory`: the ring (ticked slots, series averaging, rounding),
  the sampler (baseline, min-elapsed, per-pid deltas, cumulative CPU, host
  differencing, streams callback, start/stop), `cpu.rs` on `sysinfo` (process
  tree walk by parent pids; host built from elapsed wall time times the CPU
  count, per the plan), and the endpoint with Go's `ParseQuery` codes.
  `admin::dashboard`: `Sources` of closures, the warn-and-continue handler with
  `generated_at`/`unavailable`/section order, `parseCount`, `resources_source`
  (a `MemoryStats` trait, `rustix::fs::statfs` with Go's formula, `dir_readable`).
  `catalog::fs`: `list` with the NUL/absolute/EvalSymlinks/stat/dir/readdir error
  order, entries sorted by name before the cap, symlink entries carrying their
  resolved path, `parent_of`, Go's error mapping, the loopback gate. The folder
  import in `catalog/folderimport.rs` (readDir, evenly, childVote, guessKinds
  reasons verbatim, detectShape) and its preview/import handlers in
  `catalog/libraries.rs`, both routes mounted (`,import/preview` and `,import`
  left `PENDING_ROUTES`). `admin::streams` (Body/Session/Videos/Audio/Output wire
  shapes in Go's order and omitempty, the 50-item cap with all-session counts,
  the position rule, and the registry→streams adapter plus
  `TestStreamSessionMapsFacts`/client-name test), `admin::hardware`,
  `admin::useradmin` and `admin::accessadmin` (verbatim handlers; `or_empty`,
  `mapError`, `missing`). `server::webapp` (the five patterns, Go's redirects
  and bodies, cache policy for `/app/assets/`, index for a directory,
  index.html and bare-directory 301s, Last-Modified/If-Modified-Since/Range/
  HEAD, the mime table read from Go with `parity/gotools/mimetypes`, sniffing,
  Go's 404) and `Deps.web_dir`. `admin::peer` (ConnectInfo peer, loopback
  including IPv4-mapped IPv6, `localhost`). `platform::logging` (Level, Handle,
  Memory). `app::metrics` and `app::tasksettings` (compiled, untested wiring
  pieces). The mux's specificity now prefers an exact route over its subtree.
  **Tests: Go / ported / deferred / not portable.** `admin/settings` 26/26/0/0
  (the store contract runs on both databases; the permission-denied work-dir
  cases skip as root), `admin/metricshistory` 19/19/0/0, `admin/dashboard`
  13/13/0/0 (including the jobsapi summary test, which lives in
  `admin/jobsapi/tests.rs` because its fixture uses the store transitions),
  `admin/fs` 19/19/0/0, `admin/streams` 10/10/0/0, `admin/hardware` 2/2/0/0,
  `admin/useradmin` and `admin/accessadmin` 0 Go tests (new tests check every
  route against `parity/recordings/sqlite/recording.json`),
  `catalog/libraries` 23/23/0/0 (the folder import's eight tests included),
  `server/webapp` 4/4/0/0 (plus three
  Rust extra cases), `server/sessions` 1/1/0/0. Suite: **1023 tests** (up from
  908), 2 ignored.
  **Differences found and recorded** (notes file, "Step 8 differences from
  Go"): async admin sources for streams/hardware, a directory without
  index.html is Go's 404 rather than a listing, `.ico`/`.map` mime values per
  this machine's Go, the mux exact-vs-subtree specificity, the tokio Mutex in
  the settings service, the logging Handle, lenient import decoding, the
  recording-checked user/access admin tests, and the injected memory trait.
  **Checked.** `cargo fmt -p moss -p moss-server`; `cargo clippy --workspace
  --all-targets -- -D warnings` clean; `cargo test --workspace` on SQLite (1023
  passed, 2 ignored, 28.9 s and 30.4 s on two runs) and once with
  `KOWNIP_TEST_POSTGRES_DSN` on `moss-port-pg` (1023 passed, 56.8 s);
  `scripts/test-accounting.sh` clean with the eight new admin packages marked
  ported; `scripts/check-vod-boundary.sh` clean. Not run: the five-times and
  `--test-threads=1` loops, the corpus tests, and the parity replay, because
  1.7-1.9 are incomplete (nothing mounts the admin routes yet).
  **Next, in order.** (1) Finish `crates/moss/src/app/mod.rs`: `App::new` in Go's
  order (the draft was removed; the hard parts are sharing the server name,
  scan interval and link TTL between `App` and the settings applier, and the
  `LibraryRoots` trait, which must become async or take a cached root list).
  (2) Mount the new handlers from `server::Deps` and empty `PENDING_ROUTES`.
  (3) `crates/moss-server/src/main.rs` with `--ephemeral`, the reload layer and
  `into_make_service_with_connect_info`, then `cmd/moss`'s tests. (4) The
  cleanup items (O18, O19, O21, `with_delete`) and the deferred `server` tests.
  (5) Run the whole of plan section 4, including the parity replay.

- 2026-11-15, implementation (step 7: playback, `/video/`, progress, activity,
  the parity checks).
  **Built.** `crates/moss/src/playback`: `mod.rs` (the request's user id and the
  next-episode rule), `signedlink` (HMAC-SHA256 over the length-prefixed payload,
  base64url, `issue`/`issue_session`/`verify`, and `authorize` — the `/video/`
  check with Go's 404/401/403 answers and its escaped-path rebuild), `sessions`
  (the registry: 16 random bytes as hex, idle/drop/expiry, per-second byte
  samples and the 10 s bitrate window, newest-first views), `admission` (moss's
  viewer cap, vod's process cap, the TTL fallback, release only on a final end),
  `mediabytes` (a response-body counter plus the per-request sink the session
  registry installs), `activity` (the hook recorder with a bounded non-blocking
  queue, the ring, the rate-limited summary line, the fixed-millisecond time
  format and `GET /api/v1/activity`), `selection` (+ `defaults.rs`: the presets,
  profile and preference validation, the fixed target orders, remux → audio-only
  → full transcode → remux fallback flow, burn-in, exclusion messages),
  `start` (`mod.rs` with the handler and the `catalog::Store` `Items` impl,
  `facts.rs`, `user_defaults.rs`: the playback document, the legacy language
  keys and the series document, overlaid between the server defaults and the
  request), `progress` (`store`, `thresholds`, `resume`, `items`, `http`,
  `series`). `server::video` is the `/video/` mount and `server::playback` the
  start→registry adapter; `server::Deps` gained `playback`, `progress`,
  `activity` and `video`, each mounted only when set (the O16 pattern), and the
  eight playback routes (activity, the five progress routes, start, `/video/`)
  left `PENDING_ROUTES`.
  **Parity (required checks).** (1) *Signed links*: every token in
  `parity/fixtures/signed-links.json` verifies, each reject vector rejects with
  its own reason (malformed/bad_signature/expired), a token is dead at its
  expiry second, and Rust issues the identical token for the same inputs —
  `go_issued_links_verify_and_rust_issues_the_same_token`, plus RFC 4231's HMAC
  vectors. (2) *`/video/` end to end through real vod*:
  `crates/moss/tests/playback_parity.rs` copies `avc_aac.mkv` and
  `avc_aac_subs.mkv` into a temp library, scans them through the real
  `VodAdapter` and the O13 locator, starts playback for hls/fmp4, hls/mpegts,
  dash/fmp4 and a subtitle profile, follows the signed links (master or
  manifest, media playlist, init, one segment, one subtitle document) and
  compares status, `Content-Type` and body SHA-256 with
  `crates/moss/tests/fixtures/playback_go.json` — **all four cases equal**. The
  Go answers come from `parity/gotools/playbackdump` (a Go program under
  `parity/gotools`, run against the corpus; `scripts/playback-parity.md` has the
  commands). Random ids, tokens and timestamps are never recorded. (3)
  *Selection*: all 44 Go tests including the probe-corpus sweep and the
  file×profile matrices.
  **Tests: Go / ported / deferred / not portable.** `internal/playback` 4 / 4 /
  0 / 0; `playback/selection` 44 / 44 / 0 / 0; `playback/start` 80 / 80 / 0 / 0
  (`audio_only_test.go` included); `playback/progress` 26 / 26 / 0 / 0;
  `playback/sessions` 13 / 13 / 0 / 0; `playback/signedlink` 8 / 8 / 0 / 0 plus
  `FuzzVerify` as a seeded `fuzz_verify`; `playback/admission` 12 / 12 / 0 / 0;
  `playback/activity` 11 / 11 / 0 / 0; `playback/mediabytes` 11 / 7 / 0 / 4
  (`io.ReaderFrom`×2, `http.Flusher`, `ResponseController.Unwrap` — there is no
  `ResponseWriter` in axum; the body wrapper counts each data frame once).
  `server` 58 / 27 / 30 / 1: ported this step are `TestVideoIsMountedWithoutIts
  Prefix`, `TestVideoRequiresASignedLink`, `TestActivityEndpoint`,
  `TestSeriesProgressThroughTheStore`, `TestStartFactsReachTheRegistry` and
  `TestClientNameFlowsToStreamItem` (the last two against the registry's
  snapshot, because the streams view they used is `admin::streams`) and
  `TestLibraryPatchDeleteAndProgress` for its patch and progress halves.
  `TestStreamSessionMapsFacts` moved from step 7 to step 8 (it maps a view to
  `admin::streams`' wire shape), and `TestLibraryPatchDeleteAndProgress`'s
  delete half stays there too: `catalog::routes` leaves `with_delete` unset
  until the composition supplies the engine and busy check, so the ported test
  asserts the 501 today and the delete (with its `watch_progress` cascade) is
  covered by `catalog::tests::libraries`. `TestRemovedFileLifecycle` gained the
  two `Locate` assertions through the `DbLocator`.
  **Differences found and fixed.** (1) The audio-only attempt left its
  `audio_transcode` on the shared target, so the following full transcode asked
  vod for both at once and the refused-audio case reported the wrong reason;
  Go copies the target (`t := target`) and so does the port. (2) `Duration`
  endpoints: `expires_at` uses `time.RFC3339` (whole seconds) and activity uses
  the fixed three-digit layout, so `Timestamp` grew `rfc3339`/`rfc3339_millis`.
  (3) `transcode_busy` divided nanoseconds by 1000 instead of 1e9, answering
  `Retry-After: 7000000`. (4) Serde needed a container-level `default` on
  `ClientProfile` so an omitted codec list means "no filter", as Go's zero value
  does. All found by the ported tests.
  **Checked.** `cargo fmt -p moss -p moss-server`; `cargo clippy --workspace
  --all-targets -- -D warnings` clean for the workspace; `cargo test
  --workspace` **five times on SQLite** (908 passed, 2 ignored, 27.2-27.9 s
  each), **once with `--test-threads=1`** (908 passed, 85 s), and **twice with
  `KOWNIP_TEST_POSTGRES_DSN` on `moss-port-pg`** (Postgres 17, 55432; 908 passed,
  51 s and 58 s); `KOWNIP_TEST_CORPUS=<corpus>/files cargo test -p moss --test
  playback_parity --test scan_parity` passes (both equal to Go);
  `scripts/test-accounting.sh` and `scripts/check-vod-boundary.sh` clean. The
  Rust suite is 908 unit tests + `vod_link` + `scan_parity` + `playback_parity`,
  2 ignored (the 500k stamp benchmark and its release-only sibling); step 6 left
  688. One pre-existing flake was fixed in a harness: the jobsapi list test
  created two jobs back to back, which in the port can share a millisecond and
  then tie on the random id (`-test-threads=1` caught it), so the test moves the
  store's clock on between them. The boundary script's `use vod` alternative
  matched the prose "because vod …"; it now requires a delimiter before `use`.
  **Next:** step 8 (admin, `/app/`, the app composition, `cmd/moss`) must build
  the playback stack the way section 5 describes and pass it to `Deps`, then
  port the remaining server/admin tests.

- 2026-11-15, implementation (step 6: search, online search, admin search).
  **Built.** `crates/moss/src/catalog/search`: `mod.rs` (the index: the schema
  created in code, `EnsureSchema` with the `schema_version` key, the document
  model, the writer, `deleteWhere`/`sync`, the `catalog::Indexer` impl
  (`reindex`, `drop_library`, `prune_library`, `title_match`), `rebuild`/`fill`),
  `normalize.rs` (fold, title text, query parsing, LIKE escaping),
  `categories.rs` (Go's Unicode categories as ranges), `query.rs` (the phase
  table, `run_phase` with Go's SQL verbatim, tier/cursor ordering, art flags,
  `explain`, `snippet`), `http.rs` (the handler, the JSON shapes, the
  base64url short-key cursor, `GET /api/v1/metadata/{id}`), `online.rs` (the
  provider/store traits, the policy, the 10-minute cache, the per-user rate
  limit, `hitsFor`), `tasks.rs` (`search.reindex`, the progress reporter, the
  `Starter` and its `ReindexStarter` impl). `admin::adminsearch` is the admin
  search box, with `Store::search_files` behind its file source.
  **Wiring.** `server::Deps` gained `search`, `admin_search` and `reindex`, each
  mounted only when set (the O16 pattern); `PENDING_ROUTES` lost its five step-6
  routes, so `spec_matches_routes` is strict again for them. The app
  composition (step 8) must build them.
  **Parity.** Folding was the first thing built because it decides the rest:
  Go 1.26 ships Unicode 15.0.0 and the Rust crates carry Unicode 18, so 22,158
  code points (CJK extensions, new scripts, new Latin letters) are letters to
  Rust and separators to Go. The port generates `categories.rs` from Go's own
  `unicode` package (1,932 ranges: separator/`Mn`/letter/`Nd`) and
  `fold_table_matches_go_for_every_scalar` rebuilds Go's full table from the
  Rust `fold` for all 1,112,064 scalar values: the SHA-256 matches, and every
  one of the 989,398 differing entries matches. The Go-built index check
  (`search/parity.rs`) copies `parity/fixtures/sqlite/moss.db`, opens it with
  the Rust code (`ensure_schema` reports no rebuild), and replays the eight
  recorded search answers (seven `/api/v1/search` and one admin search) byte
  for byte: equal. Result order is Go's, ties included, because the phase query
  and the keyset cursor compare the whole nine-field tuple.
  **Benchmark (release, M1 Pro, SQLite in memory, 10k movies + 2k series +
  100k episodes).** `TestSearchLatency`: Go p50 726 µs, p95 2.169 ms, max
  3.71 ms; Rust p50 378 µs, p95 881 µs, max 3.85 ms — both well under the 50 ms
  p95 target, which the Rust test asserts. `BenchmarkSearch` (100 iterations
  Go, 200 Rust): Go 930 µs/op, Rust 692 µs/op. The index builds in 12.3 s
  (Rust) against 17.1 s (Go); seeding the corpus is slower in Rust (about 60 s
  against 21 s) because sqlx sends one `INSERT` per row, as `database/sql` did.
  **Tests: Go / ported / deferred / not portable.** `catalog/search` 25 / 25 /
  0 / 0, plus the benchmark and the latency test. `admin/adminsearch` has no Go
  tests; the port adds five (kinds and order, files/roles/jobs, filters and
  limits, bad requests, the `path.Dir`/`path.Base` helpers) because the Go
  package's only coverage is the server's `TestAdminSearch`, which is ported
  too. `admin/jobsapi` 34 / 33 / 1 / 0: `TestReindexReturnsLocationOfTheJob` is
  ported against a real `search::Starter`; `TestSummaryCountsJobsByStateAnd
  ListsTheNewest` stays for step 8. `server` 58 / 21 / 37 / 1: ported this step
  are `TestOnlineSearch`, `TestOnlineSearchWithoutProviders`, `TestAdminSearch`
  and `TestUserSettingsRegistry`, through a real server with the TMDB stand-in;
  `TestOnlineSearchPolicy` moves from step 6 to step 8 because it changes the
  policy through `PATCH /api/v1/admin/config` (the policy and its 429 are
  covered by `online_search_store`).
  **Differences fixed or recorded.** (1) A Go-built index has `fields = "null"`
  for an entry with no fields; the port writes `null` too and reads it back as
  no fields. (2) `search_files` reads its last column by position: `f.removed_at
  IS NOT NULL` has no column name, which Go's positional scan did not care
  about. (3) The brief said the cursor is raw JSON; Go base64url-encodes it, so
  the port does too (a raw-JSON cursor would not round-trip with Go). (4) The
  step-3 difference repeats: the search routes carry the server's user gate, so
  the ported `TestHTTPAccess` asserts 401 for its anonymous case instead of Go's
  200-with-no-hits. (5) Provider calls are awaited one after another instead of
  Go's one goroutine per (provider, kind); with one provider the answers are the
  same.
  **A pre-existing Postgres flake, found and fixed.** The second Postgres run
  failed `catalog::scan::tests::scan_failed_list_is_capped`: the scan fixture's
  `finish()` gave a job 20 s, and that test alone takes 16-18 s on Postgres
  (it walks a library and retries probes), so a busy machine pushed it over.
  The deadline is now 90 s; nothing in production changed and the assertion
  still fails on a real hang.
  **Checked.** `cargo fmt -p moss -p moss-server`; `cargo clippy --workspace
  --all-targets -- -D warnings` clean for the workspace (the vod path
  dependency's own warnings are its agent's); `cargo test --workspace` five
  times on SQLite (688 passed, 2 ignored, 22.5-22.9 s each), once with
  `--test-threads=1` (688 passed, 80 s), and twice with `KOWNIP_TEST_POSTGRES_DSN`
  on `moss-port-pg` (Postgres 17, 55432; 688 passed, 195 s and 141 s — the
  suite is slower than step 5's 40-50 s because the vod agent was compiling on
  the same machine; with the search tests skipped it still took 106 s);
  `scripts/test-accounting.sh` and `scripts/check-vod-boundary.sh` clean. The
  vod worktree was mid-edit once during the session (R9) and needed no change
  from moss.
  **Next:** step 7's playback (`/video/` on the O13 locator and the
  `VodAdapter`), then step 8's composition, which mounts the search handlers
  this step built.

- 2026-11-15, test port (step 5 finished: every deferred test, O15, O16).
  **The 129 deferred tests.** All are ported under their Go names and the
  step-5 packages now have none deferred: `catalog::scan` 42/42/0/0,
  `catalog::metadata` 79/79/0/0, `catalog::metadata::tmdb` 50/50/0/0,
  `tmdbstub` 2/2/0/0, `catalog` 58/58/0/0. `admin/jobsapi` stays at 32/34: the
  two left need step 6 (`TestReindexReturnsLocationOfTheJob`) and step 8
  (`TestSummaryCountsJobsByStateAndListsTheNewest`). The notes file's step-5
  deferred lists are gone; `scripts/test-accounting.sh` marks the four
  packages ported and is clean.
  **Test infrastructure built** (the brief's first item; none of it is a
  test-only branch in production logic):
  - `catalog/scan/tests.rs`: the Go fixture rebuilt on a real scheduler, the
    `FakeClock` (time moves only on `advance`), a fake engine that can fail,
    panic or gate a probe, and an async `AfterDir` hook (Go's `afterDir` func
    field, now taking the walk's token) that holds a walk. `run_scheduler`
    after `shutdown` is a restart; pause/resume and restart both resume from
    the checkpoint. `finish` advances the clock past a retry backoff when
    nothing is running. The timer gained a warning sink (Go's `slog.Logger`
    field) so its log assertions are real.
  - `catalog/metadata/fake.rs`: Go's in-memory `fakeStore` (locked fields kept,
    per-method failure injection, write/replace counters, cancellation on
    apply for the image-cancel test), Go's scripted `fakeProvider` with a
    runtime failure toggle and call counting, and a local media server for the
    image tests.
  - `catalog/metadata/tasks_tests.rs`: the task harness (real scheduler and
    catalog, scripted provider and changes feed, `FakeClock::armed_at` for
    `run_timed`, pending-row waits for each Q20 retry step).
  - Cancellation through providers: `metadata::with_cancel`/`current_cancel`
    scope the refresh's token (Go's `context.Context`), and the TMDB client
    stops its limiter wait, request and retry sleeps when it fires. The
    limiter gained `wait_cancelled` (`wait` is the never-cancelled form).
  - TMDB variants: the client tests edit parsed fixtures in memory and
    override paths; `tmdbstub`'s default catalogue was completed to match Go
    (Batman Returns, The Bat Whisperer, Spider-Man, Ocean's Eleven, Dune Part
    Two, Game of Thrones, Breaking Bad's third episode), and its variant
    endpoint now parses the body whatever its content type, as Go's did.
  **Behaviour differences the tests found, fixed in Rust.**
  (0) The Postgres suite could not finish: `#[tokio::test]` drops its runtime
  when the test returns and the pool's connections outlived it, so a full run
  against the hundred-connection development container exhausted it by the
  scan tests (`PoolTimedOut`). `TestDb::drop` now closes its pools and drops
  its schema on a one-worker runtime the harness owns, and the test pools are
  4 (app) + 2 (housekeeping) instead of 10 + 32. Two full Postgres runs then
  passed at the default thread count (49 s and 39 s).
  (1) O15: `refresh_movie`/`refresh_series` returned a bare `Err`, so a refresh
  cancelled after applying metadata was counted failed; they now return Go's
  `(Outcome, error)` pair and the library loops count it as matched. The Go
  tests pin the movie-level pair (`TestImageContextCancel`) and cancelling
  between titles (`TestRefreshLibraryCancel`); a new
  `refresh_library_counts_a_matched_title_that_was_canceled` pins the
  counters. (2) `scan::Starter` flattened a missing library's `NotFound` into a
  message; Go's `%w` keeps it, and `TestScanAcceptsShowsLibraries` failed until
  fixed. (3) The changes gap warning compared elapsed milliseconds with the
  feed's window in nanoseconds: it never warned and only clamped by accident;
  `TestTimedRefreshGapWarning` pinned it. (4) O16: the server test's deps now
  include a metadata `Tasks` and the three metadata routes left
  `PENDING_ROUTES`.
  **Checked.** `cargo fmt -p moss -p moss-server`; `cargo clippy --workspace
  --all-targets -- -D warnings`; `cargo test --workspace` five times on
  SQLite (650 passed, 1 ignored, 21-50 s each), once with `--test-threads=1`
  (650 passed, 120 s), twice with `KOWNIP_TEST_POSTGRES_DSN` on `moss-port-pg`
  (Postgres 17, 55432; 650 passed, 49 s and 39 s);
  `KOWNIP_TEST_CORPUS=<vod>/tests/corpus/files cargo test -p moss --test scan_parity`
  passes; `scripts/test-accounting.sh` and `scripts/check-vod-boundary.sh`
  clean. The Postgres runs needed the harness fix in (0) above; at the old
  pool sizes and teardown they could not finish against a hundred-connection
  container. Rust suite: 650 unit tests + vod-link
  + scan-parity, 1 ignored (the 500k stamp benchmark). The vod worktree was
  mid-edit twice during the session (R9); the runs above are those made when
  it compiled.
  **Next:** step 6 (search) on `catalog::titles`/`catalog::Indexer`; then step
  7's playback, whose `/video/` mount uses the O13 locator and the
  `VodAdapter` this step exercised end to end.


- 2026-11-15, implementation (step 5: scan, metadata, TMDB; O13; the scan
  parity check).
  **Built.** `catalog::scan`: `parse` (the default naming formats, hand-ported
  regexes), `walk` (directory order, checkpoints after each directory, the
  resumable state, the batch of files per directory, the cleaning pass,
  purging), `probe` (through `vodengine::Engine` with the task's cancellation
  token, `probe_now`), `shows` (the per-scan series/season/episode index),
  `tasks` (the `scan.walk` and `probe` kinds, the `Starter` with promotion,
  `JobResult`, `FailedProbes`) and `timer` (30 s tick, due rules, the
  attempted map, a stop handle). `catalog::metadata`: the provider model
  (`Provider`, `SeriesProvider`, `ChangesProvider`, `EpisodeCreditsProvider`,
  `PosterResolver` with capability methods instead of type assertions),
  `matcher`, `merge`, `images` (plain GET with reqwest, content-type
  whitelist, 20 MiB cap, atomic rename, orphan removal), `service` (movie
  refresh, library refresh), `series` (series, seasons, episodes, title
  links), `titles` (`titles_metadata`, aliases, the 180-day sweep), `tasks`
  (the three kinds, the hand-off, `StartLibrary`, `RefreshTitle`,
  `StartChanges`, `RunTimed`, the changes handler, the task-traffic
  marker). `catalog::metadata::tmdb`: the client (`reqwest` with rustls, 15 s
  timeout, Go's `url.Values.Encode` query encoding, api_key or bearer,
  Retry-After, 429/5xx retries, errors that never carry the key), the limiter
  (two buckets, fake clock and sleeper for its tests), movie/series/season,
  changes, credits, collection overviews, and `tmdbstub` (a fixture-driven
  test server, test-only). The catalog writes both drive
  (`metadata_store.rs`: metadata updates with locked fields, external ids,
  provider data, images, credits, provider sync, purge, locate,
  files-by-path, unprobed files, credits backfill; `titles_store.rs`: title
  rows, aliases, links, backfill, stale rows, delete) and O13's
  `storage::local::DbLocator`. The jobsapi collaborators
  (`admin/jobsapi/collaborators.rs`) are wired in `server::Deps` for the scan
  and file routes; the metadata routes wait for step 8's composition.
  **The scan parity check (required).** The Go oracle (built from `cmd/moss`
  at `a95712f` plus the untracked `go.work`) scanned a temp library of four
  corpus files (an MP4, an MKV, an MKV with subtitles, an MP4 with two audio
  tracks) and its `moss.db` was dumped with `parity/dump_scan.py` into
  `crates/moss/tests/fixtures/scan_rows_go.json`. The Rust integration test
  (`crates/moss/tests/scan_parity.rs`) copies the same files, scans them
  through the real `VodAdapter` over a real vod engine with the O13 locator,
  and dumps the same rows: **equal** (1 library, 4 movies, 4 files, 12
  tracks; random ids, timestamps, the file version and the root path are
  excluded from both). Nothing in the Rust side needed fixing for parity: the
  three differences it would have caught (episode provider ids, the limiter's
  millisecond/ nanosecond refill, the task-traffic flag) were found and fixed
  by the ported tests first.
  **Tests.** Rust suite 534 unit tests + `vod_link` + `scan_parity`, 1
  ignored (the 500k stamp benchmark) — up from 421. Per Go package: see
  section 5. The 120 unported tests are named with their reason in the notes
  (scan 29, metadata 65, tmdb 24, stub 2). `scripts/test-accounting.sh` now
  covers the four new packages as pending and is clean.
  **Checked.** `cargo fmt -p moss -p moss-server`; `cargo clippy --workspace
  --all-targets -- -D warnings` clean for the workspace (the vod path
  dependency's own warnings are its agent's); `cargo test --workspace` **five
  times on SQLite** (534 passed, 1 ignored, 20-22 s each) and **twice with
  `KOWNIP_TEST_POSTGRES_DSN` on `moss-port-pg`** (Postgres 17, port 55432; 534
  passed, ~50 s each); `KOWNIP_TEST_CORPUS=<vod>/tests/corpus/files cargo test
  -p moss --test scan_parity` passes; `scripts/check-vod-boundary.sh` and
  `scripts/test-accounting.sh` are clean. One Postgres-only failure was found
  and fixed: the jobsapi collaborator harness let its `TestDb` drop, which
  drops the schema, so its four tests saw "relation jobs does not exist"; the
  harness now keeps the guard alive, as the other fixtures do. The vod
  worktree was mid-edit twice (R9); these are the runs made when it
  compiled.
  **Next:** step 6 (search) on `catalog::titles`/`catalog::Indexer`; then
  step 7's playback, whose `/video/` mount uses the O13 locator and the
  `VodAdapter` this step exercised end to end.

- 2026-11-15, test port (step 4 finished: the scheduler behaviour tests, the
  Postgres fix, O13 and O14).
  **The 70 scheduler tests.** `crates/moss/src/platform/tasks/dispatch_tests.rs`
  ports `scheduler_test.go`, `priority_test.go` and the scheduler-driven half of
  `observe_test.go`: ordering and boost, run-after, lanes and head-of-line
  blocking, lane sizes and the governor, aging (from eligibility, from resume,
  background vs normal vs requested, partial aging), every preemption case
  (one victim, no single victim, equal levels, non-preemptible kinds, paused
  lanes, a slot being freed, bump-once, dedup and promote), the failure steers
  (retries/backoff/idle chain, permanent, fatal-to-job, unavailable pausing a
  lane, timeout, no-progress, panic), pause/resume/cancel of running handlers,
  restart recovery, shutdown requeue-and-resume, flush cadence (progress,
  result, warnings, checkpoint once per tick), the live log stream with the
  stored log and process mirror, subscribe/cancel, promote and dedup at the
  index level, concurrent enqueue with completion and with cancel, the 100-line
  log batch boundaries, the observe half (queue counts, describe/aging, failed
  tasks, prune) and the observer hooks.
  **Harness.** A real dispatcher (`run()`) over a fresh `dbtest` database and a
  `FakeClock` (the test-only clock in `clock.rs`: timers take absolute times,
  `advance` fires the due ones in time order reading each timer's own instant,
  `armed`/`fire_all` for the shutdown cases). Handlers are held on a `Gate` (an
  unbounded channel of starts and a semaphore of releases), so a test chooses
  the order tasks run in and releases them one at a time. Every wait is on an
  event with a five-second failing deadline: a start, a store poll, or an armed
  fake timer — no sleeps for luck.
  **No production change.** The flush order, the preemption order and the timers
  are Go's; the clock injection (`Options::clock`) and the observer/size/age
  hooks the harness uses were already there, and the fake clock is
  `#[cfg(test)]` only. Nothing in `scheduler.rs` or `store.rs` changed for the
  tests.
  **The Postgres failure, root cause and fix.** `TestProgressResultWarningsAndCheckpointFlushOncePerTick`
  failed on Postgres because the test read the task's checkpoint while the tick
  had only written the job's buffers. Go's `flush()` writes every job buffer
  first, then each running task's checkpoint, then the logs, and Go's own test
  waits for **both** (`getJob(...).Progress != nil && task(...).Checkpoint != nil`).
  The Rust test now polls both under the same deadline; the production order
  was already Go's and is unchanged.
  The second Postgres failure was `run_prune_applies_the_policy_now_and_every_hour`:
  `RunPrune` (as Go) finishes its pass and only then arms the hourly timer, so
  advancing the clock the moment the pass's deletes were visible could move
  time past a not-yet-armed due time and then time out. The test now waits for
  the arm (`Harness::wait_armed`) before the single advance. Go's test has the
  same race but its pass is fast enough that it never lost it on SQLite.
  **Counts (Go / ported / deferred / not portable).** `platform/tasks` 101 / 101
  / 0 / 0 (62 of them in `dispatch_tests.rs`); `admin/jobsapi` 34 / 20 / 14 / 0,
  the 14 named in the notes with their step (10 step 5, 2 step 5/6, 1 step 6,
  1 step 8); plus the jobsapi running-job stream test ported this session
  (`job_log_stream_stays_open_for_a_running_job_and_ends_on_cancel`). Rust
  suite: 421 unit tests + the vod-link test, 1 ignored (the 500k stamp
  benchmark), up from 349.
  **Test accounting.** `scripts/test-accounting.sh` now marks
  `internal/platform/tasks` **ported** (jobsapi stays pending, its deferrals are
  by step) and is clean: 101/101 tasks, 34 jobsapi (20 + 14 in the notes), and
  every step 1-3 package unchanged. The notes file's "Deferred from step 4"
  table is gone; the ported names were removed from every deferred list.
  **Decisions recorded.** O13 (`storage::local`'s database-backed `Locator` gets
  its own synchronous ~4-connection pool, not vod's index connection, no
  `Handle::block_on` on the sqlx pool) and O14 (`TestActivityEndpoint` is step
  7). Both are forward-looking: the DB-backed `Locator` arrives with playback in
  step 7.
  **Checked.** `cargo fmt --all`; `cargo clippy --workspace --all-targets -- -D
  warnings` (clean for the workspace; the only warnings are vod's own, in a
  non-member path dependency); `cargo test --workspace` **five times on SQLite**
  (421 passed, 1 ignored, ~18-20 s each) and **once with
  `--test-threads=1`** (421 passed, 72 s); `KOWNIP_TEST_POSTGRES_DSN` on
  `moss-port-pg` (Postgres 17, port 55432) **twice** (421 passed, 27 s and 40 s).
  Two notes for the next agent: `cargo fmt --all` also visits the **vod path
  dependency** (the vod worktree, which its own agent edits), so prefer
  `cargo fmt -p moss -p moss-server`, which is what to check with; and at the
  end of this session the vod worktree was mid-edit and briefly did not compile,
  so a clippy or test run during that window fails inside
  `vod/crates/vod/src/transcode/*`, not in moss. After the vod tree compiled
  again, a sixth SQLite run and a third Postgres run were green (421 passed, 1
  ignored) and `cargo clippy` was clean again.
  **Next:** step 5 (scan, metadata, tmdb) on `vodengine`; its first job is the 22
  catalog and the server tests listed under "Deferred to step 5", then the
  jobsapi scan/metadata routes whose collaborators it brings.

- 2026-11-15, implementation (step 4 partial; the vod boundary; step 5 not
  started).
  **Built.** `platform::tasks`: `store.rs` (every method one transaction under
  the Postgres advisory lock or SQLite's write reservation, the SQL copied
  verbatim: the partial-unique-index upsert, the dedup move-up, claim/retry/
  requeue/fail/fail-fatal/cancel, pause/resume/promote, the idle retry,
  recovery and pruning), `types.rs` (priorities, states, kinds, steers, the
  default backoff and idle chain), `lanes.rs`, `index.rs`, `scheduler.rs`
  (dispatcher, workers, preemption, job buffers, flush loop, clean shutdown
  that requeues running tasks), `logs.rs` (the hub: subscribers, per-task
  recent lines, the stored-line buffer), `maintenance.rs`, `observe.rs`.
  `admin::jobsapi`: every route Go registers, the job and task wire shapes,
  the job page/poll and its SSE stream, the queue view and its SSE stream with
  Go's `id:`/`event:`/`data:` framing and `: keepalive`, and the optional
  collaborators (`ScanStarter`, `MetadataStarter`, `ReindexStarter`, `Titles`,
  `Libraries`, `Probes`, `JobResults`) as traits so a route appears only when
  its collaborator is set. `api::Query` moved out of `catalog::browse` into
  `platform::api` so both decoders share Go's `url.ParseQuery` refusal.
  The server mounts the jobsapi under its admin gate when `Deps.scheduler` is
  set; `PENDING_ROUTES` lost the twelve base routes.
  **The vod boundary (step 7's first half).** `vodengine` has an async
  `Engine` trait (serve, probe with a `CancellationToken`, capabilities,
  can_serve, location, invalidate, set_hardware, close), moss-owned `pub use`s
  of vod's DTOs and constants, `VodAdapter` (every call in `spawn_blocking`; a
  probe bridges the token into a vod `Context`), `indexdb` (O5: a second
  `rusqlite` connection on the same file in WAL mode with `busy_timeout` 5000,
  or a `postgres::Client` on the same DSN, wrapped in
  `vod::database::Database`; `None` for an in-memory DSN), and `stub` (the
  canned engine, its Go tests ported). `storage::local` ports `Source`, `File`,
  `Locator`, `version`, `version_of`, `is_local`. `scripts/check-vod-boundary.sh`
  fails on any `vod::` path outside `vodengine/**`, `storage/local` and the
  vod-link test.
  **Counts (Go / ported / deferred / not portable).** `platform/tasks` 101 / 31
  / 70 / 0; `admin/jobsapi` 34 / 19 / 15 / 0; `vodengine` 2 / 2 / 0 / 0;
  `vodengine/stub` 10 / 10 / 0 / 0; `storage/local` 3 / 3 / 0 / 0; `vodengine`
  itself 2 / 2 plus 3 `indexdb` tests that have no Go counterpart (an
  in-memory DSN has no second connection, a file DSN opens one, an unknown
  driver is an error). Rust test count 349 (281 at step 3), 1 ignored (the
  500k stamp benchmark). Every
  deferred test is named with its reason in `docs/rust-port-notes.md` under
  "Deferred from step 4"; `scripts/test-accounting.sh` covers both new
  packages and is clean.
  **Step 5 is not started.** There is no `catalog::scan`, `catalog::metadata`,
  `metadata::tmdb` or `tmdbstub`, so the Go-vs-Rust scan row comparison the
  brief asked for could not be run: the scan that writes the rows does not
  exist yet. The pieces it needs are in place (the `Engine` trait and the real
  adapter for probing, `storage::local`, the scan/metadata task kinds and
  lanes, jobsapi's start routes waiting for a `ScanStarter`).
  **Not ported from step 4** (all named in the notes): the scheduler-behaviour
  tests (preemption, aging, lane pauses, timeouts, no-progress, flush cadence,
  restart/shutdown interruption, observer counts) and the jobsapi tests whose
  routes need a step 5/6/8 collaborator. Their code paths exist; the tests need
  a dispatcher harness (start `run()`, hold handlers, advance a fake clock)
  that is not written.
  **Checked.** `cargo fmt --all`; `cargo clippy --workspace --all-targets -- -D
  warnings`; `cargo test --workspace` five times on SQLite and once with
  `KOWNIP_TEST_POSTGRES_DSN` on `moss-port-pg` (Postgres 17, port 55432): 349
  unit tests + vod-link, 1 ignored. `scripts/check-vod-boundary.sh` clean;
  `scripts/test-accounting.sh` clean.
  **Next:** finish the step-4 scheduler tests with a dispatcher harness, then
  step 5 (scan, metadata, tmdb) on top of `vodengine`.

- 2026-11-15, test port (every Go test of steps 1-3, the SQLite flake, the
  `access(2)` check, O12 on Postgres).
  **The Go test port.** `internal/catalog/browse` was regrouped from one
  `tests.rs` into `crates/moss/src/catalog/tests/` (`mod.rs` = shared fixtures +
  in-process HTTP harness, `store.rs`, `browse.rs`, `collections.rs`,
  `libraries.rs`), one module per Go package, every test named after its Go
  test in snake_case. The harness mounts `catalog::routes` on an `api::Mux` and
  drives the real axum router with `tower::ServiceExt::oneshot`, with the
  identity the `X-User` header names put into the request extensions, as the Go
  tests put it in the context. Row-writing fixtures the metadata/scan steps own
  (`ReplaceImages`, `SetExternalID`, `SaveProviderData`, `ApplyMovieMetadata`)
  are written with SQL in the fixtures, so the step-3 reads are tested without
  porting step 5.
  **Counts per Go package (Go / ported / deferred / not portable).**
  catalog 58 / 36 / 22 / 0; catalog/browse 48 / 48 / 0 / 0;
  catalog/collections 5 / 5 / 0 / 0; catalog/libraries 23 / 15 / 8 / 0;
  accounts/access 1 / 1 / 0 / 0; accounts/auth 20 / 20 / 0 / 0;
  accounts/preferences 7 / 7 / 0 / 0; accounts/users 17 / 17 / 0 / 0;
  server 58 / 16 / 41 / 1; api 2 / 2 / 0 / 0. Total 239 / 167 / 71 / 1.
  Deferrals are by name under "Deferred to step N" in
  `docs/rust-port-notes.md`; the one not-portable test is Go's `recoverer`.
  Two `platform/metrics` tests were already in the notes as not portable.
  **The flaky SQLite run, root cause and fix.** `accounts::auth::tests::
  cookie_text_matches_go` failed once in 12 runs: it built the expected
  `Max-Age` from a second `Timestamp::now()` after `session_cookie` had read the
  clock itself, so a millisecond boundary between the two reads made 3600
  become 3599. Not a retry, not a sleep: the assertion now pins the exact text
  for an already-expired session (the floor is 1) and, for a live session,
  checks every byte exactly and accepts 3599 or 3600 for the one-hour TTL,
  which is what Go's `int(time.Until(expiresAt).Seconds())` truncates to as
  well. 10 full `cargo test --workspace` runs and one `--test-threads=1` run
  were clean after the fix.
  **`libraries.can_delete_files`.** `rustix::fs::access(clean(root),
  Access::WRITE_OK | Access::EXEC_OK)` and `safe_root`, exactly Go's
  `syscall.Access` + `safeRoot`, no `unsafe` (`rustix` is added to
  `crates/moss`; the workspace already linked it through vod). `TestSafeRoot`
  and `TestCanDeleteFiles` are ported.
  **O12 confirmed on Postgres.** `catalog::tests::libraries::
  library_get_and_patch_answer_on_every_driver` gets and patches a library and
  checks the counts, so the rebound `libraryCounts` query runs on the Postgres
  branch of `dbtest` too.
  **Go behaviour the new tests found wrong, now fixed.** (1) `clean_path`
  forced a leading `/`, so a relative root looked absolute and
  `safe_root("media")` answered true. (2) The browse query decoder accepted a
  lone `%`, where Go's `url.ParseQuery` refuses it: `?cursor=%%%` must be
  `invalid_query_string`, not `invalid_cursor`. (3) A create-library body with
  no `kind` answered `invalid_json`; it answers `invalid_kind`, as Go's decode
  of an empty string does. (4) The store read `Timestamp::now()` directly in
  the writes instead of the injectable clock Go's `Store.now` provided, so
  `added_at` ordering could not be made deterministic; every stamping write now
  goes through the clock. (5) Go's `ListMovies` (no live-file rule) was missing;
  ported with `TestListMovies`.
  **Test accounting.** `scripts/test-accounting.sh` maps each Go test name to
  its snake_case Rust name or to a backticked entry in the notes, prints Go /
  ported / deferred per package, and exits non-zero while a package section 5
  marks ported has an unaccounted test. It is clean for steps 1-3.
  **Checked.** `cargo fmt --all`; `cargo clippy --workspace --all-targets -- -D
  warnings`; `cargo test --workspace` 10 times and once with
  `--test-threads=1`: 281 unit tests + vod-link, 1 ignored (the 500k-row stamp
  benchmark); the same with `KOWNIP_TEST_POSTGRES_DSN` on `moss-port-pg`
  (Postgres 17, port 55432): 281 + vod-link. `scripts/test-accounting.sh`:
  clean.
  **Next:** step 4 (tasks, jobsapi, SSE). The step 5 agent ports the 22 catalog
  tests and the server tests listed under "Deferred to step 5" first.

- 2026-11-15, implementation (step 3: catalog, browse, collections, libraries).
  **Built.** `crates/moss/src/catalog`: `mod.rs` (model, `Indexer` trait,
  `TitleSort`/cursor/listing types), `store.rs` (SQL verbatim: libraries incl.
  patch/delete with the subquery clean-up, movies, series/seasons/episodes,
  files/tracks, images/external ids/credits reads, stamps, counts, collections,
  shortcuts, un/stamped files with `scan_id`), `titles.rs` (branch-per-(kind,
  library) title lists, merge in Rust, keyset cursors), `browse.rs` (titles,
  rows, shortcuts, movie/series/episode detail, series languages, eight image
  routes with a hand-written `ServeContent`: strong ETag, Last-Modified,
  single-range 206/416, If-None-Match, HEAD), `collections.rs` (name\0id
  base64url cursor), `libraries.rs` (list/get/create/patch/delete, duplicate
  root as 409 `library_exists` with details, delete-files path with the same
  escape guards). `server::Deps.catalog` is live and `catalog::routes` mounts
  every ported route on the same gate.
  **Decisions/notes.** `catalog` ids are UUIDv4 (accounts ids stay 16 random
  bytes as hex). The Postgres `SUM(size)` NUMERIC now decodes through a
  BigDecimal fallback in `db::Row` (Go's driver accepted it). `libraries`
  `can_delete_files` reads the mode's write bits instead of Go's `access(W_OK)`
  — the same answer for the ownership cases moss runs in. `auto_metadata` is an
  INTEGER column, not BOOLEAN; the port reads/writes 0/1.
  **Spec-vs-routes.** `PENDING_ROUTES` lost every browse/collection/library
  route and keeps only the two import routes (step 8), so the test is stricter
  than at step 2.
  **Tested.** `cargo fmt`, `cargo clippy --workspace --all-targets -- -D
  warnings`, `cargo test --workspace` on SQLite and with
  `KOWNIP_TEST_POSTGRES_DSN`: 172 unit tests + vod-link (step 2 had 160). Go
  test counts for the step-3 packages: catalog 58 + 1 benchmark, browse 48,
  collections 5, libraries 23 (134 + the benchmark); the Rust side has 14
  catalog tests here because the Go counts include the metadata, scan and
  search-index tests that belong to steps 5 and 6. The Rust suite ports the
  store's library/movie/series/episode/file/index/collection/shortcut
  behaviour, the browse handlers (conditional detail, cursor pages, rows,
  image ranges, shortcut validation), collection cursors and library
  create/list/patch/delete validation. Not ported: the folder-import tests
  (`guess_test`, `import_test` — import is deferred), the `cache_test` weak-ETag
  internals (the ETag path is exercised through the handlers), the SQLite-
  specific `access_other`/`access_unix` split, and the scan/metadata store
  tests that belong to step 5.
  **Benchmark.** `BenchmarkStampFiles500k` ported as
  `catalog::tests::stamp_files_500k` (`#[ignore]`, release):
  Go 2.52 µs/row (1.267 s), Rust 1.4 µs/row (0.714 s) on the same M1 Pro, both
  file-backed SQLite, 500 rows per statement.
  **Questions for the orchestrator.** (1) The folder import and the admin file
  browser: keep both in step 8, or port `admin/fs` early? (2) One full SQLite
  run reported "1 failed" without a captured name and three following runs were
  clean; if it repeats, the suspect is timestamp ties in title-list ordering.
  **Next:** step 4 (tasks, jobsapi, SSE).

- 2026-11-14, implementation (step 2: accounts and the server shell).
  **Built.** `crates/moss/src/accounts/{users,auth,access,preferences}` and
  `crates/moss/src/server` (plus `server/openapi.rs`, the `api` openapi port).
  users: argon2id PHC hashes with Go's parameters, the parameter-bounded parser,
  the dummy-hash timing path, hex ids, session tokens as 32 random bytes in
  base64url without padding stored as hex(sha256), the session lookup cache and
  last-admin guard. auth: login, authenticate with renewal and the max-age cap,
  password change, logout, setup code (base32, 20 bytes, constant-time compare),
  the per-username limiter, and Go's `Set-Cookie` text for `moss_session`
  (Path, Expires in `http.TimeFormat`, Max-Age, HttpOnly, optional Secure,
  SameSite=Lax; the clearing cookie is `Max-Age=0`). access: roles, memberships,
  grants, the visible-library answer that implements `identity::Access`.
  preferences: the five-key registry, per-item keys, size limits, version check,
  compacting that keeps key order, and the settings list. server: the route
  table with Go's `publicRoutes`/`adminRoutes` split expressed as
  `Level::{Public,User,Admin}` per route, a token-resolving middleware that
  renews cookies, the JSON error envelope for 401/403, `/healthz`,
  `/api/v1/server`, `/metrics`, the sign-in endpoints, the preference endpoints,
  the JSON `/api/` fallback, and `openapi.yaml` served byte-for-byte plus the
  derived `openapi.json`.
  **Decisions.** O10 (307) and O11 (Postgres pool 32) recorded above; the pool
  constant moved from 10 to 32.
  **Tested.** `cargo fmt`, `cargo clippy --workspace --all-targets -- -D
  warnings`, `cargo test --workspace` clean on SQLite and with
  `KOWNIP_TEST_POSTGRES_DSN` on `moss-port-pg` (port 55432): 159 unit tests + the
  vod-link test. Go step-2 packages have 105 tests (users 17, auth 20, access 1,
  preferences 7, server 58, api 2); the Rust count is 160. The gap is the
  `internal/server` tests that drive packages from steps 4-8 (sessions, jobs,
  streams, admin); they are ported with those steps, not dropped.
  **Go-written data checks.** `hashes_written_by_go_verify` verifies four PHC
  hashes produced by a throwaway Go program in `/tmp` calling
  `golang.org/x/crypto/argon2` with moss's parameters (three settings, one with
  m=4096/t=1/p=2/key=16 to prove the parameters come from the hash). The Go
  program also printed the exact `Set-Cookie` values used in the cookie test.
  `openapi_json_matches_go_when_asked` compares the served JSON with Go's
  `api.JSON()` byte for byte when `KOWNIP_TEST_GO_OPENAPI_JSON` names a file; it
  passes (311,908 bytes, identical).
  **Spec-vs-routes test.** `server::tests::spec_matches_routes` knows every
  operation in the spec. Routes not yet ported sit in `PENDING_ROUTES` with the
  step that brings them; the test fails when a pending route is registered
  (remove the entry) and when a spec operation is neither registered nor
  pending. It becomes strict when the list empties.
  **Next:** step 3 (catalog store, browse, collections, libraries).

(Append one dated entry per session: what changed, what was tested and how,
what is next, open questions for the orchestrator.)

- 2026-11-14, orchestrator: decisions O1-O9, scope, vod contract. No Rust yet.

- 2026-11-14, parity agent: step 0 built. `parity/` is a Python (uv, pytest)
  black-box harness that starts a moss binary from `--moss-bin` (plus
  `cmd/tmdb-stub`) over a fixture library copied out of the vod corpus, runs one
  fixed request list and records status, an allowlisted header set and the body
  (`parity/README.md` has every command). 317 recorded requests reach 96/96 spec
  operations; 192/359 documented status codes were hit. Deterministic by
  construction: transcoding off (`KOWNIP_TRANSCODE_FFMPEG_PATH=""`), one task worker, 24h
  session idle, fixed signing key/setup code, stub ports normalised.
  Normalised values: UUIDs/hex/base64url tokens/cursors become `id#N` by first
  appearance (also inside URLs and signed links), timestamps become
  `<timestamp>` after a run-window check (future ones keep their TTL in hours),
  strong ETags are proven against `sha256(body)`, `Content-Length` is recomputed
  from the normalised body, metric values and a short list of process-number
  keys are `<num>`, and list items are sorted by title/name/username only where
  Go's order is a random-id tiebreak (`rating_desc`, `added_desc`, default
  `/titles`). Recordings: `parity/recordings/{sqlite,postgres}`; Go replay is
  clean twice on each. Data fixtures in `parity/fixtures/`: a SQLite `moss.db`
  with 26 raw browse/search answers, argon2id password vectors, the fold of all
  1,112,064 scalar values plus its sha256, signed-link and session-token-hash
  vectors (gotools call `hashPassword`/`verifyPassword`/`fold`/`hashToken`
  through `//go:linkname`). Next: replay the Rust binary on SQLite and
  Postgres; re-record whenever `scenario.yaml` changes.
  Open question for the orchestrator: **Go moss at `a95712f` answers 500 on
  Postgres for `GET`/`PATCH /api/v1/libraries/{id}`** because
  `catalog.libraryCounts` appends `WHERE … ORDER BY` without `db.Rebind`; the
  Postgres recording keeps that 500 (`expect_status_db`). Port the bug or fix
  it in both trees? Also: task and job-control success codes (200/202 on
  `/tasks/{id}`, cancel/pause/resume/promote) are not reachable in a
  deterministic run because finished task rows are deleted; logos and season
  artwork only ever 404 because the TMDB stub has none.

- 2026-11-14, implementation (step 1: workspace and platform layer).
  **Built.** Workspace at the worktree root (`resolver = 2`; release `lto =
  "thin"`, `codegen-units = 1`), `rust-toolchain.toml` (stable), `crates/moss`
  (`#![forbid(unsafe_code)]`) and `crates/moss-server` (binary `moss`, a stub
  that loads and validates the config). `vod` is a path dependency from the
  workspace and is re-exported from `moss`; `Cargo.lock` resolves
  `libsqlite3-sys 0.35` shared by `sqlx 0.9` and `rusqlite 0.37`, which is O1
  proven for real (a `vod_link` integration test touches `vod::api`).
  Modules under `crates/moss/src/`, mirroring the Go tree: `platform/{config,
  db, api, secrets, identity, metrics, registry, languagecode}` plus three
  new pieces with no Go counterpart: `json` (Go's `encoding/json` byte
  behaviour), `gotime` (a port of `time.ParseDuration` and
  `Duration.String`), and `http` (the Go `ServeMux` shell on axum).
  **O2 decision: `Db` enum.** Evidence: with `sqlx::Any`, the migrations apply
  on both databases, but reading `movies.adult` fails with `Any driver does
  not support the SQLite type SqliteTypeInfo(Bool)`; the schema has seven
  `BOOLEAN` columns. `db::Db` is now an enum over `SqlitePool`/`PgPool` with
  `Query`/`Row`/`Value`/`Tx` wrappers (typed NULLs; INT4 read as i64 on
  Postgres; `BEGIN IMMEDIATE` on SQLite). The type test reads and writes TEXT,
  BIGINT, INTEGER, BOOLEAN, NULL and JSON-as-TEXT on both databases.
  **Tested.** `cargo fmt`, `cargo clippy --workspace --all-targets -- -D
  warnings`, `cargo test --workspace`: clean; 92 unit tests + 1 integration
  test on SQLite, and again with `KOWNIP_TEST_POSTGRES_DSN` against
  `postgres:17` on port 55432 (each DB test gets its own schema). Byte-level
  checks that were captured from Go with throwaway programs (in `/tmp`, not in
  the repo): JSON strings/floats/struct order/newline, `ParseDuration`
  messages, `Duration.String`, and the ServeMux table (405+`Allow`, `GET`
  serves `HEAD`, `{$}`, `{name...}`, longest match, percent-decoded params,
  307 clean-path and trailing-slash redirects with Go's bodies, `/api/`
  catch-all, 404/405 bodies and `nosniff`). The `languagecode` table was
  generated by running all 26^3 three-letter codes and 26^2 two-letter codes
  through Go's `language.Parse().Base()`.
  **Go-migrated database check (plan section 6, data check 1): passed.** Built
  `/tmp/moss-go` from `cmd/moss`, started it once against `/tmp/moss-go-data`
  (health check 200), stopped it, then `KOWNIP_TEST_GO_MIGRATED_DB=<copy>
  cargo test accepts_a_database_migrated_by_go`: the Rust runner sees all 20
  versions with unchanged `applied_at` values and re-applies nothing.
  **Notes file** has the two Go metric tests not ported (both about Go's
  `ResponseWriter`/`ServeContent`), the NaN/`null` JSON difference, the
  transaction-mode and pool-size notes, and the `languagecode` extlang gap.
  **Next:** step 2 (`accounts/*`, `server` routing shell, spec serving). The
  step 2 agent should use `api::Mux` (not axum's router) for routes,
  `api::DecodeJson` for bodies, `api::write_json`/`write_error` for responses,
  `db::Db` for SQL, `metrics::track` as the outer layer, and insert
  `RoutePattern` on redirect/dispatch responses (the mux does it).
  **Questions for the orchestrator:** (1) Go 1.26's clean-path/trailing-slash
  redirect is 307, not the 301 written in the plan and handoff — the port
  follows the Go binary; confirm the parity harness expects 307. (2) The
  Postgres pool cap of 10 is a choice, not parity; say if the load tests need
  Go's unlimited pool. (3) `invalid_json` messages differ as approved; the
  `unknown field` wording is now ours, so any recorded-response test must
  normalise it or ignore the message for that code.

- 2026-11-16, orchestrator (closing check). Re-verified the moss to vod
  integration against the current vod tree (vod notes and handoff last updated
  2026-11-16 08:14, `89bb202` plus uncommitted work; vod's latest passes are
  httpfile/TLS hardening and report "no API or wire change" and "Blockers:
  none"). With `KOWNIP_TEST_CORPUS` set: `scan_parity` 1/1, `playback_parity` 1/1,
  `app::contract_tests` 5/5 (scan, probe, manifest, segment and transcode
  through real vod), all green. Full suite 1088 passed, 3 ignored;
  test-accounting clean; vod-boundary clean; parity replay 317/317 on SQLite and
  Postgres (step 10 entry). **Open item for the vod agent: R12** (section 6). The
  moss port is complete and uncommitted, waiting for the user's commit and
  cutover decision (`docs/rust-port-cutover.md`).

- 2026-11-16, orchestrator (vod gate re-run). An opencode agent re-ran the Rust
  vod end gates independently, read-only, with a separate target dir, against
  the current vod working tree (HEAD `89bb202` plus about 12.5k uncommitted
  lines; the vod agent was editing private `httpfile::proxy` code during the
  run). All gates reproduce the vod notes with no regression:
  - `cargo test --workspace` green (784 library tests and the other suites);
  - handler snapshots 790 cells PASS;
  - differential Go vs Rust 33/33, 0 allowances;
  - vod-test `-m p0` v2 692/7 and legacy 576/7, with identical failing ids on
    Go and Rust (the stale Q cells);
  - `run_reference.sh` 45/2/5 on both, same two HEVC rows;
  - grammar 4/4 and 11/11;
  - probe matrix 177/133/44/0, same ids.
  No public API change affects moss. **Pinning note:** moss depends on vod by
  path, and most of the vod port is uncommitted, so vod's commit must land
  together with (or before) moss's. A moss commit alone would not build from a
  clean vod checkout. Added to the cutover doc.

- 2026-11-16, implementation sub-agent (Task B item 6: the O28 keep-alive is
  gone now that vod's V6 holds). **Code:** `vodengine::indexdb::open_postgres`
  calls `vod::database::Database::postgres(dsn)` and returns it, and the
  process-lifetime `keep_alive()` static is deleted; the engine owns the index
  through `Options::index_db` and releases the connection when it is dropped.
  `db::connect_postgres_sync` stays for the O13 locator (raw `postgres::Client`s
  still cannot be dropped on a runtime, so its rules are unchanged) and its
  comment now says so. **Test:** `indexdb::tests::a_postgres_index_connection_opens_off_the_runtime`
  is replaced by `a_postgres_index_connection_lives_and_dies_inside_the_runtime`:
  a `#[tokio::test(flavor = "multi_thread")]` creates the index on the runtime
  side, pings it on a blocking task, builds a real engine over it, drops the
  engine on the runtime side, and requires `pg_stat_activity` (found by the
  test's own `application_name`) to rise by exactly one while the engine lives
  and return to the baseline after the drop. The test's vod tables live in a
  schema of its own (`-csearch_path` in the index DSN, dropped by a guard), so
  the shared test database's `public` is untouched. **Sabotage:** restoring the
  keep-alive makes it fail with `left: 1, right: 0` ("engine shutdown must
  release the index connection"); with the change it passes. **Docs:** O28 is
  marked superseded in section 3, R12 resolved in section 6, and the notes file
  no longer says the index connection is kept for the process.
  **Verification (Rust tree uncommitted; vod worktree at `89bb202` plus
  uncommitted Task A/V6 and Task B-vod work):** `cargo fmt -p moss -p moss-server`
  clean; `cargo clippy --workspace --all-targets -- -D warnings` clean;
  `cargo test --workspace` **2x SQLite 1109 passed / 0 failed / 3 ignored** and
  **2x Postgres (`KOWNIP_TEST_POSTGRES_DSN=postgres://postgres:moss@127.0.0.1:55432/postgres`)
  1109 / 0 / 3**, the index test in both modes (Postgres branch skipped when the
  DSN is unset, where it still proves an unreachable server is an error, not a
  panic); corpus tests with `KOWNIP_TEST_CORPUS=…/vod/tests/corpus/files`:
  `scan_rows_match_go` 1/1, `playback_answers_match_go` 1/1,
  `app::contract_tests` 5/5; `scripts/test-accounting.sh` clean and
  `scripts/check-vod-boundary.sh` clean; release build green; parity replay
  **317/317 clean on SQLite** (3 invalid-json, 20 O25 allowances) and
  **317/317 clean on Postgres** via `uv run moss-parity pg up`/`pg down`
  (3 invalid-json, 7 O12, 20 O25); the release binary started on Postgres
  (throwaway `moss_start_smoke` database): `/healthz` 200 `{"status":"ok"}`,
  SIGTERM, **exit 0, no panic in stdout/stderr, and zero `moss_start_smoke`
  connections left in `pg_stat_activity` after the exit**.
