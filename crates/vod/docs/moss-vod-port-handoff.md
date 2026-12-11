# Handoff: complete the Rust vod port and connect it to moss

Status captured 2026-11-16, Task A of `docs/plans/vod-completion-plan.md`
finished the same day (see the dated section at the end of
`docs/rust-port-notes.md`). This is a working handoff, not a claim that every
gate is green. Verify its statements against the current code and test
outputs; the code wins over historical notes.

## Where the work is

- The vod Rust port is in `/Users/littlerandom/.t3/worktrees/rust-port/vod`, branch `rust-port`, HEAD `89bb202b92801e2916a146ee2bf24d31dc2d06b5`. The port and subsequent fixes are **uncommitted**, mixed with a substantial pre-existing dirty tree. Inspect `git status` and preserve all work; untracked files are part of the port. Do not reset, clean, or assume HEAD contains the changes.
- Main Go checkout: `/Users/littlerandom/development/kownip/vod`. Moss: `/Users/littlerandom/development/kownip/moss`. Inspect their current status and instructions before changing them. The Go vod implementation in the worktree is the primary behavior oracle.
- `docs/rust-port-notes.md` is the extensive in-tree record; `docs/plans/rust-port-handoff.md` is an ignored local handoff with detailed historical results. Both contain superseded sections, so read their latest entries and check the actual implementation. This file is intended as the concise starting point.
- The current agent was instructed not to commit or push, and not to modify Go files, `go.mod`, `go.sum`, `reference/`, snapshots, goldens, corpus, or the main checkout during this work. Preserve those constraints unless the user explicitly changes them. In particular, do not edit moss's `go.mod` replace directive; workspace instructions prescribe an untracked `go.work` if needed.
- Workspace instructions require `make -C tests ci` green before calling a vod change done. The corpus is gitignored; Task B restored it into this worktree with `make -C tests corpus-restore` (20 pinned files from `~/.cache/kownip-vod/corpus`, every hash verified, nothing tracked changed), so the gates here run with `VOD_TEST_CORPUS=<worktree>/tests/corpus/files`. Never regenerate it with `make corpus`.

## Current state

The Rust workspace implements the vod library and CLI, including MP4/MKV remuxing, HLS/DASH, opt-in transcoding, cache/indexing, request handling and hooks, cancellation and shutdown, logging, HTTP source handling, and seven fuzz targets. The implementation has been checked extensively against the Go code and binary. This does not establish full compatibility for all inputs or moss integration.

The test suite has a shared harness (`crates/vod-test-support`) that bounds how
many process-driving tests run at once and gives the timing assertions a
load-tolerant form; see the "Suite robustness under load" section below before
adding a test that spawns a child process or asserts on elapsed time.

The public Rust API is Rust-native. **Architecture (decided, plan V1):** the
Rust moss port embeds Rust vod *directly* as a Cargo path dependency
(`../vod/crates/vod`), with no FFI. Its `vodengine` boundary already uses
`vod::api::{new, Options, Engine, Handler::handle, …}`, `Source`/`File`, and
`database::Database`; the HTTP API description is unchanged. The older
statement that "moss embeds Go vod via `vod.New` … `*sql.DB` … `*slog.Logger`"
describes the *Go* moss only, not the port. Do not invent an FFI bridge: review
`crates/vod/src/api/`, `source/`, `httpx/`, `context.rs`, `database.rs`, and
moss's actual `vodengine` when changing the contract.

Important embedding contracts already developed:

- `Handler::serve` is blocking; async hosts must use a blocking worker. Pass a request `Context` and cancel it on disconnect/stream reset. A returned `RequestCompletion` must be completed with the transport's actual write outcome; dropping it reports cancellation. `handle` completes immediately for hosts that consume the whole response. Consult current API docs and `httpx/event.rs` for exact semantics.
- Header values are byte-preserving and first-value-wins. Embedders using raw wire headers should use the current `Headers::from_wire` contract and reject its errors before invoking the handler. Response framing and `Date` are transport responsibilities where documented.
- Logging and lifecycle hooks are part of the contract. Shutdown reports transcode/timeout errors with Go-compatible precedence. The source and event types are Rust-native; assess how moss will provide them.
- Postgres and Go-written index DB interop have environment-gated tests
  (`VOD_TEST_POSTGRES_DSN`; Docker `moss-port-pg` on 55432, DSN form
  `postgres://postgres:moss@127.0.0.1:55432/postgres`). The Postgres path is now
  exercised for create/use/drop and for the index plus transcode-init store
  contract; Go-written index interop still needs the Task B checks. The
  database implementation uses one mutexed connection; assess pooling or an
  injectable store against moss's real workloads.

## Recent HTTP source work and remaining gaps

`crates/vod/src/source/httpfile/` contains a Go-compatible byte-oriented URL parser, proxy decision layer, redirect handling, and a raw HTTP/1.1 fallback for request targets reqwest/WHATWG would rewrite. The fallback supports direct TCP/TLS, HTTP/HTTPS forward proxies and CONNECT, and SOCKS5/SOCKS5H. The normal reqwest path enables HTTP/2. Proxy-required requests never fall back to direct connections and proxy credentials stay on their hop, including TLS-in-TLS; there are adversarial Go-oracle tests for each of those properties. Preserve these properties and compare to Go with adversarial tests.

Status of the known limitations (Task A closed 4, 5 and 6; the lead decided 1,
2 and 3 as accepted differences, plan V2/V3):

1. **No connection pool in the raw exact-target fallback.** Accepted (plan V2):
   moss serves local files and never calls `open_url`/`httpfile`. Multi-window
   reads over high-latency links can still repeat connections and handshakes;
   ordinary reqwest requests keep their pool.
2. **HTTP/2 `User-Agent`: accepted difference (plan V3, revised 2026-11-16).**
   Go's h2 transport sends `Go-http-client/2.0` when the request has no
   explicit UA; this port sends `Go-http-client/1.1` on every hop. reqwest
   0.13.5 merges its client-wide default headers (UA included) into the
   request in `Client::execute_request` (`async_impl/client.rs:2631-2664`),
   before hyper sees a connection, so the value cannot depend on the negotiated
   ALPN, and reqwest's only per-request hook (the connector) receives a URI and
   cannot edit headers. The only fix would be a hand-written HTTP/2 transport
   for `https` hops, which gives up reqwest's connection pool; the lead
   accepted the difference because moss never uses remote sources. The tests
   and docs pin the `1.1` spelling everywhere.
3. **rustls cannot reach some legacy CBC-only TLS endpoints; some
   numeric-shorthand, zoned or non-UTF-8 TLS names fail closed; the HTTPS proxy
   CONNECT parser accepts a narrower grammar than Go.** Accepted (plan V2):
   compatibility gaps, not reasons to weaken certificate validation.
4. **Nested TLS EOF (was reasoned, not reproduced): covered and closed.** The
   adversarial test `raw_https_proxy_nested_tls_truncation_matches_go` builds
   TLS-in-TLS (an `https` origin through an `https` proxy) and compares four
   cuts with the Go oracle: an inner record cut mid-record (both `unexpected
   EOF`, zero bytes), a short body at a clean inner boundary (both `unexpected
   EOF`), a close without `close_notify` at a clean inner boundary (both read
   all 64 bytes), and a partial *tunnel* record after a clean inner boundary
   (both accept it). The last two are Go's per-layer rule
   (`crypto/tls/conn.go`: accept EOF without an alert "if and only if at the
   record boundary"), and the port used to fail the clean nested close because
   the inner session only ever sees the tunnel's *error* and never set its EOF
   flag. `TlsByteStream` now applies that rule at every layer.
5. **Forward-proxy header order (was edited, unverified): verified and closed.**
   `raw_forward_proxy_header_bytes_match_go` compares the exact head bytes of
   an open and a refetch through a forward proxy with the Go oracle, and pins
   the order (sorted request headers, then the transport-added
   `Proxy-Authorization`); merging the credential back into the sorted set
   fails it on the first head. `raw_https_proxy_named_dns_sni_matches_go`
   proves SNI and certificate verification use the proxy URL's name for the
   proxy hop (a certificate for another name fails both clients before any
   proxy byte), and `raw_https_proxy_tunnel_matches_go` proves the origin's
   name is the identity verified inside `CONNECT`.
6. **CLI `-pprof`.** Implemented per plan V4: the flag parses (Go's usage text
   is unchanged) and the CLI writes exactly one stderr warning that profiling
   is not available in this build and that no listener was started at the
   address. It validates nothing and binds nothing;
   `crates/vod-cli/tests/pprof.rs` covers the warning, its absence without the
   flag, an unusable address, and the absence of a listener on an address the
   test holds bound.

Also closed in the same pass: `database::Database`'s Postgres `Drop` and
`close` no longer panic inside a tokio runtime (R12: `postgres::Client` owns a
current-thread runtime), and `Database::ping` works on Postgres (it decoded
`SELECT 1`'s `int4` as `int8`). See the notes for the evidence and for the two
test flakes that were fixed.

### Flaky origin counters (2026-11-16): measurement, and a first fix that was not enough

**This section's original conclusion was wrong.** It said the flakes were gone
after the TLS origin was changed to count TLS handshake records instead of bare
accepts, and the framing test to count a process-unique request target. They were
not: `production_raw_https_does_not_trust_ssl_cert_file` still failed about one
run in three, alone, with two real ClientHellos at the origin.

What is true and was kept: both assertions read a counter on a loopback listening
socket, which records every connection or request any local process makes to
that port, and the kernel recycles port numbers; the client under test dials and
requests exactly once per run (instrumented child logs, now 100+ runs; nothing
retries in `raw::connect`, `send_chain` or `open`); Go 1.26 also dials one
connection and never retries a fresh connection's handshake.

What the first fix missed: a **foreign TLS client** at the same port. Counting
handshake records excludes bare probes and plaintext clients, not another
process that opens a TLS handshake on the recycled or shared port number.
Injecting one foreign TLS connection reproduced the failure 3/3 with the exact
message; the child's dial trace showed one dial and one handshake, and the extra
accept belonged to the probe.

Fix, in the harness only (production matches Go; no production behaviour
changed): **attribute by peer, not by protocol shape.**
`raw::Dialer`'s connect closure reports each completed connection's local
address to the test (a `#[cfg(test)]` call; shipped builds never read the
variable), and the origin counts only handshakes and requests from those peers
(`handshakes_from`, `requests_from`, `hits_for_target_from`), reporting anything
else instead of counting it. A Go oracle phase cannot report its sockets, so it
asserts an increment rather than an exact count. A new deterministic test,
`raw_https_tls_failure_does_not_try_the_next_address`, pins the property the
flake was blamed on: one port number on `[::1]` and `127.0.0.1` with an
untrusted certificate yields exactly one handshake and Go's error -- a client
that retried the next address after a TLS failure would handshake twice. It
fails under a simulated retry, and both named tests passed 100/100 afterwards
(0 failures), including under the injected foreign TLS client that used to fail
them. Details, including the refuted address-fallback hypothesis and the
measurements, are in the notes.

**Third pass (2026-11-16, after the same class kept failing): attribution now
covers every counter, and the foreign traffic is confirmed real.** The full suite
still failed a different proxy test per run; the captured one had the forward
proxy recording a second hit,
`ProxyHit { method: "GET", target: "/", host: "localhost:<port>", .. }`. No vod
test sends `GET /`: VS Code helpers and the T3 Code app probe newly opened
localhost ports with it. So *every* exact count of requests, accepts, hits or
handshakes on a test listener was a property of the machine, `== 0` assertions
included. What changed, in the harness only:

- Every double now records each connection's peer and whether it came from this
  process, and counts are taken over a `Client` (a child's reported local
  addresses plus the sockets a test double opened on its behalf, or the process's
  own sockets for an in-process client) inside a sequence **window** — the kernel
  recycles local ports, and a peer set alone attributed a Go `CONNECT` to the Rust
  client in `h2_tls_origin_through_connect_proxy_matches_go`.
- The ordinary `reqwest` route reports its dials at connect time through a
  test-only `tower` connector layer, so a hop that fails before answering is
  attributed too; the raw route keeps its dialler trace.
- Go oracle phases cannot report sockets, so they count only requests carrying a
  marker of this test's own resources (its port, its target path, its unique
  target, or the ranged read a dev-server probe does not send), and otherwise
  assert increments; no Go phase counts a bare hit.
- `VOD_TEST_FOREIGN_PROBER=1` adds an adversarial check: a child process probes
  every listener the module opens with `GET / HTTP/1.1` and a real TLS
  ClientHello, eight times each. The whole `source::httpfile` module (139 tests)
  passes with it active, 10/10 runs, and its probes are visible in a double's log
  as uncounted foreign traffic.

Five consecutive full-workspace runs are green with this (815 library tests plus
every integration binary), `fmt` and `clippy -D warnings` clean, the corpus
verify reports 20 pinned files, and a release build compiles none of the
test-only code. One Rust count remains by content — the `CONNECT` in
`https_uses_https_proxy_only`, because reqwest performs the tunnel inside its
connector and a failed tunnel future reports no local address — and the Go
phases' residual is stated in the notes.

Do not mistake a green oracle test for comprehensive network parity: TLS, HTTP/2, redirects, response framing, cancellation, auth separation, and request target bytes all need relevant tests. Use `VOD_REQUIRE_GO_ORACLE=1` so unavailable Go oracles fail rather than silently skip. The HTTP/2 test oracle recently changed to clone Go's default transport so `ForceAttemptHTTP2` is preserved.

## Validation evidence and what remains

Task A evidence (2026-11-16, this worktree, nothing committed): three
consecutive **full, unskipped** workspace runs with
`VOD_TEST_CORPUS=/Users/littlerandom/development/kownip/vod/tests/corpus/files
VOD_REQUIRE_GO_ORACLE=1 cargo test -q --workspace --offline`, all exit 0, each
with **809 library tests** plus 10, 1, 1, 67, 1, 1, 3, 3, 1, 4, 1, 2 (1
ignored) in the integration binaries. `cargo fmt --all -- --check` is clean;
`cargo clippy --workspace --all-targets --offline -- -D warnings` passes with
**0 warnings** (Task C, 2026-11-16; it was 133 pre-existing warnings before
that pass). Focused:
137 `source::httpfile` tests with the Go oracle; the three `database` tests
that need `VOD_TEST_POSTGRES_DSN=postgres://postgres:moss@127.0.0.1:55432/postgres`
(create/use/drop inside a runtime, close inside a runtime, and the Postgres
store contract) all pass; the three `-pprof` CLI tests pass.

Two test flakes were fixed with real fixes rather than retries: the `https`
proxy identity test recorded a TLS ClientHello as an HTTP request head on its
stalling-TLS proxy (binary bytes split on a stray LF look like a head), which
made "a head was sent before TLS" fail about 2% of runs — it is 0/200 after
requiring a real request line; and the real-ffmpeg smoke tests now share an
encoder bound (at most one real encoder from that module at a time), because
the only `smoke_audio_rendition` failures ever seen were under a fully parallel
suite and the failure signature (fewer uploaded segments, ffmpeg exit 0) is an
encoder whose input ended early. That test was not reproducible in ~40 targeted
runs at up to 40-way CPU oversubscription.

Two later passes addressed the same two flakes, both in the harness only. The
first (counting TLS handshake records and process-unique request targets) was
**not enough** and its "flakes gone" claim is withdrawn: a foreign *TLS* client
at the origin's loopback port produced the same failure about one run in three.
The second pass made the handshake and framing counts attributable -- the client
under test reports the local address of every connection it completes, and those
origins only count peers in that set, with Go phases asserting increments -- and
added a deterministic test that a TLS failure never advances the dial to the next
address. Each named test then passed **100/100** focused runs, including under an
injected foreign TLS client.

The third pass closed the rest of the class: the doubles' plain request counts,
their accept counts, the `== 0` assertions, in-process clients and the Go phases
are all attributed now (peer + window for our clients, content markers plus
increments for Go), and an opt-in adversarial prober injects exactly the traffic
that used to break the counts. `source::httpfile`: 10/10 runs with the prober,
139/139 tests; five consecutive full-workspace runs green. See the section above
and the notes for the mechanism and the measurements.

The differential versus a Go binary last passed **33/33** fixture/protocol
cases, reconfirmed in the Task B-vod section below on a binary rebuilt from
this tree. Rebuild the Rust binary before retesting; a prior gate report used
`target/release/vod`, so confirm it corresponds to the code under test.

The black-box `vod-test` full suites produced identical Go and Rust results,
but were **not green**: v2 1043 passed / 15 failed / 3 skipped / 16 xfailed;
legacy 924 passed / 15 failed / 124 skipped / 14 xfailed. The same failing node
IDs occurred on both; one involves a Chrome version mismatch and others are
shared expectations/behavior. The reference run similarly had 45 passed / 2
failed / 5 skipped for both implementations; the parity matrix had 133 matches
/ 44 differences / 0 errors for both. These establish parity on those cases,
not a passing reference gate. Plan V7 asks for each failing id to be reported
with why it fails on Go; the full list is in the Task B-vod section below.

## Task B-vod evidence (2026-11-16, same worktree, nothing committed)

Plan Task B items 1-5 were run here. The Rust binary is
`cargo build --release --offline` from this tree (rebuilt after the fix below);
the Go oracle is `go build -o /tmp/vod-go ./cmd/vod` from the same tree. Item 6
(moss O28) belongs to a separate agent and is not covered by these numbers.

Corpus and the reference gate (item 1, plan V5):

- `make -C tests corpus-restore`: 20 pinned files restored from
  `~/.cache/kownip-vod/corpus`, `corpus-verify: OK - 20 pinned files match`.
  `make corpus` (regeneration) was never run.
- `make -C tests ci`: **exit 0**. check-oracle 50 passed / 0 failed; goldens
  matched 28 / failed 0; faithful reference 31 passed / 0 failed / 9 skipped
  (0 known defects); MKV reference 33 / 0 / 5 with 14 known reference defects;
  differential positive control 33/33; selftest 26/0; the Go module's own
  `go build`/`go vet`/`go test ./...` green.

`ci-go`, Go vs Rust (item 2):

- `make -C tests ci-go BASE=http://127.0.0.1:18091` (Rust) and the same against
  a Go server on `:18092`: both **exit 2** with the identical `45 passed /
  2 failed / 5 skipped` and byte-identical sweep output once the base URL is
  normalised. The two failures are `hls hevc_aac.mp4` and
  `hlsfmp4 hevc_aac.mp4`: a 3000-tick (33.3 ms) in-stream PTS gap on the audio
  track at the segment 1→2 and 2→3 boundaries, with the same numbers from the
  Go server — Go behaviour the port reproduces, not a port defect (plan V7).
  `ci-go` stops at `run_reference.sh`, so its two `verify_grammar.py` steps
  never run; run by hand, both servers pass **4/4** HLS and **11/11** DASH
  grammar rules.

Differential (item 3):

- `tests/differential/compare_servers.py` over the 11 `.mp4` fixtures × 3
  protocols: **Go vs Rust 33/33 PASS, 0 allowed, 0 FAIL** (rc 0). Reference vs
  either server is 2/33 with 31 FAIL and the two logs are identical after
  normalising the port: the reference's DASH-WebM manifest/init difference
  (tests/README.md F1) is the same on both implementations, so Go and Rust are
  indistinguishable from the reference as well.

`vod-test` full suites (item 4), both grammars, both binaries, restored corpus:

| grammar | passes / fails / skips / xfails | failing ids identical Go vs Rust |
|---|---|---|
| v2 | 1043 / 15 / 3 / 16 | yes (mechanically diffed) |
| legacy | 924 / 15 / 124 / 14 | yes (mechanically diffed) |

The 15 V7 failures and why each fails on **Go** (all reproduce identically on
Rust):

| failing id | why it fails on Go |
|---|---|
| `test_h_playback.py::test_expectation_table_records_the_browser_it_was_measured_on` | the table was recorded on Chrome 156.0.8078.47; this machine has 157.0.8103.51 (environment, not server behaviour) |
| `test_q1_non_hls_ts_is_404_even_with_ffmpeg` | the test asserts only HLS/TS is transcoded, but the server answers 200 for the `hlsfmp4` master with a transcode token |
| `test_q2_malformed_token_is_400[remux-master-…]`, `[remux-index-…]`, `[remux-seg-…]` | a malformed `qx480r1000` token is not rejected as 400 up front; the request falls through to the not-enabled path and answers 404 `transcoding is not enabled` |
| `test_q2_malformed_token_is_400[transcode-master-…]`, `[transcode-index-…]`, `[transcode-seg-…]` | same, with transcoding on: 404 `hevc is offered in fMP4 segments only` instead of the expected 400 (error precedence) |
| `test_q7_cold_seek_starts_a_run_at_the_segment`, `test_q11_concurrent_viewers…`, `test_q12_transcode_max…`, `test_q17_idle_run_is_reaped`, `test_q18_far_ahead_run…` | the suite's fake `ffmpeg` counts every `-i` run as a viewer encode, but vod's startup hardware probe (B8: every candidate backend plus software is probed) runs a real encode and a read-back through `-ffmpeg`, so the run count is 2 where the test expects 1 |
| `test_q10_headers_head_range_and_past_the_end`, `test_q14_auth_is_enforced_before_a_run_starts` | same probe: the tests require zero encodes for a playlist/unauthorised request, and the probe's run is counted |

These are the vod-test suite lagging the server (probe and token behaviour),
not oracle mismatches in the port: every id fails with the same assertion text
on Go.

Database interop, both directions (item 5). "Go" here is the public API driven
by an out-of-tree overlay test (`go test -overlay`, nothing written to the
tree); "Rust" is this library's own tests. All five corpus MKVs were used.

- **SQLite index.** Rust `-index-db` wrote a database while serving; Go served
  from a copy: **60/60 artifacts byte-identical** (5 MKVs × 12 requests:
  manifests, init segments, TS/fMP4/DASH segments and fragments). Go then
  wrote one and Rust served from a copy: **60/60 byte-identical**. Hit
  evidence: Go reports `LoadEvent.Source == "index"` for all five MKVs from the
  Rust-written database, and the Rust test reports `index_stats() == (5,0)`
  with `index_parse_count() == 0` from the Go-written one (its copy is opened
  read-only, so a miss cannot repair the oracle).
- **Postgres index and init tables.** Go cold-parsed all five MKVs into schema
  `vod_interop_go` through `Options.IndexDB` + `IndexDialect: IndexPostgres`
  (there is no Postgres CLI flag, hence the helper); Rust read it: **5/5 index
  hits, 0 writes**, 60/60 statuses and 39/39 body SHA-256 equal, and the
  Go-written `vod_transcode_init` row read back byte-identically. Rust then
  wrote `vod_interop_rust`; Go read it: `Source == "index"` for all five, row
  count unchanged, the same 60/39, the same init row. The two writers' reports
  are identical (60 statuses, 39 bodies, the same init key hash `67d7487b…` and
  bytes), so the key derivation (`%q %q %q` over stream/ffmpeg/args) agrees
  across implementations.
- **Transcode init cache, end to end on SQLite.** The ffmpeg path is part of
  the key, so both servers were pointed at one path string, switched from a
  copy of the real ffmpeg to a wrapper that refuses every encode (probes pass
  through). Rust pinned the init, Go answered
  `hlsfmp4/avc_aac.mp4/init-v1-a1-qh480r1000.mp4` from the row with no encode
  possible (200, 1346 bytes); Go pinned it and Rust answered the same; both
  pinned the same 1346 bytes. This check failed before the fix below.

**Bug found by item 5 and fixed in Rust only** (recorded in the notes): the
transcode `StreamKey` version was rebuilt as `size-mtime_nanos`, but Go's
`httpx.AssetVersion` is `asset.file.Version()`, which on unix is
`size-mtime_nanos-inode`. Dropping the inode changed every transcode stream
hash (Rust `3a56fbcb…` vs Go `3ac32460…` for the same request) and therefore
the init-cache key, so neither implementation could reuse the other's pinned
init. `Asset` now carries the source `File::version()` (set on the cold-parse
and index-blob paths) and `asset_version` returns it; a unit test pins that the
asset version is the file version and keeps Go's three components. After the
fix the init-cache check passes in both directions. Nothing else changed
behaviour: the full workspace suite is green (813 library tests), the
differential is 33/33, `ci-go` is unchanged, and both `vod-test` grammars give
the identical counts and ids above. `cargo fmt --all -- --check` is clean; the
clippy state at that point was still the 133 pre-existing warnings, which Task
C below removed.

Not run here: the WebKit browser parity case (no WebKit build), so browser
coverage is Chrome only; moss item 6.

## Task C: clippy clean under `-D warnings` (2026-11-16)

Task C of the completion plan is done. `cargo clippy --workspace --all-targets
--offline -- -D warnings` exits **0 with 0 warnings** (133 pre-existing at the
start), by fixing the code rather than the lint wherever the suggested change
is provably equivalent for the concrete operand types. Behaviour did not
change, and the whole gate set was re-run on the resulting tree:

- `cargo fmt --all -- --check` exit 0; clippy `-D warnings` exit 0.
- Full, unskipped workspace suite with the restored worktree corpus and
  `VOD_REQUIRE_GO_ORACLE=1`: **twice, both green** (813 library tests plus the
  integration binaries; no test filtered, ignored or newly skipped).
- `make -C tests ci`: **exit 0** (check-oracle 50/0/0, goldens 28 matched / 0
  failed, faithful reference 31/0/9 with 0 known defects, MKV reference 33/0/5
  with 14 known reference defects, differential positive control 33/33,
  selftest 26/0, Go module green).
- Differential Go vs Rust, both binaries rebuilt from this tree, ports
  18951/18952: **33/33 PASS, 0 allowed, 0 FAIL**; servers killed.

Allows that remain are item-level and commented, each justified by Go parity:
`needless_range_loop` in the zlib/deflate row copy and the clip-range walk,
and `manual_range_contains` on the tone-map luma check (`contains` is false for
NaN, Go's `luma < min || luma > 235` is true-and-accept); plus the crate-level
`non_snake_case`/`non_upper_case_globals`/`dead_code` (Go names and ported Go
API with no in-crate caller), `too_many_arguments` and `type_complexity` (Go
parameter lists and multi-value returns), all now carrying a one-line reason.
The details, including the one rewrite that briefly changed behaviour
(`offset_freq[4..num_offsets]` panicking where Go's range is empty), are in the
dated section of `docs/rust-port-notes.md`.

## Suite robustness under load (2026-11-16)

The suite was flaky under machine load — one or two *different* tests per run on
this 10-core Mac with load averages between 40 and 141, and every failing test
passed alone. That was suite robustness, not port behaviour: every test ran at
once, each driving child processes, and some asserted wall-clock bounds, short
test-double timeouts or log counts read a moment too early.

- **New workspace member `crates/vod-test-support`** (a dev-dependency of `vod`
  and `vod-cli`; nothing in a shipped build uses it). `child_slot()` is a
  counting semaphore of `max(2, cpus / 2)` slots (`VOD_TEST_CHILD_SLOTS`
  overrides it), enforced in-process and — by one `flock`ed file per slot —
  across test binaries of the same checkout. Every test that spawns a Go
  oracle, a Rust child, a CLI server binary or ffmpeg takes one for its whole
  body. `serial_slot(name)` is a named single slot: the real-ffmpeg tests take
  `serial_slot("real-encoder")` (replacing `ffargs`'s `real_encoder_bound()`,
  now merged) and the shutdown tests take `serial_slot("shutdown")` (replacing
  their file-local mutex). The pool reports a reentrant take and a 600 s wait
  instead of hanging.
- **Timing assertions measure the thing they are about.** Both httpfile
  children print their own `PROXYCLOCK <i> <ms>` around `open`/`Do` plus the
  first read, and `assert_released_promptly` checks `configured <= elapsed <
  prompt_bound(configured)` with `prompt_bound(t) = t * 4 + 2 s`; process
  startup no longer counts and a release before the deadline now fails. The
  in-process deadline checks scale the same way (with their "alternative
  outcome" sleeps raised so the bound still means something), the shutdown
  bounds are stated relative to the fixed 10 s drain, and the doubles'
  request-head and handshake-peek timeouts are 60 s instead of 5 s/2 s — they
  are not assertions, only a way to end a silent connection.
- **Log counts after a disconnect wait for the event.** `disconnect.rs` waits
  for the master request's line before counting (the reader appends in pipe
  order, so earlier writes are in) plus a 2 s settle poll;
  `hook_logs.rs` and `log_level.rs` read stderr from a reader thread and poll
  for the expected request line before killing the server.
- **Evidence:** on the final build, five consecutive full-suite runs at default
  parallelism, exit 0 every time (159/121/121/120/116 s; 915 tests in 15
  targets, 1 ignored), then one more with ten `yes` generators saturating the
  10 cores for the whole run: exit 0, 135 s, same counts. `cargo fmt --all -- --check` clean and
  `cargo clippy --workspace --all-targets --offline -- -D warnings` exit 0. No
  production code changed, so `make -C tests ci` (exit 0) and the Go vs Rust
  differential were re-run unchanged: 33/33 PASS, 0 allowed, 0 FAIL on ports
  18971/18972, servers killed.
- **Not fixed, by design:** the suite is not faster (about 2 minutes of wall
  clock here; `shutdown.rs` is ~38 s of it), and a machine at 99 % disk with no
  free pages can still kill a real `ffmpeg` with `SIGBUS` — one such crash was
  seen while this work was being verified, and the encoder slot is the
  mitigation, not a cure.

## Recommended next actions

1. Plan V3 was decided by the lead (plan `docs/plans/vod-completion-plan.md`,
   V3 revised 2026-11-16): the h2 `User-Agent` difference is **accepted** —
   reqwest merges the client-wide UA before the protocol is known, and
   replacing the `https` route would lose its connection pool; moss never uses
   remote sources. Keep `Go-http-client/1.1` everywhere with the docs and tests
   that pin it.
2. In the moss worktree, remove the O28 process-lifetime keep-alive now that
   V6 holds (Postgres `Database` create/use/drop is safe inside a runtime), then
   run moss's own gates and update its `docs/rust-port-handoff.md`.
3. Keep the fail-closed security boundaries intact; do not weaken certificate
   validation or credential isolation for any residual above.
