> **Historical.** Written while the Rust server was ported from Go. The Go code and the `parity/` harness are gone (git tag `go-final`); the crate layout and commands below predate the single-package layout. Read the code and `README.md` for the current state.

# Step 11 plan: request-path efficiency (from the 2026-11-16 profile)

Written by the lead. The source is the read-only profile in
`/tmp/moss-profile/` (`analysis.txt`, samply recordings, statement logs). Its
numbers are per request at concurrency 1 on the seeded 110k-title catalog.

**The rule for every item:** responses stay byte-identical. The parity replay
must stay 317/317 clean on SQLite and Postgres. The full test suite stays
green. SQL text may change only where noted, and then results must be proven
equal.

## P1. Stop sqlx's acquire ping (decision O33)

`platform/db/mod.rs` `open_sqlite` (about line 737) and the Postgres pool:
set `.test_before_acquire(false)`. Go's `database/sql` never pings before use.
A broken connection already surfaces as a query error, which is Go's
behaviour too.

## P2. One connection per request on the hot paths (decision O34)

**Today:** every `Query::fetch_*`/`execute` acquires and releases a pool
connection. That is three worker round trips per statement, because sqlx pings
on release and that ping has no option. Movie detail is 7 statements, so 21
hand-offs.

**Design:**

- Add a `DbConn` (a held `PoolConnection` of either dialect).
- Add a borrowed `Executor` handle, `DbRef<'_>`, that the existing `Query`
  builder can target: either `&Db` (as today) or `&mut DbConn`.
- Store methods that are called together on a request path take `DbRef`
  (or an `impl Into<DbRef>`). Existing call sites keep passing `&Db`, so
  nothing changes for them.
- Convert these request paths to acquire one connection at the start and pass
  it down:
  - `browse::get_movie` and the series/season/episode detail handlers;
  - `browse::title_page` / `list_titles` (both branches and the stamps);
  - `playback::start` (item files, library, preferences, progress);
  - `progress` reads.
- Transactions already hold one connection: keep them as they are.
- Do not hold a connection across an `.await` on anything other than that
  connection's own queries, in particular **never across the vod
  `with_engine` hop**: release it before that hop and reacquire afterwards if
  needed. A connection must not sit idle during engine work.

**Proof:** a test counts pool acquires per request (instrument through a
counter in `Db`) and asserts 1 acquire for movie detail, 1 for title page, and
at most 2 for playback start (before and after the engine hop).

## P3. Remove the duplicate stamps query on the titles routes

`catalog/browse.rs`: `revalidate` (about line 98) computes the stamps and the
ETag, then `list_titles` calls `title_etag_for` (about line 240), which queries
the stamps again. Call sites are about lines 221, 281 and 368. Make
`revalidate` return the ETag and pass it to `with_cache`, as Go's
`internal/catalog/browse/cache.go:23-36` does. The statement count goes 4 to
3, matching Go, and one SHA-256 goes away.

## P4. Allocation-free column lookup

`platform/db/mod.rs` `Row::column_index` (about line 445) builds a
`Vec<String>` of all column names on every column read. Compare names in place
(`row.columns().iter().position(|c| c.name() == name)`), or better, resolve
indexes once per row-mapper call. No behaviour change.

## P5. Session registry: stop sweeping everything on every start (decision O35)

`playback/sessions.rs` `Registry::start` (about lines 175-187) calls `sweep`,
which runs `retain` over the whole map on every start. That is O(open
sessions) per playback. Go does the same (`sessions.go:135`) and degrades more.

**Allowed change:** sweep at most once per second (track the last sweep
time), **only if** every reader (counts, the stream list, lookups,
touch/add_bytes) already treats an idle or dropped session as absent by
checking its own timestamps. If a reader relies on sweep to hide expired
entries:

1. make that reader filter by time first;
2. prove with tests that every observable answer is identical with sweeping
   disabled;
3. only then rate-limit the sweep.

Also build the session id once (no double clone).

## P6. Middleware and JSON trims

- `platform/metrics/http.rs` (about line 24): no per-request `String` clone of
  the route pattern or status. Use `Arc<str>` patterns and a static status
  string table, and resolve the label set once per route and status.
- `server/mod.rs` `access_log` (about line 526): build its `String`s only when
  `tracing::enabled!` says the event will be recorded.
- `server/mod.rs` `require` (about lines 928-947): do not clone `RoutePattern`
  per request.
- `json/mod.rs` `encode` (about line 66): write integers with `itoa` (same
  bytes) instead of `Display`.

## P7. Playback preferences in one statement (decision O36)

Merge the three `preferences` reads on playback start into one
`SELECT ... WHERE user_id = ? AND key IN (?, ?, ?)`. Map the rows back to the
same three values, missing keys included. SQL text changes and output does not
(the moss output is the contract; compare O30). Add a test with each key
present and absent.

## Not doing

- The `SELECT 1` in `/healthz`: Go does the same, and it is what a health
  check is for.
- The SQLite re-prepare on rebind: inherent to bound parameters and roughly
  matched by Go.
- The vod hop: 2.5 µs, already solved by O31/O32.

## Verification

1. Re-run the profile's method: `/tmp/moss-profile/bench.py` and `cpu.py`, or
   `parity/perf_c1.py`, against a fresh release build. Record c1 and c16 for
   movie, library titles, default titles, search and playback, Go vs Rust,
   plus CPU per request, in a new handoff section 7 entry.
2. Parity replay, twice per database.
3. `cargo test --workspace` 3× on SQLite and 2× on Postgres.
4. Corpus tests, clippy, `cargo fmt -p moss -p moss-server`, and both scripts.

Record O33-O36 in handoff section 3.
