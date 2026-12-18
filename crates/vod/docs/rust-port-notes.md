> **Historical.** Written while the Rust server was ported from Go. The Go code is gone (git tag `go-final`); crate layout and commands below predate the single-package layout. Read the code and `README.md` for the current state.

# Rust port notes

Written while porting; the parent decides on anything under "Decisions".

## Stale historical notes (superseded; read the labelled later section)

This file is chronological. Early sections described the port at the time and
were not rewritten when later passes closed their gaps. These claims in
particular are **false as of 2026-11-15** and are kept only as history:

| Early claim | Current truth (see) |
|---|---|
| The public `vod` package (`Options`/`Engine`/`Authorizer`/`Hooks`/`Probe`) and `hwtest` are not ported; the binary and `httpx::Engine` are the only entry points. | `crates/vod/src/api/` ports the public API (`engine`, `types`, `capability`, `location`, `probe`, `hwaccel`), and `vod hwtest` works. See "Public embedding API, hardware wiring and tests". |
| Hardware probing is implemented but not wired; `-hwaccel` is accepted and ignored, transcodes are software x264, and the CLI wires no policy. | `-hwaccel*` runs a real background probe, reports `TranscodeCapabilities`, and installs the encoder policy (software fallback included). Same section. |
| Only 10 of the 49 Go session tests are ported. | All 49 are ported (the fake-process and real-ffmpeg subsets); see "Session, handler and CLI test port". |
| `Engine::close` reports only the cache/index timeout and the CLI discards its result; a shutdown that gives up on a wedged supervisor is silent. | `TranscodeRuntime::close` returns the manager error, `Engine::close_report` applies Go's `ErrCloseTimeout`-then-`close transcode` precedence, and the CLI logs Go's `close: %v` line. See F2 in "Cancellation and shutdown review fixes (2026-11-15)". |
| The CLI's `-h` usage text is a hand-written short version, not `flag`'s generated list. | Fixed in "CLI shutdown and Go flag usage (2026-11-15)": `-h` is Go's `PrintDefaults` byte for byte. |
| There are "seven `q2_malformed_token_is_400[qx…]` cells". | There are **six** (`remux`/`transcode` × `master`/`index`/`seg`); the p0 failure count of seven is `q1` plus those six. The full-suite failure count stays 15 (`q1` + six qx + seven other q-tests + the browser table). |
| The first "Performance (Apple M1 Pro…)" tables are current. | Superseded by "Gates and performance (latest pass)"; the HTTP numbers changed when the harness and server changed (e.g. Go N=1 229 → 296 MB/s, Rust 476 → 680 MB/s). |
| An unrepresentable hop that Go sends to a proxy is refused before any connection, so exact-target requests never use `HTTP_PROXY`/`HTTPS_PROXY`. | Superseded by "Proxy routes for exact-target fallback (2026-11-16, stage 3)": such a hop now takes Go's plain-HTTP-proxy route (absolute form for `http`, a real `CONNECT` tunnel for `https`). Only SOCKS and `https`-scheme proxy URLs stay refused. |

## Go bugs ported as they are

- A file may have 1024 tracks (`MAX_TRACK_COUNT`), each with a bit in the track mask. The reference has 64 bits, admits 65 tracks and rejects the 66th.
- Segment estimated durations with keyframe alignment can disagree with frame-derived segment durations; the port retains this manifest/fragment mismatch.
- MKV `retimePresentations` sums all decode-order frames after the last presentation block when tallying its trailing duration; if that block is not last in decode order, durations can be counted twice.
- WebM fragment cluster timecodes include the first frame's PTS delay, and the first block includes that delay again, so a nonzero delay is counted twice.

- HTTP sequence selectors with separate track-token groups clear earlier groups because each call to `parseTrackTokens` resets the masks.

## Go tests not ported

The authoritative, audited list is "Go test accounting" below. This early table
is kept only for history; its ffargs smoke, store logger and all seven fuzz
target rows were closed in later passes (the fuzz harnesses live in
`crates/vod/fuzz`).

| Go test | Reason |
|---|---|
| `httpfile_test.go` `TestStatsOfNonPackageFile`, the `StatsOf(nil)` half | A Rust reference is never nil; the foreign-file half is ported. |
| `mp4/edge_test.go` `TestInterfaceSeats`, nil metadata case | Rust trait references cannot be nil; the wrong-metadata type case is tested instead. |

## Differences from Go that are not bugs

- `context.Context` is `vod::context::Context` (cancel, deadline, `without_cancel`,
  `after_func`). `ctx.Value` is not provided; `loopback` is the only Go user and
  will carry its connection another way.
- A request's context is a field of `httpx::Request` (`api::Request`), not
  something the server injects: Go's `net/http` cancels `r.Context()` from its
  connection background read, and an embedding server must do the same by
  putting a cancelable child in the request and keeping the `CancelFunc`. The
  engine's reaction is Go's (transcode wait release, the "did the context cause
  this error" test, a status-0 event and no request line), but the release of
  the asset lease is `Drop`-based instead of `context.AfterFunc`-based. See
  "Per-request cancellation, transcode disconnects, HEAD route errors" below.
- `File::read_at` returns Go's `(n, err)` pair as `(usize, Option<Error>)`.
- `httpfile` drives `reqwest` on a private two-thread runtime from a blocking
  `read_at`, and races each request against the file's Context. It follows
  redirects itself, one fresh request per hop, so transport-level proxy
  credentials are recomputed as Go does. It reads the proxy environment
  (`HTTP_PROXY`, `HTTPS_PROXY`, `NO_PROXY`) like Go's
  `ProxyFromEnvironment`; see "httpfile proxy environment (2026-11-16)".
- `httpfile` sends `User-Agent: Go-http-client/1.1` to match Go's default client.
- `DirSource` omits the `filepath.Rel` escape check: `valid_id` leaves a single
  path element, so the check cannot fire.
- `gofmt::quote` approximates `unicode.IsPrint` (no general-category tables in
  std); it differs from `strconv.Quote` only for rare non-printable code points.
- `transcode` logging is an optional sink (`transcode::log::Logger`), not
  `slog`. A library engine built without `Options.logger` gets a default sink
  (`Logger::default`) that writes Info+ to stderr and drops Debug, like
  `slog.Default()`; `Logger::discard()` is the explicit silent sink. The line
  shape is slog's TextHandler shape — `time=… level=INFO msg="…" key=value` —
  with UTC (`Z`) instead of Go's local zone, because the crate forbids `unsafe`
  and std has no local-zone API. Attribute values use slog's `needsQuoting`
  rules. A custom sink keeps the original one-string contract (see "Request and
  engine logging, slog shape, fuzz-seed parity" below).

- Track language codes, labels and titles use `media::ByteString` to retain the arbitrary bytes that Go strings can carry.

- Non-UTF-8 source IDs are byte-preserving; see "Non-UTF-8 source IDs
  (closed)" below. The artifact-name half is closed too: the router and
  tokenizer parse the file name as bytes like Go's string grammar, so a name
  that is not valid UTF-8 reaches the same descriptor branch and error body
  (see "Non-UTF-8 artifacts, query strings and the transport 400").
- Persisted MKV index blobs are now byte-identical to Go's: Rust ports Go's level-6 zlib/deflate encoder and the index model keeps Go's nil-vs-empty bits. See "Persisted index blobs and zlib parity" below.

## Decisions

- MP4 `uncompress_moov` now reports Go's own zlib/deflate error strings for malformed streams, from the ported decoder in `crates/vod/src/goflate/inflate.rs`; see "Persisted index blobs and zlib parity".

## Non-UTF-8 source IDs (closed)

Go's `Source.Open(ctx, id string)` receives the raw request bytes, so on Unix a
file name that is not valid UTF-8 is served normally. The port now does the
same.

- `source::Id` is an owned byte string (`Box<[u8]>`) with Go-string comparison,
  hashing and ordering, `as_bytes`/`as_str`, `From<&str | String | Vec<u8> |
  &[u8]>`, `PartialEq` against `str`/`&str`/`String`/`[u8]`, `Debug` as Go's
  `%q` over the bytes, `Serialize` as Go's JSON string (invalid bytes become
  U+FFFD) and `Deserialize` from a JSON string. It is the Rust spelling of Go's
  opaque ID string.
- `Source::open` takes `&Id`. `DirSource` builds the path with
  `OsStr::from_bytes` on Unix, so the ID bytes reach `open(2)` unchanged.
  `valid_id` checks bytes, and its `bad id`/not-found messages use
  `gofmt::quote_bytes`, matching `%q` including `\xff` escapes.
- Engine cache keys, single-flight keys, `Asset.id`, index-store keys,
  `StreamKey.id`, transcode events, request/load events, the Authorizer and the
  public hook DTOs all carry `Id`. The server no longer answers `404 invalid
  source id` before opening the source.
- `IndexStore` takes `&Id`. On SQLite the ID is bound as a BLOB and cast with
  `CAST(? AS TEXT)`, so a valid or invalid byte sequence is stored as SQLite
  TEXT exactly as Go's string binding writes it; Rust and Go rows stay
  interchangeable. On PostgreSQL text cannot hold invalid UTF-8, so `get`/`put`
  return an error for such an ID; Go's driver has the server reject the same
  query and the engine already treats an index error as a miss.
- The DASH WebM init TrackUID is md5 over the canonical request URI. Go hashes
  `route.ID` raw, so the URI is now built and hashed as bytes
  (`webm::track_uid_from_uri_bytes`). `location`/`path_escape` also escape raw
  bytes like `url.PathEscape`.
- `MediaInfo.id` is an `Id` and serializes with Go's exact bytes: a valid ID is
  the same string, and each invalid byte is written as the ESCAPE `\ufffd`
  (`gofmt::json_string`, through `serde_json`'s raw-value path), not as the
  U+FFFD character. The decoded value is the same either way; the wire bytes
  now are too. `gofmt::lossy_utf8` is still the text conversion for `Display`
  and logs (one replacement per invalid byte, not `from_utf8_lossy`, which
  collapses a truncated multi-byte sequence). Go's other string escapes
  (`<`, `>`, `&`, U+2028/U+2029) are covered by `api::json` for other DTO
  string fields — see the review section at the end.

Portable behaviour: Windows names are UTF-16, and Go's syscall layer replaces
each invalid UTF-8 byte with U+FFFD before opening, so `DirSource` applies the
same conversion there instead of refusing. A filesystem read error on a
non-UTF-8 path keeps the raw path bytes: `DirFile` builds the message as bytes
and `error::Error::message_bytes()` feeds the response body, so
`read/readat/close <path>: …` is byte-identical to Go's `*os.PathError` (the OS
error text inside it is still Rust's; see the review section).

Public API impact: `Source` implementations take `&Id`; an `Authorizer` takes
`(&AuthorizerRequest, &Id)` and `AuthorizerRequest.path` is the decoded path's
bytes (Go's `r.URL.Path`), not a `String`; the hook DTO IDs and `MediaInfo.id`
are `Id`; the
`IndexStore` trait takes `&Id`. Engine/probe/attachment/invalidate/location
entry points take `impl AsRef<[u8]>`, so existing `&str` callers keep working
while `&Id`, `&[u8]` and `Vec<u8>` can carry arbitrary bytes. `vod::api`
re-exports `Source`, `File` and `Id`.

Coverage: `httpx::non_utf8_tests` exercises `%FF` route parsing, the cache key,
Source/Authorizer/RequestEvent/LoadEvent bytes, a 200 response from an
in-memory Source, Go's 404 quoting and the decoded `MediaInfo.id` JSON value.
`source::dirsource_tests` pins raw-byte path construction on every Unix and
opens a real non-UTF-8 name on filesystems that allow one (APFS does not, so
that half self-skips on macOS). `webm` pins
the raw-byte TrackUID, `gofmt` pins byte quoting and per-byte lossy replacement,
and `indexstore` round-trips a non-UTF-8 ID and asserts it is stored as SQLite
TEXT.

## Transcode runtime and public integration (latest)

- `transcode/proc`, `transcode/loopback`, the hardware probe (`hw`), and the
  session manager are ported, together with the HLS transcode master/index,
  fMP4 init and TS/fMP4 segment routes and the `-ffmpeg`/`-transcode-*`/
  `-auth-token` CLI flags. The public `vod` package API (Options/Engine/
  Authorizer/Hooks/Probe) is not ported; the binary and `httpx::Engine` are the
  entry points that matter for the gates.
- Hardware probing is implemented (`hw::probe`, candidates, tone-map probe) but
  `Engine::enable_transcode` does not run it yet, so `-hwaccel` values are
  accepted and ignored: transcodes use software x264. The manager's policy
  hook exists, but the CLI wires no policy. Hardware-only codecs (HEVC/AV1)
  therefore answer `ErrCodecUnavailable` from the default policy, and HDR
  sources answer `ErrHDRUnavailable`, matching the Go server without a probe.
- `proc` uses `Command::process_group(0)` and `rustix` group signals. On Linux,
  the safe `process_guard` target dependency sets `Pdeathsig` to `SIGKILL`; a
  dedicated supervisor thread owns both spawn and wait, so the caller thread
  can exit while the child runs. Both synchronous and Tokio cancellation
  watchers release their thread/task when the child exits. The Linux proc
  suite, including the parent-death regression, passed all 13 tests on
  2026-11-17. Group kill, SIGTERM/SIGKILL grace, SIGSTOP/SIGCONT pause and the
  8 KiB stderr tail are also covered.
- `loopback` runs on a private current-thread Tokio runtime with hyper. The Go
  `ConnContext` per-connection tracking is replaced by a connection-id table of
  abort handles; unregister aborts the run's connections after its in-flight
  count reaches zero, as Go closes them. `http.ServeContent`'s header set is
  reproduced for input responses (Range/206/416, Accept-Ranges, Content-Length).
- The manager keeps Go's plan/await/merge/throttle/reap/init rules and event
  queue. Two implementation differences: `Segment`/`Init` are blocking calls
  (the HTTP handler runs them on tokio's blocking pool) and the events/logger
  are delivered through a small queue with a one-line sink instead of slog.
- A recursion bug found while porting (two `r.fields()` guards in one `Event`
  literal, fixed by binding the values first) is a Rust-only implementation
  fix; Go has no equivalent.

## Go bugs ported as they are (additions)

- Backlog B8 pause rule: a hardware run is stopped instead of paused; software
  runs are paused/resumed. Ported unchanged.
- `awaitFinalUpload` gives a cleanly exited run up to `ExitGrace` for its last
  upload; the port keeps that timing.

## Go tests not ported (additions)

| Go test | Reason |
|---|---|
| `transcode/session` tests | **All 49 are now ported** (see "Session, handler and CLI test port" below). The earlier partial list is stale. |

The hardware, ffargs-smoke and store-logger rows here were closed in the latest
pass; see "Test-exception pass" at the end of this file.

## Decisions for the parent

- `vod-test` group Q contains expectations that the pinned Go oracle fails
  (`test_q1_non_hls_ts_is_404_even_with_ffmpeg` expects 404 for HLS-fMP4
  masters, the Go server serves 200; `test_q2_malformed_token_is_400[qx…]`
  treats the valid HEVC token as malformed). Rust reproduces Go, so those seven
  cells fail for both. The p0 result is otherwise identical: 692 passed,
  7 failed on each binary.
- `-hwaccel` is parsed but no probe runs, so hardware encoding is not available
  in the binary even though `hw::probe` is ported. Wiring the probe needs the
  `vod.New` layer, which is also where `TranscodeCapabilities` lives.

## Performance (Apple M1 Pro, corpus files, release Rust)

HTTP: one full HLS walk per client (`avc_aac.mp4`, 4 rounds), Rust release vs
the Go binary; throughput, per-request latency, CPU and peak RSS.

| N | Go throughput | Go p50/p99 | Go peak RSS | Rust throughput | Rust p50/p99 | Rust peak RSS |
|---|---|---|---|---|---|---|
| 1 | 229 MB/s | 2.69/7.37 ms | 26 MiB | 476 MB/s | 1.68/3.12 ms | 6 MiB |
| 16 | 1173 MB/s | 9.59/29.11 ms | 128 MiB | 2011 MB/s | 5.30/19.14 ms | 50 MiB |
| 128 | 1734 MB/s | 35.77/106.71 ms | 284 MiB | 2406 MB/s | 16.79/42.86 ms | 61 MiB |

Index benchmarks (per op, corpus MKVs, `cargo bench -p vod --bench index_bench`
and `go test -bench` on the main checkout):

| Fixture | Go encode | Rust encode | Go decode | Rust decode | Go warm | Rust warm |
|---|---|---|---|---|---|---|
| avc_aac.mkv | 332 µs | 250 µs | 77 µs | 37 µs | 103 µs | 73 µs |
| avc_aac_pgs.mkv | 497 µs | 415 µs | 86 µs | 44 µs | 120 µs | 75 µs |
| avc_flac.mkv | 203 µs | 117 µs | 39 µs | 22 µs | 75 µs | 50 µs |

The Rust numbers are from a release build with a cold memory tier per warm
load; Go ran on the pinned `90eea51` checkout (the worktree has no corpus).

## What is still not ported (end of this pass)

> Superseded by the sections below for session, handler and CLI tests; the
> remaining genuine exceptions are enumerated in "Go test accounting".

- The public `vod` package (Options/Engine/Authorizer/Hooks/Probe/CanServe/
  Location/Capabilities v7/ReadAttachment/Close/HWTest/OpenURL) and `hwtest`.
  The binary and `httpx::Engine` cover the gates; moss cannot embed the Rust
  library yet.
- Hardware probing is implemented but not wired into `TranscodeOptions`; the
  CLI accepts `-hwaccel*` and stays on software x264.
- Session tests: 10 manager tests are ported in `session_tests.rs`; the rest of
  the 49 Go session tests are listed above as not ported. vod-test group Q
  exercises the manager end-to-end (shared runs, cold seek, cap, memo, scrub,
  idle reap, pause/resume) against real ffmpeg.
- vod-test edits (allowed by the brief): the pprof listener test is skipped and
  E5's goroutine counters are dropped; its descriptor leak check still runs.

## Final gate results (this pass)

| Gate | Result |
|---|---|
| 1. handler snapshots (239) | PASS |
| 2. differential vs Go | PASS 33/33, 0 allowances |
| 3. vod-test, `-m p0` | **identical to Go**: 692 passed, 7 failed on both (stale Q cells) |
| 3. vod-test, v2 full suite | **identical to Go**: both 1043 passed / 15 failed / 3 skipped / 16 xfailed, with the same failing node ids |
| 3. vod-test, legacy full suite | **identical to Go**: both 924 passed / 15 failed / 124 skipped / 14 xfailed |
| 4. `run_reference.sh` (REFERENCE_MKV=1) | Rust and Go identical: pass apart from the two known hls HEVC reference rows |
| 4. `verify_grammar.py` | 4/4 HLS and 11/11 DASH for both |
| 4. `probe_matrix.py compare` | 177 probes / 133 match / 44 differ / 0 error on both, identical probe ids (the same 44 check-parity failures) |
| 5. performance | numbers above |

The 15 failing v2 node ids are `q1_non_hls_ts_is_404_even_with_ffmpeg`, the
six `q2_malformed_token_is_400[qx…]` cells, `q7`, `q10`, `q11`, `q12`, `q14`,
`q17`, `q18` and the browser expectation table; every one fails on the Go
binary too. `make -C tests ci-go` itself cannot run because the worktree has no
`tests/corpus` (and that directory must not be written); its Go-server half was
run directly, as recorded above.


## Public embedding API, hardware wiring and tests (latest pass)

The public `vod` API is now ported in `crates/vod/src/api/`:

- `types.rs`: `Options`, `TranscodeOptions`, `MediaInfo`/`Track`/`VideoInfo`/
  `AudioInfo`/`Extra`, `Target`/`TranscodeSpec`/`AudioTranscodeSpec`,
  `Verdict`/`TrackVerdict`, `Capabilities`/`TranscodeCapabilities`,
  `Hooks`/`RequestEvent`/`LoadEvent`/`TranscodeEvent`, `HWBackendStatus`,
  `HWSettings`, `HWTestReport`, `HWTest`, `IndexDialect`, `Revalidate`,
  `Authorizer`. JSON field names and `omitempty` behaviour match the Go tags
  (serde, with a Go-compatible float writer so `30.0` serialises as `30`).
- `capability.rs`: `CAPABILITIES_VERSION` 7, `capability_matrix`,
  `can_serve`/`can_serve_with`, transcode and audio-transcode rules,
  `transcode_capabilities_for`, `missing_transcode_decoders`.
- `location.rs`: `location`, plus a byte-accurate `path_escape` (Go's
  `url.PathEscape` rules).
- `probe.rs`: the MediaInfo mapper and the Matroska-extra DTO conversion
  (including RFC 3339 for `DateUTC`).
- `hwaccel.rs`: `HWState` (background probe, report, policy inputs, live
  `configure`, close), `HWTest`, and `HWSettings` validation.
- `engine.rs`: `new`/`Engine` (`handler`, `probe`, `read_attachment`,
  `capabilities`, `can_serve`, `location`, `invalidate`, `set_hardware`,
  `close`), the transcode stack wiring (detected ffmpeg, init cache, loopback,
  segment cache, hardware policy), `open_url`.
- `httpx` gained `probe_asset`/`probe_asset_extra` (with the head-caching
  reader, so a cold MKV probe reads at most the file size),
  `read_attachment`, `RequestEvent`/`LoadEvent`, an Authorizer hook, and a
  load hook that fires after a queued index write reports its result.
- The binary now builds on the public API: it uses `Options`/`Engine`, so
  `-hwaccel*` is a real probe + policy (no longer accepted and ignored), and
  `vod hwtest` is implemented with Go's table format and exit codes.

### Differences from Go in the public API

- The Authorizer receives `AuthorizerRequest { method, path, query, headers }`,
  not `*http.Request`; `path` is the percent-decoded path's raw bytes (Go's
  `r.URL.Path`), `query` is Go's `r.URL.RawQuery` with `query_values()` /
  `query_get()` reproducing `r.URL.Query()` / `Values.Get`; the handler is
  `Handler::handle(&httpx::Request)` rather
  than a `tower::Service` (plan D1's service shape is not wired).
  `headers` is `httpx::Headers` (also `api::Headers`), not
  `BTreeMap<String, String>`: it keeps every value in wire order as bytes and
  `get` is Go's `Header.Get` (the first value). See the transport review pass
  below for why first-value and byte safety matter.
- Rust `Duration` cannot be negative, so Go's negative `IdleTimeout`,
  `SegmentTimeout` and `RevalidateAfter` errors are type-level impossible.
  `Revalidate::Every` is the explicit spelling of Go's negative window.
- A nil slice serialises as `[]`, not Go's `null` (`tracks`, `entries`,
  `codecs`, ...). Every probe/capability value this build produces is
  non-empty, so only an artificially zero DTO differs.
- Hook and DTO IDs (`RequestEvent`, `LoadEvent`, `TranscodeEvent`,
  `MediaInfo`) are `source::Id`, the byte string; `MediaInfo.id` serializes
  with Go's exact JSON bytes, including `\ufffd` per invalid byte (see
  `gofmt::json_string`). `api::json` reproduces Go's other string escapes
  (`<`, `>`, `&`, U+2028/U+2029) for the remaining DTO string fields — see the
  last section.
- `Hooks` panics are caught with `catch_unwind`; a panic in the hook is logged
  at warn and the request continues.
- `Engine::close` reports only the metadata-cache timeout as `ErrCloseTimeout`;
  the session manager's close error is not surfaced separately.

### Tests added this pass

Public API: capability matrix (documented table, sortedness, the
`testdata/capabilities.json` golden), CanServe table rules (per-track,
selection, embedded text subtitles, subtitle-only, text formats, transcode
rules, unavailable, remux mode), the handler conformance crawl over the 18
corpus files x 4 targets with the documented G4/G8/G11 gaps, Location (all
builder/error/transcode/conformance cases), Probe (all `testdata/probe`
goldens byte-for-byte, pinned corpus rows, version, cache isolation, file
close, MKV read bound, WebM DocType, subtitle formats, raw .sup route, MP4
wvtt, embedded ffmpeg fixture), DTO JSON keys/omitempty/round-trips, Hooks,
constants, sentinels, transcode option validation, Authorizer status mapping,
CORS preflight, request/load hooks, the transcode availability matrix, event
mapping, ffmpeg decoder check, dialect and init-cache wiring, and the
hardware report/policy/live-configure/codec/tone-map/background-probe tests.
Session: capacity (live/abandoned/idle), seek-away reaping, last-upload grace.

### Go tests still not ported (this pass added the middle group)

| Go test(s) | Reason |
|---|---|
| `transcode/session` 34 of 49 | The remaining manager tests need harness features the Rust fake process does not have: pause/resume throttling with pause-unsupported processes, catch-up merges, storm, init restart/store-failure/timeout paths, fMP4 upload naming, hardware fallback/degradation and real-ffmpeg splice. |
| `TestHWStateOffIsSoftware` | Builds a nil `*hwState`; Rust has no nil reference. |
| `TestProbeMatchesFFprobe`, `TestProbeMetaMatchesFFprobe` | Compare against an external ffprobe oracle; the values they pin are asserted instead by the byte-exact `testdata/probe` goldens and the pinned corpus rows. |
| `TestValidateTranscodeOptions` negative-duration rows | A negative `Duration` cannot be constructed; the other rows run. |
| `TestCanServe` nil-`MediaInfo` row | Rust takes `&MediaInfo`; no nil value exists. |
| `transcode_initcache_test.go` (2 of 4) | Handler-level corpus tests; the same routes are covered by the 790-cell handler snapshot test and the differential gate, so these were not re-implemented as in-process tests. |
| `cmd/vod/main_test.go` (6), `cmd/vod/hwtest_test.go` (2) | CLI helpers; the binary's flags and hwtest are exercised through the gates, not unit tests. |

## Performance (this pass, Apple M1 Pro)

HTTP: one full HLS walk per client (`avc_aac.mp4`), Rust release vs the Go
binary built from the same tree, both on the corpus. The client is a single
Python process (so N=128 is partly client-bound); peak RSS from `ps`; CPU
could not be sampled reliably on macOS (`ps` reports 0.0 %CPU for the
long-lived servers), so it is omitted.

| N | Go throughput | Go p50/p99 | Go peak RSS | Rust throughput | Rust p50/p99 | Rust peak RSS |
|---|---|---|---|---|---|---|
| 1 | 284 MB/s | 2.48/5.54 ms | 10.1 MiB | 698 MB/s | 0.99/3.26 ms | 3.9 MiB |
| 16 | 936 MB/s | 6.44/25.43 ms | 10.1 MiB | 1873 MB/s | 3.44/11.98 ms | 3.9 MiB |
| 128 | 1378 MB/s | 9.88/30.08 ms | 10.1 MiB | 1998 MB/s | 4.54/13.11 ms | 3.9 MiB |

Index benchmarks (per op, same machine; `cargo bench -p vod --bench index_bench`
and `go test ./internal/httpx -bench`, 1-2 s benchtime):

| Fixture | Go encode | Rust encode | Go decode | Rust decode | Go warm | Rust warm |
|---|---|---|---|---|---|---|
| avc_aac.mkv | 305 µs | 316 µs | 70.6 µs | 45.6 µs | 99 µs | 72 µs |
| avc_aac_pgs.mkv | 482 µs | 318 µs | 82.2 µs | 41.1 µs | 111 µs | 69 µs |
| avc_aac_subs.mkv | 337 µs | 238 µs | 81.1 µs | 37.4 µs | 110 µs | 63 µs |
| avc_flac.mkv | 199 µs | 102 µs | 39.5 µs | 20.2 µs | 66 µs | 45 µs |
| vp9_opus.mkv | 336 µs | 192 µs | 56.3 µs | 28.6 µs | 85 µs | 53 µs |

## Gate results (this pass)

| Gate | Result |
|---|---|
| 1. handler snapshots (790 cells) | PASS (`httpx::snapshot_tests`, part of the 475-test suite) |
| 2. differential vs Go | PASS 33/33 fixture x protocol, 0 allowances, 0 failures |
| 3. vod-test `-m p0` | identical to Go: 692 passed / 7 failed on both (the stale Q expectations listed above) |
| 4. `make ci-go` | not runnable in this worktree: `ci` starts with `corpus-verify`, and `tests/corpus` is absent and must not be created. Its Go-server half was run directly against live Go and Rust servers: `run_reference.sh` (REFERENCE_MKV=1, CORPUS from the main checkout) gives the same result for both (only the two known `hls`/`hlsfmp4` HEVC reference rows fail), `verify_grammar.py` passes 4/4 HLS and 11/11 DASH for both, and `probe_matrix.py compare` reports 177 probes / 133 match / 44 differ / 0 error for both, with the same probe list. |
| 5. performance | tables above |

## Session, handler and CLI test port (latest pass)

All 49 Go tests in `internal/transcode/session` are now ported in
`crates/vod/src/transcode/session_tests.rs`, including pause/resume throttling,
the far-ahead stop, the storm, catch-up merges, init restart/key invalidation/
mismatch/store-failure/timeout, fMP4 upload names, hardware restart/degradation
and the real-ffmpeg splice. The harness gained the Go fake's auto-encoding
starter, pause-unsupported mode, waiter/init-waiter inspection, per-storage
runs, the finish invariants (one start per end, every registration unregistered,
every source released) and an on-upload direct path.

The port found and fixed a real implementation defect: `plan_locked` and
`start_locked` iterated `s.runs.lock().unwrap().clone()` directly, which keeps
the run-list mutex alive for the loop body; `stop_locked`/`resume_locked` then
re-lock the same mutex, deadlocking whenever a far or abandoned request stopped
a run (TestScrub, TestStoppedRunIsNotAFailure). Both now take the snapshot into
a local `Vec` first. Go has no equivalent bug: its `runs` slice is copied.

Public handler tests ported from the repo root:
- `subtitle_serve_test.go` (8) in `crates/vod/src/api/subtitle_serve_tests.rs`
- `codec_honesty_test.go` (6) and `g8_subtitle_only_dash_test.go` (1) in
  `api/codec_honesty_tests.rs`
- `audio_transcode_test.go` (6) in `api/audio_transcode_tests.rs`
- `transcode_wiring_test.go` `TestTranscodeSubtitleRenditionMap` and
  `TestTranscodeEndToEnd` in `api/transcode_wiring_tests.rs`
All use in-test ffmpeg fixtures or `VOD_TEST_CORPUS`; they skip without them.

CLI (`crates/vod-cli`): `TestParseLogLevel`, `TestFormatHWReport`,
`TestHWTestUsage`, `TestRewriteLegacyPath` and `TestBearerAuthorizer` are
ported. `TestTranscodeOptions` and `TestOpenIndexDB` are not: the Rust binary
parses flags inline and opens the database inline, with no helper to call; the
same paths are exercised by the binary and the gates. `TestLegacyGrammarHandler`
is not ported: the Rust `legacy_path` helper is tested, but the middleware's
pass-through path is only covered end to end.

Current test counts: 598 library tests and 6 CLI tests. The suite passes with
`VOD_TEST_CORPUS`, `VOD_TEST_REAL` and `MP4_MUTANTS_DIR` set; the supplied Go
index oracle (`VOD_TEST_GO_INDEX_DB`) adds its byte-parity checks when present.

## Go test accounting

836 `func Test` functions, 7 fuzz targets, 3 benchmarks. Every test function
outside the table below has a Rust port (some combined into one Rust test with
all assertions preserved, some split), and all 7 fuzz targets have a runnable
libFuzzer harness in `crates/vod/fuzz` (`FuzzMP4`, `FuzzMKV`, `FuzzMKVExtra`,
`FuzzEBML`, `FuzzBuildASSFile`, `FuzzConverters`, `FuzzBuildPGSFile`).
Everything listed here is a genuine exception.

| Go test / fuzz target | Reason |
|---|---|
| `httpfile_test.go` `TestStatsOfNonPackageFile` (nil half) | Rust references are never nil. |
| `mp4/edge_test.go` `TestInterfaceSeats` (nil half) | Rust trait references are never nil. |
| `TestHWStateOffIsSoftware` | Builds a nil `*hwState`; Rust has no nil. The reachable engine-off state (no `hw` object, `set_hardware` returns `ErrTranscodeOff`, no transcode section) is covered. |
| `TestValidateTranscodeOptions` negative-duration rows | A negative `Duration` is unrepresentable. Every integer row (storage, preset, max concurrent, cache bytes, max ahead, threads) is ported. |
| `TestCanServe` nil-`MediaInfo` row | `&MediaInfo` cannot be nil. |
| `TestNewSQLRejectsBadConfig` nil-DB/unknown-dialect halves, `TestNewSQLUnknownDialectIsReported` | A `Database` always carries a dialect chosen by its constructor, so neither a nil handle nor dialect 99 can be built. Bad TTL/MaxRows are tested. |
| `TestNewSQLPerDialect` | The Postgres SQL strings are built inline in `Sql`; SQLite is exercised end to end by the SQL and contract tests, Postgres only with `VOD_TEST_POSTGRES_DSN`. No public SQL-builder functions exist to pin the strings. |
| `TestParseMemoryCeiling` | Uses Go `runtime.ReadMemStats`; no Rust equivalent. |
| `httpx` `TestPprofHandlerIsSeparate`, `server` `TestPprofNotOnContentMux` | pprof is deliberately not ported (plan §6). |

`TestCloseClosesManagerBeforeSegmentCache` is ported in full except its final
`assertNoFFmpegChildren` process-table scan: Go's package tests run
sequentially, while Rust's harness runs one process in parallel, so another
test's live ffmpeg is indistinguishable from this run's. The hook ordering,
start/end counts, `Running == 0`, non-empty segment cache at the end event, and
marker-only work directory are all asserted.

## Persisted index blobs and zlib parity (resolved)

`crates/vod/src/goflate/` is a direct port of Go's `compress/flate` level-2..9
encoder and of Go's zlib framing, so `EncodeIndex` writes the same bytes as
`zlib.NewWriter`:

| Ported Go file | Rust file |
|---|---|
| `compress/flate/token.go` | `goflate/token.rs` |
| `compress/flate/huffman_code.go` | `goflate/huffman.rs` |
| `compress/flate/huffman_bit_writer.go` | `goflate/bitwriter.rs` |
| `compress/flate/deflate.go` (lazy matcher, levels 2-9) | `goflate/compressor.rs` |
| `compress/zlib/writer.go` | `goflate/mod.rs` |
| `compress/flate/inflate.go` + `compress/zlib/reader.go` | `goflate/inflate.rs` |

Evidence (all `#[test]`, skipped only when the Go toolchain/corpus is absent):

- `goflate::oracle_tests` runs Go's stdlib over the same inputs and compares
  byte-for-byte: empty, literals, runs, matches, all byte values, deterministic
  noise and run/noise mixtures at the structural boundaries (2..258, 16K, 32K,
  the 65273-65276 window-slide edge, 65534-65537, 128K, 200K, 300K). Every case
  also round-trips through Go's `zlib.NewReader`, through `flate2` (the decode
  path the engine keeps) and through the ported decoder.
- Levels 2-9 are compared against `zlib.NewWriterLevel`; level 6 is the default
  the blob uses. Levels 0, 1 and -2 (`NoCompression`, `BestSpeed`,
  `HuffmanOnly`) are deliberately not ported: the encoder returns Go's
  "invalid compression level" error instead of silently differing.
- Known-answer vectors recorded from Go run without a Go toolchain.
- Whole-blob parity: a database written by the Go binary (`-index-db`, all five
  corpus MKVs) is compared with `encode_index` for the same assets. Field
  stream, zlib bytes, header and CRC all match (blobs 3694, 3705, 4464, 1987,
  2173 bytes). The test copies the database, opens the copy read-only, and
  asserts the supplied file is byte-identical before and after, so a cache miss
  can never overwrite the oracle with Rust's own bytes; a missing row for the
  current source version fails with the expected id@version, the corpus path
  and the rows the oracle does hold. Set `VOD_TEST_GO_INDEX_DB` to reproduce;
  the test lives in `httpx/index_tests.rs`.
- The same comparison also runs without a supplied database
  (`go_written_index_matches_rust_without_supplied_db`): it builds `cmd/vod`,
  loads each corpus MKV through it with `-index-db` in a temp dir (one process
  per file, each stopped with SIGTERM so `Engine.Close` flushes that file's
  queued write), then compares the five rows. It skips only without a Go
  toolchain or corpus, so the strongest oracle is reproducible rather than a
  hand-made file.
- Go's nil-vs-empty wire bits are part of that comparison: each Go-written blob
  is decoded and re-encoded, and must equal the Go blob byte-for-byte (plus the
  decoded track-table presence bit must be recorded), so an empty-but-non-nil
  table cannot collapse to nil. The corpus blobs have no empty-but-present
  table, so the synthetic present-empty shape stays covered by
  `nil_and_empty_index_fields_round_trip_byte_identically`, which asserts it
  differs from nil on the wire and survives decode/re-encode.
- Decoding a blob and re-encoding it is byte-identical.

Nil vs empty: Go's writer distinguishes nil from an empty slice (`optBytes`,
`Frames != nil`, `SubtitleBlocks != nil`, `Tracks != nil`); Rust's `Vec` cannot.
`httpx::IndexPresence` on `Asset` now carries the wire bits. A cold parse leaves
them unset and presence follows emptiness, which is what Go's readers produce
(they append, so an unused table is nil). A decoded blob records the bits, so a
present-but-empty field survives a decode/re-encode. The recorded Go blobs
confirm the derived cold-parse bits equal Go's for every corpus MKV: both the
supplied and the automatically generated oracle assert the cold-parse blob
equals Go's blob and the Go blob survives decode/re-encode.

Malformed deflate diagnostics: `goflate::inflate` is used by
`mp4::uncompress_moov` and mirrors Go's bit reader, Huffman tables, the
`readHuffman` minimum-code-length optimisation and its error offsets. Its errors
split the way Go's caller sees them (`zlib.NewReader` failures -> "zlib open
failed", `io.ReadFull` failures -> "uncompress failed"). A differential test
mutates valid streams (every truncation, sampled single-bit flips, random byte
corruption, FDICT variants, ~11k cases) and requires the same success/error
class, the same message and, for successes, the same bytes as Go's
`zlib.NewReader` + `io.ReadFull`.

Remaining gaps in this area: Go's zlib fuzzing has no Rust harness (the
checked-in/generated-by-test vectors above are the coverage; the seven
parser/format fuzz targets do have one, see "Fuzz harnesses" below); index
decoding still uses `flate2` on purpose, so the flate2 cross-read stays
exercised; and the encoder does not implement the three levels the blob never
uses.

## Gates and performance (latest pass)

| Gate | Result |
|---|---|
| 1. handler snapshots (790 cells) | PASS (inside the 552-test library suite) |
| 2. differential vs Go | PASS 33/33 fixture x protocol, 0 allowances, 0 failures (re-run after this pass) |
| 3. vod-test `-m p0` | identical to Go: 692 passed / 7 failed on both (the stale Q cells) |
| 3. vod-test v2 full suite | **identical**: both 1043 passed / 15 failed / 3 skipped / 16 xfailed, with the same 15 failing node ids (q1, six qx cells, q7, q10, q11, q12, q14, q17, q18 and the browser expectation table) |
| 3. vod-test legacy full suite | **identical**: both 924 passed / 15 failed / 124 skipped / 14 xfailed |
| 4. `run_reference.sh` (REFERENCE_MKV=1) | identical: both binaries fail only the two known `hls`/`hlsfmp4` HEVC reference rows |
| 4. `verify_grammar.py` | 4/4 HLS index, 9/9 master, 4/4 iframes, 4/4 MKV index, 11/11 DASH for both |
| 4. `probe_matrix.py compare` | 177 probes / 133 match / 44 differ / 0 error for both, and the same 44 check-parity failures (identical probe ids) |
| 5. performance | tables below |

`make -C tests ci-go` still cannot run in this worktree because it starts with
`corpus-verify` and `tests/corpus` is absent and must not be created; its
reference/grammar/probe targets were run directly as above.

HTTP (Apple M1 Pro, release Rust vs the Go binary from the same tree, one full
HLS walk per client on `avc_aac.mp4`, 4 rounds; single Python client, so N=128 is
partly client-bound; peak RSS from `ps`; CPU is cumulative `ps time` for the
server process over the whole N run):

| N | Go throughput | Go p50/p99 | Go RSS | Go CPU | Rust throughput | Rust p50/p99 | Rust RSS | Rust CPU |
|---|---|---|---|---|---|---|---|---|
| 1 | 296 MB/s | 2.42/4.59 ms | 49 MiB | 0.0 s | 680 MB/s | 1.02/3.25 ms | 45 MiB | 0.0 s |
| 16 | 859 MB/s | 8.53/30.35 ms | 121 MiB | 0.4 s | 1911 MB/s | 3.62/11.46 ms | 46 MiB | 0.1 s |
| 128 | 1382 MB/s | 11.43/35.36 ms | 159 MiB | 1.5 s | 1910 MB/s | 4.91/15.46 ms | 49 MiB | 0.6 s |

Index benchmarks (per op, same machine; `cargo bench -p vod --bench index_bench`
and `go test ./internal/httpx -bench`, 1 s benchtime):

| Fixture | Go encode | Rust encode | Go decode | Rust decode | Go warm | Rust warm |
|---|---|---|---|---|---|---|
| avc_aac.mkv | 311 µs | 319 µs | 71.6 µs | 49.2 µs | 98.3 µs | 61.9 µs |
| avc_aac_meta.mkv | 317 µs | 225 µs | 71.1 µs | 33.3 µs | 98.8 µs | 57.6 µs |
| avc_aac_nocues.mkv | 318 µs | 223 µs | 71.5 µs | 33.6 µs | 107 µs | 60.2 µs |
| avc_aac_pgs.mkv | 477 µs | 322 µs | 82.2 µs | 40.8 µs | 113 µs | 67.2 µs |
| avc_aac_subs.mkv | 338 µs | 239 µs | 81.1 µs | 37.7 µs | 111 µs | 62.3 µs |
| avc_flac.mkv | 198 µs | 101 µs | 40.7 µs | 20.1 µs | 67.6 µs | 45.7 µs |
| vp9_opus.mkv | 336 µs | 192 µs | 56.2 µs | 28.8 µs | 84.7 µs | 53.0 µs |

The Go and Rust blob sizes for the same fixture differ by 14-51 bytes in that
table because it was measured before the Go-compatible encoder landed; the
blobs are now byte-identical (see "Persisted index blobs and zlib parity"). The
Rust encode column was re-measured with the ported compressor (release,
`cargo bench -q -p vod --bench index_bench`): avc_aac 227 µs, avc_aac_meta
221 µs, avc_aac_nocues 222 µs, avc_aac_pgs 345 µs, avc_aac_subs 244 µs,
avc_flac 105 µs, vp9_opus 261 µs. Encoding stays at or faster than Go (311,
317, 318, 477, 338, 198, 336 µs); decode and warm-load are untouched.

## Review pass: request windows, authorizer path, Go JSON escaping

### Request-hook media windows (`httpx::server`)

The hook's `start_ms`/`end_ms` used to be recomputed AFTER dispatch
(`Engine::event_span`): it always used the nominal grid and it reloaded the
asset, so (a) an aligned set — `/hlsfmp4/`, or `/hls/` resolved to fMP4 for
non-AVC video and for audio codecs TS cannot carry — reported a window its
bytes did not cover, and (b) a failed dispatch still reported a window.

Go takes the pair from the `response` it just built (`response.startMS/endMS`,
filled by `withWindow` -> `(*Engine).SegmentWindow`), so a body that never got
built reports `[0,0)`. The port now does the same:

- `httpx::Response` carries `start_ms`/`end_ms`; `handle_request` copies them
  into the event and `event_span` is gone.
- `dispatch_request` returns the window with the body and computes it from the
  asset it already loaded (`Engine::segment_window`, a port of Go's
  `SegmentWindow`): `request_tracks` (the RAW frame tables, matching Go's
  `initDurationMillis` input) plus `hls_segments_aligned` to choose the asset
  key-frame grid (`key_frame_grid`) or the nominal grid. A `.ts` URL on the
  hlsfmp4 location keeps Go's quirk: the window follows the resolved
  container (aligned) while the body is muxed on the nominal one.
- A failed dispatch never sets the pair, so a 404 segment reports `[0,0)`.
- A `-q` segment reports `transcode_window(plan.total_ms, plan.seg_ms, k)` —
  the fixed encoder grid the playlist declares, not the source track grid
  (`transcode_segment_body` returns it; the init and every failure path report
  nothing). `transcode_window` is a port of `httpx.TranscodeWindow`, and the
  subtitle segment of a `-q` stream now uses it too instead of a local copy.

Coverage (`httpx::event_tests`): a synthetic 10 fps asset with key frames at
0 / 4100 / 8200 ms (12.3 s) pins the two grids apart — aligned
`[0,4100) [4100,8200) [8200,12300)` on `/hlsfmp4/`, nominal
`[0,4000) [4000,8000) [8000,12000) [12000,12300)` on `/hls/`, and the aligned
grid ending a segment earlier; `transcode_window` re-runs Go's
`TestTranscodeWindow` rows; the transcode grid is checked against
`transcode_durations`, the playlist the handler emits (the invariant Go's
`TestTranscodeSubtitleWindowUsesEncoderGrid` pins without an ffmpeg fixture);
and the corpus tests pin `request_hook_reports_response_windows` (segment
window, HEAD, Range, DASH fragment window, a 404 segment and a `-q` request on
an engine without transcoding, all `[0,0)` where no body was built; the `-q`
row is the one that still reported `[0,4000)` on the old code),
`hook_windows_match_the_index_playlist` (every EXTINF the media
playlist declares equals the segment's hook window, for `hevc_aac.mp4` on
`/hls/` and `/hlsfmp4/` and `avc_aac.mp4` on `/hls/`), that `/hls/` and
`/hlsfmp4/` report the same aligned window for `hevc_aac.mp4` (whose key frames
are off the nominal grid, measured EXTINF 4.966/4.000/3.034 — the assertion
`!= [4000,8000)` is what fails on the old code), and that segment numbering is
unchanged. `api::engine_tests::hook_reports_the_segment_media_window` ports the
window rows of the public-API `tests/api/hooks_test.go` (master, two segments,
an fMP4 segment, a missing item and a segment past the end).

### Authorizer path (`AuthorizerRequest.path`)

Go hands the Authorizer the `*http.Request`, and an Authorizer reads
`r.URL.Path`: the PERCENT-DECODED path, while the router parses the escaped one
(`r.URL.EscapedPath()`). The port passed the escaped path, so `/hls/a%2Fb/...`
looked different to an Authorizer (and `/dash/movie-%FF.vtt/...` never decoded
at all).

`AuthorizerRequest.path` is now `Vec<u8>`, the decoded bytes, produced by
`httpx::percent_decode` (Go's `URL.Path` semantics: separators stay literal,
`%2F` decodes to `/`, `+` stays `+`, and a malformed escape is left verbatim —
net/http rejects such a request with 400 before a handler sees it). Bytes, not
`String`, because a non-UTF-8 name is a real path on Unix and Go keeps it raw;
`AuthorizerRequest::path_str()` is the lossy text view for callers that only
compare UTF-8 paths. This is a public API change (`path: String` -> `Vec<u8>`).

### Go-compatible JSON string escaping (`api::json`)

`serde_json` and Go's `encoding/json` agree on quotes, backslashes and control
escapes (`\n`, `\r`, `\t`, `\b`, `\f`, `\u00xx` with lower-case hex) but not on
two additions Go makes unconditionally: `<`, `>` and `&` become `\u003c`,
`\u003e`, `\u0026` (Go HTML-escapes by default), and U+2028/U+2029 become
`\u2028`/`\u2029`. A title such as "Fast & Furious" therefore differed from the
Go wire bytes even though both documents decode identically.

`api::json::{to_string, to_string_pretty, to_writer}` run serde through a
`Formatter` wrapper (`GoFormatter`) that escapes string fragments the Go way
and otherwise delegates every decision to the compact/pretty formatter, so
layout is unchanged. Rows in `api::json` pin the exact bytes produced by
`json.Marshal` (go1.26.2), including `MarshalIndent` layout and map keys. The
DTO derives themselves still use `serde_json`'s default formatter (a `Serialize`
impl cannot choose it); an embedder that must match Go byte for byte calls
`api::json::to_string`. No binary path emits JSON today, so the gates are
unaffected.

Invalid-ID bytes are closed too: `source::Id` now writes Go's exact literal
itself (see "Non-UTF-8 artifacts, query strings and the transport 400" below).

Resolved in this pass (details in the section below): the Authorizer query
string, Go's invalid-UTF-8 JSON escaping, the malformed-escape HTTP status, and
the non-UTF-8 artifact/diagnostic bytes.

Remaining, and recorded rather than fixed:

- ~~Transport-only differences in the dev binary's hyper front end~~ Resolved:
  request heads are buffered and validated like net/http's, targets hyper
  cannot carry (raw `#`, non-UTF-8, over 65534 bytes, absolute-form, `*`) are
  reconstructed from the transport's verdict, and raw query bytes now reach
  the Authorizer unchanged; see "The dev binary's HTTP/1 front end" at the end
  of this file.
- ~~The read/stat diagnostic path bytes are now exact, but the OS error text
  still comes from Rust (`io::Error`)~~ Resolved: `crate::goos` carries Go's
  `syscall.Errno` table, so a failing read prints Go's "input/output error"
  instead of Rust's "(os error 5)"; startup content-root errors match Go too.
  See the same section.
- Resolved: `-qa` audio-transcode routes now serve the audio rendition's
  master/index/init/segments. The earlier review found the port refusing them
  with 501 while Go served them; see "Audio rendition transcode (`-qa`)" below.

## Non-UTF-8 artifacts, query strings and the transport 400

This pass closed the four gaps the previous review recorded. Every row below
was checked against a Go binary built from this same tree (`go build ./cmd/vod`,
go1.26.2) over the main checkout's corpus, by comparing status, body and the
relevant headers over raw sockets.

### Non-UTF-8 artifact names (`httpx::router`)

`parse_route` used to convert the whole file name to `&str` and refuse a name
that was not valid UTF-8 with 400 `unidentified request "…"`. Go matches its
descriptor prefixes and suffixes on a byte string, so the same name reaches the
tokenizer and produces a different answer — including a *different status class*:

| Request | Go / port now |
|---|---|
| `/hls/avc_aac.mp4/attachment-%FF` | 404 `"\xff" is not a number` (used to be 400) |
| `/hls/avc_aac.mp4/sub-t%FF.ass` | 404 `"\xff" is not a number` (used to be 400) |
| `/hls/avc_aac.mp4/%FF.m3u8` | 400 `unidentified m3u8 request "\xff.m3u8"` |
| `/dash/avc_aac.mp4/manifest%FF.mpd` | 400 `did not consume the whole name "\xff"` |
| `/hls/avc_aac.mp4/index-q%FF.m3u8` | 400 `failed to parse transcode spec in "-q\xff": spec: token "q\xff": codec letter ÿ is not supported` |

`match_name`, `select_descriptor`, `parse_segment_index`, `parse_clip_index`,
`parse_track_tokens`, `parse_sequence_selectors`, `parse_decimal`,
`parse_subtitle_track_index`, `tokenize` and the four `parse_route` branches now
take `&[u8]`; every message quotes the matching bytes with `gofmt::quote_bytes`
(Go's `%q`), which is byte-identical to `quote` on valid UTF-8.
`transcode::spec` gained `parse_token_bytes`/`parse_audio_token_bytes` (the
`&str` entry points delegate) so a `-q`/`-qa` token containing an invalid byte
produces Go's `strconv.ParseUint` and `codec letter %c` text as well. A test in
`httpx::router::route_tests::non_utf8_artifact_names_parse_like_go` pins the
rows above; the old blanket refusal is gone. Non-UTF-8 *IDs* already worked and
are unchanged.

### Authorizer query (`AuthorizerRequest::query`)

Go passes the Authorizer the whole `*http.Request`; a signed-URL Authorizer
reads `r.URL.Query()` (the consumer test in `testdata/consumer` does exactly
that). `httpx::Request` now carries `query: Vec<u8>` (Go's `r.URL.RawQuery`,
without the `?`), the CLI maps `hyper::Uri::query()` into it, and
`AuthorizerRequest` carries it too, with:

- `query` — the raw bytes.
- `query_values() -> BTreeMap<Vec<u8>, Vec<Vec<u8>>>` — Go's `URL.Query()`, a
  port of `url.ParseQuery`: split on `&`, a pair containing `;` is rejected,
  `+` is a space, a malformed escape in the key or value drops that pair (not
  the query), a missing `=` is an empty value, a repeated key appends in order.
- `query_get(name)` — Go's `Values.Get`, byte-exact.

`httpx::router::query_tests::query_parsing_matches_go_url_values` pins ten rows
captured from Go's `r.URL.Query()` (including `%zz`, `;`, `=v&k=`, `a=b=c`,
`&&&`, invalid-UTF-8 `%ff`), `httpx::event_tests` pins the same values through
an Authorizer, and `vod-cli`'s `library_request_passes_the_raw_query` pins the
transport mapping (including the legacy path rewrite).
`api::engine_tests::authorizer_sees_the_signed_query_token` ports
`testdata/consumer`'s `TestAuthorizerAndMountedHandler` at the library
boundary: an HMAC-SHA256 token in the query, 401 without it, 403 for a wrong
one, a signed master whose every relative URL is followed with the token, a
Range segment that still authorises, and the master/range-segment `RequestEvent`
plus a `LoadEvent`.

### Malformed percent escape (`httpx::server`)

`/%zz/` was answered 404 `bad path` by the route parser. Go's net/http refuses
such a request target before `ServeHTTP` (a 400 with body `400 Bad Request`,
`Content-Type: text/plain; charset=utf-8`, `Connection: close`, and no
`X-Content-Type-Options`), so the Go server never reaches `ParseRoute`.
`handle_request` now checks the path first (`invalid_percent_escape`) and
returns that exact response, before the preflight and method checks, and emits
no hook event because no item was parsed. The transport adds its own
`Content-Length`/`Date`; status, body and the two headers match Go.
`httpx::server::tests::malformed_percent_escape_matches_go_transport_400` pins
GET, a POST that would otherwise be 405, and a preflight.

### Invalid-UTF-8 JSON (`source::Id`, `gofmt::json_string`)

`Id` serialized invalid bytes as the U+FFFD character, while Go's encoder walks
the string one rune at a time and writes each invalid byte as the ESCAPE
`\ufffd`. `gofmt::json_string` now emits Go's exact string literal for arbitrary
bytes (quotes, the short control escapes, `\u00XX`, HTML-escaped `<`/`>`/`&`,
`\u2028`/`\u2029`, and `\ufffd` per invalid byte, valid text raw).
`Id::serialize` uses it through `serde_json`'s `raw_value` feature (the crate
now enables `raw_value`), so `MediaInfo.id` and every hook DTO ID are
byte-identical whether the caller uses `api::json::to_string` or a plain
`serde_json::to_string`; a valid ID keeps the normal path, so `GoFormatter` is
still the thing to use for other string fields. `gofmt::tests::
json_string_matches_go_marshal`, `api::json::tests::
an_invalid_utf8_id_matches_go_marshal_byte_for_byte` and the updated
`httpx::non_utf8_tests::media_info_json_id_has_go_bytes` pin the Go bytes.

### Read/stat diagnostics (`error::Error`, `source::DirFile`)

Go's `*os.PathError` prints the path as raw bytes. `DirFile::read_at`,
`closed_err` and the negative-offset error now build their message as bytes
(`path_bytes()`, Unix `OsStrExt`; Windows keeps Go's U+FFFD conversion), and
`error::Error` keeps the raw message (`new_bytes`/`wrap_bytes`,
`message_bytes()`), so `httpx::error_response` writes exactly `err.Error()` plus
the newline that `http.Error` adds. `message()` stays the lossy text view for
logs. `source::dirsource_tests::
dir_file_diagnostics_keep_raw_non_utf8_path_bytes` and
`httpx::server::tests::error_bodies_write_the_raw_message_bytes` pin it. The
OS error text itself is still Rust's (see the residual list above).

Test counts after this pass: 598 library tests (`cargo test -p vod --lib` with
`VOD_TEST_CORPUS`) and 6 CLI tests, all green.

## Audio rendition transcode (`-qa`), implemented

The audio-only transcode path (backlog B7) is now served; it used to answer
501 "audio transcoding is not implemented yet". The session manager, ffmpeg
argv (`ffargs::build_audio`/`fingerprint_audio`), `StreamKey` audio hash,
init cache and segment cache were already ported and needed no change; the
HTTP layer was the missing half:

- `httpx::transcode`: `audio_transcode_plan` resolves the one selected audio
  track, takes its own duration as the stream extent and builds an audio-only
  session key (`audio` spec, `VideoPos`/`BurnPos` `-1`, `AudioPos` the
  container index, `FMP4` true). `audio_rendition_track` describes the output,
  never the source: codec `mp4a.40.2` or `ec-3`, the token's channels and
  bitrate. `audio_master_body` clears the request's audio mask, builds the
  remux video/subtitle renditions from the same request, appends the AUDIO
  rendition and forces unmuxed segments; `audio_index_body` writes the fixed
  encoder grid and calls `Manager::touch` so reading the playlist keeps the
  stream's runs alive.
- `stream_plan` selects the audio or video plan for the init and segment
  routes, so `-qa` segments share the video path's manager, loopback upload,
  segment/init cache, media window and error mapping. `server.rs` sends `-qa`
  routes through `handle_transcode_route` (which branches master/index on the
  audio token) and the 501 refusal is gone; the router already restricted
  `-qa` to `/hlsfmp4/` master/index/init/segment and left the track masks
  alone, as Go does.
- Byte parity was checked against the Go binary built from the same tree over
  the corpus: masters and playlists are byte-identical (`avc_ac3.mp4` with
  `qaac2r128` and `qaec6r640`, `avc_aac_subs.mkv` with `-t1`,
  `avc_aac_2audio.mp4` with `-a2`), as are the generated init and segment
  bytes for a run from zero and for a seek restart that starts at segment 3.
  Error bodies and statuses match too (missing audio, past end, `/hls/`).

Tests added in `httpx::audio_transcode_tests` (8, all skip without ffmpeg or
`VOD_TEST_CORPUS` as the port's other real-ffmpeg tests do):

| Test | Ports / covers |
|---|---|
| `audio_master_and_index_match_go` | Exact Go master and media-playlist bytes for AAC and E-AC-3, a text subtitle rendition, a second audio track, the missing-track 404 and the `/hls/` refusal. |
| `audio_segments_windows_and_cache` | Real init/segments: request-hook windows on the encoder grid, init/past-end windows `[0,0)`, CORS and no validator, cache identity, Range/HEAD, AAC probe and decode, continuity. |
| `audio_seek_restart_reuses_the_init` | `TestAudioTranscodeEAC3SeekRestart`: restart at segment 3 uploads the same init as a run from 0, lands on the grid and joins the earlier run without a gap. |
| `audio_eac3_rendition` | `TestAudioTranscodeServesConvertedRendition` and the E-AC-3 output rows: `ec-3` master, eac3/6 output, decode and continuity. |
| `audio_transcode_errors` | Missing audio, video-only and audio-only sources, `-qa` with transcoding disabled (Go's single gate) and an audio-only rendition playlist. |
| `audio_source_codecs_convert_to_aac` | `TestAudioTranscodeSourceCodecs`: 13 source codecs (ac3, eac3, dts, truehd, flac, opus, vorbis, mp3, pcm_s16le, pcm_s24le, alac, mp2, alac in MP4) to AAC, channels, decode, continuity, and the remuxed video's packet sizes unchanged. |
| `audio_transcode_eac3_source` | `TestAudioTranscodeEAC3`: generated HEVC + E-AC-3 5.1 source, 6/2/1 channel outputs, four segments, remux video identity. |
| `audio_transcode_to_eac3` | `TestAudioTranscodeToEAC3`: DTS 5.1 to E-AC-3, `ec-3` only in the master, decode and E-AC-3 frame continuity. |

Still not ported in this area:

- An audio track with a zero duration has no fixture, so the "the selected
  audio stream has no duration" 404 is reachable but not asserted.
- `TestAudioTranscodeServesConvertedRendition`'s corpus segment is covered by
  `audio_segments_windows_and_cache` rather than as a separate test.

`transcode::ffargs::smoke_tests::smoke_audio_rendition` ports
`TestSmokeAudioRendition`: it runs `build_audio`'s argv against a real loopback
upload server on a generated 5.1 AC-3 source and checks that init.mp4 arrives
first, that a run started at segment 1 uploads the same init as one from 0,
that the segments are the expected grid names, and that the first segment
starts at its grid position with AAC 5.1.

Gate notes for that pass: `cargo test -p vod --lib` (with `VOD_TEST_CORPUS`)
was 588/588 green in about 14 s (597/597 after the review pass above); the
corpus handler snapshots are unchanged (588 included `httpx::snapshot_tests`
and the new `transcode::ffargs::smoke_tests`). The Go oracle used for the byte
comparison was `go build ./cmd/vod` from the same tree, run with `-ffmpeg` and
`-transcode-storage memory` over the main checkout's `tests/corpus/files`.

## Request targets, the consumer suite and OS errno text (latest pass)

This pass closed the two transport-only differences the last review recorded,
ported the remaining five `testdata/consumer` tests, and replaced Rust's OS
error text with Go's `syscall.Errno` table where Go's text reaches a diagnostic.

### The consumer suite (`crates/vod/tests/consumer.rs`)

Go keeps `testdata/consumer` in a separate package that imports only the public
package, so anything that needs `internal/` is a broken API. Its Rust
counterpart is a Cargo integration test: a separate crate that can name only
`vod`'s public items. Unlike the in-crate ports it builds its own
`Source`/`File` (Go's `corpusSource`/`osFile`), its own SQLite database and its
own HTTP server with Range support for `open_url`, and it is the only test that
must keep compiling against the *embedding* surface.

| Go test | Rust port | Pins |
|---|---|---|
| `TestProbePublicAPI` | `probe_public_api` | MP4/MKV container and track counts through a custom `Source`, `ErrNotFound` for a missing item. |
| `TestTargetsAndLocations` | `targets_and_locations` | The four supported (protocol, packager) pairs: `CanServe` OK/remux, a relative `Location`, and a 200 for `/{location}` through the handler. |
| `TestOpenURLSource` | `open_url_source` | `open_url` as a `File` and behind a custom `Source` (a real ranged-HTTP server), and that a failure never leaks the URL. |
| `TestInvalidateAfterReplace` | `invalidate_after_replace` | `Invalidate` after replacing the file: the master body changes and at least two `OnLoad` events fire. |
| `TestIndexDBFromConsumer` | `index_db_from_consumer` | The caller opens the SQLite index: a cold load is `parse` with `index_saved`, a second engine on the same database is `index`. |
| `TestAuthorizerAndMountedHandler` | `api::engine_tests::authorizer_sees_the_signed_query_token` (earlier pass) | HMAC token in the raw query, 401/403, following every relative URL, a Range segment. |

Porting them exposed public-surface gaps, now fixed (all additive):

- `api::{Request, Response, AuthorizerRequest}`: `Handler::handle` takes
  `httpx::Request`, so an embedder had to name an internal-looking module to
  call it. The handler and Authorizer types are re-exported next to `Engine`.
- Go's root sentinels are re-exported at the same place:
  `api::{ERR_NOT_FOUND, ERR_UNAUTHORIZED, ERR_FORBIDDEN, ERR_UNSUPPORTED_FORMAT,
  ERR_UNSUPPORTED_CODEC, ERR_RANGE_UNSUPPORTED}` (`Error::is` is `errors.Is`).
- `api::ERR_CLOSE_TIMEOUT` is new, and `Engine::close` returns Go's
  `fmt.Errorf("%w: %v", ErrCloseTimeout, httpx.ErrCloseTimeout)` — the text
  "vod: close timeout: httpx: close timed out" — because the consumer cleanup
  is the one place that distinguishes that error
  (`api::engine_tests::close_timeout_error_matches_go`). The timeout branch
  itself needs an in-flight lease, which the public API does not expose; only
  the construction is pinned. Note that Go's `Engine.Close` also surfaces a
  transcode close error ("vod: close transcode: ..."), which the port still
  does not: `Engine::close` reports only the metadata-cache timeout.

### The dev binary's HTTP/1 front end (`crates/vod-cli/src/transport.rs`)

The library was already byte-exact for the same `Request`; the remaining
differences were in how hyper turns socket bytes into one. `GoTargetStream`
now owns that translation: it buffers each request head (bodies stream
through), validates it with net/http's rules, makes it hyper-safe, and queues a
`Verdict` that the connection's service pops one per dispatched request.

What net/http does that hyper does not, and what the port now does:

- **Request target.** Go's `url.ParseRequestURI` is byte-oriented: it splits at
  the first `?` and keeps a literal `#` in the path (`master.m3u8#frag` is Go's
  400 `unidentified request "master.m3u8#frag"`), keeps control bytes out, and
  rejects a malformed percent escape in the *path* only (a bad escape in the
  query is left for the Authorizer). hyper truncates at `#`, decodes nothing
  and rejects bytes its URI grammar calls invalid. The bytes hyper refuses —
  `"`, `#`, `<`, `>`, `\`, `` ` `` and anything ≥ 0x80 — are percent-encoded
  for hyper, and the engine percent-decodes the path again, so the router sees
  Go's bytes. Origin-form targets stay as sent when they are already safe.
- **Targets hyper cannot carry at all** — a target over 65534 bytes (the
  `http` crate's `MAX_LEN`), absolute-form, asterisk-form, `CONNECT`
  authority-form — are replaced with `/` and reconstructed from the verdict:
  `Target { path, query }` carries Go's `EscapedPath` bytes and
  `URL.RawQuery` bytes. The service feeds both to the handler, so a 1 MB query,
  a raw `#` or a non-UTF-8 query byte reaches the Authorizer exactly as in Go.
  The old "raw query is transported percent-encoded" limitation is gone.
  Absolute-form and `CONNECT` authorities are validated like Go's
  `parseAuthority`: the userinfo character set and escapes, bracket structure,
  and port (only the first colon introduces a port for http/https, the last for
  other schemes), so `http://host:bad/x` is Go's 400.
- **Head budget.** net/http accepts a 1 MiB head plus 4 KiB of bufio slop and
  answers 431 past it. hyper's default read buffer is ~400 KiB and its target
  cap 65534. The stream buffers the head itself against
  `GO_HEAD_LIMIT = 1 MiB + 4 KiB` (rejecting 431 with Go's body) and forwards
  at most that plus a rewritten target; `max_header_size`/`max_buf_size` are
  raised to match. The boundary was measured: Go and the port both accept a
  1 052 672-byte head and both answer 431 at 1 052 674 bytes. Go measures socket
  bytes read (including up to 4 KiB of read-ahead) and the port measures head
  bytes; the two coincide for whole-head shapes.
- **Request-line and head validation.** net/http rejects a leading empty line
  before a request line — with one RFC 7230 tolerance: after a POST it peeks
  four bytes and discards leading CR/LF. (The previous comment here claimed Go
  always skips empty lines; it does not.) The port reproduces both, plus: a
  token method; `HTTP/d.d` (1.x served, other majors 505 with Go's body, the
  `PRI * HTTP/2.0` preface passed through as 1.1 like net/http); `Host`
  required on HTTP/1.1 except for `CONNECT` and the h2c preface; at most one
  `Host` (400) and `ValidHostHeader` bytes (400 with Go's `malformed Host
  header` body); header names/values `textproto` would reject (400); a space
  before a colon (the later `invalid header name` 400); obs-fold folded into
  one space-separated value like `textproto` (the review pass below moves the
  special-header checks to the folded value and pins the no-re-trim rule);
  `Content-Length` duplicates must agree and parse as Go's 63-bit decimal;
  exactly one `Transfer-Encoding: chunked` header is understood (anything else
  501 `Unsupported transfer encoding`), and HTTP/1.0 ignores it as net/http
  does. All rejections use Go's status and exact body, replace the client's
  head with a minimal synthetic request, and swallow the rest of the
  connection so hyper cannot parse or answer anything net/http would have
  dropped.
- **Framing.** Chunked wins over `Content-Length` (RFC 9112) and the port
  drops the `Content-Length` header from the head forwarded to hyper: hyper
  would otherwise see both and disable keep-alive as its smuggling guard,
  closing a connection net/http keeps. The chunked body itself is framed by the
  port, not by hyper: the chunk-size line and the trailers are parsed with
  net/http's rules and re-emitted canonically (`size\r\n`, the data verbatim,
  the CRLF footer, an empty trailer block), and a body net/http rejects ends
  the read side. See the second review pass below for why the raw bytes could
  not be forwarded.
- **Connection lifetime.** `.half_close(true)`: hyper's default HTTP/1 server
  discards the response when a client shuts down its write side immediately
  after the request, which net/http always answers. `.max_headers(512)` lets
  more than hyper's default 100 header lines through; net/http has no count
  limit, but hyper allocates per-request scratch from this number (about 24 KiB
  at 512, 768 KiB at 16384), so the port bounds it. `OPTIONS *` becomes a 200
  with `Content-Length: 0` and no content type (net/http's
  `globalOptionsHandler`), with the client's keep-alive/close and HTTP/1.0
  semantics carried into the stand-in request.
- **Header map.** Go promotes and then deletes `Host` before the handler runs;
  the port drops it from the `Request` the Authorizer sees. Header *values* are
  bytes and lookups take the first value — see the review pass below, which
  replaced the original single-valued `String` map.

Verified: an 80-case raw-socket differential against `go build ./cmd/vod` from
this tree (empty root, so every request reaches the router) covering the rows
above plus pipelined requests after CL and chunked bodies, absolute-form,
authority and long-target cases, a refused request with a
request-line-shaped body, and a client half-close. Status code, body bytes and
connection-close behaviour are identical in 79 of 80 cases; the one status
difference is the documented IP-literal gap. Header-level differences remain in
two groups: the pre-handler error rows (Go omits `Date`/`Content-Length` and
puts the detail in the reason phrase) and three large-body rows where Go sends
`Transfer-Encoding: chunked` and the port sends `Content-Length` (same body
bytes). The `vod-cli` test `transport_matches_go_request_handling` pins the
Go-captured status/body rows, including the half-close regression;
`transport::tests` pins the rewriter, `split_target`, the head validator, the
framing rules, authority validation and verdict ordering.

#### Review pass: duplicate values, folded heads, Expect, bounded bodies (2026-11-15)

An independent replay of raw heads against `go build ./cmd/vod` (same tree,
`go1.26.2`) found nine more divergences in the rewritten front end; all are
fixed and pinned. The Go binary used as the oracle was built in the worktree
but not committed; the comparison harness lived outside the repo.

- **Duplicate headers take the first value.** Go's `Header.Get` reads
  `v[0]`; the port's `BTreeMap<String, String>` collect kept the last, so
  `Authorization: Bearer s3cret` followed by `Bearer wrong` was accepted and
  the reverse was forbidden. `httpx::Headers` (below) keeps every value in
  wire order and `get` returns the first, matching Go for Authorization,
  Range, If-None-Match, If-Range, Origin, and every other `Header.Get` use.
- **Header values are bytes.** net/http's `validHeaderValueByte` accepts
  obs-text (`0x80..=0xff`); the CLI's `value.to_str().ok()` dropped such a
  header from the Authorizer. `Authorization: Bearer s3cr\xfft` was a 401
  (missing header) instead of Go's 403 (wrong token). Values now stay
  `Vec<u8>`; the engine only interprets the headers it parses (`Range`,
  `If-None-Match`, `If-Range`) as text and treats a non-UTF-8 value as
  unparseable, which is what Go's parsers do.
- **Exact header bytes across hyper.** httparse trims trailing OWS from every
  header value, but Go keeps the folded trailing space an empty continuation
  leaves (`Authorization: Bearer s3cret\r\n \r\n` is Go's value
  `"Bearer s3cret "`, so the token compare fails with 403). The transport now
  queues its post-fold header list per served request (`transport::
  ExactHeaders`, an internal type), and the service builds the library
  `Request` from it instead of hyper's trimmed view. hyper's view remains a
  fallback for an embedder that does not use the wrapper. The typed
  `Headers::get` therefore returns Go's exact bytes, including trailing
  spaces.
- **The handler's header map after `readRequest`.** Go deletes `Host` and
  `Transfer-Encoding`, deletes `Content-Length` and `Trailer` on a chunked
  request, and collapses agreeing duplicate `Content-Length` values to the
  trimmed first (a lone one keeps its folded bytes). The library request now
  applies the same mutations, so an Authorizer that inspects those headers
  sees net/http's map rather than the raw client lines. The engine itself
  never read them.
- **`Expect`.** A request whose first `Expect` value has no `100-continue`
  token is net/http's `sendExpectationFailed`: 417, empty body, no
  `Content-Type`, `Connection: close`, no handler (HTTP/1.0 included; the
  status line mirrors the request version). `100-continue` is a token match,
  not an exact-value match. The port rejects with `Reject::ExpectationFailed`
  and a version-appropriate synthetic request.
- **`100-continue` body lifetime.** When the handler never reads a 1.1 body,
  net/http wraps it in `expectContinueReader`, never sends the interim 100,
  and answers `Connection: close`. The service now does the same: the response
  carries close and the body is not read. HTTP/1.0 `Expect` is ignored by
  net/http, so the body is drained normally and the connection survives.
- **Unread bodies are drained, bounded.** `finishRequest` consumes an unread
  body up to `maxPostHandlerReadBytes` (256 KiB) *before* the response, so a
  pipelined request is still answered; at/over the budget (known
  `Content-Length`), or when the drain hits the 256 KiB + 1 cap for a chunked
  body, Go answers `Connection: close` without reading. The service ports that
  rule (`body_policy` + `drain_request_body`); a delayed CL or chunked body no
  longer drops the next request, and a 300 KB one closes like Go.
- **`OPTIONS *` bodies.** `globalOptionsHandler` reads up to 4 KiB and closes
  above it; the synthetic request now keeps the body framing and
  `Expect: 100-continue`, and the service applies the 4 KiB bound. A 4097-byte
  (or larger) body is `200` + `Connection: close` with no next request; exactly
  4096 still keeps alive. With `Expect: 100-continue` the interim 100 is
  emitted exactly as Go's handler-read path does.
- **Folded heads after folding.** The fold matches textproto (one space, each
  line trimmed, accumulated value never re-trimmed — two empty continuations
  leave two trailing spaces). `Host`, `Content-Length`,
  `Transfer-Encoding` and `Expect` are now read from the post-fold list; before,
  they were captured from the first physical line, so
  `Content-Length: 1\r\n 0` was framed as 1 byte and `Host: exa\r\n mple` passed
  host validation until hyper saw the folded head.
- **`readTransfer` precedes the version check.** Go's `readRequest` runs
  `parseTransferEncoding` then `fixLength` before `serve()`'s 505, so a bad or
  conflicting `Content-Length` on `HTTP/2.0` is a plain 400, not 505. The
  order is now TE → CL → version → Host → header names. (A bad TE is still 501;
  a bad Host value is still after the version.)
- **`scheme:/path` is not opaque.** `url.ParseRequestURI` gives
  `scheme:/hls/x` the path `/hls/x` with `OmitHost`; the port returned an empty
  path, so `GET scheme:/hls/a.mp4/master.m3u8` was a 404 instead of Go's 200.
  Only a *rootless* absolute URI (`mailto:x`) is opaque.
- **Legacy path trims one slash.** Go's `strings.TrimPrefix` removes a single
  leading slash, so `//local/hls/content/...` has six segments and is not the
  legacy grammar; `trim_start_matches` rewrote it. `strip_prefix` matches.
- **Truncated head + FIN is Go's 400.** A FIN mid-head is
  `io.ErrUnexpectedEOF` (or a malformed request line) and net/http writes a
  plain 400; a FIN at a request boundary stays a silent close. The port used
  to return no response at all.
- **Bearer compare is constant time.** `cmd/vod` uses
  `subtle.ConstantTimeCompare`; the port's `==` on `String` is now the same
  length-then-XOR compare over bytes.

##### `httpx::Headers`: the public header contract (moss integration)

`Request.headers` and `AuthorizerRequest.headers` are no longer
`BTreeMap<String, String>`; they are `vod::api::Headers` (re-exported from
`httpx`), the Rust spelling of Go's `http.Header`:

- `insert(name, value)` is `Header.Set` (replace), `add` is `Header.Add`
  (append, wire order), `remove` is `Header.Del`.
- `get(name) -> Option<&[u8]>` is `Header.Get` (first value);
  `get_str(name) -> Option<&str>` is for text-only callers; `get_all(name)` is
  `Header.Values`; `iter()` yields `(lower-case name, first value)`.
- Names are compared case-insensitively and stored lower-case. Values are
  bytes, so obs-text survives a non-UTF-8 request exactly as in Go.
- `FromIterator<(K, V)>` exists for `[("range", "bytes=0-0")].collect()`. It is
  `Header.Add`, not `Header.Set`: every value is kept in wire order, so a
  repeated name's `get` returns the **first** value. (It used to collect with
  `insert`, which kept only the last value of a repeated name — the exact
  accept/reject flip this type exists to prevent. Use `insert` explicitly when
  a caller means to replace.)
- `Headers::from_wire(http10, values)` is the header map net/http hands a
  handler after `readRequest`: `Host` and `Transfer-Encoding` deleted, a
  chunked request also loses `Content-Length` and `Trailer`, agreeing
  duplicate `Content-Length` values collapse to the trimmed first (a lone one
  keeps its folded bytes), and a leading `Pragma: no-cache` becomes
  `Cache-Control: no-cache` when the request has none
  (`fixPragmaCacheControl`). It is **fallible**: the three shapes `readTransfer`
  refuses (`fixLength`'s disagreeing duplicate or non-numeric
  `Content-Length`, `fixTrailer`'s reserved `Trailer` key) come back as a
  `WireError`, because net/http would have answered a bare 400 before any
  handler and an embedding server must not put a smuggled map in front of an
  Authorizer. It is public because an embedding server needs the same
  mutations; the CLI calls it instead of carrying a private copy.

For moss: build `vod::api::Request::headers` from the wire lines with
`Headers::from_wire(version == HTTP/1.0, lines)`. On `Err(WireError)` answer
`WireError::status()` (400) with the body `400 Bad Request` and
`Connection: close`, and run no handler — that is what net/http writes.
Otherwise the map keeps every value in wire order and applies net/http's
`readRequest` mutations, so a repeated `Authorization` compares its first line
like Go. Do not collapse duplicates yourself and do not use
`HeaderValue::to_str` (obs-text would be lost). If you collect the map by hand
instead, `FromIterator` is `Header.Add`; `insert` is `Header.Set`. An Authorizer
receives the same map and should compare tokens byte-wise, with a
constant-time compare for secrets, like `cmd/vod`. `Headers` is additive to the
public API; `Request` still implements `Default`. If moss puts `Handler`
behind its own HTTP server, it is responsible for the same fidelity points the
CLI wrapper handles: wire-order values, obs-text values, folded trailing spaces
(many parsers trim them), deleting `Host` before the Authorizer runs, and the
three `WireError` refusals.

Residual, recorded rather than fixed (transport pass):

- Size-refused bodies: Go's `closeWriteAndWait` sends a FIN and waits 500 ms
  before closing; hyper closes the socket. The complete response is written in
  both cases, but a client that keeps sending can see a reset from the port
  where Go's FIN arrives first.
- A non-UTF-8 `Access-Control-Request-Headers` is echoed into the response
  lossily (`Response.headers` is still `String`); the engine only reflects it
  on a preflight, and Go would echo the raw bytes.
- HTTP/1.0 connection reuse for an ordinary (non-`OPTIONS *`) request is
  hyper's decision, not `plan.keep_alive`'s. Go's `wantsHttp10KeepAlive` reads
  only the first `Connection` value: with `Connection: foo` then
  `Connection: keep-alive`, net/http closes and hyper keeps the connection
  open (no `Connection` header on either response; the next request is still
  parsed identically). The `OPTIONS *` stand-in does use Go's rule.
- The status-line phrase, `Date`/`Content-Length` on pre-handler errors, the
  512-header cap, absent `ReadHeaderTimeout`/`IdleTimeout`, IP-literal
  validation and response header order remain as listed below.

#### Review pass: chunked body framing and trailers (2026-11-15)

A second independent replay of raw heads against `go build ./cmd/vod`
(go1.26.2, same tree) found that the transport still forwarded chunked framing
*raw* to hyper. hyper's chunked parser is not net/http's, and two parsers that
disagree about where a body ends are a request-smuggling shape: hyper read the
next request's head as trailer data while the verdict queue had already moved
on, so the request after it was answered with the wrong path and credentials.
All cases below were measured against Go first (trailer matrix, size sweep
4080-8192, chunk-line extensions either side of 4096 bytes, excess overhead
at 60 and 300 chunks) and then replayed against the port.

- **Trailers are parsed by the transport, not by hyper.** net/http reads them
  with `textproto.ReadMIMEHeader` after `SeeUpcomingDoubleCRLF`; hyper refuses
  an obs-fold and a space before the colon, and does not treat a bare-LF blank
  line as the end at all. The transport now applies net/http's rules
  (`valid_trailer_fields`, `trailer_fields_end`, `find_trailer_end`) and hands
  hyper the empty trailer block. Before: a bare-LF trailer lost the
  pipelined requests after it (`0\r\nX-T: v\n\nGET /two` served only
  `/one`); obs-fold and `X-T : v` closed the connection where Go serves it
  (`Connection: close`, next request dropped); a 4097-byte trailer served the
  next request where Go refuses it.
- **The trailer's two boundaries are distinct.** `SeeUpcomingDoubleCRLF` is a
  DoS guard, not the end: a `\r\n\r\n` must end within Go's 4096-byte
  `bufio.Reader` before Go parses anything, but the field block itself ends at
  the first blank line, which may be a bare `\n` and may be earlier than that
  `\r\n\r\n` (in the replay, the guard was satisfied by the *next request's*
  head terminator). So the transport buffers until the guard passes, parses the
  block, and replays the bytes it buffered past the trailer back into the head
  parser. A bare-LF trailer with no following `\r\n\r\n` inside 4096 bytes
  (Go's `errTrailerEOF`/suspiciously long path) ends the read side like the
  other framing errors.
- **The 4096 boundary is exact.** A trailer block whose terminator ends at
  4096 bytes is accepted; 4097 is refused. Measured by sweeping a single
  padded field and by many small fields (the limit is the whole block).
- **Chunk-size lines are validated and canonicalised.** Go's `readChunkLine`
  requires CRLF with no other CR, at most 4096 bytes with the terminator,
  trims trailing OWS, cuts the extension at `;` *first*, then parses one to
  sixteen hex digits. So `5 ;x`, `5\t;x` and `0 ;x` are 400/close in Go (the
  cut leaves `5 `) while hyper accepts them and keeps the connection; a
  17-digit `00000000000000005` is Go's "http chunk length too large"; a bare
  LF is errata 7633. The transport now emits only `size\r\n`, so hyper frames
  the body from the same number net/http did. `5;x`, `5 ` and `0;x` stay
  accepted (canonical `5\r\n`, `0\r\n`).
- **The chunk footer is exactly CRLF.** Go reads two bytes with `io.ReadFull`
  and requires `\r\n`; the port now does the same instead of accepting any
  empty line, so a bare-LF footer is a framing error, not a body continuation.
- **`chunkedReader.excess` is ported.** 16 bytes of overhead per chunk plus
  twice its data are free; past 16 KiB of padding the body is refused
  (`chunked encoding contains too much non-data`). Measured: 60 chunks of one
  byte with 100-byte extensions pass, 300 fail — in both implementations at the
  same chunk.
- **A framing error is net/http's close, not a guess.** `Phase::Poisoned`
  drops the rest of the connection and ends the read side. hyper's body read
  fails, the service's `body_policy`/`drain_request_body` adds
  `Connection: close`, the engine's answer is still written, and nothing after
  the body is parsed as a request — which is exactly what Go does (its
  `closeAfterReply` is set while the response header is written, so the close
  header is present too). Verified for `Expect: 100-continue` and `OPTIONS *`
  bodies as well.
- **`Headers::from_iter` is `Header.Add`.** It used `insert`, so a collected
  `Authorization: Bearer first` + `Bearer second` kept only the last value and
  flipped the Authorizer's decision. Duplicates now stay in wire order and
  `get` returns the first, matching `Header.Get`; `insert` is still `Set`.
- **The `readRequest` header view is public.** The CLI's private
  `go_header_view` became `Headers::from_wire(http10, lines)` in `httpx`, with
  the mutation rules and the HTTP/1.0 `Transfer-Encoding` rule in its doc, so
  moss does not have to copy it. The CLI calls it.

Regression coverage: `transport::tests` (`d1_bare_lf_trailers_resync_at_the_next_request`,
`d2_obs_fold_trailer_is_accepted`, `d3_space_before_colon_in_trailer_name_is_accepted`,
`d4_trailer_terminal_must_end_within_4096_bytes`,
`trailer_guard_may_look_past_the_field_block`,
`chunk_size_lines_are_validated_and_reframed`,
`chunk_footer_must_be_crlf_and_overhead_is_bounded`,
`chunked_framing_is_split_independent` — the same input as one write, one byte
at a time, and split before every boundary), the CLI's
`trailer_and_chunk_framing_match_go` (raw socket, Go-measured rows including a
three-request pipeline after a bare-LF trailer), the library's
`httpx::headers::tests` and the out-of-module
`tests/consumer.rs::headers_from_wire_for_embedding`.

Residual, recorded rather than fixed:

- Trailer *fields* never reach the handler: net/http merges them into
  `Request.Trailer`, the library `Request` has no such view and the engine
  never reads one, so the reframed block is empty. A field Go accepts with a
  space before the colon could not be spelled in hyper's `HeaderMap` anyway. A
  trailer Go rejects is still rejected.
- hyper's own `CHUNKED_EXTENSIONS_LIMIT` is never reached because the
  canonical line drops extension text; only Go's 16 KiB excess rule applies.

### Trailer-header reserved keys, a linear guard, and a fallible `Headers::from_wire`

Three review findings from the framing pass, reproduced against net/http 1.26
with a raw-socket oracle before being fixed.

**`Trailer: Content-Length` (or `Trailer`, or `Transfer-Encoding`).** A chunked
request that names one of the three reserved fields in its request `Trailer`
header is `readTransfer`'s plain 400 — `400 Bad Request`, `Connection: close`,
no handler — because `fixTrailer` rejects it. Ordering matters: `readTransfer`
runs after `fixLength` and before `serve`'s version and `Host` checks. The
version/`Host` half is observable on the wire, because those errors have their
own codes and bodies; the `fixLength` half is not (both write the same bare
400), so it is pinned by the check's position rather than by a test.

| request | Go | port before | port now |
|---|---|---|---|
| `HTTP/2.0` + chunked + `Trailer: Content-Length` | 400 bare | 505 | 400 bare |
| HTTP/1.1, no `Host`, chunked + `Trailer: Content-Length` | 400 bare | `400 …: missing required Host header` | 400 bare |
| HTTP/0.9 + chunked + `Trailer: Trailer` | 505 | 505 | 505 |
| HTTP/1.0 + `Trailer: Content-Length` | 200, header kept | 200 | 200 |

`foreachHeaderElement` splits the value at commas, trims each element and skips
empties, on the *folded* value, so `Trailer: X-Ok,\r\n Content-Length` and a
second `Trailer` header are refused too. The rule lives once, in
`httpx::bad_trailer_key`, and both `transport::plan` and `Headers::from_wire`
call it. A non-chunked message is not an error and keeps the header
(go.dev/issue/27197); HTTP/1.0 and HTTP/0.9 ignore `Transfer-Encoding`
altogether, so neither is "chunked" and neither is checked.

**The trailer guard was quadratic.** `trailer_byte` rescanned the whole
prefix for `\r\n\r\n` on every byte. Go's `seeUpcomingDoubleCRLF` is **not**
quadratic, which an earlier revision of these notes claimed: it peeks 4, 5,
6 … bytes and calls `bytes.HasSuffix(buf, "\r\n\r\n")`, and `HasSuffix`
compares only the last four bytes, so the loop is linear in the peeked length
(`Peek` returns the buffer, it does not copy). The port now runs the same scan
as four bytes of KMP state (`trailer_guard`, one byte of work per input byte)
and then parses the field block once. Measured with a standalone cost model of
the two loops at `-O` (a 4 KiB trailer whose terminator never arrives, which
is the worst case — the guard has to scan to the 4096-byte limit):

| | 1 trailer | 1000 trailers |
|---|---|---|
| per-byte rescan (previous) | 8.1 ms | 8.8 s |
| KMP state (now) | 16 µs | 15.6 ms |

That is ~500× for the one request and ~560× in aggregate, and the bound is
unchanged: the match must end within 4096 bytes, the same window Go's 4096-byte
`bufio.Reader` gives its peek loop.

**`Headers::from_wire` now returns `Result<Headers, WireError>`.** It used to
silently collapse disagreeing `Content-Length` values (a request-smuggling
shape) and had no `fixPragmaCacheControl`. The three refusals are `fixLength`'s
disagreeing duplicates, `fixLength`'s unparsable value (empty, signed,
non-digit, over `MaxInt64`; checked even when the request is chunked, as Go
does), and `fixTrailer`'s reserved key. `WireError::status()` is 400 for all
three, and `Display` names the offending bytes for a log. The pragma rule is
net/http's: the **first** `Pragma` value must be exactly `no-cache`
(case-sensitive, byte-wise) and no `Cache-Control` of any kind may be present.
An embedder answers 400 with the body `400 Bad Request` and closes. The binary
is not affected in practice — `transport::plan` applies the same checks before
hyper sees a byte, so `library_request` cannot get an error behind it; the
conversion to `Result` there is the defensive path for a caller that supplies
its own front end.

Gates for this pass (no goldens, snapshots, corpus files, `*.go`,
`go.mod/go.sum` or `reference/` touched):

| Gate | Result |
|---|---|
| `VOD_TEST_CORPUS=… cargo test -q --workspace` | **613 library + 7 consumer + 53 CLI + 1 doc test, all green** (was 609/7/50/1) |
| raw-socket matrix, Go `vod` vs the port, same bytes | **26/26 rows identical** on status code, `Connection`, body and stream framing; the two differences are the recorded reason-phrase residual (`HTTP/1.1 400 Bad Request: missing required Host header` and the 505 detail) |
| differential vs Go (same tree, main-checkout corpus) | PASS 33/33 fixture × protocol, 0 allowances, 0 failures |

New tests: `httpx::headers` (`from_wire_applies_fix_pragma_cache_control`,
`from_wire_refuses_what_fix_length_refuses`,
`from_wire_refuses_a_reserved_trailer_key`, `wire_error_describes_the_refusal`),
`transport::tests` (`double_crlf_guard_matches_a_full_scan`,
`double_crlf_guard_is_linear`, `reserved_trailer_keys_are_refused_like_fix_trailer`),
the CLI raw-socket rows in `trailer_and_chunk_framing_match_go`, the
`library_request` pragma/`Trailer` assertions, and the consumer's
`WireError` case.

Residual, recorded rather than fixed:

- Trailer *fields* still never reach the handler (no `Request.Trailer`), so
  the three reserved-key refusals and the framing are what the header work can
  promise; a field Go accepts with a space before the colon could not be
  spelled in hyper's `HeaderMap` anyway.
- `Headers::from_wire` cannot express `Request.Host` (the promoted value) or
  `Request.Trailer`; an embedder that needs them reads them from its own front
  end.

Residual, recorded rather than fixed:

- net/http writes its pre-handler errors with `fmt.Fprintf(c.rwc, ...)`: no
  `Date`, no `Content-Length`, and a reason phrase that includes the detail
  (`HTTP/1.1 400 Bad Request: missing required Host header`). hyper has no
  custom-reason-phrase API and adds `Date`/`Content-Length` itself, so those
  responses differ in the status *line* and those two headers while the status
  code, body bytes and `Connection: close` match.
- Response bodies over Go's few-KiB sniff threshold are chunked in Go and
  `Content-Length`-framed here (hyper knows the body length). Body bytes and
  status match; header framing differs.
- A head under 1 MiB with more than 512 header lines is refused 431 where Go
  would accept it (see `max_headers` above).
- The *contents* of an absolute-form IP literal are not validated (`netip`
  parsing is not ported), so `GET http://[not-an-ip]/x` is served here and
  refused 400 by net/http.
- No `ReadHeaderTimeout`/`IdleTimeout`: `cmd/vod` sets 10s/60s on its
  `http.Server`, hyper's header timeout needs a `Timer` this binary does not
  install. The byte budget above still bounds memory; only the time bound is
  missing.
- Response header *order* still differs (hyper emits `Content-Length` before
  the engine's headers). The suites compare value-or-absence, never order.
- The wrapper is only in the binary. An embedder that puts `Handler` behind
  its own server gets that server's parsing and framing.

### Go's OS error text (`crates/vod/src/goos.rs`)

Go's `*os.PathError` prints its errno through `syscall.Errno.Error()`, a
platform table; Rust prints "Input/output error (os error 5)". `goos` now holds
Go 1.26's table for darwin and linux (generated from `src/syscall/zerrors_*.go`,
with the darwin-arm64 errno 106 and linux-arm64 errno 133 extras, and Go's
"errno N" fallback for gaps), and `io_error_text` falls back to Rust's text when
there is no errno (a synthesized `io::Error`, or a platform with no table).

Used where Go's text reaches a diagnostic: `DirFile::read_at` (the response
body of a real read failure), `Error::from_io` messages, and `New`'s content-root
`stat` failure, which now reads `vod: content root: stat /x: no such file or
directory` like Go instead of Rust's "(os error 2)". Tests:
`goos::tests` (common errnos, the fallback, the arch-specific rows, table sortedness),
`dirsource_tests::read_failure_reports_go_errno_text` (a directory used as a
read handle: Go's `read <path>: is a directory`), and
`api::engine_tests::new_reports_go_content_root_error`.

Still different, recorded honestly: Windows and other Unix platforms keep
Rust's text; transcode store errors are built without the operation and path
Go's `*os.PathError` carries; and network errors from `httpfile` keep Rust's
text where Go has `*url.Error`/`*net.OpError` texts (the URL is deliberately
never quoted, as in Go).

### Gates

| Gate | Result |
|---|---|
| `cargo test -q --workspace` with `VOD_TEST_CORPUS` | 613 library + 7 consumer + 53 CLI + 1 doc test, all green |
| differential vs Go (same tree, main-checkout corpus) | PASS 33/33 fixture × protocol, 0 allowances, 0 failures |
| raw-socket request-target/transport matrix vs Go | identical status, body, Content-Type and Connection on 29/29 reviewed cases (plus the OPTIONS body-bound rows and folded-head rows checked separately); the chunked-framing replay adds 55 trailer/chunk-shape cases and 4 byte-at-a-time variants, all identical |
| raw-socket trailer-header/pragma matrix vs Go (this pass) | 26/26 rows identical on status code, `Connection`, body and stream framing; two rows differ only in Go's detailed reason phrase, which hyper cannot spell |
| handler snapshots (790 cells) | PASS (inside the library suite) |

The full `vod-test`/reference/grammar/probe gates were not re-run in this pass
(no corpus in the worktree, and `tests/corpus` must not be created); the changes
touch the CLI front end, the errno text of diagnostics, the header contract of
the library and the trailer framing guard, none of which those suites exercise
beyond the handler responses that the snapshot and differential gates cover.

One environment note: the library suite with `VOD_TEST_REAL` flaked once on
`transcode::loopback::tests::test_close_closes_idle_connections` and
`transcode::ffargs::smoke_tests::smoke_audio_rendition` while a load test was
running in parallel; both pass on re-run and the whole 604-test suite passes
single-threaded. Neither test is touched by this pass (both need a real socket
or ffmpeg and are wall-clock sensitive).

## Test-exception pass: wiring, CLI, probe, store logs, concurrency (2026-11-15)

This pass audited the explicit "not ported" table against the current Go and
Rust trees and closed every item that has a portable counterpart. HEAD is
unchanged; nothing was committed or pushed.

Closed:

- **Init-cache wiring.** `api::engine::new_init_cache` is now `pub(crate)` and
  has faithful ports of `TestNewInitCacheMemoryOnly`, `TestNewInitCacheSQLiteTier`
  and `TestNewTranscodeInitCacheWiring`: cold miss, first-writer-wins, the
  created `vod_transcode_init` table (queried through `sqlite_master`), the
  pinned init surviving a new cache over the same database, and an engine with
  ffmpeg + IndexDB creating the table before the first request. The previous
  Rust test only built the engine and never asserted any of this.
- **Init-cache contract.** `initcache::tests::store_contract` runs the Go
  contract suite over memory, SQL/SQLite and tiered backends: miss, pin/get,
  first pin wins, caller-copy isolation, distinct keys, empty/oversized
  rejection and eight concurrent pins with exactly one winner.
  `initcache_sql::tests::schema_creation_migration_and_bad_config` now also
  asserts both tables, the `created_at` index and `schema_version = 1`, porting
  the remaining assertions of `TestNewSQLCreatesSchemaOnFirstUse`.
- **Close order.** `TestCloseClosesManagerBeforeSegmentCache` is ported with a
  real run: the end hook reads the segment cache while the manager closes, and
  the test pins one start/end per run, `reason=closed`, `Running == 0`, a
  positive cache size at the end event, and a marker-only work directory. Two
  `#[cfg(test)]` accessors expose the manager running count and segment cache.
  The final Go process-table scan (`assertNoFFmpegChildren`) is not portable to
  a harness that runs one process in parallel; see the accounting table.
- **CLI.** `cmd/vod`'s `transcodeOptions`, `openIndexDB` and the legacy-grammar
  middleware now have Rust helpers (`transcode_options`, `open_index_db`, and
  `library_request` applying the rewrite) and ports of `TestTranscodeOptions`,
  `TestOpenIndexDB` and `TestLegacyGrammarHandler`. `parse_args` uses the same
  helper, so the binary no longer resolves `-ffmpeg` twice. `Database::ping`
  gives `openIndexDB` its Go `db.Ping` step.
- **Probe oracles.** `probe_tests::probe_matches_ffprobe` runs ffprobe over the
  same fixture set as the committed probe goldens and compares codec name,
  dimensions, channels, sample rate, per-track duration (edit-list files
  excluded) and MKV format duration. `probe_meta_matches_ffprobe` ports the B1
  metadata oracle: title, writing app, global/per-stream tags, chapters,
  attachment names/MIME/sizes, attachment bytes, `ErrNotFound`, and the
  other-corpus Extra checks.
- **Store logging.** The transcode segment cache now emits Go's startup line
  (`transcode segments storage=… dir=… ram_backed=… cap_bytes=…`), the
  once-per-crossing over-cap warning, and the open/remove warnings. Tests port
  `TestStartupLogLine` (memory, RAM-backed disk, ordinary disk, injected statfs
  and cap) and `TestOverCapWhenAllReferenced`. The logger moved to
  `transcode::log::Logger`, re-exported as `transcode::session::Logger`; the
  store takes it through `Config.logger`, and `Engine` passes its logger down.
  Linux tmpfs/ramfs magic numbers set `ram_backed`; other platforms report
  false, as Go's non-Linux statfs does.
- **Real-ffmpeg smoke tests.** `transcode::ffargs::smoke_tests` now ports
  `TestSmokeSegmentsOnGrid` (TS segments on the 10+4N grid, first PTS and one
  keyframe) and `TestSmokeFMP4Uploads` (init uploaded first, identical init for
  a run started at K, `styp`/`moof` segment starts) using the loopback server
  as the input and upload endpoint.
- **Real hardware tests.** `hw::tests::test_real_backend` (VOD_HW) and
  `test_real_tone_map` (VOD_TONEMAP_FFMPEG/VOD_TONEMAP_DIR) are ported; they
  skip without the environment, like the Go tests.
- **Concurrency.** `httpx::race_tests::concurrent_ranged_requests` ports
  `TestConcurrentRangedRequests`: 32 workers x 25 iterations over duplicate and
  overlapping HLS-fMP4/DASH fragments and inits for an MP4 and an MKV, full
  MP4/MKV re-parses of shared bytes, and per-request MKV readers. Every body is
  compared by SHA-256 with its single-threaded baseline, and the cache is
  checked to return one asset per file.

Validation (quiet, corpus read-only from the main checkout):

- `cargo build -q -p vod -p vod-cli` clean apart from pre-existing warnings.
- `cargo fmt --all --check` clean.
- `VOD_TEST_CORPUS=<main checkout>/tests/corpus/files
  VOD_TEST_REAL=<main checkout>/tests/corpus/real/real_world_1min.mkv
  MP4_MUTANTS_DIR=/tmp/vod-rust-mutants cargo test -q --workspace` ->
  **627 library + 7 consumer + 56 CLI + 1 doc test, all passed** (was
  613/7/53/1). The concurrency test accounts for ~47 s of the 59 s library run.
- `VOD_TEST_GO_INDEX_DB` and `VOD_TEST_POSTGRES_DSN` were not supplied, so the
  external index-DB and Postgres branches stayed skipped. Gates 1-5 were not
  re-run; none of these changes alters a response body except the new store log
  lines (stderr), and the snapshot test inside the suite still passes.

Remaining exceptions are the table rows in "Go test accounting" plus the
`assertNoFFmpegChildren` half. The exact list is 7 fuzz targets, 2 nil-reference
halves, `TestHWStateOffIsSoftware`, the negative-duration rows, the nil
`MediaInfo` row, the nil/unknown-dialect SQL halves, `TestNewSQLPerDialect`,
`TestParseMemoryCeiling` and the two pprof tests. (Superseded: the seven fuzz
targets were ported in the fuzz/logging pass below, so only the remaining test
rows stand.)

Library/API impact for moss: `Options.logger` now also receives the segment
cache's startup/over-cap/warn lines (Go's `slog` contract); with no logger the
library now uses Go's `slog.Default()` behaviour (stderr at Info) — an earlier
pass here left it silent, fixed in "Fuzz harnesses and default-logger parity"
below. `Database::ping` is the one new public method. `new_init_cache` and the
two engine test accessors stay crate-private. No public type or hook changed.

## Fuzz harnesses and default-logger parity (2026-11-15)

This pass closes the last seven accounting rows (the fuzz targets) and the
documented logger difference. No response body, golden, corpus file, Go file,
`go.mod/go.sum` or `reference/` file was touched.

### Fuzz targets

`crates/vod/fuzz` is a separate cargo-fuzz workspace (excluded from the root
workspace, own lockfile) with:

- `src/lib.rs`: one check function per target, holding the Go assertions and
  the containment argument. Both the libFuzzer binaries and the smoke driver
  call these, so the two cannot drift.
- `fuzz_targets/fuzz_*.rs`: seven `libfuzzer-sys` targets named exactly like the
  Go targets (`FuzzMP4`, `FuzzMKV`, `FuzzMKVExtra`, `FuzzEBML`,
  `FuzzBuildASSFile`, `FuzzConverters`, `FuzzBuildPGSFile`).
- `seeds/<target>/`: the Go seeds as raw bytes. The MP4 and MKV corpus files
  were decoded from Go's `go test fuzz v1` text form (16, 3096, 4096, 11802,
  8192 and 65536 bytes); the EBML/converters/PGS/ASS seeds are the exact
  `f.Add` values, framed as documented in the README. `FuzzMKVExtra`'s three
  seeds were built by Go test code and never checked in; `generated_seeds`
  rebuilds the same three shapes (full file, no SeekHead, first half) with the
  Go `el`/`u`/`cat` helpers.
- `src/bin/fuzz_smoke.rs`: deterministic xorshift mutator over the same seeds
  for stable toolchains. It replays every seed unchanged first, then runs
  `VOD_FUZZ_ITERS` (default 20000) mutations per target, writes a failing input
  to `target/fuzz-failures/` and exits non-zero.

The properties are the Go ones, unchanged in substance:

| Target | Accepted error classes | Success invariants |
|---|---|---|
| `FuzzMP4` | `mp4.ERR_BAD_DATA`, `mp4.ERR_FRAGMENTED`, `media.ERR_NOT_THIS_FORMAT` | tracks <= `MAX_TRACK_COUNT`, every frame <= `MAX_FRAME_SIZE` |
| `FuzzMKV` | `mkv.ERR_BAD_DATA`, `mkv.ERR_BAD_REQUEST`, `ebml.ERR_BAD_DATA` | every frame size <= `MAX_FRAME_SIZE`; `offset+size` inside the input and inside `[read_offset, read_offset+frame_window.len())` |
| `FuzzMKVExtra` | never fails (Go `ReadExtra` is total) | attachment indexes in order and payload inside the file, <= 1000 attachments, <= 10000 chapters, SimpleTag nesting <= 8 |
| `FuzzEBML` | `ebml.ERR_BAD_DATA` | no other error class |
| `FuzzBuildASSFile` | never fails | output starts with `assHeader(codecPrivate)`, the default header is used for blank input, every event is `Dialogue: ` with >= 10 comma fields |
| `FuzzConverters` | never fails | converter returns a Doc and `segment_body` does not panic |
| `FuzzBuildPGSFile` | never fails | every record has `PG`, the clamped 90 kHz PTS, DTS 0, a size that fits, and consumed segment bytes <= block bytes |

One additive API was needed for the MKV window property: Go's `ParseAll`
returns `md` and the target reads `md.readOffset`/`md.FrameData()`.
`mkv::parse_all` deliberately keeps returning only tracks, so this pass adds
`mkv::parse_all_with_metadata` and `mkv::ParsedAll { tracks, read_offset,
frame_window }`. That is a new public type and function; nothing existing
changed, and no engine caller uses it.

Validation (bounded, quiet):

- `cargo fmt --check` clean in both workspaces (root and `crates/vod/fuzz`).
- Stable smoke, `VOD_FUZZ_ITERS=100000`: all 7 targets passed, 100000 mutations
  each after replaying every seed. Per target: MP4 0.14 s / 697k exec/s / max
  18645 B; MKV 0.30 s / 328k exec/s / max 75970 B; MKVExtra 0.10 s / 979k
  exec/s / max 561 B; EBML 0.05 s / 2.1M exec/s / max 104 B; ASS 0.16 s /
  632k exec/s / max 580 B; converters 0.18 s / 543k exec/s / max 209 B; PGS
  0.02 s / 4.7M exec/s / max 138 B.
- libFuzzer with the default AddressSanitizer build, `-runs=20000
  -max_len=262144` per target: all seven `Done 20000 runs` with no crash,
  timeout or leak report (FuzzMP4 was also run to 50000 runs with ASan). All
  runs started from the checked-in seed corpus copied to a scratch corpus
  directory (`crates/vod/fuzz/target/fuzz-corpus/<target>`).
- The stable smoke driver and libFuzzer both cover the same check functions;
  the smoke run is the reproducible one without nightly.

Remaining fuzz limitations: the Go fuzzers cover only these seven targets, so
the zlib/deflate paths still rely on the differential vectors above; libFuzzer
needs nightly and is not part of `cargo test`; the tuple targets use a fixed
framing because a Rust fuzz target takes one `&[u8]`. The seed gap was closed in
the 2026-11-15 pass: `FuzzMKVExtra`'s three seeds are now byte-for-byte the Go
`richFile` fixtures (see "Request and engine logging and fuzz-seed parity").

### Default logger

Go's `Options.Logger` is nil-safe by falling back to `slog.Default()`, which
writes Info+ text lines to stderr and drops Debug. The port's sink had treated
`None` as silence, so a library engine with no logger emitted nothing where Go
emitted the transcode/init-cache diagnostics.

- `transcode::log::Logger::default()` is now the Go default: Info/Warn/Error
  reach stderr, Debug is filtered. `Logger::discard()` remains the explicit
  silent sink (Go's discard handler).
- `api::new` resolves `Options.logger.unwrap_or_default()` once, so every
  `if let Some(logger)` path in the transcode stack (transcode-enabled line,
  init-cache tier lines, hook-panic warns, manager and segment-cache lines)
  uses the default when the embedder supplied none.
- `store::Config.logger == None` and `session::Config.logger == None` now
  resolve to the same default (`unwrap_or_default`), not to discard.
- `initcache_sql::Config` gained `logger: Option<Logger>` (Go's
  `SQLConfig.Logger`). It emits `initcache: delete expired init` and
  `initcache: corrupt init row` at Debug and `initcache: sweep after pin` at
  Warn, exactly where Go does.
- `initcache::Tiered` gained `with_logger` (Go's `NewTiered` logger argument).
  It emits `initcache: memory get` (Debug), `initcache: database get` (Warn)
  and the two pin fallback lines. `Tiered::new` keeps its two-argument shape
  and uses the default logger.
- `api::new` passes its resolved logger into both tiers.

Tradeoff, documented in the module: a custom sink still receives one
preformatted string (message, then attributes), so an embedder that parses the
level/message pair keeps its old contract. The *default* sink now formats the
line exactly like slog's TextHandler — `time=<RFC3339 millis> level=INFO
msg="transcode enabled" ffmpeg=8.1 …` — so the transcode-enabled and
init-cache-tier lines were split into a message plus `attr` pairs to match Go's
`logger.Info("transcode enabled", "ffmpeg", …)` calls. The one remaining
difference is the time zone: the default prints UTC, Go prints local time.

Tests added: `transcode::log::tests` (default drops Debug, emits the
time/level/msg shape, slog quoting and duration rules, custom sink sees all
levels, discard sees none),
`initcache_sql::tests::corrupt_rows_are_logged_at_debug`, and
`initcache::tests::tiered_logs_database_failures_and_falls_back` (memory debug,
database Warn, pin fallback, memory-only pin error).

### Remaining platform-only limitations

- The engine's *request* line, index read/encode/write warnings, subtitle drop
  warnings and the HEVC recovery warning were closed in the 2026-11-15 pass
  below. Go's "failed body write" case still has no Rust equivalent: the
  library assembles whole bodies in memory and writes nothing, so a transport
  that streams them (the dev binary's hyper front end) owns that Warn. The
  level mapping is ported whole for a transport that gains the path.
- Hook panics and transcode lines go to stderr by default; a long-running
  embedder that wants silence must opt into `Logger::discard()` (Go opts in by
  passing a discard logger too).
- libFuzzer/cargo-fuzz require a nightly toolchain; the stable smoke driver is
  the portable gate, but it is mutation-based rather than coverage-guided.
- Gates 1-5 were not re-run. No response body changed; the new lines are
  stderr only, and the snapshot test inside the library suite still passes.

Full suite with the main checkout's corpus, read-only:
`VOD_TEST_CORPUS=…/tests/corpus/files
VOD_TEST_REAL=…/tests/corpus/real/real_world_1min.mkv
MP4_MUTANTS_DIR=/tmp/vod-rust-mutants cargo test -q --workspace` ->
**631 library + 7 consumer + 56 CLI + 1 doc test, all passed** (was
627/7/56/1; the four new library tests are the logger, corrupt-row, tiered and
default-logger cases). One earlier workspace run failed `open_url_source`
(consumer) under the default 7-way parallel test threads with a transport
error/404 from its in-test HTTP server; it passed every serial run and passed in
the final full run. The test family is unchanged by this pass and the HTTP
source is untouched.

## Request and engine logging, slog shape, fuzz-seed parity (2026-11-15)

Closes the three items the previous handoff listed as "remaining platform-only"
(Go's request line, the engine's index and subtitle/HEVC warnings, and the
default logger's format), plus one further Go logger line found on review
(`loopback: serve`). No Go file, `go.mod/go.sum`, `reference/` file,
snapshot, golden or corpus byte was touched; the existing edit in progress was
preserved.

### What Go does, and what the port now does

- **Request line.** `server.ServeHTTP` calls `logRequest` after `emit` for
  every request whose route parsed (including authorizer denials, transcoding
  disabled, missing items and cancellations), and for a route-parse error with
  an empty ID/kind. It is one line, `msg="vod: request"`, with `method`, `id`,
  `kind`, `status`, `bytes`, `duration`, and `segment` when 1-based > 0,
  `range=true` when the request carried `Range`, `err` when the event carried
  one. `requestLevel`: 5xx Error, 4xx Info, a failed body write after a success
  status Warn, everything else (2xx/304) Debug. A status-0 event (client
  cancelled) gets no line; CORS preflight, a non-GET/HEAD method and an
  invalid request target never reach the route parser and get none either.
  The port's `Engine::handle_request` (the merged `server.ServeHTTP`) now
  emits exactly those lines through the engine's logger; `request_level` is
  ported whole, and the body-write Warn is unreachable because the library
  writes no body (see limitations).
- **Engine warnings.** Go's `httpx.Engine.SetLogger` covers `vod: index read
  failed` (only when the context is not already done), `vod: index encode
  failed` (skipping `ErrIndexUnsupported`), `vod: index write failed` (from the
  background save, `ok=false`), the three `vod: subtitle track dropped`
  reasons with their `limit`, and `vod: HEVC decoder configuration recovery
  failed`. All are Warn with the same attribute names (`id`, `err`, `track`,
  `reason`, `limit`, `error`). The port's `httpx::Engine` gained the same
  logger field and `set_logger`; `load_indexed` takes the Context for the
  read-failure guard, `load_file`/`load_container_tracks`/
  `extract_subtitle_docs`/`enrich_mkv_tracks` take the logger, and the
  subtitle byte-cap total now stops at the cap like Go's loop.
- **Loopback serve.** Go's `loopback.New(logger)` logs `loopback: serve` at
  Error when its `http.Server.Serve` returns. The port's
  `loopback::Server::new_with_logger` (used by `api::new`; `new()` keeps the
  default logger for tests) logs the same line for a failed listener
  conversion and for each accept error, with Go's 5 ms..1 s retry backoff.
  Difference: Go retries a *temporary* accept error through the std error log
  and returns (slog line) on a permanent one; the port has no std log and no
  portable temporary/permanent split, so every accept error is this Error line
  and the loop keeps serving.
- **Engine/logger wiring.** `api::new` resolves `Options.logger`
  (`unwrap_or_default`) once and calls `engine.set_logger`, exactly where Go
  calls `engine.SetLogger(logger)`; the request hook, load hook, transcode
  stack and index/subtitle lines therefore share one logger and a request is
  logged once.
- **Default format.** `Logger::default()` is now slog's TextHandler shape:
  `time=<RFC3339 millis> level=INFO msg=<slog-quoted> key=value …`. Empty,
  space/`=`/control/quote/non-UTF-8/Unicode-space values are quoted with
  `strconv.Quote` rules; a lone backslash is not quoted; ints, bools and
  durations are written bare; durations use `time.Duration.String`. Debug is
  still filtered. The transcode-enabled and init-cache-tier lines were split
  into a message plus attrs to match Go's field split, and every existing
  `err=`/`stderr=`/path attribute went through the shared quoting helpers.
  The one difference left is the time zone: the port prints UTC because the
  crate forbids `unsafe` and std has no local-zone API; on a UTC host the bytes
  match Go.
- **Custom sinks.** `Logger::new`'s `Fn(&str, &str)` contract is unchanged: a
  custom sink still receives `(LEVEL, "message attrs")`, unfiltered, and is
  never reformatted. Only the default sink splits message and attributes.

### Tests added

- `transcode::log::tests`: the default drops Debug and emits the
  time/level/msg shape; RFC3339 millis including leap day, epoch-1 and year 1;
  slog quoting (space, `=`, `"`, newline, tab, backslash, NBSP, invalid UTF-8,
  printable non-ASCII); attribute pairs; Go duration strings; custom sink
  contract; discard.
- `httpx::logging_tests` (ports of `internal/httpx/logging_test.go` and
  `internal/httpx/server/logging_test.go`): `request_level` mapping (including
  the write-error Warn), one line per request across master/index/segment/
  range/404/304 with the right levels, `kind`, `segment`, no path, an
  authorizer 500 at Error, one Warn per subtitle drop reason (cue cap,
  byte cap, unreadable payloads) and silence for empty/short/image tracks, the
  HEVC recovery Warn, and index read/write Warn through a failing store.
- `api::engine_tests`: ports of `TestWarnLevelPlaybackIsSilent` and
  `TestDebugLogsOneLinePerSegment` through `Options.logger`, plus
  `index_failures_reach_the_options_logger` (a closed SQLite index database
  makes the read and the queued write warn through `Options.logger`).

### Fuzz review against the Go targets and seeds

An independent pass over all seven harnesses found the property functions
faithful to the Go ones (`FuzzMP4` limits and error classes; `FuzzMKV` frame
size, file and window containment; `FuzzMKVExtra` caps, attachment order and
payload containment, SimpleTag depth; `FuzzEBML`'s six-spec table; the ASS
prefix/default-header/10-field checks; converter nil/`segment_body` totality;
PGS magic, clamped PTS, DTS 0, payload containment and consumed bytes), and the
MP4/MKV/EBML/ASS/converters/PGS seeds byte-exact against the checked-in corpus
and `f.Add` tuples (verified by decoding Go's `go test fuzz v1` files and
rebuilding the tuples).

One real omission was fixed: `FuzzMKVExtra`'s three in-code Go seeds were only
"the same shapes". The fuzz crate now ports the Go fixture helpers
(`testEBMLID`/`testEBMLUint`/`sizedEBML`/`fixed4`/`mkvBytes`/`testInfo`/
`testTracks`/`testCluster`/`simpleTag`/`testTags`/`testChapters`/
`attachedFile`/`testAttachments`/`richChildren`/`richFile`) and rebuilds the
three files byte-for-byte, including the two-pass SeekHead offsets. The
checked-in `seeds/FuzzMKVExtra/` files were regenerated (`fuzz_smoke
--write-seeds`), and a lib test pins them to the generator and asserts the
extras reader returns Go's `checkRichExtra` fixture (title, muxing/writing app,
two tags with the nested COMMENT>PARENT>CHILD chain, two chapters with the
German language and hidden second edition, cover.jpg 225 B and tiny.ttf
1024 B). A stricter-than-Go detail: the frame-index window check uses
`checked_add`, so an overflowing `Offset+Size` fails instead of wrapping past
the Go assertion.

Validation (bounded, quiet):

- `cargo fmt --all --check` clean in both workspaces.
- Fuzz, stable smoke `VOD_FUZZ_ITERS=100000`: all 7 targets passed after
  replaying every seed. MP4 4 seeds/0.15 s, MKV 2/0.32 s, MKVExtra 3/0.32 s
  (max input 5262 B, up from 561 B with the real fixtures), EBML 3/0.05 s, ASS
  3/0.18 s, converters 4/0.20 s, PGS 4/0.02 s.
- libFuzzer with the nightly default ASan build: `FuzzMKVExtra -runs=20000`
  and `-runs=5000` for each of the other six, `-max_len=262144`, all
  `Done N runs` with no crash, timeout or leak.
- `crates/vod/fuzz` `cargo test --lib`: the seed-parity test passes.

Full suite with the main checkout's corpus, read-only:
`VOD_TEST_CORPUS=…/tests/corpus/files
VOD_TEST_REAL=…/tests/corpus/real/real_world_1min.mkv
MP4_MUTANTS_DIR=/tmp/vod-rust-mutants cargo test -q --workspace` ->
**645 library + 7 consumer + 56 CLI + 1 doc test, all passed** (was
631/7/56/1; the new library tests are 7 `httpx::logging_tests`, 3 api logger
tests and the expanded `transcode::log` tests).

### Moss implications

- `Options.logger` now also receives the request line (Info for 4xx, Debug for
  2xx/304, Error for 5xx) and the engine's index/subtitle/HEVC Warns, matching
  Go's `slog` contract. A moss embedder that leaves `logger` unset will now see
  those lines on stderr; one that wants silence passes `Logger::discard()`.
- The default line grew a `time=` field and moved attributes out of the quoted
  message, so any scraper matching `msg="vod: request …"` must match
  `msg="vod: request"` plus `key=value` pairs. Custom sinks that wrap
  `slog.Logger` are untouched: they still get `(level, "message attrs")`.
- The request line is emitted by the library handler, so moss must not add a
  second request log of its own for the same handler.
- No response body, header, hook DTO or public type changed. New public
  surface: `httpx::Engine::set_logger`, `Logger::error`,
  `loopback::Server::new_with_logger`, and the
  `transcode::log` attribute/`text_value`/`duration_string` helpers.
  `httpx::load_file`, `load_container_tracks`, `extract_subtitle_docs` and
  `enrich_mkv_tracks` gained a logger/ID parameter (compile-time break for a
  direct caller of those crate-public helpers; the public `api` surface is
  unaffected).
- `cmd/vod` still injects its own `vod: level message` sink, so the binary's
  line format is unchanged by this pass; only the library default follows slog.

### Remaining gaps

- Go's failed-body-write request line (Warn after a success status) has no
  library equivalent: the handler returns a whole body and the transport
  writes it. A hyper front end that can report a write failure would call
  `request_level(status, true)` and log it itself.
- The loopback accept-error path keeps serving on a permanent error where Go
  would stop, and reports Go's temporary-error retries through the embedder's
  logger instead of the std error log (see above). Unreachable in normal
  operation; no test provokes it.
- The default log time is UTC, not the process's local zone (see above).
- `cmd/vod` ignores `-log-level` beyond validating it and formats its lines as
  `vod: info …`; that is pre-existing dev-binary behaviour, not the library's.
- The fuzz targets remain bounded by the smoke driver on stable; coverage-guided
  runs need nightly.

## CLI log level, local time, request-write timing, loopback accept errors (2026-11-15)

Closes the four gaps the previous section listed for logging: `cmd/vod`
ignored `-log-level` beyond validating it, the default log time was UTC, a
failed body write never produced Go's Warn request line, and a permanent
loopback accept error kept the accept loop alive. No Go file, `go.mod/go.sum`,
`reference/` file, snapshot, golden or corpus byte was touched.

### What Go does (verified against go1.26.2 source and a live binary)

`cmd/vod/main.go` builds two loggers: `log.New(os.Stderr, "vod: ",
log.LstdFlags|log.Lmicroseconds)` for startup/shutdown/fatal lines (no level,
always printed) and `slog.New(slog.NewTextHandler(os.Stderr, &slog.HandlerOptions{
Level: <parsed>}))` for everything `vod.New` logs. `parseLogLevel` maps
`debug|info|warn|error` (trimmed, case-folded) and `logger.Fatalf`s on anything
else (standard-log prefix, exit 1); flag errors stay flag's exit 2.
`slog`'s text time is `time.Now()` in `time.Local` with exactly three
fractional digits (`appendRFC3339Millis`: truncate to ms, add 100µs, drop the
4th digit), and `log.LstdFlags|Lmicroseconds` prints the local wall clock as
`2006/01/02 15:04:05.000000`.

`internal/httpx/server.ServeHTTP` logs its one request line after
`writeResponse`, so `duration` covers the write. `requestLevel` is 5xx Error,
4xx Info, a failed body write after a success status Warn, everything else
Debug; `logRequest` appends `err` from the event, which on the success path is
the failed `w.Write` error (a socket `*net.OpError` such as `write tcp
127.0.0.1:8080->127.0.0.1:60123: write: broken pipe`). HEAD and 304 have no
body write.

`net/http.Server.Serve` retries a *temporary* accept error
(`net.Error.Temporary`: EINTR, EMFILE, ENFILE, EAGAIN/EWOULDBLOCK/ETIMEDOUT,
and accept-time ECONNRESET/ECONNABORTED) with a 5 ms..1 s doubling backoff and
logs `http: Accept error: accept tcp <addr>: <err>; retrying in <backoff>`
through the server's `ErrorLog` (the standard logger). Any other accept error
ends `Serve`; `loopback.New`'s goroutine then logs `loopback: serve` at Error
with `err=<*net.OpError>` and stops accepting.

Measured side by side (TZ unset and TZ=UTC), the Go and Rust binaries now emit
the same shapes, e.g.:
`vod: 2026/11/15 15:27:34.947989 listening on http://127.0.0.1:18097 serving /tmp (segment 4000ms)`
and
`time=2026-11-15T15:27:35.952-05:00 level=INFO msg="vod: request" method=GET id=nope.mp4 kind=master status=404 bytes=26 duration=65.583µs err="failed to open \"nope.mp4\""`.

### What the port now does

- **Level.** `transcode::log::Level` (`Debug|Info|Warn|Error`, `parse`, `name`)
  and `Logger::text(level)` give the default TextHandler sink a threshold;
  `Logger::default()` is `Logger::text(Level::Info)` as before. `-log-level` is
  parsed after the flags (so flag errors keep exit 2), an unknown word is a
  standard-log `vod: <timestamp> -log-level "x": want …` line and exit 1, and
  the CLI passes `Logger::text(level)` to `vod.New`, exactly where Go passes
  the slog handler. Startup, shutdown, `-cache-validate`, index-DB, engine and
  listen failures use Go's standard-log shape (`std_log`), which the level does
  not filter (Go's `log.Logger` has no level).
- **Local zone.** `localtime` reads the TZif database the way Go's `time.Local`
  does: `/etc/localtime` for an empty `TZ`, a `TZ` path (leading `:` allowed),
  or `/usr/share/zoneinfo/<TZ>` then `/var/db/timezone/zoneinfo/<TZ>`; an
  unreadable/malformed/unknown zone falls back to UTC. It exposes
  `offset_seconds`, `civil_time` and `format_std_log_time`. The slog line now
  prints the process's offset (`Z` for zero), and the standard-log lines print
  the local wall clock. The zone is cached once per process, like `time.Local`.
- **Request line timing and failed writes.** `httpx::Engine::serve` is the
  handler without the line: it returns the response and the `RequestEvent` (or
  `None` for a pre-route answer). `httpx::log_request_line(logger, method,
  event, write_error)` writes Go's line, with `write_error` becoming the `err`
  attribute and the Warn level after a success status. `Handler::handle` keeps
  its old contract (`serve` + line). The CLI uses `Handler::serve`, wraps a
  non-empty GET/206/4xx/5xx body in `LoggedBody`, and logs when hyper releases
  the body — after its write attempt — so `duration` includes the write.
  `GoTargetStream` records the last socket `poll_write` error per connection in
  a cell that every response clears; `LoggedBody::drop` reads it, so a failed
  body write is Warn with `err="write: <io error>"`, and a clean write stays
  Debug/Info/Error. HEAD, 304, 204 and empty bodies are logged at service
  return (hyper never writes them). The old blanket `vod: connection error`
  line is gone: Go is silent for connection read/parse errors.
- **Loopback accept errors.** `accept_error` is Go's branch: a temporary
  error (portable `ErrorKind`s plus EMFILE/ENFILE on Unix) doubles 5 ms..1 s
  and logs `http: Accept error: accept tcp <addr>: <err>; retrying in <backoff>`
  at Error; a permanent one logs `loopback: serve` with Go's `accept tcp
  <addr>: <err>` text and ends the accept loop.
- **Secrets.** The line still carries only method/id/kind/status/bytes/
  duration/segment/range/err; a new integration test sends `?token=…` and
  `Authorization: Bearer …` and asserts neither reaches stderr.

### Tests added

- `localtime::tests`: v1 and v2 (64-bit block) TZif parsing, transition and
  pre-transition selection, DST/no-transition zones, malformed input, Go's
  standard-log timestamp shape at 0/+02:00/-05:30, and the civil-date round
  trip.
- `transcode::log::tests`: `Level::parse`/threshold table, offset formatting
  (UTC, +02:00, -05:30, day rollover), the process-zone assertion, and
  `text_line_matches_go_slog`: a `go run` program builds a fixed
  `slog.Record` in a +02:00 fixed zone and the port's line is asserted
  byte-identical (skips without a Go toolchain).
- `transcode::loopback::tests`: Go's temporary/permanent classification
  (including EMFILE/ENFILE) and the log/retry/stop behaviour of
  `accept_error`, including Go's message text and backoff.
- `httpx::logging_tests`: `serve` writes no line, `log_request_line` emits
  Debug for a clean 200 and Warn with `err` for a failed write.
- `crates/vod-cli/tests/log_level.rs` (end-to-end binary): `info` keeps the 404
  request line, `warn` and `error` drop it, the startup line survives every
  level; a query token and Authorization header never reach stderr; an unknown
  level exits 1 with the standard-log prefix.
- CLI unit tests: `parse_log_level` mapping and `writes_body`; a dropped
  `LoggedBody` logs Warn from a recorded write error and Debug otherwise.

Full suite with the main checkout's corpus, read-only:
`VOD_TEST_CORPUS=…/tests/corpus/files
VOD_TEST_REAL=…/tests/corpus/real/real_world_1min.mkv
MP4_MUTANTS_DIR=/tmp/vod-rust-mutants cargo test -q --workspace` ->
**657 library + 7 consumer + 58 CLI unit + 3 CLI integration + 1 doc test,
all passed** (was 645/7/56/1). `cargo fmt --all --check` clean; clippy reports
only pre-existing warnings.

### Moss implications

- New public names: `vod::transcode::log::Level` and `Logger::text(level)`
  (also reachable as `vod::transcode::session::Logger`), `vod::localtime`
  (`offset_seconds`, `civil_time`, `format_std_log_time`, `Zone::parse`),
  `httpx::Engine::serve`, `httpx::Handler::serve` and
  `httpx::log_request_line`. `Handler::handle`, `Options.logger` and the
  `(LEVEL, "message attrs")` custom-sink contract are unchanged.
- `api::Response` gains one public field, `fail_body: bool` (Go's `failBody`
  reports `0, err`, every other error page `len(err.Error())+1`). It is
  additive; a transport only needs it if it builds its own `RequestEvent`
  instead of using the completion, which it should not.
- `RequestCompletion` is `Send` (it can live in a transport's body future) and
  deliberately not `Clone`; the hook runs on the thread that completes or
  drops it, so it may be an I/O task thread.
- `serve` no longer logs and no longer takes the request line on itself; it
  returns a `RequestCompletion` that fires `OnRequest` **and** writes the line
  exactly once when the transport reports its write result (see the
  2026-11-15 completion section at the end of this file, which supersedes the
  old "call `log_request_line` yourself" advice). Never call
  `log_request_line` for a request that has a completion: that would log it
  twice.
- Log timestamps are now the process's local zone, not UTC. A scraper or test
  that compared `Z` timestamps must set `TZ=UTC` (the logger caches the zone on
  first use, as `time.Local` does).
- `-log-level` now has teeth: `warn`/`error` hide the Info 4xx and Debug
  2xx/304 request lines. Startup/shutdown lines are still unfiltered.
- The library's `Options.logger` still defaults to Info on stderr; moss that
  wants silence keeps passing `Logger::discard()`.

### Remaining gaps

- The failed-write `err` text is the port's `write: <io error>` (the binary
  prints `write: Broken pipe (os error 32)`), not Go's `*net.OpError`
  (`write tcp <local>-><remote>: …`). Level, status, attrs and the one-line
  rule match. On a failed write the binary reports `bytes=0` because hyper
  does not expose how many body bytes it accepted, where Go reports its partial
  `n`; an embedder that knows the count passes it to
  `WriteOutcome::failed(bytes, error)`.
- A failed write on a HEAD/304/204/empty response is reported by the completion
  as a plain whole write, because Go's `WriteHeader` has no result either. The
  binary therefore adds no Warn line for a failed head write.
- The temporary accept-error line goes through the embedder's slog logger
  (`msg="http: Accept error: …"`, level Error) where Go uses the standard
  logger (`ErrorLog`); the text and backoff match. A `TZ` POSIX rule string
  (`EST5EDT,M3.2.0,M11.1.0`) is not parsed, only zone files, so such a `TZ`
  falls back to UTC; Go parses the string. A version 3+ zone file's trailing
  POSIX rule is likewise not evaluated: timestamps past its last tabulated
  transition (beyond 2037 in the installed tables) keep the last offset.
- `-pprof` remains accepted and ignored (pprof is not ported), and the flag
  usage text is the short version, not `flag`'s generated list.
- An error page longer than net/http's 2048-byte pre-chunk buffer is framed
  differently: `http.Error` deletes `Content-Length`, then net/http buffers the
  page and, over 2048 bytes, sends `Transfer-Encoding: chunked` with no
  `Content-Length` (verified with a long missing ID: 2012-byte page ->
  `Content-Length: 2012`; 2062-byte page -> `chunked`). `Response` states the
  error page's `Content-Length` explicitly, so the binary frames it with
  `Content-Length` at every size. Same status, body and CORS/ETag headers;
  framing only, and pre-existing. Success responses are unaffected: Go sets
  `Content-Length` itself in `writeResponse`.
  **Fixed in the 2026-11-15 response-framing section at the end of this file**
  (the DTO no longer states it; the binary applies `chunkWriter`'s rule).

## The request hook after the write: `RequestCompletion` (2026-11-15)

Go fires `OnRequest` from `ServeHTTP` **after** the response was written
(`internal/httpx/server/server.go:147-246`, hook comment at `:51-54`), and the
same event feeds the one `vod: request` line (`:295-315`). The port fired it
inside `serve`, before the body existed on the wire, with the intended length
and the handler's duration. That made every hook consumer (moss's metrics,
debugging, watch-state heuristics) see timing and byte counts Go never reports
and could not report a failed write at all.

### What Go reports (measured, then replayed)

`emit(status, written, resp, err)` (`server.go:176-195`) is called on every
path, and `logRequest` uses the same event:

| Request | Go event |
|---|---|
| 200/206 GET, body fully written | status, `n` from `w.Write` (body length), `Err` nil |
| 200/206 GET, body write failed | status, `n` from `w.Write`, `Err` = the write error, line at **Warn** (`requestLevel`, `:279-293`) |
| 416 page | status 416, `len(ebody)` = 197, `Err` = `httpx.RangeNotSatisfiable()` ("requested range not satisfiable"); the write result is discarded (`:497`) |
| error page (4xx/5xx from `writeError`/`http.Error`) | status, `len(err.Error())+1`, `Err` = the handler's typed error; **the write result is discarded** (`http.Error` returns nothing) |
| HEAD 200 | status 200, **0** bytes, no error (`WriteHeader` only) |
| HEAD 404 | status 404, `len(err.Error())+1`, typed error (the error path never looks at the method) |
| authorizer denial | status, `len(http.StatusText(code))+1`, the authorizer error |
| `failBody` (payload read failed inside `writeResponse`) | the read error's status, **0** bytes, the read error; CORS header stays on the page, ETag removed |
| client cancelled before a response | status **0**, 0 bytes, `Err` = the context error, and `logRequest` writes **no line** (`:232-238`) |

`writeResponse` (`:464-530`) is the source of the success-side numbers;
`failBody` (`:535`) answers a body read that failed after those headers were
set, so its event is the error page's status and typed error with **0** bytes
(see the failBody section below for the measured headers).

### The port

- `httpx::Engine::serve` now returns `(Response, Option<RequestCompletion>)`.
  It builds the event exactly as before (status, id, kind, segment, range,
  window, intended bytes) but fires nothing. `None` still means net/http
  answered before the route parser (CORS preflight, non-GET/HEAD, malformed
  target).
- `RequestCompletion::complete()` is Go's whole-write result: `Written{bytes:
  intended}`. `complete_with(WriteOutcome)` takes `Written{bytes}`,
  `Failed{bytes, error}` (Go's `n, err`) or `Cancelled{error}` (status 0, no
  request line).
- Exactly once: `complete[_with]` consumes the value, and the `Drop` impl
  completes as `Cancelled(ERR_COMPLETION_DROPPED)` when the transport forgot,
  so `OnRequest` sees exactly one event per served request and a dropped
  completion is a cancelled request, never an invented success. The hook then
  runs under `catch_unwind` in the public API as before.
- The completion owns the request line as well as the hook: both come from one
  `emit`, so a transport cannot report the hook and the log differently. The
  line's `duration` is taken at completion, so it covers the write, and a
  `Failed` outcome on a success status logs at Warn with the write error.
- Go's error-page rule is followed: when the event already carries a handler
  error, the outcome is ignored (bytes stay as built, the typed error stays).
  HEAD/304/204 and any 0-byte success ignore it too, because Go's
  `WriteHeader` has no result.
- `Engine::handle_request` is `serve` + `complete()`: the in-memory caller
  takes the whole response, so the hook and the line fire once, immediately.
- A route that never parsed keeps Go's split: `serve` returns a hookless
  completion, so the line is written and `OnRequest` is **not** fired (Go's
  `ParseRoute` error path calls `logRequest` directly, `server.go:157-168`,
  with an event whose `Bytes` is left 0 — see the parse-failure section at the
  end of this file).
- `Handler::handle` and `Handler::serve` keep their shapes except that `serve`
  now returns the completion (`api::RequestCompletion`, `api::WriteOutcome`
  and `api::ERR_COMPLETION_DROPPED` are re-exported by `vod::api`).

Two Go-parity bugs surfaced while pinning this, both fixed:

- **416 had no typed error.** `httpx::range_not_satisfiable()` existed but the
  two 416 builders (`success_from_reader` and `generated_response`) left
  `status_error` unset, so the hook reported `Err` nil where Go reports
  `RangeNotSatisfiable`, and the line lacked `err="requested range not
  satisfiable"`. Both now set it; the 416 log line is Info with the error.
- **HEAD on an error page reported 0 bytes.** The event was built from the
  body *after* HEAD suppression, but Go's error path reports the page length
  regardless of method. `serve` now keeps the intended length across the HEAD
  clear for an event that carries a handler error.

### The binary

`crates/vod-cli` no longer keeps a pending log: `LoggedBody` holds the
completion. It records `poll_write` errors on the connection (as before) and
whether hyper took all of the body's bytes (`handed >= intended`), and on drop
reports:

- a recorded socket error: `Failed{0, "write: <io error>"}` (hyper exposes no
  partial count);
- all body bytes handed over: `Written{intended}` (Debug);
- otherwise: `Failed{0, "write: connection closed before the response body was
  written"}` (hyper accepted the frame but never the whole body, Warn).

Bodiless responses (HEAD, 304, 204, empty) complete at service return, exactly
where Go's `writeResponse` returns. A 4.8 MB segment with a client that reads
only the head and closes now produces the Warn line Go produces:
`status=200 bytes=0 err="write: Broken pipe (os error 32)"`.

Limitations (also in the handoff): on a failed write the binary reports
`bytes=0` where Go reports Go's partial `n` (the consumer oracle below shows
Go's 494741 on the same exchange), the err text is the io error rather than
Go's `*net.OpError`, and a failed *head* write at service return is invisible,
as it is to Go's `WriteHeader`.

### `failBody`: a failed attachment read (2026-11-15)

Go reads an attachment payload *inside* `writeResponse`
(`server.go:464-530`), after it has set `Content-Type`,
`Access-Control-Allow-Origin` and the ETag on `w.Header()`. A read that fails
there goes to `failBody` (`:535`): `w.Header().Del("ETag")`, then `writeError`,
whose `http.Error` result is discarded — the caller returns `(code, 0, err)`.
The page that reaches the client therefore keeps the CORS header `http.Error`
does not touch, loses the ETag, and carries no header the success path would
have set after the read (`Accept-Ranges`, `Content-Range`, `Content-Length` is
left to net/http). The event reports **0 bytes** and the read error.

Measured with a Go oracle (`crates/vod/tests/fail_body_semantics.rs`, below)
on `avc_aac_meta.mkv` (attachment 0, 225 bytes at offset 676):

| Request | Go |
|---|---|
| GET, payload read errors | 404, `failed to read at offset 676: read: attachment gone`, page 52 bytes, CORS kept, no ETag/Accept-Ranges, event `(404, 0, err)` |
| GET + `bytes=0-3`, same | identical (the 206 headers are set after the read) |
| GET + `bytes=224-` | 404, offset 900 in the text |
| GET, payload short (EOF) | 404, `attachment of "avc_aac_meta.mkv" is truncated`, same page shape, `(404, 0, err)` |
| HEAD, failing source | 200, no read at all, CORS + ETag + Accept-Ranges + Content-Length 225, `(200, 0, nil)` |
| GET + `If-None-Match: *` | 304 before any read, CORS + ETag, `(304, 0, nil)` |
| GET + unsatisfiable Range | 416 page with CORS (`RangeNotSatisfiable` event), as before |

The port read attachment bytes while building the response, so the failure was
a dispatch error: the page was rebuilt from scratch (no CORS), and the event
reported `len(page)` instead of 0. Both are now Go's:

- `success_from_reader` catches a failed payload read and answers
  `fail_body_response`: the error page `http.Error` would write, with the CORS
  header from the in-progress response kept and the ETag, Accept-Ranges,
  Content-Range removed. The status, body text and typed error were already
  right; they stay.
- `Response::fail_body` records Go's `(0, err)` result, and `serve` reports
  **0** bytes for it where every other error page reports
  `len(err.Error())+1`. `Response` is the public DTO, so this is a new public
  field (additive; it is documentation-only for a transport).
- Nothing changes for the dispatch error paths: a failure *before*
  `writeResponse` (`AttachmentPayload` not found, too large, no attachments)
  still answers a plain error page without CORS, which is what Go's
  `ServeHTTP` error branch does.

One more event-shape fix while checking the completion hooks: a
`WriteOutcome::Cancelled` now zeroes `start_ms`/`end_ms`. Go's only status-0
event is emitted with `resp == nil` (`emit(0, 0, nil, err)`), so it never
carries a media window, while the port was keeping the window of a response
that never reached the wire.

### Tests

- `httpx::server::tests::failed_body_read_answers_go_fail_body` (new): a
  failing payload read answers `fail_body_response` — 404, `http.Error`'s page,
  CORS kept, ETag/Accept-Ranges/Content-Range absent, `fail_body` set — for the
  200 and the 206 read, and HEAD still answers 200 without reading.
- `httpx::completion_tests` (10): nothing fires from `serve`; one event and one
  line after `complete`; partial `Failed{7}` reports 7 bytes and Warn; a
  `Cancelled` event has status 0, no line and **no media window**; HEAD and 304
  ignore the outcome; error pages keep their fields under a failed write; the
  416 page reports 197 bytes and its typed error; `duration` covers a 40 ms
  delay; `handle_request` completes once; a route that never parsed writes its
  line with 0 bytes and fires no hook; a dropped error page keeps its fields and
  line; a preflight/405/malformed target gets no completion and no line.
- `crates/vod/tests/fail_body_semantics.rs` (new integration test, Go oracle):
  a generated program with the public package probes the corpus for the
  attachment offset, then drives eleven requests through a `Source` whose
  payload reads fail (`error` and short-EOF modes) and a `ResponseWriter` this
  file controls. Each row prints status, event bytes, event error, the header
  contract's headers and the body hex; the Rust side runs the same table
  through `Handler::serve` + `complete_with(written(page))` and must match Go
  row by row — including the CORS header and `bytes=0` on the failBody rows,
  which is also the assertion that a transport cannot turn failBody into a
  success.
- `crates/vod/tests/hook_semantics.rs` (Go oracle): a generated program in a
  temporary module imports the public Go package, installs `Hooks.OnRequest`,
  and drives the same eight requests through a `ResponseWriter` this file
  controls (whole, failing, partial-at-7). It prints `(status, bytes, error)`
  per request and fails on a second event. The Rust side runs the same table
  through `Handler::serve` + `complete_with` and the rows must match exactly,
  including the 416 error text, the HEAD 404 length, and the error page that
  ignores a failed write.
- `crates/vod-cli/tests/hook_logs.rs` (raw sockets): starts the binary and
  `go build ./cmd/vod` over the corpus, sends a whole GET, a HEAD, a 404 and
  four large-segment requests whose client stops reading after the head, and
  compares the `vod: request` rows: status, level and bytes match Go exactly
  for the first three; each reset request has exactly one line with status 200
  and at least one of them fails its write on both implementations.
- `crates/vod/tests/consumer.rs::request_completion_for_embedding`: the
  out-of-module contract moss uses (nothing fires early; whole/HEAD/partial/
  404/dropped outcomes; five events for five requests), plus
  `request_completion_is_send` (the completion crosses into a transport's body
  future) and `panicking_request_hook_is_recovered_after_the_write` (a hook
  panic on the completion thread is logged and the request line still goes
  out).
- The CLI unit test for `LoggedBody` now maps a completion instead of a
  private log record.

Full workspace run with the main checkout's corpus, read-only:
`VOD_TEST_CORPUS=…/tests/corpus/files
VOD_TEST_REAL=…/tests/corpus/real/real_world_1min.mkv
MP4_MUTANTS_DIR=/tmp/vod-rust-mutants cargo test -q --workspace` ->
**668 library + 10 consumer + 1 hook-oracle + 1 failBody-oracle + 58 CLI unit +
1 raw-socket + 3 CLI integration + 1 doc test, all passed** (was
664/8/1/–/58/1/3/1). `cargo fmt --all --check` clean; clippy reports only
pre-existing warnings. The consumer `open_url_source` parallel flake did not
appear in this run.


## Response framing and header bytes against net/http (2026-11-15)

The last documented transport residual — Go sends `Transfer-Encoding: chunked`
for an error page over 2048 bytes where the port sent `Content-Length` — is
fixed, together with the header-order, `Date`, `OPTIONS *` and reason-phrase
differences found while measuring it. No Go file, `go.mod/go.sum`,
`reference/`, snapshot, golden or corpus byte was touched.

### What net/http actually does

`http.Error` deletes `Content-Length` (`net/http/server.go`), so the handler
header map has none; `chunkWriter.writeHeader` then decides the wire framing:

- A body that fits `bufferBeforeChunkingSize` (2048) is still in the
  `bufio.Writer` when `finishRequest` runs, and with `handlerDone` set
  net/http computes `Content-Length` from it — even for HEAD, when the page
  is non-empty (`(!isHEAD || len(p) > 0)`).
- A larger GET body passed through `chunkWriter.write` *inside* the handler,
  before `handlerDone`: HTTP/1.1 gets `Transfer-Encoding: chunked` (one chunk
  for `http.Error`'s single `fmt.Fprintln` write, `%x` lower-case size), and
  HTTP/1.0 is close-delimited with neither header.
- A HEAD page over the buffer was written through `chunkWriter` before
  `handlerDone` too, so it carries neither header.
- `WriteHeader` order is the sorted handler map first, then `extraHeader`:
  `Date`, `Content-Length`, `Content-Type`, `Connection`,
  `Transfer-Encoding`.

Measured against `go build ./cmd/vod` (go1.26.2, this tree) over raw sockets:
2012-byte page -> `Content-Length: 2012`; 2022 -> `Content-Length: 2022`;
2048 -> `Content-Length`; 2049 -> `chunked` (`801\r\n…\r\n0\r\n\r\n`); HEAD
2048 -> `Content-Length`, HEAD 2049 -> neither; HTTP/1.0 2049 -> neither,
raw body, close. Go's 416 phrase is `Requested Range Not Satisfiable`
(`http.StatusText`), hyper's canonical one is `Range Not Satisfiable`. The
pre-handler error path (`fmt.Fprintf(c.rwc, ...)`) writes its status line with
`StatusText: detail` in the reason phrase and no `Date`/`Content-Length`.

### What the port now does

- **The DTO carries Go's handler header map, not the wire framing.**
  `httpx::Response.headers` for an `http.Error` page no longer has
  `content-length`; the 416 page keeps the one Go's `writeResponse` sets, and
  success responses keep theirs. `Response`'s doc states the contract.
- **`go_framing` in `crates/vod-cli/src/main.rs`** is `chunkWriter`'s decision:
  `Explicit` (handler set a length), `Length(n)` (buffered page, HEAD
  included), `Streamed` (2048+ GET: unknown body length, so hyper chunks on
  1.1 and close-delimits on 1.0), `Empty` (HEAD over the buffer, 304/204/1xx).
  The binary inserts the `Content-Length` itself, after `Date`, so the header
  order matches `extraHeader`; `LoggedBody` reports an unknown `size_hint`
  only for the `Streamed` case.
- **`Date` is explicit.** `.auto_date_header(false)` for the connection and a
  `Date` on every handler response (and the 417 and `OPTIONS *`), formatted by
  the new `gotime::format_http_time` (`http.TimeFormat`, UTC). Go's
  early-error path gets none, so `protocol_response` adds none.
- **Reason phrases.** `httpx::status_text` (Go's `http.StatusText` for the
  engine's codes) is public and attached from the engine response as hyper's
  `ReasonPhrase` extension, so 416 is `Requested Range Not Satisfiable`.
  `Reject::reason()` carries the early-error phrases, including
  `Bad Request: missing required Host header` and the 505 detail; the 417 uses
  the plain `Expectation Failed`.
- **`OPTIONS *` header order.** `globalOptionsHandler` sets `Content-Length: 0`
  on the map, so it precedes `Date`/`Connection`. hyper re-adds a
  zero-length body's CL at the end, so the stand-in uses `NoDataBody`
  (`is_end_stream() == false`, exact size 0), which makes hyper see a length
  and write the header in place.
- **A HEAD error page's length.** `serve` clears the body for HEAD, so
  `RequestCompletion::intended_bytes()` (new, additive) exposes the response
  body's length **on the wire** — the page net/http buffered — and the binary
  uses it for the framing decision and the `Content-Length` value. It is not
  always the hook's byte count: a route that never parsed reports 0 there (see
  the 2026-11-15 parse-failure section at the end of this file).
- **`LoggedBody` must not report `is_end_stream()`.** Declaring end-of-stream
  made hyper drop the body right after the last frame, before the socket write
  that can fail, so `hook_logs` saw four full writes where Go saw four broken
  pipes. The trait default (false) keeps the body alive to the ordinary end
  path; `hook_logs` is green again.

### Tests

- `crates/vod-cli/tests/response_framing.rs` (new, raw sockets, Go oracle):
  14 engine rows compared byte-for-byte after normalising the `Date` value —
  small 404, page at 2048 and 2049 (GET, HEAD, HTTP/1.0), 200, 206, 304, 416,
  405, `OPTIONS *`, 417 — plus a two-request pipeline whose first response is
  chunked. Chunked rows compare decoded bodies, chunk boundaries and heads,
  and pin the one remaining byte difference (hyper's upper-case hex chunk
  size). Four pre-handler rows compare status line (phrase included), headers
  minus `Content-Length`, body and close, and assert hyper adds exactly one
  `Content-Length` where Go has none.
- `httpx::server::tests` now asserts an `http.Error` page carries no
  `Content-Length` (failBody and the non-UTF-8 message rows), and
  `response_policy_matches_go_server` (Go oracle, `VOD_TEST_GO_SERVER`) checks
  Go's wire CL against the page it built for GET rows while the DTO has none.
- `gotime::tests::format_http_time_matches_go_time_format` covers epoch, leap
  days, year 1, 2100 and sub-second truncation with Go-measured strings.
- `main.rs` unit tests pin `go_framing` at the buffer boundary, HEAD and
  bodiless statuses; `transport::tests` pin every `Reject::reason()`.

Full workspace with the main checkout's corpus, read-only:
`VOD_TEST_CORPUS=…/tests/corpus/files
VOD_TEST_REAL=…/tests/corpus/real/real_world_1min.mkv
MP4_MUTANTS_DIR=/tmp/vod-rust-mutants cargo test -q --workspace` ->
**669 library + 10 consumer + 1 hook-oracle + 1 failBody-oracle + 60 CLI unit +
1 response-framing + 3 CLI integration + 1 doc test, all passed** (was
668/10/1/1/58/–/3/1). `cargo fmt --all --check` clean. The consumer
`open_url_source` parallel flake appeared once (it passed on every rerun,
serial and parallel); nothing in this pass touches `httpfile`.

### Residual (precise)

- **Chunk-size case.** hyper formats chunk sizes with `{len:X}` (upper-case
  hex); Go's `%x` is lower-case. Sizes, boundaries, payload bytes, the CRLF
  footer and `0\r\n\r\n` are identical; only the hex digits' case differs. A
  fix needs hyper's encoder or a socket-level rewriter.
- **Pre-handler error framing.** Go writes `HTTP/1.1 <code> <phrase>\r\n
  Content-Type: …\r\nConnection: close\r\n\r\n<body>` with no
  `Content-Length`, delimited by close. hyper cannot close-delimit HTTP/1.1,
  so the port's answer carries one `Content-Length` line (status line,
  headers, body and close match otherwise). The CL is absent on the 417 (Go's
  path adds `Content-Length: 0` and `Date`, which the port now matches).
- `plain(500)` (a failed blocking task) is an invented in-process page; it
  carries a `Date` and a `Content-Length` like any handler answer.
- The `Date` value itself is per-response wall clock; no test compares it.

### Accurate partial-write accounting: feasibility (2026-11-15)

Go's event and Warn line carry the `n` from `ResponseWriter.Write`, i.e. the
body bytes the socket accepted before the error. The binary reports `bytes=0`
on a failed body write because hyper exposes no such count. Is an exact count
reachable?

- **No, not without owning response serialization.** `GoTargetStream`
  implements `AsyncWrite` for the whole connection, so its `poll_write` sees
  the encoded response head, hyper's chunk framing and (on a pipelined
  connection) later responses as one byte stream. It could count accepted
  bytes, but attributing them to the body requires parsing hyper's framing on
  the write side, across arbitrary `poll_write` splits, with chunked
  encoding, `Content-Length`, HEAD/304 and pipelining. That is a second
  response encoder whose job is to disagree with the first.
- **An approximation is possible but must not be called Go's `n`.** Counting
  every accepted byte after the last response head and subtracting a parsed
  chunk overhead would usually be right, but a partial head write, a chunk
  boundary or a connection error before the first body byte makes it wrong in
  exactly the cases the metric is for. "At least X bytes" or "0" is honest;
  a number that looks like Go's is not.
- **The correct seam already exists.** `WriteOutcome::failed(bytes, error)`
  takes the real count from a transport that has one, and `complete_with`
  passes it into `RequestEvent.bytes` unchanged. An embedder that writes the
  body itself (and therefore knows how many bytes its writer accepted) gets Go's
  event exactly; hyper's binary cannot, and records 0 rather than inventing a
  value. Only a hyper-internal per-body counter (not exposed in 1.12) or a
  custom response encoder would change that.

## Per-request cancellation, transcode disconnects, HEAD route errors (2026-11-15)

A review reproduced the one behaviour this pass closes: a client that goes
away while a transcoded segment is being produced. Go cancelled `r.Context()`,
the Manager's wait resolved with `context.Canceled`, `ServeHTTP` returned
without writing, the hook reported status 0 and no request line was written.
The port had no request context at all — `transcode_segment_body`, the
transcode master/index loads and the engine's `LoadAsset` calls hardcoded
`Context::background()`, so the same client got a `200` after the 30 s segment
timeout had elapsed and the body write failed. The HEAD half is separate: a
HEAD for a route `ParseRoute` rejects returned its `http.Error` page to an
embedder and reported `bytes=0` on the hook.

### What Go does (measured against go1.26.2 and a live binary)

- **The disconnect exists before the handler runs.** `conn.readRequest`
  finishes reading the request and calls `c.r.startBackgroundRead()`
  (`server.go:2060-2062`), which starts a goroutine blocked on
  `rwc.Read`. Any read error — EOF from a close *or a half-close*, or a reset —
  reaches `handleReadErrorLocked` → `cr.conn.cancelCtx()` (`:759-773`). The
  request context derives from the connection context, so the handler's
  `r.Context()` is done. `w.cancelCtx()` runs again after `ServeHTTP` returns
  (`:2075`). Since Go 1.11 a *byte* read into the background buffer is not a
  disconnect (a pipelined request), and the comment at `:706-728` records that
  a pipelined-then-closed client is instead caught on the next write.
- **The transcode handler turns that into no response at all.**
  `handleTranscodeSegment` passes `r.Context()` to `Manager.Segment`, and on
  error answers `emit(0, 0, nil, err)` when `errors.Is(err, r.Context().Err())`
  (`internal/httpx/server/transcode.go:217-227`). `emit` fires `OnRequest` with
  status 0; `logRequest` returns immediately for status 0 (`:295-297`).
  `TestTranscodeClientDisconnect` pins the recorder (no body, no
  `Content-Type`, status 0, the context error).
- **The wire answer is net/http's implicit 200.** A handler that returns
  without `WriteHeader` gets `finishRequest`'s `WriteHeader(StatusOK)` and an
  empty body, so a half-closed client that still reads observes
  `HTTP/1.1 200 OK`, `Date`, `Content-Length: 0`, `Connection: close`, no
  `Content-Type`. Measured identical on `go build ./cmd/vod` and the Rust
  binary with a fake ffmpeg that never uploads, twice (half-close and full
  close), one `transcode: ffmpeg started` line for both requests: the run
  survives its cancelled waiter.
- **The parse is detached, the lease is not.** `LoadAsset(ctx, id)` takes the
  lease and hands it to `context.AfterFunc(ctx, release)`; `openSource` opens
  with `context.WithCancel(context.WithoutCancel(ctx))`, so a cancelled request
  neither aborts a cold open nor its parse; `TranscodeOpener` calls
  `loadAssetLease(context.WithoutCancel(ctx), id)` for the same reason — a run's
  lease must outlive the request that started it (`engine.go:309-368,450-462`).
- **A HEAD route error reports the page on the wire, 0 bytes to the hook.**
  `ServeHTTP`'s parse-failure branch calls `s.logRequest` directly with a
  `RequestEvent{Status, Duration, Err}` it never fills in (`:157-168`) — there
  is no `emit` call on this path, so the hook sees nothing and the **line
  reports `bytes=0` for GET and HEAD**. net/http still frames and sends the
  `http.Error` page it buffered, so the wire has a `Content-Length` (and a HEAD
  has no body). A live Go oracle test pinned the 0 for both methods.

### The port

- **`httpx::Request::context`** is Go's `r.Context()`, with `context()` and a
  builder `with_context(ctx)`. `Context` implements `Default` as
  `context.Background()`, so *every existing construction site keeps compiling
  and means Go's no-request-context state*. `api` re-exports
  `Context`/`CancelFunc` and `Handler::serve`'s doc carries the contract and a
  doc test; `Context` and `CancelFunc` are `Send + Sync + Clone` (asserted), so
  a transport can hold the cancel handle on its own thread.
- **The engine observes it in Go's two places.** `serve` checks a dispatch
  error against `request.context.err()` and, when it matches, replaces the
  response with `Response::cancelled` (`status: 200`, no headers, no body,
  `status_error` = the context's error); the event becomes status 0, 0 bytes,
  no media window and the context error, and `log_request_line` suppresses the
  line. The hook still fires, as Go's `emit` does. `transcode_segment_body`
  takes the context and passes it to `Manager::init`/`Manager::segment` (whose
  waits already honoured a context, from the session port), and
  `attachment_response`, `dispatch_request` and `handle_transcode_route` load
  the asset with it. The parse stays detached because `open_source` and the
  flight wait never abort on cancellation, and the transcode opener now spells
  `open_ctx.without_cancel()` where it used to pass a hardcoded background.
- **The binary wires the disconnect.** `engine_response` builds a cancelable
  child per request, `serve`s on the blocking pool, aborts the watcher and
  cancels when the handler is done — net/http's `w.cancelCtx()` position.
  `watch_disconnect` is the background read: tokio has no `try_clone`, so
  `watch_clone` `dup(2)`s `stream.as_fd()` with `rustix::io::dup` (no std
  borrow, no `ManuallyDrop`), then `TcpStream::peek` waits for readability.
  `Ok(0)` (empty receive buffer plus FIN) and any socket error cancel the
  context; `Ok(n > 0)` (a pipelined request) returns without cancelling, like
  Go's `hasByte`. Nothing is consumed, so hyper keeps owning every byte.
- **An empty 200 keeps Go's header order.** hyper skips a `Content-Length` the
  handler set on a response with no body and appends its own after
  `Connection: close`, which moved the header. The no-body branch now uses the
  `NoDataBody` stand-in already used for `OPTIONS *` (known length 0,
  `is_end_stream() == false`), so the header is written in `extraHeader`
  position: `Date`, `Content-Length`, `Connection`.
- **The HEAD route error is fixed for embedders, without inventing event
  bytes.** `serve`'s parse-error branch clears the body for HEAD, so the DTO
  never carries a HEAD body, and the completion keeps the page length as its
  *wire* bytes (`intended_bytes()`) for framing. The hook event and the line
  report Go's **0** bytes — the first version of this fix put the page length
  in the event, which the live Go oracle disproved for GET as well as HEAD.

### Differences (recorded, not silent)

- **The lease is released by `Drop`, not by `context.AfterFunc`.** Go starts a
  timer on the request context that releases the lease the moment the context
  is done; the port's `AssetLease` is dropped when the request path returns,
  which for the cancelled wait is immediately after the Manager reports it.
  Reaching exact parity would need `tokio::spawn` on the request path, which
  panics outside a runtime — `Handler::handle` is a blocking API and must stay
  usable from a plain thread. The observable event, line and bytes are
  identical.
- **The background read is HTTP/1-only and connection-level.** The watcher
  peeks the TCP socket, so an HTTP/2 stream reset (a different connection-level
  lifetime) is not visible to it; an embedder serving HTTP/2 must cancel the
  request context from its own per-stream cancellation. The engine contract is
  the same either way (see "Moss impact").

### Tests

- `httpx::cancel_tests::transcode_wait_resolves_with_the_request_context`
  (new): a fake `proc::Starter` whose process never uploads and a real
  loopback, a 30 s Manager timeout, cancellation the instant the run exists.
  Asserts the wait returns in under 10 s (`< 10s` of a 30 s timeout — the
  waiter release, not the timeout), `Response::cancelled` with status 200, no
  header and no body, `intended_bytes() == 0`, exactly one hook event with
  status 0/0 bytes/no window/`context.Canceled`, no request line, and
  `Manager::running() == 1` afterwards.
- `httpx::cancel_tests::cancelled_context_does_not_abort_a_cold_parse` (new):
  a gated `Source`, cancelled while `Open` is in flight, still answers the
  master playlist with 200 and one line — Go's `WithoutCancel` behaviour.
- `httpx::server::tests::
  unparseable_route_reports_zero_event_bytes_and_its_page_on_the_wire` (was
  `head_of_an_unparseable_route_*`): the GET page length, the HEAD's empty body,
  no `Content-Length` in the DTO, `intended_bytes() == page length` for both,
  `bytes=0` on both lines, and no hook event. The live Go oracle in
  `vod-cli/tests/hook_logs.rs` pins the 0 bytes for GET and HEAD.
- `context::tests::context_and_cancel_func_cross_threads` (new): a clone
  cancelled from another thread is visible, a second cancel keeps the first
  error, and both types are `Send + Sync + Clone`.
- `vod-cli/tests/disconnect.rs` (new, live Go oracle): a fake ffmpeg script
  answers the four capability probes from a canned listing (no real ffmpeg
  needed) and sleeps for a playback job. Half-close → byte-identical head to
  `go build ./cmd/vod` after `Date` (`200`, `Content-Length: 0`,
  `Connection: close`), no body, released in under 8 s; full close → no request
  line; one request line total (the master); one `transcode: ffmpeg started`
  line, so neither implementation restarted the run.
- `vod-cli/tests/response_framing.rs` gained two oracle rows (`GET /nope` and
  `HEAD /nope`), so the HEAD page's `Content-Length` is pinned against Go over
  a socket.

### Gates (this tree, corpus from the main checkout, read-only)

`cargo fmt --all --check` clean; `VOD_TEST_CORPUS=…/tests/corpus/files
VOD_TEST_REAL=…/tests/corpus/real/real_world_1min.mkv
MP4_MUTANTS_DIR=/tmp/vod-rust-mutants cargo test -q --workspace` -> **673
library + 10 consumer + 1 hook-oracle + 1 failBody-oracle + 60 CLI unit + 6 CLI
integration (disconnect 1, hook-logs 1, log-level 3, response-framing 1) + 2
doc tests, all passed**. (`consumer::open_url_source`, the documented flake,
failed in two intermediate workspace runs and passed on every standalone
rerun and on the final full run; `httpfile` is untouched.) The background-read
trick, the empty-200 header order and the HEAD framing were also measured by
hand against the Go binary over raw sockets before they were pinned.

### Moss impact

- **Wire the context, then the rest is Go's.** moss's HTTP server must, per
  request, create `let (ctx, cancel) = Context::background().with_cancel();`,
  put `ctx` in `httpx::Request::context`, and call `cancel.cancel()` when the
  client goes away (and, as net/http does, once the handler is done). The
  engine then releases a transcode wait immediately, keeps the encoder run for
  the reaper, emits one status-0 hook event with the context's error and writes
  no request line. Nothing else in the request path changes behaviour: a
  cancelled client still gets its remux body if the bytes were already on their
  way, because the parse is detached exactly as in Go.
- **`Response::cancelled` is the flag, `status` stays 200.** Writing the
  response as it stands reproduces Go's implicit `200` + `Content-Length: 0`
  for a half-closed client; skipping the write is equally faithful on a dead
  socket. Do not invent a 499 or an error page: Go writes neither, and the
  hook event is already status 0.
- **Disconnect detection is the transport's, and the binary shows one way.**
  For hyper over HTTP/1, duplicate the socket (`rustix::io::dup` on
  `stream.as_fd()`, since tokio's `TcpStream` has no `try_clone`), register the
  duplicate, and `peek`: `Ok(0)` or an error means gone, a byte means stop
  watching. Under HTTP/2, cancel from the stream's own reset/body error
  instead; the engine contract does not change. Go's own limit applies:
  a pipelined request followed by a close is only noticed on the next write.
- **`RequestCompletion::intended_bytes()` is the wire body length.** If moss
  writes responses itself, a HEAD for an unparseable route must send the
  page's `Content-Length` and no body, and `Response.body` is empty for HEAD
  by design; the completion carries the length net/http frames. It is not the
  hook's byte count on a parse failure: Go's event and line report 0 there
  (see the parse-failure section at the end of this file).
- **`log_request_line` is unchanged but the rule is.** A status-0 event gets no
  line; moss's own request logging must skip it the same way, and must not
  report a cancelled request as a 200.

## Parse-failure event bytes, the blocking contract, wakeup investigation (2026-11-15)

### The bug: a route that never parsed reported the page length to the hook

The previous pass fixed a HEAD of an unparseable route by keeping the page
length in the *event's* `bytes`. That was wrong for the hook and the line, and
wrong for GET as well as HEAD. Go's `ServeHTTP` parse-failure branch
(`internal/httpx/server/server.go:157-168`) is:

```go
code := s.writeError(w, r, err)
s.logRequest(httpx.RequestEvent{
    Status:   code,
    Duration: time.Since(started),
    Err:      err,
}, r)
```

There is no `emit` call on this path: `emitRequest` (the `OnRequest` hook) is
never called because no item ID exists, and `RequestEvent.Bytes` is left at its
zero value, so `logRequest` writes `bytes=0`. net/http still frames and sends
the `http.Error` page it buffered (`Content-Length` for a page at or below
2048 bytes, no body for HEAD). Measured over raw sockets against
`go build ./cmd/vod` and the Rust binary: `GET /nope` and `HEAD /nope` each log
`level=INFO … status=404 bytes=0 … err="no location for \"/nope\""`, while the
wire answer is the 24-byte 404 page (HEAD: `Content-Length: 24` and no body).

**The fix separates the two numbers.** `RequestCompletion` now carries the
response's *wire* body length next to the `RequestEvent`:

- `RequestEvent.bytes` is what the hook and the line see (Go's event).
- `RequestCompletion::intended_bytes()` is the length the transport frames
  (the page net/http buffered, before HEAD suppression).

For a parsed route the two are the same up to the cases Go already
distinguishes (HEAD success 0/0, HEAD error page page/page, `failBody`
0/wire body length). For a parse failure the event is **0** and the wire length
is the page — for GET and HEAD alike. The comment in `serve`, the `event.rs`
doc, the `Handler::serve`/`Response` contract and the `main.rs` framing comment
now state that split instead of the old "Go reports the page length" claim.

### Tests

- `httpx::server::tests::
  unparseable_route_reports_zero_event_bytes_and_its_page_on_the_wire`
  (renamed from the HEAD-only test): GET and HEAD of `/nope`, the GET page
  length and the HEAD's empty body, no DTO `Content-Length`,
  `intended_bytes() == page length` for both, and `bytes=0` on **both** lines.
- `httpx::completion_tests` asserts `bytes=0` on the parse-failure line in both
  places it is exercised (immediate and dropped completion).
- `vod-cli/tests/hook_logs.rs` (live Go oracle) gained `GET /nope` and
  `HEAD /nope` rows: the five pre-reset rows are compared field-for-field
  (level, status, bytes, error) against `go build ./cmd/vod`, and both rows
  must say 0 bytes. This is the test that disproved the old claim.

### The blocking contract, written down

- `Handler::serve` and `Handler::handle` are **blocking** calls: they read the
  source, parse metadata on a cold open, and a transcoded segment waits on a
  condition variable for up to the 30 s segment timeout. Only the *write* is
  deferred to the completion. A Tokio adapter must call them through
  `spawn_blocking` (the binary's `serve_connection` does), never directly on an
  async worker, or a slow parse/transcode stalls the reactor thread. The doc on
  `Handler::serve` now says this, with the snippet moss should use.
- `Context::after_func` is `tokio::spawn`, not a goroutine: it **panics on a
  thread with no Tokio runtime**. `Handler::handle` must stay callable from a
  plain thread, which is why the engine releases its `AssetLease` with `Drop`
  rather than `after_func` (the notes' difference section). A `spawn_blocking`
  task does have the runtime in scope, so registering one there is fine. Go
  also fires the callback at the context *deadline*; this port's
  `with_timeout` only reports `err()`/`done()` once the deadline passes, so an
  `AfterFunc` on a timeout context does not run by itself. Two new tests pin
  both halves: `after_func_panics_without_a_runtime` and
  `after_func_is_callable_from_a_blocking_task`.

### Cancellation polling: investigated, measured, deliberately not replaced

> Superseded later the same day: the wait now wakes on cancellation. See
> "Cancellation wakeup implemented and the `open_url_source` flake" at the end
> of this file for the implementation, the numbers and the trade-offs.

The transcode waits poll the context: `Done::wait` (`session.rs:298`) and
`wait_changed` (`:1808`) wait on a `Condvar` with a 50 ms / 20 ms cap purely so
a context cancellation (or deadline) ends the wait. `context.AfterFunc` cannot
be the wakeup: it needs a runtime, and the blocking API must work without one.

Measured on this machine, corpus-backed, idle fake encoder, 12 cancels of a
segment wait (time from `cancel.cancel()` to `serve` returning):

| | min | median | avg | max |
|---|---|---|---|---|
| current polling | 0.37 ms | **15.8 ms** | 12.6 ms | 23.4 ms |
| condvar notify → wake (floor) | 0.02 ms | 0.18 ms | 0.42 ms | 4.6 ms |

The floor is lower, but the achievable win is ≤20 ms on a path where the client
is already gone, against a 30 s timeout: nothing else waits on the result. The
replacement is *possible* without a runtime — poll `CancellationToken::cancelled()`
(or a `Context::done()` future for a no-deadline context) with a custom
`Waker` whose `wake` sets a generation and `notify_all`s the Condvar, re-checking
that generation under the same mutex before `wait_timeout` so a wake between
the check and the wait is not lost (a bare `notify_all` before a wait is). Two
reasons it is not done here:

- **Deadlines.** `with_timeout` never cancels the token; `done()`'s deadline arm
  uses `tokio::time::sleep_until`, which panics off-runtime. A waker-only path
  still needs the timer bound, so the poll stays for deadline contexts anyway.
- **Risk vs. parity.** A hand-rolled waker with a lost-wakeup protocol in the
  hot transcode path is one more concurrency mechanism to audit, for a change
  no oracle can see (the event, line and bytes are identical). The current
  bound is deterministic and documented; revisit only if a real workload shows
  cancelled waits mattering.

### Gates

`cargo fmt --all --check` clean. Full workspace with the main checkout's
corpus, read-only: **675 library + 10 consumer + 1 hook-oracle + 1
failBody-oracle + 60 CLI unit + 1 hook-logs + 1 disconnect + 3 log-level + 1
response-framing + 2 doc tests, all passed** (was 673 library: the two
`after_func` tests are new; the renamed server test replaces its predecessor).
The known `consumer::open_url_source` flake failed once in a workspace run and
passed standalone and on the final run; nothing here touches `httpfile`.
`make -C tests ci-go` still cannot run in this worktree (no `tests/corpus`) and
vod-test was not re-run: no response body changed.

## Cancellation wakeup implemented and the `open_url_source` flake (2026-11-15)

Two independent pieces of work: the consumer test's parallel flake is root-caused
and fixed in the *test harness*, and the session's cancellation waits now wake on
`cancel()` instead of polling. No Go file, `go.mod/go.sum`, `reference/`,
snapshot, golden, corpus byte or public API was touched.

### The `consumer::open_url_source` flake: macOS non-blocking `accept`

The flake is real and reproducible: `open_url_source` failed **4/500** standalone
runs and **64/200** under eight `yes` processes, always inside the second half of
the test (the engine over `UrlSource`), with the engine logging
`failed to open "media.mp4"` or `failed to read at offset …: vod: http request
failed` and the test seeing 404 where it wants 200. Instrumenting the test server
(crate-private `serve_one`) showed the cause directly:

```
FILESERVER accepted Ok(127.0.0.1:57313)
FILESERVER read error: Os { code: 35, kind: WouldBlock, message: "Resource temporarily unavailable" }
```

`FileServer::new` sets the listener non-blocking so its accept loop can poll a
shutdown flag. **On macOS/BSD an accepted socket inherits `O_NONBLOCK`** (Linux
does not, which is why the same test never flaked on the Linux CI). `serve_one`
is written against blocking reads and writes, so:

- if the request head has not landed by the time the connection is accepted,
  `read` returns `EAGAIN` and the connection is closed with no response at all
  (the client sees a reset → `vod: http request failed: connection error`);
- if the head arrives, `write_all` of the 256 KiB read-ahead body can hit
  `EAGAIN` and truncate the response (the client sees an incomplete message →
  `vod: http request failed`).

The fix is `stream.set_nonblocking(false)` on the accepted stream before
`serve_one` runs, plus treating a transient `accept` error (EINTR,
ECONNABORTED) as retryable instead of breaking the accept loop, as Go's
`http.Server` does. (The transient-*accept-error* retry is also what the port's
loopback server does; it is not the same fix twice: the loopback server is
async hyper/tokio, never converts an accepted socket to blocking mode and
*wants* the inherited `O_NONBLOCK`, so only this blocking test server needed
`set_nonblocking(false)`.) The non-blocking
*listener* stays (the shutdown poll needs it) and no assertion changed. Nothing in `httpfile`,
`open_url` or the corpus was wrong; an earlier report blaming the corpus
`fs::read` was a misattribution — no `fs::read` failure reproduced in ~1,500
runs.

Evidence, same machine, same corpus:

| run | before the fix | after the fix |
|---|---|---|
| `open_url_source` standalone | 4/500 failed | **1000/1000 passed** |
| full `consumer` binary (10 tests, parallel) | 1/128 instrumented failed | **200/200 passed** |
| 8 concurrent workers × 120 standalone runs | — | **960/960 passed** |
| 200 standalone runs under 8× `yes` CPU load | **64 failures** (A/B binary) | **0 failures** |

The A/B pair was two builds of the same test binary (`cmp` differs only in the
fix); the old binary's failures are the same two messages above.

### The wakeup: `Context::on_done` and no polling

`Context` gained a crate-private runtime-free notification (there is no public
API change; `after_func`/`done()` still need a runtime):

- `Context::on_done(f)` registers `f` on the context **and every ancestor**,
  because token children inherit cancellation but plain callbacks do not.
  `cancel_with` sets the error, cancels the token, then drains the listener list
  and runs each callback **on the cancelling thread**. A registration that races
  a cancel is handled twice over: a callback that is drained runs once, and a
  registration arriving after the drain sees `is_done()` and runs inline — an
  `AtomicBool` makes the two racing paths one wakeup. The returned `DoneWatch`
  unregisters on drop.
- `Done::wait` and `wait_changed` register a callback that locks *the same
  mutex the waiter checks under* and `notify_all`s that condvar, then wait
  without a poll cap. The lost-wakeup argument is the mutex: a cancel that
  lands before the check is visible to `ctx.err()`; a cancel that lands after
  blocks on the mutex until `wait_timeout` has atomically registered the waiter,
  so its notify cannot be lost.
- **Deadlines are preserved exactly, and are deliberately not notifications.**
  The wait is bounded by `min(caller deadline, Context::deadline())`, which
  `child()` already merges with its ancestors, so a `with_timeout` request ends
  at its deadline without a timer thread; `Context::deadline()` is the
  crate-private accessor. `done()` still uses `tokio::time` for async callers.
- `Manager::close`'s waitgroup loses its pointless 20 ms cap: `wg_done` notifies
  the condvar on every decrement and the loop has nothing else to re-check; it
  now waits until the count is zero or the one-hour deadline.

Cost: one `Arc` + boxed closure + one mutex push/pop per context and ancestor per
blocked wait iteration, and one extra mutex lock per `cancel()` (empty list in
the common request case). `wait_changed` is entered once per run-state change, so
the allocation is dwarfed by the work that woke it.

### Measured: latency and CPU

Cancel → `segment()` return, corpus-backed, fake encoder, 20 samples per storage,
the same path the earlier pass measured at median 15.8 ms:

| storage | min | median | max |
|---|---|---|---|
| memory | 14.9 µs | **22.6 µs** | 189.7 µs |
| disk | 12.4 µs | **28.4 µs** | 912.3 µs |

That is ~500× lower at the median and it no longer depends on where the poll
interval happened to be; the max is scheduler noise, not a bound.

Idle CPU, 300 waiters sleeping 5 s in each storage (10 s of test wall time,
`/usr/bin/time -lp` on the same test binary), old polling vs new:

| build | user | sys |
|---|---|---|
| polling (50 ms / 20 ms caps) | 0.21–0.27 s | 2.25–3.54 s |
| wakeup | 0.04 s | 0.04–0.06 s |

The wakeup build's CPU is the test harness itself (300 thread spawns, temp
directories); the waits cost nothing while idle. Cancelling all 300 took
2.3–16.9 ms end-to-end including 300 channel receives in the test.

Go comparison, same shape as `internal/transcode/session/manager.go:653-712`
(each waiter selects on the run's changed channel, a per-request segment timer
and `ctx.Done()`), 300 goroutines, same 5 s × 2 rounds: **user 0.00 s, sys
0.00 s, cancel-all 0.57–0.66 ms**. The port is now the same class of wait — a
parked thread woken by the canceller — rather than a timer-driven re-check; the
remaining difference is Go's work-stealing scheduler versus 300 OS threads, not
the wakeup mechanism. (The Go number is a standalone program reproducing the
`select` shape, not the Go engine with ffmpeg; the mechanism is the one the
engine uses.)

### Tests (nothing weakened; two existing tests strengthened)

- `context::tests::{on_done_wakes_a_blocking_wait_without_a_runtime,
  on_done_follows_the_parent_chain_and_unregisters_on_drop,
  on_done_is_immediate_when_done_but_a_deadline_is_not_a_timer,
  on_done_registration_races_cancel_without_a_lost_wakeup}`: no runtime, exact
  once, parent chain, guard removal, inline fire when already done, and a
  20-round × 8-waiter barrier race where cancel lands between spawn and
  registration.
- `transcode::session_tests::test_cancel_wakes_a_segment_wait_without_polling`:
  twenty cancels, individually timed; at most two may exceed 8 ms. **Verified to
  fail on the old code** (20/20 slow, max 34.2 ms) and pass on the new one
  (medians above). It prints its min/median/max under `--nocapture`.
- `test_context_deadline_ends_a_segment_wait`: a 60 ms request context ends a
  30 s segment wait with `DeadlineExceeded`.
- `test_one_cancel_wakes_every_waiter`: sixteen requests on one run, one parent
  cancel; every waiter gets `Canceled` (a lost wakeup would sit out the 30 s
  timeout and fail the test).
- `test_cancel_before_the_wait_registers`: 50 rounds with cancel landing from
  0 µs to 1 ms after the request starts, covering the inline path.
- The consumer harness fix is covered by the stress evidence above; the test's
  assertions are unchanged.

### Residual

- A waiter still costs one stack thread; the wakeup does not change that (Go
  parks a goroutine).
- `on_done` runs on the cancelling thread, so a callback must be quick and must
  not take a lock the canceller may already hold. Both session callbacks only
  lock their own condvar mutex. It is crate-private on purpose: moss gets the
  benefit without a new public API to keep compatible.
- `Context::after_func` is unchanged and still needs a runtime; a blocking
  embedder continues to release resources with `Drop` (the `AssetLease`).
- Deadlines do not notify. The engine's own waits bound themselves with the
  crate-private `Context::deadline()`; an embedder outside the crate has no such
  accessor, so a hand-written blocking wait must poll `err()` or use
  `done()`/`after_func` with a runtime.

## Cancellation and shutdown review fixes (2026-11-15)

Follow-up pass on the review of the cancellation wakeup. Six findings (F1-F6)
are fixed; one inaccurate comment claim is corrected. Nothing here changes a
response byte or the public API. Every existing test assertion is kept except
one: the loopback close test's dial of the freed port, which was unsound and is
replaced by deterministic assertions on the server it created (F6).

### F1: `Manager::close` honours the caller's context

Go (`manager.go:620-647`) runs `m.wg.Wait()` in a goroutine and selects against
`ctx.Done()`. The port waited on its own counter with a hard-coded one-hour cap
and only consulted `ctx` afterwards, so a cancelled shutdown blocked for an
hour on a wedged supervisor (and `Harness::finish` would have hung the suite).
The wait is now `wg.wait(ctx.deadline(), ctx, |n| *n == 0)`: a `Context`
cancellation, a context deadline or the count reaching zero all end it, and a
`!drained` return is `ctx.err()` as in Go. Cancellation is delivered by the
same `on_done` callback the segment waits use, so nothing polls.

The engine side is wired the way Go's `Engine.Close` is
(`vod.go:552-557`): `httpx::engine::Engine::close(timeout)` now gives the
session Manager a `with_timeout` context of that same close timeout instead of
`Context::background()`. Before, the manager call had no bound at all, so the
engine's close timeout could not stop a wedged encoder; with `timeout = None`
(Go's "wait forever") a background context is still used. The manager's error
is not surfaced as Go's `vod: close transcode: <err>` — `Engine::close` still
returns only the cache/index timeout flag — which is recorded as residual below.

### F3: `close` stops and joins the idle reaper

Go closes `reapStop` and waits for `<-reapDone` before it waits on the
supervisors. The port used to close `reapDone` itself, which made the signal
mean "close was called", left the reaper thread running for up to
`ReapInterval`, and let a `reap()` overlap the caller's post-close work. The
reaper now parks on a `ReapControl` condvar (stopped under the same mutex that
guards the flag, so `close` cannot lose the wakeup), `close` signals it and
joins its `JoinHandle`, and the thread keeps no strong `Arc<Manager>` while
parked (a Manager dropped without `close` is still freed). Reaper shutdown no
longer costs one reap interval: `close` with a 600 s interval returns in
microseconds.

### F2: a child's deadline error survives a later ancestor cancel

`Context` records its first cause with the instant it happened (`Cause { at,
err }`) and `done_at()` picks the earliest of: its own recorded cause, its own
deadline, or the earliest ancestor cause. `cancel_with` only records a cause
that is not later than an ancestor's, and a deadline records the deadline
instant (what Go's timer would have fired at), not the moment it is noticed. So:

- parent cancel *after* the child's deadline → `DeadlineExceeded` (was
  `Canceled`), which is what Go's once-only `cancelCtx.cancel` keeps;
- parent cancel *before* the child's deadline → `Canceled`, even when read after
  the deadline, as Go's propagated error is the first event.

The only observable difference is error identity and text on the Go-shaped
error: hook `err` attributes, `httpfile`'s Canceled/TimedOut mapping and an
embedder's `errors.Is` checks. Never the wire.

### F4: one documented wait protocol instead of two copies

`Done::wait` and `wait_changed` were two hand-written copies of
register → bound → check → wait. They are now `Wake<T>` (`Mutex<T>` +
`Condvar`) plus `Wake::wait`, which also backs the `wg` supervisor count, and
the invariants are written down once in the `context` module docs:

1. `cancel_with` publishes the cause, drops that lock, cancels the token, drains
   the listener list **under its own lock**, drops that, then runs the callbacks
   — so no context lock is held while a callback runs and the waiter's lock
   order (predicate mutex → `Context::err`) is never reversed.
2. A waiter registers **before** it takes its predicate mutex. The callback
   locks that mutex, so a cancel that lands after the check blocks until
   `wait_timeout` has parked the waiter atomically (no lost wakeup); registering
   while already holding the mutex would self-deadlock, because `on_done` runs
   inline for an already-done context and `std::sync::Mutex` is not reentrant.
3. The drain and the inline path can both reach one registration; the `ran`
   flag makes that a single wakeup.
4. Dropping a `DoneWatch` only edits the listener vecs, so it may race a cancel
   (the callback may still run once).

### F5: the cancellation timing test measures the distribution

`test_cancel_wakes_a_segment_wait_without_polling` used "at most 2 of 20 samples
over 8 ms", which a scheduler spike can redden (a 17.6 ms maximum was seen under
load). It now asserts a **median** ≤ 6 ms plus at most 5 of 20 samples over
20 ms, and prints min/median/max. That still detects polling with room to spare:
median 21-22 µs measured here, while a 20 ms poll cap gives ~10 ms and the old
50 ms `Done::wait` cap ~25 ms. A/B against the old behaviour (registration
removed, 20 ms cap restored) failed at median **28.6 ms** on the first storage;
with the wakeup restored, medians are 22.1 µs (memory) and 21.3 µs (disk).

### F6: the loopback close flake is real, and it was the assertion

`loopback::tests::test_close_closes_idle_connections` failed intermittently
because of its last line, `connect_timeout(closed_addr)` must fail — an
assertion about machine-wide socket state, not about this server. Reproduced
here at **8/20 runs** of the transcode tests (170-250 ms of tests in parallel).
Instrumented: the connect succeeded to the freed port and was then reset
(`local 127.0.0.1:62418`, `peer 127.0.0.1:62407`, `ConnectionReset`, 0 bytes);
immediately afterwards nothing listened on that port, no other
`loopback::Server` had ever used it, and a concurrent `TcpListener::bind` of the
address succeeded. A listener therefore completed the handshake at connect time
and was gone by inspection: `close()` releases an ephemeral port that a parallel
test in the same process is handed immediately (macOS allocates ephemeral ports
in the same range, and its allocator reuses recently freed ports under
concurrent binds; sequential bind/close/connect never reproduced it in 100,000
tries).

The test now asserts what its name claims, deterministically, on the server it
created: the accepted keep-alive connection is idle, `close` closes it (the next
read is EOF, not a response or a timeout), the accept loop — the only owner of
the listening socket — has exited (`join` taken), the state is closed with no
entries, and `register` after close is refused. All previous assertions about
the server itself are kept; only the port-state dial is gone. 0/30 runs of the
transcode tests fail with the new test.

### Parity detail found while fixing the comment (loopback header bound)

Go sets `ReadHeaderTimeout: 10 * time.Second` and leaves read/write/idle at zero
(`loopback.go:88-91`, asserted by Go's `TestNoTimeoutsExceptHeader`). The port
inherited hyper's **30 s** default. It now sets `HEADER_READ_TIMEOUT` (10 s)
explicitly, with hyper-util's `TokioTimer` (hyper alone has no clock and panics
with "timeout set, but no timer set"). `test_no_timeouts_except_header` is no
longer a plain GET: it sends a request head in two pieces more than a second
apart and requires the 200, which fails if a shorter read/idle bound exists. The
10 s value itself cannot be read back from hyper, so it is a documented constant
used directly by the builder.

Two inaccurate comments are fixed: the loopback `Entry::conns` field comment
claimed the server's entries mutex guards it (true in Go, false here — it has
its own mutex, taken after entries, never under it), and this file's earlier
wording that `set_nonblocking(false)` was "the same call the loopback server
makes" is corrected above (the loopback server is async and keeps `O_NONBLOCK`).

### Tests added

- `context::tests::child_deadline_error_survives_a_later_parent_cancel`,
  `parent_cancel_before_the_deadline_stays_canceled` (the second also reads the
  child after its deadline, which pins the first-event ordering).
- `session_tests::test_close_stops_and_joins_the_reaper` (600 s reap interval,
  close must return in under 2 s, flag set, handle joined).
- `session_tests::test_close_honours_the_context_while_supervisors_run`: a
  wedged encoder (`FakeProc::set_stop_ignores`) whose `stop` is accepted but
  never exits, as a real ffmpeg that ignores SIGTERM. With a 60 ms context the
  close returns `DeadlineExceeded` after it, with the cancel handle
  `Canceled`; in both the run is still alive and was stopped, the supervisor
  count is still 1, and when the process is released afterwards the queued
  "end" arrives and the source is released.
- Loopback: the rewritten close test above and the slow-head header test.
- `httpx::cancel_tests::engine_close_bounds_the_manager_by_its_timeout`: a
  wedged encoder (`IdleStarter`/`IdleProc` in `wedged` mode) with a live run, a
  60 ms engine close timeout; close returns after it, with the run still alive,
  and the supervisor ends the run once the process is released. Verified to
  hang (>30 s, killed) with `Context::background()` wired into the manager call.

### Gates

`cargo fmt --all --check` clean. Full workspace with the main checkout's corpus
(read-only) and the mutant set: **688 library + 10 consumer + 1 hook-oracle + 1
failBody-oracle + 60 CLI unit + 1 hook-logs + 1 disconnect + 3 log-level + 1
response-framing + 2 doc (1 ignored), all passed** (was 683 library: two new
context tests, two new session tests, one new engine close test). Stress: `transcode::` 30/30 clean runs
after the loopback rewrite (8/20 failed before it), `context::` unchanged and
green, and the whole lib suite run twice. One `smoke_audio_rendition` failure
appeared in an early 20-run batch and not in the next 30; the same
real-ffmpeg-under-load flake is already recorded at the top of this file and the
code path is untouched.

### Residual

- A `close` with `Context::background()` still waits for every supervisor, as
  Go's `wg.Wait()` does. Shutdown paths should pass a bounded context (moss
  already has one) or a stuck ffmpeg holds the caller.
- `Context::err()` now walks the ancestor chain (one mutex per level) instead of
  two locks; chains are 1-3 deep and the walk allocates nothing.
- Deadlines still do not notify, so the crate-private `Context::deadline()`
  remains the way an internal blocking wait ends a `with_timeout` context.
- `Entry::conns` keeps its own mutex rather than Go's server-wide one; the lock
  order (entries → conns) is written on the field and in `acquire`.
- `httpx::engine::Engine::close` used to swallow the manager's close error: Go
  returns `vod: close transcode: <err>` when the transcode close fails even
  though the cache close succeeded, and the port's `bool` only reported the
  cache/index timeout. Closed in the next section (F2): `close_report`,
  `CloseError` and the public error text, with `close`'s `bool` unchanged.

## Lost wakeup, close-error precedence, event reentrancy (2026-11-15)

Three findings from the follow-up review. No Go file, `go.mod/go.sum`,
`reference/`, snapshot, golden or corpus byte was touched. One public method
changed shape (`TranscodeRuntime::close` now returns the manager's error) and the
public `Engine::close` can now return an error Go returns and the port dropped;
`httpx::Engine::close`'s `bool` and the `Context`/`Handler`/`CapabilitiesVersion`
surfaces are unchanged.

### F1: the stream waits lost a signal that landed during their predicate

Go snapshots the wakeup channel **under the manager mutex**
(`ch := r.s.changed` at `manager.go:691`, `init.go:142`, `run.go:183`), and every
state change that wakes a waiter also happens under that mutex (`signal` closes
and replaces the channel at `stream.go:98-101`, called from `supervise`,
`segmentDoneLocked` and the init upload). A change and its wakeup are therefore
one atomic step from a waiter's point of view: there is no window.

The port has no manager-wide mutex around run fields, so it uses a generation
counter instead: `signal` bumps it after publishing the state, and the waiter
passes a snapshot to `wait_changed`, whose ready predicate is "the generation
differs". `await_segment`, `await_init` and `await_final_upload` took that
snapshot **after** their predicate checks:

    if let Some(seg) = self.cache.open(hash, k) { ... }
    if ended { ... }
    let gen = r.s.generation();          // <- too late
    wait_changed(&r.s, gen, ...)

A signal landing between the last check and `generation()` is then already in
the snapshot: the state it published was missed (the checks ran before it), and
nothing bumps again, so the waiter parks until the deadline (30 s
`segment_timeout`, 2 s `exit_grace`) with the answer already published. It is the
classic lost wakeup, and unlike the cancellation one it is invisible to a timing
test that only measures a healthy path.

The snapshot is now taken at the **top of every iteration**, before any state the
signal covers, in all three waits. The invariant is written where it can be read
before the next copy is made: on `Stream::generation`, on `wait_changed` (which
also records why reading `gen` after the predicate loses the wakeup and why Go's
shape has no window), and on `Wake::wait` for the predicate rule.

A second invariant is now stated explicitly, because the obvious "fix" is wrong:
the predicate passed to `Wake::wait` may only read the generation. `signal` runs
with the manager `state` lock held (`supervise`, `segment_done_locked`), so a
predicate that took `state` or a run's `fields` while holding the generation's
mutex would close the cycle state → generation → state. Reading the generation
is a separate, short lock acquisition and never nests.

`await_final_upload` now returns `bool` (true = the run settled, false = the exit
grace ran out) so a test can assert *why* it returned instead of timing it. The
supervisor ignores it, exactly as before.

### The regression is deterministic, not scheduler-dependent

`WaitPoint::{Segment, Init, FinalUpload}` plus a test-only, thread-local
`wait_hooks` module fire inside the predicate → registration window. A test arms
a closure for one point, calls the wait on its own thread (the hook is
thread-local, so it cannot fire another test's waiter), and the closure publishes
the end state and signals — precisely the interleaving that used to be lost.
All three tests call the wait **on the test thread** (segment/init through
`Manager::segment`/`Manager::init`, final upload through a new
`test_await_final_upload` that runs the supervisor's wait on the caller), so a
single hook point covers each one.

The assertions are on the returned answer, never on elapsed time: `ERR_PAST_END`
for the segment, `ERR_CLOSED` for the init, `true` for the final upload — each
distinct from the deadline's `ERR_TIMEOUT`/`false`. A/B with the old ordering
(snapshot moved back after the predicate, hook kept) fails all three: they take
the 2 s segment deadline and the 50 ms exit grace. With the fix the same seven
tests (three new, plus the three pre-existing in their filters) pass in
0.15-0.18 s, 10/10 runs.

### F2: `Engine::close` reports the manager's error, with Go's precedence

Go's `Engine.Close` (`vod.go:551-571`):

1. if transcode is on: `e.hw.close()`, then `e.transcode.Close(ctx)` with a
   timeout context, keeping `transcodeErr`;
2. close the loopback listener and the segment cache, ignoring their errors;
3. `err := e.engine.CloseWithTimeout(e.closeTimeout)`; if it fails, return
   `fmt.Errorf("%w: %v", ErrCloseTimeout, err)` — **the cache/index timeout wins**;
4. only then, if `transcodeErr != nil`, return `vod: close transcode: <err>`.

The port kept step 1's order and timeout but dropped the error:
`TranscodeRuntime::close` discarded `Manager::close`'s `Result`, and
`httpx::Engine::close`'s `bool` only described the cache/index timeout, so a
shutdown that gave up on a wedged supervisor was silent at the CLI, and the
public `Engine::close` could never produce Go's `vod: close transcode: ...`.

`TranscodeRuntime::close(ctx) -> Option<Error>` now returns the manager's error
after the loopback/segment closes. `httpx::Engine::close_report(timeout)` returns
`Option<CloseError>` with Go's precedence (`TimedOut` first, then
`Transcode(err)`), and `Engine::close(timeout) -> bool` is a one-line wrapper over
it — `matches!(..., Some(CloseError::TimedOut))` — so its meaning, its callers and
every existing test are unchanged. The public layer maps it with a new
`api::engine::close_error`: `TimedOut` → the existing `close_timeout_error()`
("vod: close timeout: httpx: close timed out"), `Transcode(e)` →
`Error::wrap("vod: close transcode: <e>", &e)`, so `Error::is` still finds the
manager's error (Go's `%w`). The public `Engine::close` signature (`Result<()>`)
does not change.

**The cache/index "double budget" claim is not true, and nothing was changed for
it.** One deadline is computed before the cache close and reused for the index
writes (`Engine::close_report`; Go's `CloseWithTimeout` does the same:
`deadline := now.Add(d)` at entry, then `cache.closeAllUntil(deadline)` and
`waitGroupUntil(deadline)`). The cache spends part of the budget and the index
wait only gets what is left, so the two cannot sum to 2×`d`. A comment now states
that, so a future "fix" cannot silently double the close budget.

**Go's hardware close condition needs no change here.** Go calls
`e.hw.close()` only inside `if e.transcode != nil`, but in the port `api::Engine.hw`
is `Some` only when `new_transcode` built it (from `runtime.hw`), which happens
only when transcoding is configured and is immediately followed by
`set_transcode`. `hw.is_some()` therefore implies `transcode.is_some()`, and the
order (hardware, then manager) already matches.

The CLI now reports a close error at shutdown, as Go's `cmd/vod` does
(`logger.Printf("close: %v", err)` right before "stopped", `main.go:193-195`):
the line is emitted only when `close` fails, in the same `vod: <time> close: …`
shape, and it is not fatal. Before this, a shutdown that gave up on a wedged
encoder (a timeout) was exactly the silence the review described.

### Tests

- `session_tests::await_segment_keeps_a_signal_that_lands_before_its_registration`
  (both storages), `await_init_keeps_a_signal_that_lands_before_its_registration`,
  `await_final_upload_keeps_a_signal_that_lands_before_its_registration` — the F1
  regression, A/B'd against the old ordering.
- `httpx::cancel_tests::engine_close_reports_the_manager_error`: a run started
  directly on the manager (test-local source, wedged encoder) so the engine's
  metadata cache holds no lease; `close_report(60 ms)` returns
  `Transcode(DeadlineExceeded)`, `close`'s `bool` stays false, and the supervisor
  ends once the process is released. Fails with `close reported None` without the
  fix.
- `httpx::cancel_tests::engine_close_prefers_the_cache_timeout_over_the_manager_error`:
  the same rig plus an unreleased `load_asset` lease, so the cache cannot settle;
  the report is `TimedOut`, not the (also present) manager error — Go's step 3
  before step 4.
- `api::engine_tests::close_error_matches_go`: the text, the wrapped cause and
  the precedence of `close_error`, including `None`.
- `session_tests::on_event_may_call_running` — see F3.
- The CLI's `close: <err>` line has no oracle test: reaching it deterministically
  needs a shutdown that outlives a held lease or a wedged encoder, which the
  existing CLI tests deliberately do not build. Its shape is Go's line and it is
  emitted only on error, so the five CLI test binaries are unchanged.

### F3: `Config.on_event`'s reentrancy contract, and the reaper guard

Go documents the contract at `manager.go:134-137`: events arrive in order and
never concurrently; the callback runs with the Manager's lock released, so it may
call `Running`, but not `Segment` or `Close`. The port's `flush` already releases
the state lock before delivering (only the `deliver` slot is held, as in Go), but
the field carried no contract at all, so a reader could not tell what was safe.

I checked every `flush` call site (planning in `segment`/`init`, the segment
waiter's error branch, `supervise`'s end and `close`): none holds `state`, and no
other path reaches the sink. So this is documentation plus a pin, not a
behavioural bug: the field now states the ordering and the delivery guarantee,
names `running()` as allowed, and names `segment`/`init`/`close` as a deadlock.
`on_event_may_call_running` has the callback read `running()` from a helper
thread with a 1 s timeout, so a future regression (a delivery under the state
lock) fails in about a second with the observed values instead of hanging the
suite on the thread that owns the lock; A/B'd by holding `state` across the
callback, which fails with `[("start", None), ("end", None)]`.

The reaper guard is a real (if latent) lifetime bug, fixed:
`if let Some(join) = self.reap_join.lock().unwrap().take()` holds the
`MutexGuard` for the whole `if let` block in edition 2021 (temporary lifetime
extension in the scrutinee), so `Manager::close` joined the reaper while holding
`reap_join`. Nothing deadlocks today — the reaper thread never takes that mutex,
a second `close` returns at the `closed` flag before it, and there is no
`Drop for Manager` — but any future path that joins from there, or a concurrent
`test_reaper_joined`/join, would wait on an exit it cannot help with. The handle is
now taken out first and the join runs without the lock; no behaviour change is
observable.

### Gates

`cargo fmt --all --check` clean. Full workspace with the main checkout's corpus
(read-only), the real file and the mutant set:
`VOD_TEST_CORPUS=…/tests/corpus/files VOD_TEST_REAL=…/tests/corpus/real/real_world_1min.mkv MP4_MUTANTS_DIR=/tmp/vod-rust-mutants cargo test --workspace`
→ **695 library + 10 consumer + 1 failBody-oracle + 1 hook-oracle + 60 CLI unit +
1 disconnect + 1 hook-logs + 3 log-level + 1 response-framing + 2 doc (1
ignored), all passed** (was 688 library: the three F1 tests, one on_event test,
two engine-close tests and one `close_error` test). Run twice, both green, and a
third time after the CLI change, when the CLI binaries were unchanged (60 unit +
1 disconnect + 1 hook-logs + 3 log-level + 1 response-framing).
Focused: `transcode::` 156/156 three times; the seven new/changed tests 10/10
(0.15-0.18 s per run); `httpx::` 125/125.

### Residual

- A signal that lands *inside* one of the three waits' predicates is still only
  handled at the next iteration, which is correct but means a redundant wakeup;
  no latch is needed because the generation is monotonic.
- The segment/init waits still have no notification for a *deadline* (no timer
  thread in this port), so a deadline ends the wait by bounding `wait_timeout`.
- `CloseError::Transcode` is hard to observe end-to-end with a wedged encoder:
  that run holds a metadata lease, so the cache close times out too and Go's
  precedence reports `TimedOut` (as Go does). The test therefore starts the run
  on a test-local source; the public mapping is covered separately by
  `close_error_matches_go`.
- `TranscodeRuntime::close` changed from `-> ()` to `-> Option<Error>`. It is a
  statement-position call everywhere in the tree; only code that used its unit
  value would notice.
- `on_event` still panics through to its caller: the API layer wraps user hooks
  in `catch_unwind`, but a direct `session::Config` user that panics inside the
  callback drops the `deliver` slot by unwinding and poisons it. Go has no
  equivalent (a panic there kills the process). Not changed: swallowing a sink's
  panic is a policy decision, and the delivery contract above is what the port
  documents.

## CLI shutdown and Go flag usage (2026-11-15)

Two `cmd/vod`-level gaps closed, both verified against Go 1.26.2's source and a
live binary from this tree. No `*.go`, `go.mod/go.sum`, `reference/`, snapshot,
golden or corpus byte was touched.

### Shutdown: Go's fixed 10 s server drain

`cmd/vod/main.go:178-197` waits for SIGINT/SIGTERM, logs `shutting down`, then
calls `srv.Shutdown(ctx)` with `context.WithTimeout(context.Background(),
10*time.Second)`; on `context.DeadlineExceeded` it runs
`logger.Fatalf("shutdown: %v", err)`, which exits 1 **before** `engine.Close()`
and before `stopped`. `-close-timeout` is passed to `vod.New` and is the
engine's own close budget; it does not shorten `Shutdown`.

`http.Server.Shutdown` closes idle keep-alive connections immediately and waits
only for connections with a request in flight, so an idle browser tab does not
delay shutdown (measured: Go `exit=0` in 2 ms with a keep-alive connection open
and `-close-timeout 30s`).

The port used `min(-close-timeout, 10s)` and counted **every open connection**:

- with the default `-close-timeout 30s`, one idle keep-alive connection held
  shutdown for the full 10 s (measured 10.069 s before the fix);
- with `-close-timeout 50ms`, a request still in flight was abandoned after
  50 ms, the engine was closed and `stopped` printed, exit 0 — where Go waits
  10 s and exits 1 with `shutdown: context deadline exceeded` (measured Go
  10.051 s, exit 1, no `stopped`; old port 1.145 s, exit 0, `stopped`).

The fix follows the Go mechanisms directly:

- a server-wide `tokio::sync::watch<bool>`; each connection task selects on the
  hyper connection and the flag, and on the flag calls hyper's
  `graceful_shutdown()` — an idle connection closes at once, a response in
  flight finishes and then the connection closes;
- Go's `StateNew` grace (`closeIdleConns`, issue 22682): a connection accepted
  but with no request head read yet is not closed immediately; Go treats it as
  idle after five seconds and only then closes it. A per-connection
  "served a request" flag drives the same rule — a connection that has served
  one closes at once, a silent one waits out `STATE_NEW_GRACE` (5 s), and a
  request that starts during the wait releases it so the response can finish
  first;
- `Connections` (a live count plus `Notify`) waits for every connection task to
  end, bounded by `SHUTDOWN_DRAIN` (10 s). The wait takes the deadline as a
  parameter, which is the deterministic test seam; the binary always passes
  `SHUTDOWN_DRAIN`. `wait_for_new_connection_grace` takes its grace the same
  way (unit-tested at 60 ms).
- On expiry the binary logs `shutdown: context deadline exceeded` in the
  standard-log shape and calls `std::process::exit(1)`; `engine.close()` and
  `stopped` are skipped. A clean drain proceeds to `engine.close()`, logs Go's
  `close: %v` only on error, then `stopped`, exit 0.

The accept loop stops accepting (the listener is dropped) before the drain. A
request that completes inside the drain is not disturbed: the existing
`LoggedBody` completion and request line still fire after the body write.

### `-h`: Go's generated flag usage

`cmd/vod` uses the standard `flag` package, so `-h`/`-help`/`--help` print
`Usage of <os.Args[0]>:` plus `PrintDefaults` to stderr and exit **0**; a flag
error prints its message, then the same usage, and exits **2**. The port had a
two-line hand-written `usage:` blurb and exited 2 for `-h`.

`FLAGS` is now the flag table in `PrintDefaults` order (alphabetical), with each
flag's Go type name, usage text and non-zero `DefValue`; `usage()` reproduces
`UnquoteUsage` (including `auth-token`'s backquoted
`Authorization: Bearer <token>`), the `\n    \t` indentation, quoted string
defaults, and `(default 30s|2s|4000|"info")`. Compared byte-for-byte with
`go build ./cmd/vod`, both invoked with `argv[0]` `./vod`, for `-h`, `-help`,
`--help`, an undefined flag, an invalid uint, an invalid duration and a missing
value.

The parser now matches `flag`'s shape: one or two dashes, `-name=value`,
`-name value` for non-bools, a bool's implicit `true` and `=false`, `--`
terminating the list, parsing stopping at the first non-flag, base-0 integers
(`0x10`, `010`, `0b101`, `0o17`), `strconv.ParseBool` spellings, and Go's
messages (`flag provided but not defined: -x`, `flag needs an argument: -x`,
`invalid value "x" for flag -x: parse error|value out of range`; duration Set
errors are `parse error`, since `flag` discards `time.ParseDuration`'s detail).
`transcodeOptions` moved back to after flag parsing: a bad `-ffmpeg` is a
`logger.Fatalf` (standard-log line, exit 1) as in Go, not a flag error.

### Tests

- CLI unit (`cargo test -p vod-cli --bins`, 67): `usage_is_go_flag_defaults`
  (order, type names, backquote, defaults), `flag_errors_are_go_flag_messages`,
  `flags_parse_go_forms`, `base_zero_integers_match_flag`,
  `durations_match_go_parse_duration`,
  `connection_drain_is_bounded_and_woken_by_the_last_close` (40 ms timeout arm,
  then the zero-count arm, then a wake during the wait), and
  `new_connection_grace_is_go_state_new` (60 ms grace, then the served-request
  fast path, then a request arriving during the wait).
- `crates/vod-cli/tests/usage.rs`: the seven-row byte comparison with Go.
- `crates/vod-cli/tests/shutdown.rs`, real signals, Go oracle each:
  idle keep-alive + `-close-timeout 30s` -> exit 0, `stopped`, under 2 s;
  a 502 request that finishes inside the drain + `-close-timeout 50ms` ->
  response completes, exit 0, `stopped`; a request that outlives 10 s +
  `-close-timeout 50ms` -> exit 1, `shutdown: context deadline exceeded`, no
  `stopped`, no `close:`; a silent connection with no request ->
  exit 0 after Go's five-second `StateNew` grace (Rust 4.8 s, Go 5.8 s).
  The file is `#![cfg(unix)]`; its four cases are serialized by a test mutex
  (each owns servers and a fake encoder, and parallel startup made one read
  sporadic) and take ~37 s for both binaries. `Server::start` retries on a
  fresh port when a child exits during startup, so a free-port race cannot
  hand a test another test's server.

### Gates

`cargo fmt --all --check` clean. With the main checkout's corpus read-only:

    VOD_TEST_CORPUS=…/tests/corpus/files
    VOD_TEST_REAL=…/tests/corpus/real/real_world_1min.mkv
    MP4_MUTANTS_DIR=/tmp/vod-rust-mutants cargo test -q --workspace

-> **695 library + 10 consumer + 1 failBody + 1 hook + 67 CLI unit + 1 usage +
1 disconnect + 1 hook-logs + 3 log-level + 1 response-framing + 4 shutdown +
1 doc + 2 doc (1 ignored), all passed** (was 60 CLI unit; +7 unit tests, +1 usage
binary, +4 shutdown; the full CLI target takes ~42 s, the workspace 1:52.6).
`crates/vod-cli/tests/log_level.rs`'s `Server::start` got the same startup
retry (no assertion changed): one parallel run under load had a free-port race
hand it a shutting-down server and its first read panicked with a reset.

Latest end-gate record (unchanged by this CLI-only pass; carried forward from
the parent's run): 790 snapshot cells pass; differential 33/33 MP4
fixture-protocol rows, 18/18 MKV and 29 transcode, 0 allowances; vod-test v2
identical for both binaries at **1043 passed / 15 failed / 3 skipped / 16
xfailed** with the same 15 node ids (q1, six qx cells, q7, q10, q11, q12, q14,
q17, q18, browser table); legacy 924 / 15 / 124 / 14 on both; `probe_matrix.py
compare` 177 probes / 133 match / 44 differ / 0 error for both with the same 44
probe ids. Exact `make -C tests ci-go` remains blocked in this worktree because
it starts with `corpus-verify` and `tests/corpus` is absent and must not be
created; its Go-server targets were run directly from a corpus checkout and
pass (`MAKE_EXIT=0`, "ci: all reference-facing gates passed").

Latest performance (Apple M1 Pro, release Rust vs Go from the same tree, one
full HLS walk per client, 4 rounds; the shutdown path adds one watch branch per
connection, not per request):

| N | Go throughput | Go p50/p99 | Go RSS | Rust throughput | Rust p50/p99 | Rust RSS |
|---|---|---|---|---|---|---|
| 1 | 296 MB/s | 2.42/4.59 ms | 49 MiB | 680 MB/s | 1.02/3.25 ms | 45 MiB |
| 16 | 859 MB/s | 8.53/30.35 ms | 121 MiB | 1911 MB/s | 3.62/11.46 ms | 46 MiB |
| 128 | 1382 MB/s | 11.43/35.36 ms | 159 MiB | 1910 MB/s | 4.91/15.46 ms | 49 MiB |

Index benchmarks (same table as "Gates and performance (latest pass)"): encode
at or faster than Go (227/221/222/345/244/105/261 µs for the seven fixtures vs
311/317/318/477/338/198/336 µs), decode 0.4-0.6×, warm load 0.6-0.7× Go.

### Moss impact

None. This is `cmd/vod` only: `serve_connection`, `Connections` and the flag
table are private to the binary; the public `vod` API, `Engine`, wire bytes,
headers and log lines of a served request are unchanged. `-close-timeout` keeps
its existing engine meaning and the startup/close error lines keep their
existing shape.

### Residual

- `flag`'s base-0 integers with underscores (`1_000`) are not accepted (Go's
  `ParseInt`/`ParseUint` base 0 allows them); no documented invocation uses one.
- `time.ParseDuration` arithmetic is the port's existing `f64` form, not Go's
  exact integer/fraction split, so a value at the edge of int64 nanoseconds can
  round; the flag path hides the parse detail anyway (`parse error`).
- The fatal drain leaves the in-flight request and its ffmpeg process to process
  exit, exactly as Go's `os.Exit` does; no graceful engine close runs on that
  arm by design.
- The shutdown oracle is unix-only (SIGTERM via `/bin/kill`); the tracker itself
  is platform-independent.

## httpfile proxy environment (2026-11-16)

Go's `httpfile.Open` takes an `*http.Client`; a nil one is `http.DefaultClient`,
and any client with a nil `Transport` (`&http.Client{}` included) uses
`http.DefaultTransport`, whose `Proxy` is `http.ProxyFromEnvironment`. So every
default-configured client reads the proxy environment. The Go behaviour is
`net/http/transport.go:966-974` plus its vendored
`golang.org/x/net/http/httpproxy` (Go 1.26).

`crates/vod/src/source/httpfile/proxy.rs` ports that decision layer; `HttpClient`
installs it as a `reqwest::Proxy::custom` closure, so reqwest supplies only the
transport (absolute-form forwarding for `http`, `CONNECT` for `https`) and the
decision stays ours.

### Go behaviour ported

- `HTTP_PROXY`/`http_proxy`, `HTTPS_PROXY`/`https_proxy`,
  `NO_PROXY`/`no_proxy`: the first **non-empty** of each pair wins (`getEnvAny`).
  `CGI = REQUEST_METHOD != ""`.
- The environment is read **once per process** (`http.envProxyOnce`), on the
  first proxy lookup. A variable set afterwards has no effect for the life of
  the process. `proxy::config()` is the same `LazyLock` snapshot, first touched
  by the first `HttpFile::request`, not by `HttpClient::new`.
- An `https` request uses `HTTPS_PROXY` only. Go 1.26 has **no** fallback to
  `HTTP_PROXY` (the `transport.go` doc comment no longer says otherwise). An
  `http` request never uses `HTTPS_PROXY`; any other scheme gets no proxy.
- `localhost` and loopback addresses (127.0.0.0/8, ::1) bypass the proxy
  before `NO_PROXY` is consulted. Go's `IP.IsLoopback` applies `To4` first, so
  an IPv4-mapped IPv6 address such as `::ffff:127.0.0.1` is loopback too; the
  port normalizes mapped addresses before the test.
- `NO_PROXY` grammar, all case-insensitive and whitespace-trimmed: `*`; an IP
  with optional port; a CIDR (IPv4 or IPv6); a domain with an optional port and
  optional leading dot; a `*.domain` prefix. A bare name matches the name and
  its subdomains, a leading dot only the subdomains. A bracketed IPv6
  **without** a port is (as in Go) a domain entry, never an address. IP
  equality and `IPNet.Contains` follow Go's byte-length rules: an IPv4 address
  equals its `::ffff:` mapped form, and a CIDR is an IPv4 range only when its
  *masked* network is still IPv4-mapped. `::/0`, `::ffff:0:0/90` and
  `::ffff:0:0/95` therefore do not contain IPv4 or mapped addresses;
  `::ffff:0:0/96` (and longer prefixes on a mapped network) do. A CIDR prefix
  must be ASCII digits only — leading zeros are accepted, a sign, space,
  trailing junk or an out-of-range value makes the entry malformed and it is
  ignored.
- CGI (Issue 16405): when `REQUEST_METHOD` is set and the request is `http`
  with `HTTP_PROXY` set, the proxy function returns an error instead of using
  an attacker-controllable proxy. `httpfile`'s `transportError` drops that
  text, so the observable result is `vod: http request failed`. `HTTPS_PROXY`
  is not refused.
- Proxy URL parsing (`httpproxy.parseProxy` + `config.init`) is a local port of
  Go's `net/url.Parse`, not the URL crate's WHATWG parser. The first parse is
  tried; if it fails, or its scheme or its host is empty, `http://` + value is
  parsed and its result is used **even when hostless**. If both fail,
  `config.init` ignores the value and the client connects **directly**. If the
  first parse succeeded, its result is kept even when it cannot dial. Host and
  path/opaque escaping are contextual: an opaque `scheme:rest` is not
  unescaped, a query is not validated, a fragment and a path are, and a host
  accepts only non-ASCII percent escapes (plus `%25` for an IPv6 zone) and the
  RFC 3986 reg-name set. The port is `:` + digits only, not range-checked. A
  value starting with `//` or `/` therefore becomes hostless in the prefixed
  parse even when the first parse found a host, and `http:///h` retries as
  `http://http:///h`, whose authority is `http:` (proxy host `http`).
- Proxy schemes: Go's transport special-cases `socks5` and `socks5h` only.
  Both send the **host name** to the proxy (`socks5` is documented to behave
  like `socks5h`), so DNS happens at the proxy. Every other scheme — `socks4`,
  `socks4a`, `ftp`, … — is a plain HTTP proxy: plain TCP, absolute-form
  requests, `CONNECT` for https targets. Such a scheme has no default port in
  Go (`http`, `https`, `socks5`, `socks5h` do), so without an explicit port the
  dial fails. reqwest supports only http/https/socks URLs, so the port
  normalizes `socks5`/`socks5h` to `socks5h` and rebuilds every other scheme as
  an HTTP proxy with the port Go would have dialled.
- SOCKS username/password (from the proxy URL's userinfo, percent-decoded) is
  sent during the SOCKS handshake, not as `Proxy-Authorization`. A SOCKS URL
  with an entirely empty userinfo (`socks5://@proxy`) is the one case the URL
  type cannot carry: Go offers username/password authentication with empty
  strings, this build offers none. A proxy that requires authentication with
  empty credentials would reject the handshake; no test asserts the difference.
- HTTP proxy userinfo becomes `Proxy-Authorization: Basic …`
  (percent-decoded) on the hop to the proxy only — the absolute-form forward
  request, or the `CONNECT` request — exactly where Go puts it
  (`pconn.mutateHeaderFunc` and the CONNECT headers); it is never a header of a
  request to the origin. An empty userinfo (`http://@proxy`, `http://:@proxy`)
  is present in Go and sends `Basic Og==`. The URL type cannot carry empty
  credentials, so the client registers a custom transport proxy that matches
  only those decisions and carries `basic_auth("", "")`; reqwest then writes
  `Basic Og==` on the matched proxy hop (forward request *and* `CONNECT`) and
  nowhere else. No proxy header is ever set on an origin request.
- `Stats.Requests` still counts a request whose proxy decision refuses it: Go
  calls `f.requests.Add(1)` before `client.Do`.
- IDNA: Go's `canonicalAddr` and `NO_PROXY` domain entries both use
  `idna.Lookup.ToASCII` (non-transitional UTS #46, so `faß.de` becomes
  `xn--fa-hia.de`), which makes a unicode name and its A-label match in either
  direction. The port applies the same mapping with the `idna` crate.
- Redirects: `HttpClient` disables reqwest's redirect layer and
  `HttpFile::send_chain` runs Go's `Client.do` loop itself: only 301, 302, 303,
  307 and 308; Location parsed and resolved with a local port of Go's
  `net/url` (`url.Parse` + `URL.ResolveReference`, not WHATWG); a 3xx without
  Location is returned to the caller; Go's `defaultCheckRedirect` (ten
  requests, so the tenth redirect is not followed); the initial Range/If-Match
  headers copied to every hop with Go's sensitive-header stripping; and
  `Referer` from the previous URL's `URL.String()` (none on an https->http
  hop), so a pathless URL has no trailing slash. Every hop is a **fresh** reqwest request, so the
  transport proxy matcher runs again and recomputes `Proxy-Authorization` —
  including the empty-userinfo `Basic Og==` — exactly where Go's
  `connectMethod.proxyAuth` does. A proxy refusal between hops aborts the chain
  (CGI cannot degrade into a direct connection). Each redirect body is closed,
  with Go's 2 KiB slurp for small or unknown-length bodies. `Client.Timeout` is
  one deadline from before the first hop through the final response body, and
  the file Context cancels the chain. Origin-URL userinfo stays a per-hop URL
  credential: reqwest derives Basic auth from the hop URL, as Go's `send` does,
  so an absolute Location without userinfo does not inherit it and a relative
  Location (which keeps the base URL's authority) does.

### Differences and limitations

- **Uppercase localhost.** The URL parser lowercases DNS names before the
  resolver sees them, so `http://LOCALHOST/` takes the localhost bypass; Go's
  `host == "localhost"` test is case-sensitive and would consult `NO_PROXY`
  (and use the proxy). The difference is benign for a literal loopback address
  and is documented, not fixed.
- **No transport abstraction.** `HttpClient` is the `*http.Client`; every
  instance behaves like Go's nil-`Transport` client. Go can pass a client with
  a custom `Transport` (for example one with `Proxy: nil`) to disable the
  environment; this API cannot.
- **HTTPS through an HTTP proxy** is now covered end to end: the proxy opens a
  real `CONNECT` tunnel to a local TLS origin, which answers the ranged GET
  with 206 bytes and records the headers it received. The tunnel authority,
  the `Proxy-Authorization` on the `CONNECT`, the `HTTPS_PROXY`-only rule and
  the absence of any proxy header inside the tunnel are asserted against Go
  (`proxy_authorization_stays_on_the_https_proxy_hop`).
- **HTTPS-scheme proxies** (`HTTPS_PROXY=https://…`, i.e. TLS *to the proxy*)
  are passed to reqwest but untested.
- **IDNA coverage.** The test table covers unicode/A-label domains, `*.` and
  leading-dot entries, uppercase, and the non-transitional `faß.de` case. The
  `idna` crate's default mapping is not exhaustively compared with Go's Lookup
  profile for every exotic code point.
- **Proxy value parsing is a local `net/url` port**, not a byte-for-byte copy:
  it covers the grammar `parseProxy` exercises (scheme, query, fragment, path,
  opaque, userinfo, reg-name host, bracketed IPv6 with an optional zone,
  optional numeric port) and the Go 1.26 `go.mod` default of strict colons for
  `http`/`https`. Exotic `net/url` errors and the exact `url.Error` text are not
  reproduced; only the parse/no-parse and the decision fields are.
- **Redirect Location resolution is Go's `net/url`, then verified against the
  URL crate.** `Location` bytes are parsed with `url.Parse` semantics
  (scheme/authority/opaque/query/fragment, dot-segment resolution, userinfo,
  percent-escape and control-byte validation) and resolved with
  `URL.ResolveReference`. The result is converted to a `reqwest::Url` only
  after the URL crate is shown to have kept the same scheme, dialled host,
  port and request target; otherwise the hop fails with
  `vod: http request failed`. A backslash is therefore a path byte
  (`/\host/p` -> `/%5Chost/p` on the same host), never an authority
  separator. Remaining limitations:
  - Percent-encoded dot segments are not dot segments to Go but the URL crate
    collapses them, so `/a/%2e%2e/b` cannot be represented; the hop is
    refused (Go would send `/%2e%2e/b`). The same applies to an initial URL
    whose path has literal `.`/`..` segments: Go sends them, the URL crate
    normalizes them, so the request is refused rather than sent with a
    different path.
  - A numeric-shorthand request host (`127.1`, `0x7f.0.0.1`, `010.0.0.1`) is
    refused instead of being canonicalized by WHATWG, because `getaddrinfo`
    and the WHATWG IPv4 parser do not agree on every form. Refusing is the
    safe side: no connection is made to a host Go might not have dialled.
  - A literal space in a raw query (`/p?a b`) and a non-UTF-8 query byte can
    be sent by Go verbatim; the URL crate percent-encodes or strips them, so
    such a request is refused.
  - The `Host` header can differ textually where the dial target does not:
    Go keeps an explicit default port (`h:80`), host case and raw UTF-8, while
    reqwest serializes the A-label, lowercases, and omits `:80`. The dial
    host and port are verified equal.
  - An opaque `scheme:rest` Location (e.g. `http:foo`) and a non-http(s)
    scheme transport-fail in Go; this build refuses them before sending.
- **A redirect body larger than 2 KiB is not drained**, matching Go's own rule
  (`maxBodySlurpSize`): the connection is closed instead of reused. Small or
  unknown-length bodies are slurped first, also as in Go.
- **The request URL is Go-parsed, then still handed to the URL crate.** The
  initial URL and every redirect hop are parsed with `net/url` and checked
  before use (see the redirect limitation above); numeric-shorthand hosts are
  refused, so they can no longer bypass loopback detection as a WHATWG
  canonical address. The proxy *decision* still receives a `reqwest::Url`, so
  a literal port such as `:080` reaches `NO_PROXY` as `80` while Go's decision
  sees `080`; ordinary ports match. The proxy **value** side keeps Go's raw
  host and port throughout the decision.
- **Proxy host dialing still passes through a WHATWG URL.** `127.1`,
  `0x7f.0.0.1` and `010.0.0.1` are preserved in the decision, but the transport
  URL is built with the URL crate, which canonicalizes them (or rejects the
  host), while Go dials the raw name. Ordinary names, dotted-quad IPv4 and IPv6
  literals are unaffected.
- **A hostless parsed proxy dials differently.** Go's transport dials `:port`
  for a hostless URL (the doc for `net.Dial` says an empty host means the local
  system); this build refuses before sending. Both fail in practice, and the
  refusal is the safer behaviour.
- **IPv6 zone literals in a proxy value** parse and keep Go's decision fields,
  but reqwest cannot dial a zoned address, so the value is refused.
- **Non-UTF-8 environment values** are not readable through `std::env::var`
  (Go reads bytes). A percent escape inside a UTF-8 value that decodes a host
  to non-UTF-8 bytes is kept for the decision but cannot be dialed.
- A `CONNECT` request's header set is not asserted beyond `Proxy-Authorization`;
  only the authority and the decision are compared with Go.

### Tests

`crates/vod/src/source/httpfile/proxy_tests.rs` (27 tests; part of
`cargo test -p vod --lib`). `VOD_REQUIRE_GO_ORACLE=1` turns an unavailable Go
oracle into a failure instead of a skip; the redirect tests are gated on the
redirect oracle they actually spawn, not on the fetch oracle. Environment-dependent tests never mutate the test
process environment: the parent hosts the servers and spawns a **Go child**
(stdlib `net/http`, built once with `go build` in a temporary module whose `go`
directive is the installed toolchain's, so per-module `GODEBUG` defaults such
as Go 1.26's `urlstrictcolons=1` apply; skipped without a toolchain) and a
**Rust child** (this test binary re-executed with the `proxy_child_runner`
filter, environment cleared), so no test can race another or the
once-per-process snapshot. The redirect oracle is a second Go child whose
`Transport` trusts the local self-signed TLS origin; it sends the ranged GET
`httpfile` sends and optionally sets `http.Client.Timeout` or a context
cancellation from the environment. The test servers record what they received:
the forward proxy records the method, target, `Proxy-Authorization`, Range,
If-Match and Referer of each hop (and can tunnel `CONNECT` to a routed
destination), the plain origin records the same fields plus `Host`, and the TLS
origins do the same inside the tunnel while serving ranged 206 bytes or a
redirect. A route test skips only when the non-loopback address is actually
unreachable (checked with a real `connect_timeout` before the clients run),
never because Rust and Go disagree.

- `decisions_match_the_go_semantics` / `decisions_match_go_proxy_from_environment`:
  a ~120-case table run through `ProxyConfig::from_env_vars` and through a fresh
  `http.ProxyFromEnvironment` process per case: uppercase/lowercase precedence,
  https/no-fallback, CGI, loopback (including mapped IPv6), the full CIDR
  length rules, prefix spelling, IP equality, domain/subdomain/`*`/port
  matching, userinfo (including empty), every `net/url` slash/opaque/host/port
  form below, SOCKS and other schemes, malformed direct-versus-refusal values,
  and unicode/A-label `NO_PROXY` matching.
- `ip_and_cidr_match_go_net_semantics`: the loopback `To4` rule, `IP.Equal`
  across the 4/16-byte forms, `IPNet.Contains` for `::/0`,
  `::ffff:0:0/{90,95,96,97,104}`, IPv4/mapped candidates, and the ASCII-digits
  prefix grammar.
- `go_url_forms_route_like_go`: a live forward proxy and a live origin decide
  each form by what actually received the request, not by DNS failure. A
  `//host` or `/host` value reaches neither; `proxy:80%` and port `99999` reach
  neither; `ho st:80`, `a%20b:80`, `127.0.0.1:80%` and a leading-space value
  go direct to the origin; `http://127.0.0.1:port`, an uppercase scheme, a
  leading-zero port, a bad query escape, `socks4://` and empty/embedded
  userinfo reach the proxy with the same `Proxy-Authorization` as Go
  (`Basic Og==` for the empty userinfo).
- `http_proxy_is_used_and_bypasses_loopback`: a forward proxy sees the
  absolute-form request; a loopback URL does not touch it.
- `no_proxy_selects_the_route`: a non-loopback address of the host goes direct
  with `NO_PROXY` and through the proxy without it (skips only when that
  address is actually unreachable).
- `proxy_credentials_are_sent_as_basic_auth`: identical
  `Proxy-Authorization` at the proxy for both clients; the password never
  appears in a child's output.
- `https_uses_https_proxy_only`: both clients `CONNECT` to the right authority
  with the proxy's `Proxy-Authorization` under `HTTPS_PROXY`, and neither uses
  `HTTP_PROXY` for an https URL.
- `cgi_refuses_http_proxy`: `REQUEST_METHOD` + `HTTP_PROXY` fails without
  reaching the proxy or the origin, with Go's redacted error text.
- `proxy_authorization_stays_on_the_https_proxy_hop`: a proxy that opens a real
  `CONNECT` tunnel to a local TLS origin. With an empty userinfo, an empty
  user/password and a named user, the `CONNECT` carries exactly Go's
  `Proxy-Authorization` (`Basic Og==` for the empty forms) and the request the
  origin receives inside the tunnel carries none — for both clients, with the
  password absent from either child's output.
- `proxy_authorization_follows_each_redirect_hop_only`: one plain origin issues
  four redirects (http→https, cross-host, same-host, proxied→direct loopback),
  run under two environments so the http and https proxies hold opposite
  credentials. Every proxied hop, cross-host included, carries the credentials
  of the proxy that took it; the TLS origin inside the tunnel and the origin
  that received the direct hop see no header. Range, If-Match and Referer are
  compared with Go at every observer.
- `https_to_http_redirect_recomputes_proxy_auth`: a TLS origin redirects to a
  plain origin on a proxied name, with different credentials on `HTTPS_PROXY`
  and `HTTP_PROXY`. The `CONNECT` carries the https proxy's credential, the
  following forward hop the http proxy's, the plain origin sees no proxy
  header, no Referer is sent on the https->http hop, and the Range survives.
  The whole trace is compared with Go.
- `redirect_status_codes_and_relative_location_match_go`: 301, 302, 303, 307
  and 308 all reach the ranged response through a relative Location, forwarding
  Range and Go's Referer. Compared with Go.
- `redirect_limit_matches_go`: nine redirects (ten requests) succeed; ten
  redirects fail after exactly ten requests, and neither client sends the
  eleventh. Compared with Go.
- `redirect_timeout_and_cancellation_span_all_hops`: a chain that answers each
  hop after 120 ms. `http.Client.Timeout` stops both clients near the deadline
  (not once per hop), and a caller cancellation releases both chains, each
  after only a few hops.
- `origin_userinfo_basic_auth_does_not_follow_a_cross_host_redirect`: an origin
  URL with userinfo sends Basic auth on its own request, as Go's `Client.send`
  does, but an absolute cross-host or same-host Location without userinfo does
  not inherit it. Compared with Go.
- `https_to_http_redirect_refuses_cgi_proxy_on_the_hop`: a local TLS origin
  redirects to plain HTTP; the first https hop is direct, the http hop is
  refused under `REQUEST_METHOD` + `HTTP_PROXY` with no origin or proxy hit.
  Controls show the chain succeeding without `REQUEST_METHOD`, succeeding when
  `HTTP_PROXY` is a value Go's parser rejects (direct), failing when the value
  parses but cannot be dialled, and failing with `NO_PROXY=*` (CGI is checked
  before `NO_PROXY`). All compared with the Go oracle.
- `malformed_proxy_values_match_go_direct_or_error`: values Go's parser rejects
  (invalid percent, control characters) connect directly to a non-loopback
  origin; values it parses into a hostless/undialable proxy fail without
  reaching the origin. Compared case by case with Go.
- `non_http_proxy_schemes_are_plain_http_proxies`: `socks4`, `socks4a` and
  `ftp` with a port send an absolute-form request to the proxy exactly as Go
  does; the same schemes without a port fail on both.
- `socks5_proxies_match_go_remote_dns_and_auth`: a local SOCKS5 server records
  the address type; both `socks5` and `socks5h` send the target host name, Go
  and Rust agree, username/password is sent in the SOCKS handshake, the
  password never appears in child output, and a loopback target bypasses the
  proxy.
- `transport_errors_are_redacted`: an unreachable proxy with credentials and a
  secret-bearing URL yields an error containing neither the proxy (or its
  userinfo) nor the origin URL or token.
- `proxy_environment_is_read_once`: two different hosts in one child, with
  `NO_PROXY=*` set between them, both still use the proxy for both clients.

### Proxy credential boundary: transport-level proxy auth (2026-11-16, later pass)

`HttpFile::request` used to attach `Proxy-Authorization: Basic Og==` to the
request when the proxy URL had an empty userinfo. That is a **request** header,
so it travelled as an origin header whenever the hop to the proxy was a TLS
tunnel: a `CONNECT`ed https request carried the proxy credential inside TLS to
the origin. Go's `Transport` never does that — `proxyAuth` is applied by
`pconn.mutateHeaderFunc` to the forward request the proxy receives and to the
`CONNECT` request, not to `req.Header` — so the header was both a leak and a
Go mismatch.

The client now registers two custom transport proxies in order. The first
matches only a decision whose proxy URL has an empty userinfo and carries
`basic_auth("", "")`; reqwest writes `Basic Og==` on the matched
absolute-form forward request (`Client::proxy_auth`) or `CONNECT`
(`connect_via_proxy`). The second is the ordinary environment matcher, which
derives non-empty credentials from the proxy URL. This code no longer sets a
proxy header on a request to the origin at all, and the empty-userinfo
`CONNECT` now matches Go instead of sending nothing.

Verified with a forward proxy that opens a real `CONNECT` tunnel to a local
TLS origin which serves ranged bytes and records the headers it receives, plus
a plain origin that records the same. A temporary revert of the fix made the
new HTTPS test fail with `/movie.mp4?token=SECRET [Basic Og==]` at the TLS
origin against Go's `[]`, so the regression test has real teeth.

The redirect loop (added after that pass) rebuilds each hop as a fresh
reqwest request, so the same transport matcher recomputes
`Proxy-Authorization` for a cross-host hop; Go's per-hop `proxyAuth` and this
port now agree for URL credentials and `Basic Og==` alike. That is pinned by
`proxy_authorization_follows_each_redirect_hop_only` and
`https_to_http_redirect_recomputes_proxy_auth`.

The redirect loop also makes `Client.Timeout` one deadline for the chain and
the final body (Go's `deadline` + `cancelTimerBody`), keeps Go's 10-request
limit, closes every redirect body with the 2 KiB slurp rule, forwards the
initial Range/If-Match with Go's sensitive-header rule, and sends Go's Referer
(never on https->http). Residual differences are limited to WHATWG URL
resolution/serialization of exotic Location or Referer values, recorded under
"Differences and limitations".

### Redirect parity (2026-11-16, later pass)

Go's `http.Client` redirect loop was previously left to reqwest's redirect
layer with a custom policy, which only checked the proxy decision and the
10-hop limit. reqwest builds `Proxy-Authorization` in `Client::proxy_auth`
before its redirect layer, then copies request headers to the next hop and
strips the header when host, port or scheme changes; Go recomputes it in
`connectMethod.proxyAuth` for every hop. The mismatch was documented as
fail-safe: a cross-host proxied hop reached the proxy without credentials
where Go sends them.

`HttpClient` now sets `reqwest::redirect::Policy::none()` and
`HttpFile::send_chain` is a local port of `Client.do` for a body-less GET. It
resolves Location with `Url::join`, keeps the 301/302/303/307/308 set, applies
Go's redirect limit (ten requests), copies the initial headers per hop with
Go's sensitive-header rule, sets the Referer per hop, drains the previous body
with the 2 KiB rule, and resolves the proxy decision before every send. Each
hop uses a new `reqwest` request, so reqwest's transport matcher recomputes
the proxy credential. A refusal still aborts the chain in
`send_chain`/`request`, so a CGI refusal can never fall through to a direct
connection. The `Client.Timeout` deadline starts before the first send and is
returned with the response so `read_exact` finishes under the same deadline;
the file Context cancels the whole chain.

API implications: none. `HttpClient` and `HttpFile` keep their shape and the
observable redirect behaviour is now Go's, not reqwest's; `Stats.Requests`
still counts one `Do`, not one hop, as Go does. A body larger than 2 KiB on a
redirect is dropped without draining, matching Go's own `maxBodySlurpSize`
behaviour, so that connection is not reused. `httpfile_tests`'
`redirect_forwards_the_validator` pins the If-Match forwarding on a read after
`Open` that takes a redirect.

Remaining gaps: that pass still used `Url::join` (WHATWG), not Go's RFC 3986
`url.URL.Parse`, so exotic Location values (backslashes, spaces, non-UTF-8
bytes) or non-ASCII Referer serialization could differ; ordinary absolute,
root-relative, path-relative and protocol-relative Locations were covered by
the oracle tests. **Superseded by the security pass above (2026-11-16):**
Location and the initial URL now use `net/url` semantics plus a
host/port/target verification step, and a backslash can no longer change the
host.

### Redirect URL security (2026-11-16, security pass)

**Defect.** `send_chain` resolved `Location` with `reqwest::Url::join`, which
is WHATWG URL resolution. `Location: /\127.0.0.1:PORT/path` was read as a
protocol-relative reference whose authority is `127.0.0.1:PORT`, so the client
connected to a different host than Go. Go's `url.Parse` treats `\` as an
ordinary path byte and sends `/%5C127.0.0.1:PORT/path` to the original host.
The same parser mix also meant the initial raw URL was normalized (dot
segments, backslash-as-slash) and that the `Referer` came from
`reqwest::Url::to_string()` (a pathless URL gained a trailing `/`). A Location
with `0x80..=0xff` was rejected outright (`HeaderValue::to_str`), while Go
accepts obs-text and percent-escapes it in the request target.

**Fix.** `crates/vod/src/source/httpfile/gourl.rs` is a byte-oriented port of
the parts of `net/url` that decide the request: `url.Parse`,
`URL.ResolveReference`/`resolvePath`, `URL.String`, `URL.RequestURI`,
`EscapedPath`/`RawPath`, `Hostname`/`Port`, and `shouldEscape` for the path,
fragment, host, zone and userinfo modes. `HttpFile::request`/`send_chain` now
keep a `GoUrl` for the initial URL and for every hop, build the Referer from
`URL.String()` (userinfo removed), and cross Go's raw `URL.Host` for the
sensitive-header rule. The proxy parser's `unescape_bytes`, `Mode`,
`go_split_port`, `valid_optional_port_bytes` and `validate_ip_literal` are
shared; the WHATWG `Url::join` path is gone.

Before each hop is sent, `gourl::request_url` proves that the URL crate kept
the same scheme, **dialled** host, port and request target:
- IP literals are compared as `IpAddr` (so `[::FFFF:127.0.0.1]` and
  `[::ffff:7f00:1]` agree), ASCII names case-insensitively after the same
  IDNA mapping Go's `canonicalAddr` uses, and ports numerically.
- The path must equal Go's `EscapedPath` and the query Go's `RawQuery`
  (presence included). Anything the URL crate would rewrite — encoded dot
  segments, literal dot segments, a space in the query — is refused with
  `vod: http request failed` rather than sent to a different path or host.
- Numeric-shorthand hosts are refused this way too. On macOS `getaddrinfo`
  resolves `127.1` and `0x7f.0.0.1` to `127.0.0.1` and `010.0.0.1` to
  `10.0.0.1`; WHATWG maps the last one to `8.0.0.1`, and other platforms may
  disagree again. No connection is attempted.

This is the security boundary: a redirect can never reach a host Go would not
have dialled. The residual cost is a refusal where Go would send a request
(encoded/literal dot segments, space in a raw query, non-UTF-8 query,
non-http(s) or opaque Location, numeric-shorthand host). Those cases are
tested as refusals; they are not silently normalized. Textual `Host` header
differences (default port, case, raw UTF-8 vs A-label) remain; the dial target
is verified equal.

**Tests.** `crates/vod/src/source/httpfile/gourl_tests.rs` pins parse, resolve,
String, RequestURI, host/port and representability against values produced by
Go 1.26.2 (including `/\host`, `%2e`/`%2E` segments, raw path spelling,
userinfo, IPv6 zones, strict http colons and invalid escapes).
`proxy_tests` adds `redirect_location_parsing_matches_go_and_never_hits_an_unintended_host`
(two real origins: slash-backslash, network-path, HTAB, `%zz`, raw `0xFF`,
dot segments, and a pathless Referer compared against the Go redirect
oracle), `redirect_encoded_dot_segments_are_refused_rather_than_normalized`,
and `initial_url_keeps_go_path_and_refuses_whatwg_numeric_hosts` (a backslash
initial path stays on one origin; numeric-shorthand hosts and normalized dot
paths never reach the origin). *(The two refusal tests named in the previous
sentence were replaced by the raw-transport parity tests in the next section;
the backslash assertion survives as
`initial_path_backslash_stays_on_the_origin`.)* The gate bug is fixed: tests
that spawn the redirect oracle now use `go_redirect_oracle_or_skip` instead of
the fetch oracle, and `VOD_REQUIRE_GO_ORACLE=1` makes a missing oracle fail.
Verified with that variable set: **731 library tests + 10 + 1 + 1 + 67 + 1 + 1
+ 3 + 1 + 4 + 1 + 2 (1 ignored)**, `cargo test -q --workspace` with
`VOD_TEST_CORPUS` and `VOD_REQUIRE_GO_ORACLE=1`, all green; `cargo clippy
-p vod --lib --tests` reports no warning in the touched files.

**API / embedder impact.** No public API or signature change. `HttpFile` now
refuses a few URL forms Go accepts (listed above) instead of sending a
normalized request; a signed/Location URL containing `%2e` segments, a raw
space in the query, or a numeric-shorthand host would fail closed. `moss`
passes remote URLs from library configuration and follows redirects from the
origin; it should not rely on WHATWG normalization of those forms. `Stats`
still counts one `requests` per `Do` (not per hop), unchanged.

**Open residual.** Full byte-for-byte parity is not achievable without
bypassing the URL crate for the request target (hyper only takes a `Uri`). A
future change could construct the hyper request target directly from
`GoUrl::request_target`; until then the refusal list above is the exact
residual. **Superseded for direct `http://` requests by the raw HTTP/1.1
fallback below (2026-11-16):** those forms are now written on the wire, and
the remaining refusals are proxied and `https` hops only.

### Exact request targets: raw direct HTTP/1.1 fallback (2026-11-16)

**Decision.** The URL crate's WHATWG parser cannot represent Go's request
target or Host for a set of URLs Go accepts (literal and `%2e` dot segments, a
raw byte in the query, numeric-shorthand hosts, host case, an explicit default
port, a zone literal). Rather than replace the whole reqwest transport in one
change, `crates/vod/src/source/httpfile/raw.rs` is a contained fallback used
per redirect hop, and reqwest stays the transport for every URL
`gourl::request_url` can represent unchanged.

> **Stage 2 (later section, 2026-11-16) supersedes the `https` refusal recorded
> here:** a direct `https://` hop is now written on the raw path and terminated
> with rustls. The proxy refusals in this section were superseded again by
> stage 3 (plain HTTP proxies) and stage 4 (`https`-scheme and SOCKS proxies).
> References below to `raw_direct_https_and_proxied_routes_stay_refused` are
> superseded by `proxied_routes_never_use_the_raw_direct_route`.

**Supported routes (exactly).**

- Direct `http://` only. No TLS, no proxy, no SOCKS, no HTTP/2. *(Stage 1
  scope; stage 2 adds direct `https://` TLS below. Proxy, SOCKS and h2 are
  still out of scope. Stage 5 later enabled h2 on reqwest's ordinary route; the
  raw route described here stays HTTP/1.1-only.)*
- Route selection per hop: if `gourl::request_url` succeeds, the hop is
  reqwest (existing behaviour, including its proxy decision and pooling). If
  it fails, `proxy::ProxyConfig::resolve_go` runs on Go's own `Hostname()` and
  `Port()` bytes; only `ProxyChoice::Direct` proceeds. A `Proxy`/`Refuse`
  decision is refused before a connection with `vod: http request failed`
  (in stage 1 any `https` URL was refused the same way; stage 2 sends a direct
  one over TLS).
- Wire request: Go's `Request.write` for a body-less GET — `GET
  <RequestURI> HTTP/1.1`, `Host` from `PunycodeHostPort` + `ValidHostHeader` +
  `removeZone` (case, explicit port and numeric spelling kept; a zone
  stripped), `User-Agent: Go-http-client/1.1`, URL userinfo as
  `Authorization: Basic …`, then Range/If-Match/Referer sorted by canonical
  name. `http.NewRequest`'s `removeEmptyPort` is applied to the initial URL
  only (a redirect `Location` keeps `host:` as Go's `Client.do` does).
- Dial: `(URL.Hostname(), URL.Port())` through libc `getaddrinfo` on the
  blocking pool, addresses tried in resolver order, 30 s per-address dial
  timeout (Go's `DefaultTransport`). *Superseded by the 2026-11-16 review pass
  below: one shared deadline over resolution and every address, Go's
  `partialDeadline` split, and `canonicalAddr`'s IDNA mapping.* An empty host is
  Go's "no Host in request URL"; a non-numeric or out-of-range port is a
  connection error.
- Response: head capped at Go's 10 MiB `maxHeaderResponseSize` (found with a
  linear CRLFCRLF scan, parsed once with `httparse`) and at 256 headers
  (`httparse`'s fixed slice; over that is a plain failure). *The 10 MiB budget
  is cumulative across every interim 1xx and the final head; see the
  2026-11-16 review pass.* Non-terminal 1xx
  responses are skipped (101 is terminal). Framing ports `transfer.go`:
  duplicate Content-Length must agree after OWS trim and parse as digits
  ≤ 2^63-1; a single `Transfer-Encoding: chunked` (HTTP/1.1 only, no OWS trim)
  overrides Content-Length; 1xx/204/304 have no body; otherwise
  Content-Length, chunked (extensions skipped; CRLF footer and a bounded
  trailer block required), or connection-close-delimited. `readExact`'s
  `want + 1` limit still catches a body longer than its Content-Range, and a
  chunked or short body never yields a silent short read.
- Timeout/cancel: `http.Client.Timeout` is one deadline for the whole chain and
  the final body, as before; the file Context drops the in-flight future and
  closes the socket. Without `Client.Timeout` there is no response-header
  timeout, exactly as the reqwest path behaves today.
- Redirects: `send_chain` stays the loop (301/302/303/307/308, ten requests,
  per-hop Referer and Go's sensitive-header rule). A hop can switch transports
  in either direction; the proxy decision is recomputed for every hop.

**Residual, deliberately not implemented in this stage.**

- A proxied hop whose Go URL is unrepresentable is refused, not sent, and
  never degrades into a direct connection. Proxy dialing (absolute-form,
  CONNECT, SOCKS, TLS-to-proxy) stays with reqwest and so stays available only
  for representable URLs. *(Superseded by stages 3 and 4: the raw writer now
  dials the proxy with Go's absolute form, `CONNECT`, SOCKS5 and TLS-to-proxy.
  It still never degrades into a direct connection.)*
- A direct `https://` URL the URL crate cannot represent is refused; the raw
  path has no TLS stack (no certificate verification, ALPN or h2). *(Superseded
  by stage 2: verified TLS with platform roots and HTTP/1.1 ALPN; h2 remained
  out of scope for the raw route. Stage 5 enabled h2 on the ordinary reqwest
  route only.)*
- No connection pool on the raw path: one TCP connection per fallback request.
  reqwest's pool still serves representable hops.
- Resolution follows the platform's default resolver profile, not Go's
  `GODEBUG=netdns=go` path; a resolver failure is a connection error. A
  `getaddrinfo` call cannot be cancelled: a cancelled request releases the
  caller at once but the blocking thread finishes on its own. Go's
  happy-eyeballs 300 ms fallback is not reproduced; addresses are tried
  sequentially.
- `httparse` rejects obs-fold headers and caps a head at 256 headers where
  Go's `textproto` accepts them; both fail closed (plain transport error), and
  an LF-only head is rejected where `textproto` would accept it.
- Header values are written from validated `HeaderValue`/base64 bytes, so no
  CTL can be injected; the request target is checked for CTL exactly as Go's
  `stringContainsCTLByte`.
- Two Host spellings that resolve to the same address are separate routes (no
  pool), harmless.
- Non-UTF-8 query bytes cannot arrive through `httpfile::open(&str)`; the raw
  writer would carry them (`RequestURI` bytes) and `request_head` is
  byte-oriented.

**Security boundary retained.** `gourl::request_url` still gates the reqwest
path; the raw path is reachable only when that gate refuses, and only on a
direct Go decision, so no crafted `Location` can change the dialled host,
bypass a proxy, terminate TLS on reqwest's behalf, or send a WHATWG-normalized
target. A backslash remains a path byte
(`initial_path_backslash_stays_on_the_origin`), and the raw fallback is never
entered with a proxy configured
(`raw_direct_https_and_proxied_routes_stay_refused`).

**Tests.** New Go-oracle parity tests in `proxy_tests.rs`, all comparing real
wire bytes at real origins/proxies:
`raw_direct_target_bytes_and_host_match_go` (request line and Host bytes for
literal/`%2e` dots, a raw space in the query, `127.1`, `0x7f.0.0.1`,
`LOCALHOST`), `raw_direct_redirect_hops_match_go` (both hops raw; request
line, Host, Range and Referer compared with Go's redirect oracle),
`raw_direct_response_framing_matches_go` (chunked with/without trailers,
truncated chunked, short Content-Length, duplicate equal and different
Content-Length, chunked over Content-Length, unsupported Transfer-Encoding,
1xx then 206, EOF-delimited 206, and a head over the 10 MiB cap),
`raw_direct_timeout_matches_go`, `raw_direct_cancellation_matches_go`.
Rust-side framing/security assertions:
`raw_direct_bodyless_status_has_no_body`,
`raw_direct_https_and_proxied_routes_stay_refused`, and
`raw_path_reads_ranges_and_forwards_the_validator` (Range and If-Match for a
raw target), `resolve_go_uses_go_host_and_port_bytes` (the Go-side proxy
decision from raw host/port bytes, including case-sensitive `localhost` and
`:080`), plus the unit table in `raw_tests.rs` (request head bytes, wire
Host spelling, base64, `transfer.go` framing, chunk-size grammar). The old
refusal-only tests
`redirect_encoded_dot_segments_are_refused_rather_than_normalized` and
`initial_url_keeps_go_path_and_refuses_whatwg_numeric_hosts` are gone.

`VOD_REQUIRE_GO_ORACLE=1` with the corpus-backed workspace (747 library
tests plus every integration suite, one pre-existing ignored test) is green;
`cargo fmt --all -- --check` and `cargo clippy -p vod --lib --tests` report no
warning in the changed files.

**API / embedder impact.** None: `HttpClient`, `HttpFile`, `Open`, `Stats` and
the moss wire contract are unchanged. A URL that used to fail closed (direct
`http://` with literal/encoded dot segments, a raw space in the query, or a
numeric-shorthand Host) now reads successfully with Go's exact bytes. `moss`
needs no change; it can now store such URLs in library configuration or
receive them in a redirect. A redirect body larger than 2 KiB is still closed
without draining, as before.

**Dependency.** `httparse = "1"` (already in `Cargo.lock` through hyper, so
offline builds resolve); no other dependency changed.

### Review pass: bounded reads, chunk grammar, mid-body timeout, 1xx budget, dial deadline, IDNA (2026-11-16)

Five independently reported httpfile issues were confirmed against Go 1.26.2
first (`net/http`, `net/http/internal`, and the repository's own
`internal/source/httpfile`), then fixed in the Rust port. The Go `httpfile`
package is now also an oracle: `go_httpfile_oracle` copies
`internal/source/source.go` and `internal/source/httpfile/httpfile.go` into a
self-contained stdlib-only temp module (one import path rewritten) and drives
the shipped implementation through the existing `PROXYCHILD` protocol. No Go
file is modified; `GOPROXY=off` keeps the build offline.

**1. `read_exact` and `want == math.MaxInt64`.** Go is
`io.ReadAll(io.LimitReader(r, want+1))`; `want+1` is int64 arithmetic and wraps
to `math.MinInt64`, `LimitReader` with a negative `N` reads nothing and reports
EOF, and the empty body is shorter than `want`, so `readExact` returns
`io.ErrUnexpectedEOF`. Probed with a hostile `206` (`Content-Range: bytes
0-9223372036854775806/9223372036854775807`) and an 8 MiB body: Go returned
`unexpected EOF` in 180 ms from the 8 MiB response, the origin having written
only 132 KiB before the close. The port computed `(want + 1) as usize`, which
under `[profile.test] overflow-checks = false` wrapped to 2^63: the old code
drained all 16 MiB of the regression server. `read_exact` now uses
`want.checked_add(1)` and returns `ERR_UNEXPECTED_EOF` without performing a
single body read, so the limit is both exact and a memory guard; the loop
clamps with an i64 limit to stay exact off 64-bit hosts. Regression:
`hostile_content_range_is_bounded_on_both_routes` (both transports, 16 MiB
offered, the origin's write counter must stay under 8 MiB, the error is
`ErrUnexpectedEOF`, no URL leaked) and
`hostile_content_range_matches_go_on_both_routes` (both routes against the Go
`httpfile` oracle, both `unexpectedeof`). Reverting only the checked add makes
the first test fail with "read 16777216 of 16777216 body bytes".

**2. Blank chunk-size line.** Go 1.26's `parseHexUint` starts with
`if len(v) == 0 { return 0, errors.New("empty hex number for chunk length") }`
(`net/http/internal/chunked.go:278`); `beginChunk` trims trailing OWS and cuts
the extension first, so `""`, `" \t"` and `";ext"` are all errors, never the
final chunk (only the digit `0` is). Probed through Go `httpfile` with the 64
bytes already received and a complete trailer block after the blank line: Go
reports `unexpected EOF`. The Rust `parse_chunk_size` returned `Ok(0)` for an
empty digit run, and the unit table asserted `("", 0)`; that assertion was
wrong and is replaced by the Go-oracle-corrected table. The parser now rejects
an empty digit run. Oracle framing cases `chunked_empty_size_line` and
`chunked_whitespace_size_line` fail on both clients; before the fix Rust
answered `ok 64` while Go failed.

**3. Client timeout mid-body.** Go's `readExact` maps *any* body read error to
`io.ErrUnexpectedEOF` unless `f.ctx.Err() != nil`, in which case it is the
Context error. `http.Client.Timeout` cancels the request context, not the
file's, so a timeout after the response headers is a short body. Probed: a 2 s
body delay with `Timeout: 250ms` -> `unexpected EOF`; the same delay with the
file Context cancelled -> `vod: http request: context canceled`. The port
returned the `DEADLINE_EXCEEDED` transport error for a body-read timeout. It
now returns `ErrUnexpectedEOF`, and checks the file Context first (both select
branches can be ready at once) so a done file Context still reports the
context error. Regression:
`client_timeout_mid_body_matches_go_on_both_routes` covers both transports and
both classes (client timeout -> `unexpectedeof`, file cancel -> `canceled`)
against the Go oracle. With the old branch restored, the Rust child reports
`err deadline`.

**4. Cumulative 10 MiB header budget.** Go's `persistConn.readLimit` starts at
`maxHeaderResponseSize` (10 MiB) per request and `readResponse` resets it only
when an `httptrace` hook consumed the 1xx; this client installs no hooks, so
interim 1xx responses and the final head share one budget
(`transport.go:2329,2545`). Probed: 17 interim 103s of ~512 KiB then a 206
succeeds, 23 fail with `vod: http request failed`. The raw reader capped each
head block individually and drained every 1xx, so the interim bytes reset the
cap. `read_head` now tracks consumed interim bytes and rejects once the
cumulative total (plus the buffered next head) exceeds 10 MiB. Framing cases
`interim_1xx_budget_under_10_mib` and `interim_1xx_budget_over_10_mib` cover
both sides against Go; with the old per-block cap the over case answered
`ok 64`.

**5. Dial deadline and resolver order.** Go's `DefaultTransport` uses
`net.Dialer{Timeout: 30s}`; `DialContext` folds that into the dial context's
deadline (keeping an earlier `http.Client.Timeout`), resolution runs inside it,
and `dialSerial` walks the resolver's addresses in order with
`partialDeadline` dividing the remaining budget (two-second floor) and
returning the first address's error. The raw transport resolved with no
deadline, gave each address a fresh 30 s, and iterated `addrs.pop()` (reverse
order). `raw::send` now takes the request deadline, computes
`min(now + 30s, request deadline)`, resolves under
`timeout_at(deadline, spawn_blocking(..))`, and walks `addrs` in order with
`partial_deadline` per attempt, keeping the first failure (timed-out attempts
still let later addresses try, as Go does). The dial is behind a test-only
`Dialer` seam (`resolve` + `connect` + timeout), keyed by dial host so parallel
tests cannot see each other's dialer and the real resolver is never involved.
Tests: `dial_tries_resolver_addresses_in_order` (refused then open),
`dial_deadline_bounds_resolution` (a 400 ms resolver under a 60 ms deadline),
`dial_shares_one_deadline_across_addresses`, `client_deadline_caps_the_dial`,
`partial_deadline_divides_the_shared_budget_like_go`, and
`raw_dial_releases_on_context_cancel` (a blocked connect released by the file
Context with `CONTEXT_CANCELED`). No privileged port, no root, no DNS: every
test connects only to loopback listeners or injected futures.

**6. Dial host IDNA.** Go's `canonicalAddr` applies `idnaASCII` to
`URL.Hostname()` (ASCII unchanged, case included) and falls back to the raw
name on a mapping error. Measured with a custom `DialContext`: `bücher.test` ->
`xn--bcher-kva.test:80`, `faß.de` -> `xn--fa-hia.de:80`, `LOCALHOST:8080`
unchanged, `[::1%25lo0]:9` -> `[::1%lo0]:9`. The raw transport dialed the raw
UTF-8 name, which only exits for a non-ASCII Host that also forces the raw route
(dot segments, a raw query byte, an explicit default port). `dial_host_port`
now maps with the same `idna_ascii` helper and falls back to the raw name; a
non-UTF-8 host remains a connection failure (Go's failed lookup), never a
lossy name that could resolve. Unit-tested in
`dial_host_matches_go_canonical_addr` without touching the system resolver.

**Residuals.**

- **Reqwest header spelling (unchanged).** These fixes do not change the
  reqwest route's on-wire spelling: reqwest serializes its own `Host` (default
  port omitted, lowercased) and its own header order, where the raw route
  writes Go's `Request.write` bytes exactly. The dial target is still proved
  equal by `gourl::request_url`; only the textual `Host`/header spelling can
  differ on representable URLs, as recorded above.
- The reqwest route's 1xx and header limits are hyper's, not Go's, so the
  cumulative 10 MiB budget is enforced only by the raw reader (the route that
  owns its framing). That remains the pre-existing split between the two
  transports.
- `getaddrinfo` cannot be cancelled: the caller is released at the deadline but
  the blocking thread finishes on its own. Go's happy-eyeballs 300 ms fallback
  is still not reproduced; addresses are tried sequentially.
- The raw reader's read-ahead is 8 KiB, so the exact 10 MiB boundary can differ
  from Go's 4 KiB `bufio` by that much. The tests use clear margins (1024 bytes
  over the single-head cap, multiples of 512 KiB for 1xx).
- `httparse` still rejects obs-fold and LF-only heads and caps a head at 256
  headers where `textproto` accepts them; all fail closed.
- The dial seam exists only under `cfg(test)`; production builds have no
  injection point and no public API change (`HttpClient`, `HttpFile`, `Open`,
  `Stats` are untouched).

**Verification.** `VOD_REQUIRE_GO_ORACLE=1 cargo test -q -p vod --lib
source::httpfile`: 88 passed (was 78). Full workspace with
`VOD_TEST_CORPUS=/Users/littlerandom/development/kownip/vod/tests/corpus/files
VOD_REQUIRE_GO_ORACLE=1`: 757 library tests plus 10 + 1 + 1 + 67 + 1 + 1 + 3
+ 1 + 4 + 1 + 2 (1 ignored), all green. `cargo fmt --all -- --check` clean;
`cargo clippy -p vod --lib --tests` adds no warning in the touched files
(pre-existing `useless_vec` and unused-item warnings elsewhere are untouched).

## Direct HTTPS fallback and TLS verification (2026-11-16, stage 2)

> Supersedes the `https` refusal in the two sections above: a direct `https`
> hop whose Go target or Host the WHATWG parser rewrites is now written on the
> wire and terminated with rustls. Proxy routing is unchanged — a hop Go would
> send to a proxy is still refused before any connection (stage 3).

**Decision.** Stage 1 narrowed the raw transport to direct `http://` so it
could never terminate TLS on its own terms. This stage adds that TLS stack for
exactly the routes the raw transport already owns, without touching reqwest or
the proxy decision: the raw writer and response reader are unchanged, only the
byte stream beneath them can now be a rustls session.

**Route matrix (exact, per redirect hop).**

| Go URL / proxy decision | Transport |
|---|---|
| Representable by `gourl::request_url` (any scheme reqwest supports) | reqwest, unchanged (its proxy, TLS and pool; origin ALPN `h2, http/1.1` since stage 5 — at this stage it was `http/1.1` only, and proxy TLS still clears ALPN) |
| Unrepresentable `http://`, `ProxyChoice::Direct` | raw TCP |
| Unrepresentable `https://`, `ProxyChoice::Direct` | raw TCP + rustls (this stage) |
| Unrepresentable, `ProxyChoice::Proxy` or `Refuse` | refused before any connection, both schemes |
| `https://` through a proxy, representable | reqwest CONNECT, unchanged |
| `https://` through a proxy, unrepresentable | still refused (stage 3) |

**What the raw `https` path does.**

- **TLS stack.** rustls 0.23 with the `aws-lc-rs` provider already built for
  reqwest's rustls feature, chosen explicitly with `builder_with_provider` (it
  never installs or depends on a process-default provider). Verification is
  `rustls-platform-verifier` 0.7 — **the same verifier reqwest 0.13.5's rustls
  feature uses** — so the raw route applies the host's trust policy instead of
  a second webpki-only one. On Apple and Windows the verifier constructor is
  cheap and trust evaluation runs inside the handshake with the system
  facilities (ignoring `SSL_CERT_FILE`/`SSL_CERT_DIR`, applying the platform
  policy such as Apple's certificate rules). On Linux it is webpki over the
  platform store loaded by `rustls-native-certs` (honouring those variables,
  as Go's `crypto/x509` does). The configuration is built once per process in
  a `LazyLock` on the blocking pool; a verifier that cannot be built (no
  usable roots) is cached as `None` and fails every request closed, and there
  is no insecure fallback. See the platform-limitations residual below.
- **Identity: SNI, IDNA and IPs.** The verified name is the IDNA-mapped dial
  host from `canonicalAddr` — the same name the socket is dialled for, so a
  hostname rewrite cannot pass verification. A unicode name verifies and sends
  its A-label. An IP literal becomes `ServerName::IpAddress`, which sends no
  SNI and matches only IP SANs. An IPv4-mapped IPv6 literal
  (`[::ffff:127.0.0.1]`) is normalized to its IPv4 form first, because Go's
  `net.IP.Equal` equates the two and webpki does not. A zoned literal
  (`[::1%25lo0]`) or a name rustls rejects fails closed before dialing.
  **Correction:** a numeric-shorthand host such as `127.1` is *not* an invalid
  `ServerName` to Go — `net.ParseIP` returns nil, so Go verifies it as the DNS
  name `127.1` and would accept a `DNS:127.1` certificate.
  `rustls-pki-types` rejects a DNS name whose final label is all-numeric, so
  this port fails closed before dialing. That is a documented compatibility
  residual (it never verifies a different identity), not Go parity; exact
  parity needs a custom verifier for numeric-looking names.
- **Verification.** Full chain and hostname verification against that name.
  A certificate, hostname or alert failure is Go's plain transport failure
  (`vod: http request failed`): Go returns those outside `*net.OpError`, so
  `transportError` does not print `connection error`. A true socket failure
  during the handshake (reset, aborted) stays the connection-class error. The
  text is redacted either way, so no certificate, host or URL text leaves the
  transport.
- **Handshake timeout.** Go's `DefaultTransport.TLSHandshakeTimeout` is a
  separate 10 s, capped by an earlier `http.Client.Timeout`.
  `tlsHandshakeTimeoutError` implements `net.Error` with `Timeout() == true`,
  so `httpfile.transportError` maps **both** bounds onto the same
  `context.DeadlineExceeded` text, `vod: http request timed out: context
  deadline exceeded`; only the instant differs. The deadline is a pure
  function (`handshake_deadline`) with a unit test, and a `cfg(test)` seam
  shortens the transport bound for the end-to-end Go comparison (the Go
  oracle sets its `Transport.TLSHandshakeTimeout` to the same value).
- **Cancellation.** The handshake is awaited inside the same `select!` as the
  rest of the request, so a done file Context drops the handshake future and
  closes the socket immediately; dropping the future at any await point is a
  clean cancellation.
- **Stream generalisation.** `Response`/`Conn` now read from
  `Box<dyn Stream>` where `Stream: AsyncRead + AsyncWrite + Unpin + Send`, so
  one framing implementation serves TCP and TLS. Dropping the response closes
  the underlying stream.
- **Unclean TLS close, by record boundary.** rustls reports a TCP close
  without `close_notify` as `UnexpectedEof` whether it happened between
  records or inside one, while Go's `crypto/tls` returns `io.EOF` for the
  first and `io.ErrUnexpectedEOF` for the second. The raw transport wraps the
  TCP socket under the TLS session in a small tracker that follows the
  plaintext TLS record headers (content type, version, length) to know whether
  the last read ended on a record boundary. A boundary close is end-of-stream,
  so an EOF-delimited response completes exactly as Go's does; a cut record
  is an error, so an EOF-delimited body whose exact bytes arrived before the
  cut now fails with `unexpected EOF` as Go does. A Content-Length or chunked
  body cut short fails on both sides either way. **This replaces the stage-2
  blanket mapping, which overclaimed:** a mid-record cut after the wanted
  bytes used to be accepted where Go reported `unexpectedeof`.
- **Plain HTTP stays free.** The TLS configuration (and therefore the platform
  verifier build) is created only for an `https` hop, on the blocking pool.
  Building it eagerly for a plain `http` fallback was a real regression found
  by the existing timeout tests: with the earlier root-store loader the macOS
  keychain read took ~1.7 s and consumed a 250 ms `Client.Timeout` before the
  dial. An `http` fallback now never touches TLS state, and a first `https`
  fallback cannot stall an async worker while the verifier is built (a Linux
  root-store read) or the handshake evaluates the chain (Apple).

**Unchanged by this stage.** Request-line and Host bytes (`Request.write`,
including an explicit `:443`), URL userinfo as `Authorization: Basic …`,
Range/If-Match/Referer, the sensitive-header rule, the ten-request redirect
limit, redirect body slurping, `Content-Range`/size checks, `readExact`'s
`want + 1` bound, and `transfer.go`'s response framing. The proxy decision is
still `ProxyConfig::resolve_go` on Go's own host/port bytes, run before any
connection; the raw path cannot turn a proxied hop into a direct one.

**Test-only trust, and why production cannot use it.** The only way to inject
roots is `HttpClient::new_with_test_roots` (plus `with_test_timeout` and
`with_test_tls_handshake_timeout`), all `#[cfg(test)]`, and the fields they set
are private and unset by every production constructor (which use the platform
verifier and Go's 10 s constant). The Rust child reads
`VOD_PROXY_CHILD_CA_FILE`; that variable is read by the test child runner, not
by the library, and a shipped build has no such code path. With it unset the
child runs the production configuration, which is what the `SSL_CERT_FILE`
test needs. The Go `httpfile` oracle grew `VOD_GO_TLS_CA_FILE`, which replaces
its system roots with exactly that CA (and `VOD_GO_TLS_HANDSHAKE_MS` to shorten
`Transport.TLSHandshakeTimeout`), so both children verify against identical
bytes and exercise the same bound. Certificates live in
`crates/vod/src/source/httpfile/tls_testdata.rs` (test-only PEMs: a CA plus a
`localhost`/`127.0.0.1` leaf, a second CA plus an untrusted leaf, and a leaf
for `other.test`), so the tests need no OpenSSL at run time. Their 10-year
validity is fine for webpki with injected roots but cannot pass Apple's
platform policy, so a platform-trust test can only prove rejection, never
acceptance, without installing a CA on the host.

**Tests (all against a real local TLS origin and Go).**

- `raw_direct_https_trusted_cert_matches_go` — controlled-CA leaf; literal and
  `%2e` dot segments, a raw space in the query, and an IP-literal URL (no SNI,
  IP SAN); request line, Host, User-Agent and Range bytes equal Go's; URL
  userinfo becomes `Authorization` on both and never reaches the target; no
  `Proxy-Authorization` at the origin; the bearer URL never appears in child
  output.
- `raw_direct_https_untrusted_cert_matches_go` — a valid leaf under another CA
  is rejected by both clients before a request head, and the **exact text**
  (`vod: http request failed`, not `...: connection error`) matches Go's.
- `raw_direct_https_host_mismatch_matches_go` — a trusted certificate with only
  a DNS SAN for `other.test` fails for an IP-literal URL in both clients, with
  the same exact text as Go.
- `raw_direct_https_ipv4_mapped_ipv6_identity_matches_go` — the trusted
  `IP:127.0.0.1` leaf verifies for `[::ffff:127.0.0.1]` as well as the plain
  address, with identical request bytes; removing the normalization makes the
  Rust side fail at certificate verification.
- `raw_direct_https_handshake_timeout_and_cancel_match_go` — a TLS origin that
  accepts TCP and never speaks; a 250 ms client timeout and a 150 ms file
  Context cancel both end the handshake quickly with the same **exact texts**
  as Go (`vod: http request timed out: context deadline exceeded`, then
  `vod: http request canceled: context canceled`).
- `raw_direct_https_transport_handshake_timeout_matches_go` — the same stalled
  origin with **no** client timeout: the transport's own bound (250 ms in both
  children through the test seam and the oracle's `TLSHandshakeTimeout`) is
  the deadline-class error, proving Go's `net.Error.Timeout` mapping.
- `raw_direct_https_truncated_record_matches_go` — an EOF-delimited 206 whose
  exact 64 bytes arrive, then a partial TLS record, fails with the exact
  `unexpected EOF` on both clients; the clean-boundary control succeeds.
  Reverting the tracker makes the Rust side answer `ok 64`.
- `raw_direct_https_redirect_hops_match_go` — two raw TLS hops with a relative
  `Location` containing `%2e`; request line, Host, Range and Referer match Go.
- `raw_direct_https_response_framing_matches_go` — chunked, short
  Content-Length and EOF-delimited responses over TLS agree with Go (the
  EOF-delimited case also pins the unclean-close mapping).
- `proxied_routes_never_use_the_raw_direct_route` — replaces the old
  `raw_direct_https_and_proxied_routes_stay_refused` and no longer uses
  `127.1`: each half first proves the raw route reaches the origin with **no**
  proxy through an injected non-loopback resolver, then sets `HTTP_PROXY` /
  `HTTPS_PROXY` and requires the refusal before any connection (the TLS origin
  counts no new TCP accept and the proxy sees no attempt). The old https half
  was vacuous because rustls refuses `127.1` before a dial anyway.
- `production_raw_https_does_not_trust_ssl_cert_file` (Apple/Windows) — the
  child runs the real `HttpClient::new()` with **no** test root injection and
  `SSL_CERT_FILE` pointing at the controlled CA only. The chain is the
  397-day `PLATFORM_*` leaf, so it satisfies Apple's subscriber-validity policy
  and the failure cannot be blamed on that policy: if the variable were
  honoured the chain would verify. The platform verifier must ignore it, both
  clients must fail with the plain transport text, and the origin must see no
  request head — but exactly one TCP accept each, proving the platform
  verifier was built and the handshake reached certificate verification rather
  than failing before the dial. A control with `VOD_PROXY_CHILD_CA_FILE`
  proves the same chain does verify when trusted. Temporarily honouring `SSL_CERT_FILE` in
  `native_client_config` makes this test read `PROXYCHILD 0 ok 64`.
  A Linux-only companion test documents the opposite, deliberate semantics
  (webpki + `rustls-native-certs` honours the variable, as Go does there); it
  is compiled but not run on the macOS host.
- Unit tests: `request_head_covers_http_and_https` (replaces
  `request_head_refuses_non_http`; https head bytes, explicit `:443`, other
  schemes refused), `https_dial_and_tls_identity_match_go` (443 default, IDNA
  A-label, IP vs DNS `ServerName`, zoned literal and numeric-shorthand names
  fail closed), `tls_handshake_deadline_matches_go` (10 s transport bound,
  earlier client deadline wins, test seam), `tls_failure_classes_match_go`
  (socket kinds stay connection-class; certificate/alert/decode kinds are the
  plain failure), `tls_record_tracker_marks_only_record_boundaries`,
  `server_name_normalizes_ipv4_mapped_ipv6`, and
  `native_client_config_is_built_once_from_the_platform_verifier` (built once
  or cached as a closed failure; no assertion about contents).

**Verification (this tree, corpus from the main checkout, read-only).**

- `VOD_REQUIRE_GO_ORACLE=1 cargo test -q -p vod --lib source::httpfile`:
  **104 passed**, 0 failed (was 97; the review pass added seven).
- `VOD_TEST_CORPUS=/Users/littlerandom/development/kownip/vod/tests/corpus/files
  VOD_REQUIRE_GO_ORACLE=1 cargo test -q --workspace --offline`: **773 library
  tests** plus 10 + 1 + 1 + 67 + 1 + 1 + 3 + 1 + 4 + 1 + 2 (1 ignored), all
  green; `httpx::race_tests::concurrent_ranged_requests` is slow (over 60 s)
  but passed.
- `cargo fmt --all -- --check` clean; `cargo clippy -p vod --lib --tests`
  reports no warning in the touched files.
- One unrelated flake was observed once in an earlier run:
  `transcode::proc::tests::test_grandchild_killed_with_group` failed with
  `Operation not permitted (os error 1)`; it passes alone and in the re-runs,
  and no transcode code was touched.

**Residual (precise).**

- **Proxies remain stage 3.** An unrepresentable hop that Go would proxy is
  refused, on both schemes, before any connection. Proxied TLS (CONNECT,
  proxy credentials, SOCKS) stays reqwest's for representable URLs.
  *(Superseded by stages 3 and 4: every proxy decision Go can dial now has a
  raw route, including an `https://` proxy and SOCKS5.)*
- **No HTTP/2 on the raw route.** ALPN offers only `http/1.1`, because the raw
  writer speaks HTTP/1.1 and must not be mistaken for an h2 peer. Go's default
  transport offers `h2,http/1.1`; a server that requires h2 fails on an
  exact-target raw hop while Go succeeds. *(Correction, 2026-11-16 stage 5: the
  earlier sentence "reqwest's route still negotiates h2 for representable
  URLs" was **false**. reqwest was built without its optional `http2` feature,
  so the ordinary route also offered only `http/1.1`. The ordinary route now
  negotiates h2; see "HTTP/2 on the ordinary route" below. This residual is the
  raw exact-target transport only.)*
- **No pooling or resumption on this route.** Each fallback hop opens a fresh
  TCP connection and TLS handshake, with no idle pool and no session cache;
  reqwest's pool still serves representable hops.
- **One verifier policy, per-platform limits.** The raw route now uses
  `rustls-platform-verifier`, the same verifier as reqwest's rustls route and
  the same trust evaluation as Go on Apple/Windows. Two limits remain.
  (1) On Linux the verifier is webpki over `rustls-native-certs`, which does
  no Certificate Transparency enforcement and no OCSP fetching, unlike some
  platform stacks; Go's Linux verifier is also a static-root webpki-style
  check, so the practical difference is policy detail. (2) Positive parity
  with Apple's *policy* (≤398-day subscriber validity, SHA-1/key-size rules,
  per-cert trust settings, AIA chasing) cannot be exercised end-to-end without
  installing a CA in the host store: every TLS test injects a test root, and
  the embedded 10-year certificates could never pass Apple's policy. Using the
  same platform verifier is the fix; the residual is that the shipped policy
  path itself is unverifiable by this suite.
- **`SSL_CERT_FILE`/`SSL_CERT_DIR` semantics are the platform's.** On Apple
  and Windows both the platform verifier and Go ignore them, and the
  production-path subprocess test proves a CA present only there does not
  widen trust. On Linux the platform verifier (webpki over
  `rustls-native-certs`) honours them, as Go's `crypto/x509` root loader does,
  so parity is preserved; that branch is platform-gated and was not run on the
  macOS host this tree was verified on.
- **First-request trust-store cost.** On Linux `Verifier::new` loads the
  platform store on the first `https` fallback (a blocking call, hence the
  blocking pool) inside the request deadline; on Apple the constructor is
  cheap and trust evaluation runs during the handshake. A very short
  `Client.Timeout` can fire during either. Plain `http` never pays it.
- **TLS 1.2 CBC-only servers cannot be reached.** rustls offers only AEAD
  suites (no CBC, no RSA key exchange); Go's TLS 1.2 defaults include CBC
  suites, so an old WebDAV/NAS endpoint that offers only
  `ECDHE-RSA-AES128-SHA` (or `AES128-SHA`) still works for Go and fails the
  handshake here. This is inherent to rustls and also affects reqwest's route;
  the control (`ECDHE-RSA-AES128-GCM-SHA256`, ChaCha20-Poly1305) succeeds on
  both. Not fixable without a second TLS stack.
- **Numeric-shorthand TLS names fail closed.** `127.1`, `0x7f.0.0.1` and
  `010.0.0.1` are DNS names to Go (`net.ParseIP` returns nil), so Go verifies
  them as such, while `rustls-pki-types` rejects an all-numeric final label
  before dialing. Documented residual: no connection is made, and the port
  never verifies a different identity. Exact parity needs a custom verifier
  for numeric-looking names.
- **A 16-byte mapped SAN matched against an IPv4 host** would need a custom
  verifier; Go's `net.IP.Equal` accepts the reverse direction too. Real CAs do
  not issue mapped SANs, so this stays unhandled.
- **TLS features not offered by the raw route:** no client certificates, no
  early data, no renegotiation, no session tickets/resumption, no h2 ALPN. Go's
  default client also sends no client certificate, so the observable difference
  is h2. *(The ordinary reqwest route now negotiates h2 — stage 5; this list is
  the raw exact-target transport.)*
- **Unclean close now follows Go's record rule.** A close at a record boundary
  is `io.EOF`, a cut record is `io.ErrUnexpectedEOF`; the tracker is bounded
  (a 5-byte header plus the record length, both capped) and never inspects
  plaintext. The remaining limit is that the tracker observes the bytes rustls
  reads, so a close the stack never reads (because the caller stopped earlier)
  is not classified — which also matches Go, whose body reader stops at the
  same point.
- **Zoned IPv6 literals** cannot be named for TLS and fail before dialing;
  Go's `crypto/tls` rejects the same name, but the two error texts differ (both
  redacted here).
- The 10 s transport handshake timeout is covered end to end with a shortened
  test seam; the production constant itself is unchanged and unit-tested.

**API / embedder impact.** None: `HttpClient`, `HttpFile`, `Open`, `Stats`
and the moss wire contract are unchanged; the only new fields are private and
test-only constructors are `cfg(test)`. A URL that used to fail closed — a
direct `https://` target with literal/`%2e` dot segments, a raw query byte, or
a numeric-shorthand Host — now reads successfully with Go's bytes, and a
redirect from an `https` origin into such a target works. Trust is now the
host platform's (the platform verifier), so on a host whose trust store cannot
be built the request fails closed rather than accepting anything. `moss`
needs no change.

### Review pass: platform trust and TLS parity (2026-11-16)

An independent review of the raw TLS route found eight divergences (F1-F8).
All are fixed or explicitly recorded; this pass changes only
`source/httpfile` and its tests/docs (no Go file, no `.go`, `go.mod/go.sum`,
`reference/`, snapshots, goldens, corpus or the kownip checkout).

| # | Finding | Resolution |
|---|---|---|
| F1 | transport 10 s TLS handshake timeout was the plain failure | both handshake bounds now `request_timeout_error()`; `raw_direct_https_transport_handshake_timeout_matches_go` pins Go's exact text with a 250 ms seam on both sides |
| F2 | cert/hostname/alert failures said `...: connection error` | `tls_failure` classifies by `io::ErrorKind`; only reset/aborted/broken-pipe/not-connected stay connection-class; untrusted and host-mismatch tests compare the exact Go text |
| F3 | `[::ffff:127.0.0.1]` did not match an `IP:127.0.0.1` SAN | `server_name` normalizes `Ipv6Addr::to_ipv4_mapped`; new end-to-end test with the controlled leaf and a plain-address control |
| F4 | docs claimed Go rejects a numeric shorthand `ServerName` | corrected: Go verifies `127.1` as a DNS name; this port fails closed because rustls-pki-types rejects all-numeric final labels; recorded as a compatibility residual |
| F5 | `rustls-native-certs` honoured `SSL_CERT_FILE` on macOS, broadening trust past Go/reqwest | production now uses `rustls-platform-verifier`; a no-seam child test proves the variable does not widen trust on Apple/Windows, plus a Linux-only companion for the opposite, deliberate semantics |
| F6 | webpki ignored native platform policy (e.g. Apple validity rules) | same fix: the platform verifier applies the host policy; the positive policy path stays untestable without installing a CA on the host and is recorded as such |
| F7 | TLS 1.2 CBC-only servers work in Go, not rustls | recorded as a stack limitation (also affects reqwest); AEAD controls are green |
| F8 | an EOF-delimited body cut mid-record was accepted | a bounded on-wire TLS record tracker decides boundary-vs-cut; the new truncated-record test fails (`ok 64`) if the tracker is reverted |

**Evidence (this host, macOS).** Each new assertion was checked against a
reverted implementation: removing the IPv4-mapped normalization fails
`raw_direct_https_ipv4_mapped_ipv6_identity_matches_go` at verification;
reverting `tls_failure` to `Connection` fails the untrusted-cert test with
`...: connection error`; mapping the handshake timeout to `Other` fails the
transport-bound test with the plain text; removing the record tracker makes
the truncated-record test answer `ok 64` while Go reports `unexpected EOF`.
The proxy-bypass test proves reachability without a proxy first (injected
non-loopback resolver) before asserting the refusal. Targeted runs:
`VOD_REQUIRE_GO_ORACLE=1 cargo test -q -p vod --lib source::httpfile` →
**104 passed** (was 97).

**Dependency.** `rustls = "0.23"`, `tokio-rustls = "0.26"` and
`rustls-platform-verifier = "0.7"` (all already in `Cargo.lock` through
reqwest 0.13.5, so offline builds resolve; `aws-lc-rs` is already built for
reqwest's rustls). `rustls-native-certs` is no longer a direct dependency; the
platform verifier pulls it in on Linux. The dev-dependency copy of rustls is
gone because it is now a normal dependency.

## Proxy routes for exact-target fallback (2026-11-16, stage 3)

> Supersedes the proxy refusals in the httpfile sections above: an
> unrepresentable hop that Go's proxy decision sends to a proxy now goes
> through it, using the raw writer. The two decisions this writer could not
> speak in this stage (SOCKS, and an `https`-scheme proxy URL) were closed by
> stage 4 below; no hop ever falls back to a direct connection.

**Decision.** Stage 1/2 kept the raw transport direct-only so it could never
turn a proxied request into a direct one. This stage routes the same exact
bytes through the proxy Go's own decision selected, keeping the decision layer
(`source/httpfile/proxy.rs`, already a port of `ProxyFromEnvironment` plus
`x/net/http/httpproxy`) as the only authority on *where* a hop goes and the raw
writer as the authority on *what is said*. Nothing in the representable-URL
(reqwest) route changed.

**Route matrix (exact, per redirect hop).**

| Go URL / proxy decision | Transport |
|---|---|
| Representable by `gourl::request_url`, `Direct` | reqwest, unchanged |
| Representable, `Proxy` | reqwest (its absolute form, `CONNECT`, SOCKS and TLS-to-proxy), unchanged |
| Representable, `Refuse` (CGI) | refused before any connection, unchanged |
| Unrepresentable `http://`, `Direct` | raw TCP, origin-form (stage 1) |
| Unrepresentable `https://`, `Direct` | raw TCP + rustls (stage 2) |
| Unrepresentable `http://`, `Proxy` with an HTTP-scheme proxy | raw TCP to the proxy, **absolute-form** request (this stage) |
| Unrepresentable `https://`, `Proxy` with an HTTP-scheme proxy | raw TCP to the proxy, **`CONNECT`** to `canonicalAddr(origin)`, then rustls to the origin and the origin-form request inside the tunnel (this stage) |
| Unrepresentable, `Proxy` with `socks5`/`socks5h` | SOCKS5 negotiation, then the origin-form request (stage 4) |
| Unrepresentable, `Proxy` with an `https://` proxy URL | TLS to the proxy, then absolute form / `CONNECT` (stage 4) |
| Unrepresentable, `Refuse` (CGI) | refused before any connection |

`send_chain` computes this per hop, so a redirect re-evaluates the decision and
the credential for the new URL exactly where Go's `Transport` calls `Proxy`.

**What the raw proxy path writes.**

- **Decision input.** `ProxyConfig::resolve_go` is called with Go's own bytes:
  `url.scheme()`, `url.hostname()`, `url.port_bytes()`. A literal port such as
  `:080`, raw case, a numeric-shorthand host and a zone literal therefore reach
  `NO_PROXY`/loopback exactly as in Go. A `Proxy` value Go parses into something
  this build cannot dial (no hostname, no port and no default, a port above
  65535, a non-UTF-8 host) is Go's dial failure, so it is reported as
  `vod: http request failed: connection error` without connecting.
- **Absolute form (`http`).** Go's `Request.write` with `usingProxy = true`:
  `GET <scheme>://<cleaned Host><RequestURI> HTTP/1.1`, the same Host text as
  the origin-form route (raw case, explicit default port, punycoded A-label,
  zone removed), `User-Agent: Go-http-client/1.1`, then the sorted header set.
  A Host that is not a valid header field is an **error** when proxied (Go's
  `http: invalid Host header`), not the empty field a direct request sends; a
  URL with no host at all is Go's `errMissingHost`. Both are the plain
  transport failure.
- **`CONNECT` (`https`).** Go's `Transport.dialConn`: `CONNECT
  <canonicalAddr> HTTP/1.1` where the authority is `net.JoinHostPort` of the
  IDNA-mapped origin hostname and `URL.Port()` (literal, defaulted per scheme,
  brackets for IPv6) — never the raw `URL.Host`. `Host:` is the same text,
  `User-Agent` the default, and the only other header is
  `Proxy-Authorization` from the proxy URL's userinfo. Go's `Request.write`
  writes the target from the opaque authority verbatim (a zoned literal keeps
  its zone) and strips the zone only from `Host:`; this port refuses a zoned
  IPv6 origin before dialing, at `server_name`, so no zoned `CONNECT` is ever
  written. The unit-level `connect_head` (unreachable for a zone) strips it
  from both fields and empties a non-Host-safe authority, where Go empties
  only the Host field.
- **Credentials stay on their hop.** `Proxy-Authorization: Basic
  base64(user:password)` (percent-decoded; absent password = empty; an empty
  userinfo such as `http://@proxy` or `http://:@proxy` is present in Go and
  sends `Basic Og==`) is written only on the absolute-form request or the
  `CONNECT`. The origin request — the forwarded path the proxy builds, or the
  origin-form head inside the tunnel — never carries it, and the proxy never
  sees the origin URL's own `Authorization`. Both directions of separation are
  asserted against Go.
- **TLS identity is the origin.** After a 200 `CONNECT` the connection is
  wrapped in rustls with `ServerName` from the origin's `canonicalAddr` host
  (IP literal → `IpAddress`, no SNI; IPv4-mapped IPv6 normalized), the same
  identity, verifier and 10 s `TLSHandshakeTimeout` as the direct route. The
  proxy's own address is never an identity and no client certificate is sent.
- **Framing.** The `CONNECT` answer is read with `http.ReadResponse`'s rules,
  not the transport's read loop: **no interim 1xx skipping** (a 1xx is the
  proxy's final answer), body framing validated before the status check
  (`Content-Length` grammar/duplicates, `Transfer-Encoding`, HTTP/1.0), the
  10 MiB head budget, and bytes after the head dropped when the connection is
  handed to TLS (Go discards its `bufio.Reader`). The head is located by a
  `\r\n\r\n` scan (an LF-only head never terminates) and parsed once by the
  shared `httparse` reader, which rejects an obs-fold continuation, more than
  one space after the status version, and more than 256 header fields — all
  fail closed as the plain transport error where Go's `textproto`-based
  `http.ReadResponse` accepts them. A non-200 is Go's plain
  transport error (Go returns the reason phrase, which is redacted here); a
  malformed head or framing error is the same class. The origin response inside
  the tunnel uses the unchanged reader (1xx skipping, chunked/trailer bounds).
- **Timeouts and cancellation.** The dial (proxy, then origin through it) uses
  Go's 30 s `Dialer.Timeout` capped by `http.Client.Timeout`; the `CONNECT`
  write-and-read has Go's one-minute
  `testHookProxyConnectTimeout(ctx, 1m)` bound, itself capped by the request
  deadline, and expires as the **timeout** class (`context.DeadlineExceeded` in
  Go); TLS then gets the separate 10 s handshake bound. Dropping the future on
  a cancelled file Context closes the connection at any stage, including mid
  `CONNECT` and mid handshake.

**Refusals and limitations (recorded, not silent).**

- **SOCKS** (`socks5`/`socks5h`): closed by stage 4 — the raw writer speaks
  RFC 1928/1929 with Go's remote-DNS and credential rules. The representable
  route still gets reqwest's SOCKS.
- **`https`-scheme proxy URL**: closed by stage 4. (The claim that `net/http`
  has no TLS-to-proxy support was wrong for Go 1.26: `dialConn` terminates TLS
  when `cm.scheme() == "https"` and verifies the proxy name, so the raw writer
  mirrors that rather than inventing a behaviour.)
- **CGI** (`REQUEST_METHOD` + `HTTP_PROXY` on an `http` request) stays a
  refusal on both routes; it never degrades into a direct connection.
- **A hostless origin through a proxy** fails before connecting here (Go dials
  the proxy first, then `Request.write` returns `errMissingHost`). Same error
  class, one connection fewer.
- **A hostless proxy value** (`http:///h` and friends): Go dials `:port` (the
  local system) and fails; this build refuses with the connection-error text.
- **A non-UTF-8 origin host through a `CONNECT`** is refused before the proxy
  is dialled (at `server_name`) with the connection-error text, instead of
  sending a CONNECT with raw bytes; Go would send them in the target and
  `Host`.
- **CONNECT reason phrases** are never surfaced (the transport error is
  redacted), matching the port's existing rule that the bearer URL and wire
  text stay out of diagnostics.
- **No connection reuse or HTTP/2 behind a tunnel on the raw route.** A raw hop
  opens one
  connection (proxy dial + CONNECT + TLS for `https`); to an HTTPS proxy origin
  that is a fresh handshake per request, exactly like the direct raw route.
- The CONNECT authority is built from `URL.Port()` without range-checking, so
  a port the local stack would reject (`:99999`) is still sent to the proxy, as
  Go does; the proxy's answer decides.

**Tests (host: macOS; `VOD_REQUIRE_GO_ORACLE=1`).**

`crates/vod/src/source/httpfile/proxy_tests.rs` and `raw_tests.rs`:

- `raw_proxied_hops_use_the_proxy_and_never_bypass_it`: the `http` hop reaches
  the proxy in absolute form with the expected credential and the origin sees
  no proxy header; the `https` hop CONNECTs to `other.test:<port>` and only
  then reaches the TLS origin, which sees the exact dot-segment target and no
  proxy header. A test-injected resolver points both host names at a second
  live listener: it records zero requests / zero TCP accepts, so a bypass would
  be caught even though the request would still succeed. A `NO_PROXY` case
  proves the same target then goes direct.
- `raw_forward_proxy_absolute_form_matches_go`: the four userinfo shapes
  (empty userinfo, empty user:pass, user without password, user:pass), exact
  absolute target/`Host`/`Proxy-Authorization` at the proxy and `Host`/
  `User-Agent`/`Range` at the origin, compared with the Go `httpfile` oracle.
  A closing case adds origin URL userinfo and proves the proxy hop carries only
  its own credential while the origin still receives the userinfo `Basic`.
- `raw_connect_tunnel_matches_go`: exact `CONNECT` authority/`Host`/
  `User-Agent`/`Proxy-Authorization` for the empty-userinfo, empty-user:pass
  and named forms, the byte-exact origin-form request inside the tunnel, no
  proxy header there, and a final origin-userinfo case (proxy sees no
  credential, origin sees exactly `Basic dXNlcjpwYXNz`). Compared with Go.
- `raw_proxy_refusals_match_go`: a `407` to the forward request is Go's
  `vod: remote returned status 407`; a `407`, a `CONNECT` with an unsupported
  `Transfer-Encoding`, and an interim `100` answer to `CONNECT` are all
  `vod: http request failed`; the origin is never reached. Exact text compared
  with Go.
- `raw_connect_certificate_failure_matches_go`: an untrusted chain through a
  real tunnel fails before a request head with Go's exact text, and the
  production path (no test root, platform verifier) fails the same way.
- `raw_redirect_hops_reroute_and_recompute_proxy_auth`: http→https with
  opposite credentials on `HTTP_PROXY`/`HTTPS_PROXY`, each hop carrying its
  own; then https→http, which drops the `Referer` (Go's downgrade rule) and
  switches credential. Traces compared with Go.
- `raw_proxy_timeout_and_cancel_match_go`: a proxy that accepts the `CONNECT`
  and never answers ends as the **timeout** class under
  `http.Client.Timeout` and the **canceled** class under a context cancel, in
  well under a second (not the 60 s CONNECT bound), with no origin connection.
- `raw_forward_proxy_framing_matches_go`: chunked, chunked+trailer, truncated
  chunked, unsupported `Transfer-Encoding`, interim 1xx then 206, and an
  EOF-delimited body, all through the proxy, compared with Go.
- `raw_route_refuses_tls_and_socks_proxies`: both refusal decisions open **no**
  socket (accept counter) and never reach the origin, for `http` and `https`
  origins alike.
- `cgi_refuses_http_proxy` (extended): the CGI refusal also covers an
  unrepresentable target on the raw route, for both clients.
- `malformed_proxy_values_match_go_direct_or_error` (extended): a proxy value
  Go parses into something undialable fails the same way on the raw route and
  never becomes a direct request.
- Unit: `forward_request_head_is_go_using_proxy`,
  `connect_head_is_go_dial_conn`, `connect_authority_is_go_canonical_addr`
  (default/literal/leading-zero ports, IPv6 brackets, IDNA, numeric shorthand,
  hostless, zone), and `connect_deadline_is_go_proxy_connect_timeout`.
- **No seam for the `CONNECT` budget.** There is no test-only shortening of
  the one-minute bound (Go has `testHookProxyConnectTimeout`), so a stalled
  *write* cannot be brought under a shortened bound deterministically: with no
  client deadline it runs the full minute, and with one the outer
  `Client.Timeout` masks which deadline fired.
  `raw_proxy_timeout_and_cancel_match_go` covers a stalled read under the
  client deadline and cancellation; the pure
  `connect_deadline_is_go_proxy_connect_timeout` pins the bound arithmetic.

**Sabotage evidence.** Returning `None` from `proxy_authorization` fails both
credential parity tests at the expected `Basic Og==`; making `raw_route` return
`Route::Direct` for an `https` origin fails
`raw_proxied_hops_use_the_proxy_and_never_bypass_it` with
`the https origin name was dialled directly past HTTPS_PROXY` (accept count 1).
The old test that asserted the refusal
(`proxied_routes_never_use_the_raw_direct_route`) was replaced by the routing
test above; with the new behaviour it failed with `ok 64`, which is how the
change was observed.

**Focused runs.** `VOD_REQUIRE_GO_ORACLE=1 cargo test -q -p vod --lib
source::httpfile` → **116 passed** (was 104; one refusal test replaced, nine
proxy-route tests and four unit tests added). `cargo fmt --all -- --check`
clean; clippy adds no warning in the touched files. Workspace:
`VOD_TEST_CORPUS=<main checkout>/tests/corpus/files VOD_REQUIRE_GO_ORACLE=1
cargo test -q --workspace --offline` → 784 library tests plus every
integration binary, exit 0.

**Moss implications.** No API, manifest or wire change. A library entry that
is an `http(s)` URL with an exact request target Go keeps (literal dot
segments, percent-encoded dots, a raw query byte, a numeric-shorthand or
mixed-case host, an explicit default port) now also works when the moss host
sets `HTTP_PROXY`/`HTTPS_PROXY`: the request goes to that proxy, with the
credentials in the proxy URL used only on that hop, and `HTTPS_PROXY` proxies
get a real `CONNECT` tunnel with the origin's certificate verified against the
origin name by the platform verifier. `NO_PROXY` and the CGI refusal behave as
before. A SOCKS proxy or an `https://` proxy URL still refuses such a target
(plain transport failure, never a direct connection); an environment with those
proxies therefore needs the URL to be representable, or the proxy to be an
`http://` URL, before such a target can be fetched.

## Exact-target fallback: TLS-to-proxy and SOCKS5 (2026-11-16, stage 4)

> Closes the two routes stage 3 recorded as gaps. An unrepresentable hop whose
> proxy decision is `https://…` or `socks5`/`socks5h` now goes through that
> proxy on the raw writer, with Go's own protocol, credentials and error
> classes. Nothing about the representable (reqwest) route, the public API or
> the proxy decision layer changed, and a proxied hop still never becomes a
> direct one.

**Go's shape, read from `net/http` 1.26 (`transport.go`, `socks_bundle.go`).**

- **`https://` proxy.** `dialConn` dials `cm.addr()` = `canonicalAddr(proxy)`
  in plain TCP, and because `cm.scheme()` is the proxy URL's scheme it then
  calls `addTLS(ctx, firstTLSHost)` where `firstTLSHost` is the host half of
  that *dial* address — the proxy's identity, never the origin's. Then the
  ordinary HTTP proxy protocol runs over that session: absolute form for an
  `http` target, `CONNECT` + a second `addTLS(ctx, cm.tlsHost())` for an
  `https` target. The origin's TLS session is nested inside the proxy's, and
  `addTLS` documents exactly that ("If pconn is already a TLS tunnel, this
  function establishes a nested TLS session inside the encrypted channel").
- **SOCKS.** `dialConn` dials `canonicalAddr(proxy)` (default port 1080) and
  hands the connection to `socksDialer.connect` with `cm.targetAddr` — the
  *origin's* `canonicalAddr`. `socks5` and `socks5h` are the same code path:
  `net.SplitHostPort`, `net.ParseIP` (IPv4-mapped IPv6 reduced with `To4`),
  otherwise the host name bytes (≤ 255, "FQDN too long"). The name is never
  resolved locally. The port is `strconv.Atoi` then `1 > port || port >
  0xffff`; that check runs *after* the proxy TCP connect and before the
  greeting, which is why this port keeps the same order. `pconn.isProxy` is
  not set for SOCKS, so the request inside is the origin-form head.

**What this port does.**

- **One route value, three protocols.** `raw::Route` is `Direct` or
  `Proxy(ProxyAddr)`, where `ProxyAddr` carries the proxy protocol
  (`tls` / `socks`), the `Proxy-Authorization` value for an HTTP proxy and the
  SOCKS username/password separately. `raw_route` builds it from the proxy
  URL's scheme exactly as `net/http` does: `socks5`/`socks5h` → SOCKS5,
  `https` → TLS to the proxy, everything else → a plain HTTP proxy (Go treats
  an unknown scheme as an HTTP proxy; without a default port and without an
  explicit one it is undialable, which stays Go's dial failure,
  `connection error`).
- **Two identities, one verifier.** Both handshakes use the platform verifier
  configuration (`rustls-platform-verifier`, the same verifier reqwest's
  rustls route uses). The proxy's `ServerName` comes from the proxy's
  `canonicalAddr` host, the origin's from the origin's; SNI is the A-label, or
  none for an IP literal. The origin session is a rustls client over the proxy
  session, so the proxy sees opaque bytes. ALPN is `http/1.1` for both.
- **Credentials on their hop only.** The HTTP `Proxy-Authorization` (including
  the empty-userinfo `Basic Og==`) is written on the absolute-form request or
  the `CONNECT` and nowhere else; the origin URL's userinfo stays an
  `Authorization` header of the origin request (forwarded or inside the
  tunnel). SOCKS carries the proxy URL's userinfo in the handshake and no
  HTTP header at all — never on the origin request either.
- **SOCKS negotiation, byte for byte.** Greeting `05 01 00` without a
  userinfo, `05 02 00 02` when the proxy URL had one (an empty `@` counts).
  Go only runs the RFC 1929 exchange when it configured authentication *and*
  the server picked `02`; a server picking `00` gets no credentials, and an
  empty username is Go's `invalid username/password`. A method that was not
  offered is `unsupported authentication method N`. The `CONNECT` command
  uses ATYP 1 for IPv4 (mapped forms reduced), 4 for IPv6, 3 for a name, then
  the big-endian port. The reply's version, code, reserved field, address type
  and bound address are all validated; the bound address itself is discarded
  (Go only exposes it as `BoundAddr`).
- **Deadlines and cancellation.** The proxy dial uses the shared 30 s dial
  deadline; the proxy TLS handshake and the origin TLS handshake each get Go's
  10 s `TLSHandshakeTimeout` capped by the request deadline; the `CONNECT`
  exchange keeps its one-minute bound. The SOCKS exchange is bounded by the
  request deadline alone, as Go's `connect` sets `ctx.Deadline()` as the
  socket deadline — with no client timeout there is no bound, also as Go.
  Cancelling the file Context drops the future and closes the connection at
  any stage, including mid-negotiation; `httpfile` reports the Context's own
  error, which is what Go's `getConn` returns when the Context wins.

**Failure classes (compared with the live Go `httpfile` oracle).**

| Failure | Class |
|---|---|
| proxy identity unrepresentable (zone, numeric shorthand) | connection error (Go fails inside `wrapErr`, `proxyconnect`) |
| TLS to the proxy: certificate, name, alert, socket | connection error (`wrapErr` wraps every non-timeout error) |
| TLS to the proxy: handshake timeout | timeout (`tlsHandshakeTimeoutError`, `Timeout()` true) |
| dial the proxy (refused, DNS, timeout) | connection error / timeout, as stage 3 |
| SOCKS greeting, auth, reply or bound-address failure | connection error (`*net.OpError` from `DialWithConn`) |
| SOCKS target port outside 1..=65535, or a name over 255 bytes | connection error, after the proxy connect and before the greeting |
| SOCKS write/read socket error, or a stalled negotiation at the deadline | connection error / timeout |
| origin TLS inside the tunnel (certificate, name, alert) | plain transport failure (the second `addTLS` is outside `wrapErr`) |
| `CONNECT` non-200 or malformed answer | plain transport failure, as stage 3 |

**Tests (host: macOS; `VOD_REQUIRE_GO_ORACLE=1`).**

- `raw_https_proxy_forward_matches_go`: a TLS proxy double terminates the
  proxy session and forwards to a live origin; exact absolute target,
  `Host` and `Proxy-Authorization` (including empty userinfo and `user:`),
  no SNI for the IP-literal proxy, the origin-form request the origin
  receives, and no proxy credential there. Both clients compared.
- `raw_https_proxy_tunnel_matches_go`: `CONNECT` authority/`Host`/credential
  over the proxy TLS session, then the origin's nested TLS session: the inner
  request line and `Host`, no proxy header inside, proxy SNI empty and origin
  SNI `other.test`. Both clients compared.
- `raw_https_proxy_credentials_stay_on_their_hop`: origin userinfo through the
  tunnel and through a forward hop: `CONNECT`/proxy request carry only the
  proxy value, the origin sees only its own `Basic`.
- `raw_https_proxy_identity_matches_go`: proxy name mismatch and untrusted
  proxy chain are exact `vod: http request failed: connection error` with no
  `CONNECT` sent; a trusted proxy with a mismatched *origin* certificate fails
  as the plain `vod: http request failed` after the `CONNECT` and the inner
  SNI is the URL host; a proxy that never speaks TLS ends as the handshake
  timeout with an exact text match. This is the pair that pins the two
  identities as independent.
- `raw_socks5_routes_and_remote_dns_match_go`: both spellings send the host
  name (ATYP 3), the greeting is `05 01 00` without userinfo and `05 02 00 02`
  with it, credentials arrive in the handshake and never in the child output,
  the origin-form request inside is byte-identical to Go's, an empty userinfo
  reaches a no-auth server with no credential exchange, and a loopback target
  bypasses the proxy on both clients.
- `raw_socks5_https_origin_matches_go`: TLS to the origin inside the SOCKS
  tunnel (origin-form request, no proxy header), and a certificate that does
  not cover the URL host is the plain transport failure after a completed
  handshake.
- `raw_socks5_failures_match_go`: refused method list, wrong reply version,
  non-zero reply code, non-zero reserved field, unknown address type, a
  truncated bound address and rejected credentials are all the exact
  `vod: http request failed: connection error`, with the origin untouched and
  no direct dial.
- `raw_socks5_deadline_and_cancel_match_go`: a stall after the `CONNECT` ends
  at the client timeout and a stall before the greeting ends as canceled, both
  in well under a second, with exact texts compared and no fallback.
- `raw_https_proxy_redirect_recomputes_credentials`: an `https` first hop
  through the TLS proxy that redirects to an `http` hop through a plain proxy:
  each proxy sees its own credential only, the origin sees no proxy header,
  and a test-injected resolver proves the redirect target was not dialled
  directly. Traces compared with Go.
- `raw_tls_and_socks_routes_never_bypass` (replaces the stage-3 refusal test):
  an `https` proxy that never speaks TLS is dialled (one accept) and fails
  inside the handshake; a SOCKS proxy that refuses the methods is dialled and
  answered; a closed SOCKS proxy is a connection error; in every case the
  origin name's injected resolver stays silent.
- Unit: `socks_target_address_types_match_go` (IPv4, mapped IPv6, IPv6, name,
  numeric shorthand, zone, port range, FQDN length),
  `canonical_host_port_matches_the_connect_authority`,
  `socks_handshake_bytes_match_go` (exact greeting/auth/`CONNECT` bytes against
  a scripted server), and `proxy_identity_failures_are_connect_errors`.

**Sabotage evidence.** Four temporary changes, each reverted: verifying the
origin session against the connection's dial host (the proxy) fails
`raw_https_proxy_tunnel_matches_go` with `err vod: http request failed`;
always sending the no-auth greeting fails
`raw_socks5_routes_and_remote_dns_match_go` at the expected `user`/``
mismatch; adding the HTTP proxy credential to the raw origin header set fails
`raw_https_proxy_credentials_stay_on_their_hop` with
`Proxy-Authorization: Basic dXNlcjpwYXNz` at the origin; and returning
`Route::Direct` for a SOCKS decision fails
`raw_tls_and_socks_routes_never_bypass` with `ok 64` (the injected resolver
made the bypass succeed).

**Focused runs.** `VOD_REQUIRE_GO_ORACLE=1 cargo test -q -p vod --lib
source::httpfile` → **129 passed** (was 120: one refusal test replaced, nine
integration tests added, four unit tests added). `cargo fmt --all -- --check`
clean; no new clippy warning in the touched files. Workspace:
`VOD_TEST_CORPUS=<main checkout>/tests/corpus/files
VOD_REQUIRE_GO_ORACLE=1 cargo test -q --workspace --offline` → **890 tests**
across the library (798) and every integration binary, exit 0.

**Residual (recorded, not silent).**

- **A proxy (or origin) name rustls cannot represent** — a zoned IPv6 literal,
  a numeric shorthand such as `127.1`, or a non-UTF-8 host — fails closed
  before the handshake. For the *proxy* that is reported as a connection error
  (Go's `proxyconnect` wrap); Go would verify `127.1` as a DNS name and send a
  zoned/raw-byte name. Same identity gap as the direct TLS route, now also on
  the proxy hop.
- **No h2 to the proxy on either route.** Go's default transport offers
  `h2,http/1.1` to an `https` proxy as well; the raw transport offers
  `http/1.1` only, and the ordinary route's reqwest deliberately clears ALPN
  on the TLS-to-proxy configuration (`connect.rs`:
  `tls_proxy.alpn_protocols.clear()`, because the tunnel needs HTTP/1.1
  CONNECT). Stage 5's h2 therefore reaches origins, not TLS proxies. (Go would
  also use h2 *to the proxy* for an `http` target if it negotiated it.)
- **No pooling, resumption or `Proxy-Connection`.** One connection per hop, a
  fresh handshake to the proxy and, for `https`, a fresh nested handshake —
  the same shape as the rest of the raw route.
- **SOCKS reply bytes beyond the documented shape** (extra trailing bytes,
  pipelined data) are left on the stream for the HTTP response, exactly as
  Go's unbuffered `io.ReadFull` reads leave them.
- **A non-UTF-8 origin host under SOCKS** is refused before the proxy dial
  (the shared `canonical_host`), where Go would send the raw bytes as a name;
  the same residual as the `CONNECT` authority.
- **SOCKS with a proxy URL userinfo whose password is absent** sends an empty
  password, as Go's `u.Password()` reports it; there is no way to express
  "no password" separately in the protocol.

**Moss implications.** No API, manifest or wire change. An exact-target
library URL that Go keeps (literal or percent-encoded dot segments, a raw
query byte, a numeric-shorthand or mixed-case host, an explicit default port)
now also works when the moss host's `HTTP_PROXY`/`HTTPS_PROXY` is an
`https://` proxy or a `socks5`/`socks5h` proxy: TLS to the proxy is verified
against the proxy's own name with the platform verifier, a SOCKS target is
resolved by the proxy (never locally), and the proxy's credential stays on its
hop. `NO_PROXY`, the loopback bypass, the CGI refusal and every error text are
unchanged. An `https` proxy that insists on h2, or a proxy/origin host rustls
cannot spell, is the remaining way such a URL fails where Go might succeed.

## HTTP/2 on the ordinary route (2026-11-16, stage 5)

> Supersedes the residual that said the ordinary route already spoke h2. It
> did not; see the correction below. The raw exact-target transport is *not*
> part of this change and stays HTTP/1.1-only.

**Decision.** Enabling Go parity for HTTP/2 means enabling reqwest's `http2`
feature on the ordinary (representable-URL) route. Go's `DefaultTransport` sets
`ForceAttemptHTTP2`, so for an `https` origin it offers ALPN
`h2, http/1.1` and uses h2 when the server selects it; an h2-only origin
therefore works under Go. The port had `default-features = false, features =
["rustls", "socks"]`, which left `http2` off: reqwest's rustls ALPN list was
`["http/1.1"]`, and an h2-only origin failed here. Nothing in the raw writer
changed; its explicit `http/1.1` ALPN is a separate constraint (it writes
HTTP/1.1 bytes and must never be mistaken for an h2 peer).

**Correction (false claims).**

- "reqwest's route still negotiates h2 for representable URLs" was **false**.
  The feature was off. The statement is corrected at its stage-2 site, and the
  same claim in `docs/plans/rust-port-handoff.md` is corrected there.
- The Go oracle hid the gap: `GO_HTTPFILE` built
  `&http.Transport{Proxy: http.ProxyFromEnvironment}` and set
  `TLSClientConfig` for test roots. Go deliberately disables HTTP/2 for a
  hand-built transport with a non-nil `TLSClientConfig` unless
  `ForceAttemptHTTP2` is set, so the "Go oracle" was h1-only too. It now clones
  `http.DefaultTransport` (which carries `ForceAttemptHTTP2`) and only replaces
  the root store, timeout and handshake bound. A test that compares two
  identically downgraded clients proves nothing; the sabotage below shows the
  difference.

**Implementation.**

- `crates/vod/Cargo.toml`: `reqwest` features are now
  `["rustls", "socks", "http2"]`. This enables `h2`, `hyper/http2`,
  `hyper-util/http2` and `hyper-rustls/http2`; reqwest's `HttpVersionPref::All`
  path then sets `alpn_protocols = ["h2", "http/1.1"]` on the **origin** TLS
  config. Its separate proxy TLS config clears ALPN (`connect.rs`):
  `http2` therefore covers origins, not TLS proxies.
- No production code path selects h2 manually, sets `http2_only`, or changes
  the redirect loop, proxy matcher, headers, timeouts or body handling. h2 is
  negotiated only by TLS ALPN; plain `http` remains HTTP/1.1 (Go has no h2c
  prior knowledge either).
- `HttpClient::new_with_test_roots` (test-only) now applies the injected roots
  to reqwest as well, via `tls_certs_only`, and to the raw route as before.
  `tls_certs_only` is deliberate: `add_root_certificate` still uses
  `rustls-platform-verifier`, whose Apple subscriber-validity policy rejects
  the embedded 10-year test leaf. Production builds are untouched and keep the
  platform verifier on both routes.
- `GO_HTTPFILE` gained `VOD_GO_READS` (`off:len` list; a negative offset counts
  from the end) and emits `READCHILD <i> read <off> <n> <hex> <kind>` lines.
  Without the variable the old single 64-byte read and its
  `PROXYCHILD <i> ok|err` line are byte-for-byte unchanged, so no existing
  comparison moved to the new path.

**Tests (local h2 TLS origin, Go oracle).** The harness in `proxy_tests.rs` is
a real hyper server over tokio-rustls with configurable ALPN. It records the
negotiated protocol, the HTTP version, the target and the headers, serves
ranged 206 responses with a strong ETag and Last-Modified, and can stall. It
closes a connection that negotiates no ALPN even though rustls accepts one:
otherwise a client without ALPN support would fall back to HTTP/1.1 and look
successful.

- `h2_tls_origin_range_reads_and_auth_match_go` — h2-only origin. Open with a
  64-byte window, then a read served from the window, a refill outside it, a
  read larger than the window, and a tail read that ends at EOF. Both clients
  read the exact expected bytes; all four origin hits are `HTTP/2.0` with ALPN
  `h2`; Range is `0-63`, `80-143`, `400-599`, `936-999`; refills carry
  `If-Match: "v1"`; the URL userinfo arrives as
  `Authorization: Basic dXNlcjpwYXNz`.
- `h2_tls_origin_redirects_match_go` — a 302 from one h2 origin to a second;
  both hops are h2 on both clients and the final bytes match. This proves the
  redirect loop's fresh reqwest request still negotiates h2.
- `tls_origin_without_h2_still_uses_http1_match_go` — the control: an origin
  that offers only `http/1.1` negotiates down, both clients read identical
  bytes and every hit is `HTTP/1.1`. Offering h2 costs no HTTP/1
  compatibility.
- `h2_tls_origin_deadline_matches_go` — an h2 origin that records the request
  and never sends a response head is `Client.Timeout` on both clients
  (`deadline`, under 2 s), not a hang.
- `h2_tls_origin_through_connect_proxy_matches_go` — h2 inside a real
  plain-HTTP `CONNECT` tunnel (the existing tunnelling proxy double): one
  CONNECT with the right authority and no invented credential, then an h2
  origin request whose userinfo `Authorization` survives and whose
  `Proxy-Authorization` is absent.

**Sabotage evidence (each change reverted).**

- Remove `http2` from reqwest's features: `h2_tls_origin_range_reads_and_auth_match_go`
  fails at open with `vod: http request failed: connection error` — the
  h2-only ALPN has no common protocol. This is the exact failure the change
  fixes.
- Revert the Go oracle to the hand-built `&http.Transport`:
  Go connects with no ALPN and `HTTP/1.1`; the test fails on
  `alpn: ""` / `version: "HTTP/1.1"`. The old oracle would have compared the
  port against a downgraded Go client and missed the gap.

**Verification (macOS host).**

- `VOD_REQUIRE_GO_ORACLE=1 cargo test -q -p vod --lib source::httpfile` →
  **134 passed**, 0 failed (was 129; five added).
- `VOD_TEST_CORPUS=/Users/littlerandom/development/kownip/vod/tests/corpus/files
  VOD_REQUIRE_GO_ORACLE=1 cargo test -q --workspace --offline
  -- --skip smoke_audio_rendition` → exit 0: **802 library tests** plus 10, 1,
  1, 67, 1, 1, 3, 1, 4, 1, 2 (1 ignored) in the integration binaries. The
  skipped `transcode::ffargs::smoke_tests::smoke_audio_rendition` failed once in
  the unsuppressed parallel run (`["seg-1.m4s", "seg-2.m4s"]` vs three
  segments) and passes alone; it is an unrelated ffmpeg/timing flake and no
  transcode or ffargs code was touched.
- `cargo fmt --all -- --check` clean; `cargo clippy -p vod --lib --tests`
  reports no warning in `httpfile/mod.rs` or `httpfile/proxy_tests.rs`
  (pre-existing warnings elsewhere are unchanged).

**Residual (precise).**

- **The h2 `User-Agent` differs.** Go's HTTP/2 transport sends
  `Go-http-client/2.0` when the request has no explicit User-Agent; the port
  sets reqwest's client-wide `Go-http-client/1.1` (Go's HTTP/1 spelling).
  reqwest writes the header before ALPN is known, so it cannot choose per
  negotiated protocol. Servers that key on the UA see `1.1` where Go sends
  `2.0` over h2. The tests pin both spellings so the difference is visible; a
  fix needs a reqwest hook (or an h2 request writer) that does not exist here.
- **Raw exact-target route: still HTTP/1.1-only.** A raw hop whose Go target
  the WHATWG parser rewrites still fails against an origin that requires h2
  where Go succeeds. That is a deliberate separate transport constraint, not
  something this stage claims to close.
- **A custom Go transport that disables h2 has no Rust equivalent.** Passing a
  hand-built `http.Transport` with a non-nil `TLSClientConfig`/`DialContext`
  and no `ForceAttemptHTTP2` makes Go offer `http/1.1` only; this `HttpClient`
  has no switch to stop offering h2. Against ordinary servers the result is the
  same; against an h2-only server this port would succeed and such a Go client
  would fail. `OpenURL`'s nil client / `http.DefaultClient` semantics — the
  documented case — are the ones matched here.
- **h2 to an `https` proxy is not offered.** reqwest keeps a second TLS config
  for proxy connections with ALPN cleared (`connect.rs`:
  `tls_proxy.alpn_protocols.clear()`), because the tunnel needs an HTTP/1.1
  `CONNECT`. Enabling `http2` therefore covers the origin connection only. Go
  offers `h2, http/1.1` to an `https` proxy, so an h2-only TLS proxy still fails
  on this route (and on the raw route). The tests prove h2 to the origin
  directly and through a plain-HTTP `CONNECT` tunnel, not to a TLS proxy.
- **hyper's h2 settings are not Go's.** Flow-control windows, max concurrent
  streams, frame/header-list caps and keepalive pings are hyper defaults, not
  Go's. The tests are sequential ranged reads; a server that depends on a
  Go-specific h2 setting under concurrency could still differ.
- **h2 wire spelling on the ordinary route** is reqwest/hyper's:
  lowercase header names, `:authority` instead of `Host`, no
  `Connection`/`Accept-Encoding` surprises beyond what the request writer
  already had. This is the pre-existing reqwest-route residual, now also on h2;
  it is not the raw route's byte-exact `Request.write` guarantee.
- **Test-only trust seam.** The h2 tests verify with injected roots via
  `tls_certs_only`; production still uses the platform verifier, and the
  platform-policy tests are unchanged. No production certificate policy
  changed.

**Moss implications.** No API, manifest, metadata or wire change. A remote
library URL served by an h2-only or h2-preferring origin now behaves as it does
under Go instead of failing with a transport error; an HTTP/1.1-only origin is
unchanged, proved by the h1 control. Moss does not call `OpenURL` today, so no
live moss path changes; a future remote source gets Go's default ALPN rather
than the previous `http/1.1`-only offer. A server that keys on the h2
`User-Agent` sees the port's `Go-http-client/1.1` instead of Go's
`Go-http-client/2.0`; that is the one observable header difference introduced.
The raw exact-target route's h2 limitation, the custom-transport residual and
the h2-only TLS proxy case above are the remaining differences in this area.

## Completion pass: Task A of the vod completion plan (2026-11-16)

The port moved to the moss orchestrator (T3 thread
`5fc99b0e-00af-4801-804a-bf6b7ff01adc`); this section is Task A of
`docs/plans/vod-completion-plan.md`, items 1-9. Work happened in
`/Users/littlerandom/.t3/worktrees/rust-port/vod` (branch `rust-port`, HEAD
`89bb202b`), uncommitted: **no commits, pushes, resets or cleans**, no Go file,
`go.mod`/`go.sum`, `reference/`, snapshot, golden or corpus content touched,
and the main checkout's corpus used read-only. Every cargo test, oracle and
server ran under `timeout`, and every server the tests started was killed. The
Go implementation is the oracle throughout; `VOD_REQUIRE_GO_ORACLE=1` makes a
missing oracle fail instead of skip.

### 1. Tree inspection

`git status` is 35 modified and 26 untracked entries — the port, plus
`docs/moss-vod-port-handoff.md` — and the set did not change during this pass.
`cargo check --workspace --all-targets --offline` compiled, so nothing was left
half-edited. `cargo fmt --all -- --check` was **not** clean at hand-over
(`proxy_tests.rs` had unformatted blocks from the cancelled verification task);
`cargo fmt --all` was applied, which changes formatting only.

### 2. Forward-proxy request bytes (handoff limitation 5)

`raw_forward_proxy_header_bytes_match_go` drives a forward proxy whose origin
answers two window reads, and compares the **exact head bytes** of the open and
the refetch with the Go `httpfile` oracle. It also pins the order itself
(`If-Match`, `Range`, then the transport-added `Proxy-Authorization`) and that
the credential appears exactly once. Sabotage: merging the credential back into
the sorted header set fails the test on `open request head` with the byte lists
differing at exactly the `Range`/`Proxy-Authorization` position, so the test
catches the regression it exists for.

`raw_https_proxy_named_dns_sni_matches_go` covers SNI/certificate identity for
the proxy hop: the proxy is named `localhost` in the proxy URL, its handshake
carries that SNI, a certificate for another name fails both clients with a
connection error and **no** proxy request, and the dial address never decides
the identity. The origin half is already pinned by
`raw_https_proxy_tunnel_matches_go` (inner session SNI = the URL host, verified
against the origin's certificate inside `CONNECT`).

### 3. Nested TLS truncation/EOF (handoff limitation 4)

The reviewer's suspicion was reasoned, never reproduced. It is now a
regression test with a real oracle comparison:
`raw_https_proxy_nested_tls_truncation_matches_go` builds TLS-in-TLS (an
`https` origin through an `https` proxy) and cuts the stream after the same
complete head and `206` with `Content-Range: bytes 0-63/1000` and no
`Content-Length` (an EOF-delimited body, so a 64-byte window read asks for a
65th byte):

| case | what the test does | Go | port before | port now |
|---|---|---|---|---|
| `inner_mid_record` | partial *inner* TLS record header, close | `unexpected EOF`, 0 bytes | same | same |
| `short_body_clean_close` | 32 of 64 bytes, clean inner boundary | `unexpected EOF` | same | same |
| `clean_close_without_notify` | 64 bytes, inner records whole, close with no `close_notify` | ok, 64 bytes | `unexpected EOF` | ok, 64 bytes |
| `outer_mid_record` | 64 bytes, inner whole, partial *tunnel* record | ok, 64 bytes | `unexpected EOF` | ok, 64 bytes |

The discovery: Go's rule is **per layer** — `crypto/tls/conn.go` turns an
`ErrUnexpectedEOF` from the connection into `io.EOF` "if and only if at the
record boundary" (`c.rawInput.Len() == 0`), i.e. the session's *own* framing,
not the transport's. A session nested in a tunnel therefore accepts a close of
the tunnel when its own records end cleanly, and the port was consulting an
EOF flag that a nested session never sets (it only ever sees the tunnel's
error). `TlsByteStream::poll_read` now reports a boundary close as a clean
end-of-stream at every layer and leaves a partial record an error, which is the
same rule and gives the same answers for both framed and EOF-delimited bodies.
A short read is still never a success: the two short cases above are errors on
both clients.

The test double gained `TlsProxy::start_scripted` and two explicit `Step`
variants — `WireRaw` (the inner session's record layer, i.e. the outer TLS
stream) and `WireTcp` (below both sessions) — so each layer can be cut
independently.

### 4. Plan V3 (h2 `User-Agent`): blocked on a decision, not done

Go's HTTP/2 transport sends `Go-http-client/2.0` when the request has no
explicit UA; the ordinary reqwest route sends `Go-http-client/1.1` over h2 (the
h1 spelling). This could not be fixed inside reqwest: 0.13.5 merges its
client-wide default headers, UA included, into the request in
`Client::execute_request` (`src/async_impl/client.rs:2631-2664`) **before**
hyper has a connection, so the value cannot depend on the negotiated ALPN, and
the only per-request hook (`connector_layer`) receives a `Uri` and cannot edit
headers. Two coherent implementations exist and both need a decision the plan
does not make for us:

- hand-written HTTP/2 transport for `https` hops (the raw writer already has
  the dial/proxy/TLS plumbing, but ALPN is only known after the handshake, so
  *every* `https` hop would move off reqwest and lose its connection pool — a
  regression plan V2 does not authorise);
- accept the difference (current state), documented in the handoff with the
  exact reqwest merge point.

The existing tests pin both spellings on purpose so the difference stays
visible. No certificate, proxy or credential behaviour is involved.

### 5. Plan V4: `-pprof`

The flag now parses into the options (Go's usage text is unchanged, byte for
byte) and `main` writes exactly one standard-log warning:
`-pprof: profiling is not available in this build; no pprof listener started at
<addr>`. It validates nothing and binds nothing. `crates/vod-cli/tests/pprof.rs`
asserts the single warning and its address, that Go's `pprof on http://…`
success line and any `pprof listen:` error are absent, that the content
listener still serves 404, that the test's own socket on the requested address
never sees a connection, that the warning is absent without the flag, and that
an unusable address still serves. The previous behaviour (accepted and silently
ignored) fails all of these, so a regression cannot pass as compatibility.

### 6. Plan V6 / moss R12: Postgres `Database` off the runtime

`postgres::Client` owns a current-thread `tokio::Runtime`; dropping it (and
`Runtime::block_on` during `connect`) panics inside another runtime
(`postgres-0.19.14/src/connection.rs:66`). Now:

- `Database::postgres` runs the connect on a plain `std::thread` and joins, so
  construction is valid from any context, async included.
- `Database::drop_connection` moves a Postgres client to a plain
  `std::thread` for its drop and joins, so `Drop` and `close()` are safe
  anywhere and `close` stays synchronous. SQLite still drops in place.
- `ping()` decodes no columns: `SELECT 1` is `int4`, which the previous
  `Column::Int64` decode rejected on Postgres ("error deserializing column 0")
  — a real bug the new test found. SQLite is unaffected.

Tests (env-gated on `VOD_TEST_POSTGRES_DSN`, Docker `moss-port-pg` on 55432,
`postgres://postgres:moss@127.0.0.1:55432/postgres`):
`postgres_database_survives_a_runtime` (`#[tokio::test(flavor =
"multi_thread")]`: construct in the runtime, `ping` on a blocking task, drop in
the runtime), `postgres_close_inside_a_runtime` (close in the runtime, then a
statement reports `database is closed`), and
`sqlite_database_drops_inside_a_runtime` (the non-Postgres drop path). All
four `database::tests`, including the existing Postgres store contract, pass
with the DSN. Sabotage: reverting `drop_connection` to drop the client in place
fails both Postgres runtime tests with the panic above.

### 7. The two flaky tests

- `raw_https_proxy_identity_matches_go`. **Root cause found.** Its
  stalling-TLS-proxy double parses whatever arrives as an HTTP head, and a TLS
  ClientHello is binary that the line reader splits on a stray LF, so it
  occasionally produced something head-shaped; the hit was then recorded and
  the "a head was sent before TLS" assertion failed. Instrumented runs showed
  the recorded `first` line starting `16 03 01 …` (a handshake record) in 4 of
  200 runs. Fix: the double records a hit only for an HTTP/1 request line
  (`is_http_request_line`: method, target, `HTTP/1.x`), which is the only thing
  an HTTP proxy should count; the stall/response behaviour is unchanged. After
  the fix: **0 failures in 200 runs**, 4-way parallel.
- `transcode::ffargs::smoke_tests::smoke_audio_rendition`. **Not
  reproduced.** ~40 targeted runs, including 7-way parallel invocations and 40
  CPU burners on 10 cores, were green, as were 15 whole-`source::httpfile`
  runs and the three full workspace runs. The only recorded failures were in
  fully parallel suites, with the signature "fewer uploaded segments, ffmpeg
  exit 0", i.e. the real encoder saw its input end early (a killed or failed
  encoder would exit non-zero, and the server cannot lose an upload silently:
  it inserts before writing the 201). The fix is a real resource bound, not a
  retry or skip: the three real-encoder smoke tests in that module share
  `real_encoder_bound()`, keeping at most one real encoder alive from it at a
  time. This is recorded as mitigation with the evidence above, not as a
  proven root cause.

### 8. Verification

- `cargo fmt --all -- --check`: clean.
- `cargo clippy --workspace --all-targets --offline`: no error; 133 warnings
  workspace-wide, all pre-existing (none in `database.rs`, `raw.rs`,
  `proxy_tests.rs`, `ffargs.rs`, `tests/pprof.rs`; the two in
  `vod-cli/src/main.rs` are at unrelated pre-existing lines). Sabotage-style
  reverts and the fixes above introduced none.
- Three consecutive **unskipped** full runs of
  `VOD_TEST_CORPUS=/Users/littlerandom/development/kownip/vod/tests/corpus/files
  VOD_REQUIRE_GO_ORACLE=1 cargo test -q --workspace --offline`: all exit 0,
  each **809 library tests** plus 10, 1, 1, 67, 1, 1, 3, 3, 1, 4, 1, 2 (1
  ignored) in the integration binaries (55.3 s, 53.5 s, 54.9 s).
- Focused: `source::httpfile` with the oracle — **137 passed** (was 136; +1
  nested-TLS test). Postgres-gated `database::tests` with the DSN above — 4
  passed. `vod-cli`: all suites, including the three new `-pprof` tests.

### 9. Docs

`docs/moss-vod-port-handoff.md` now states the decided architecture (Rust moss
embeds Rust vod directly through `../vod/crates/vod`; no FFI — the Go `vod.New`
/ `*sql.DB` description is the Go moss only), gives each limitation a status
with evidence, and replaces the stale validation section with the numbers
above. This section is the dated record for the pass.

### Residual (Task A scope)

- **V3 h2 `User-Agent`** is un-implemented by design decision, see above.
- **Raw exact-target route is still HTTP/1.1-only.** A raw hop to an
  h2-required origin still fails where Go succeeds; unchanged and separate from
  the nested-TLS work (plan V2 accepts the raw route's constraints).
- **h2 `User-Agent` to an `https` proxy** is part of V3 (same reqwest merge
  point; no h2 to TLS proxies at all on either route).
- `smoke_audio_rendition`'s flake is bounded, not explained; see item 7.
- Task B (gates, differential, `vod-test`, database interop, moss O28 removal)
  is untouched by this pass.

## Task B-vod: reference gate, differential, vod-test and database interop (2026-11-16)

Task B items 1-5 of `docs/plans/vod-completion-plan.md`, run in this worktree
against `cargo build --release --offline` from this tree. Nothing committed.
Item 6 (moss O28) is another agent's work and is not covered here.

### 1. Corpus and `make ci`

- `make -C tests corpus-restore` restored 20 files from
  `~/.cache/kownip-vod/corpus` and re-verified every pin (`corpus-verify: OK -
  20 pinned files match`). Plan V5: no regeneration.
- `make -C tests ci` **exit 0**: check-oracle 50 passed / 0 failed, goldens
  matched 28 / 0 failed, reference 31/0/9 (0 known defects), reference-mkv
  33/0/5 (14 known reference defects), differential positive control 33/33,
  selftest 26/0, `go build`/`go vet`/`go test ./...` green.

### 2. `ci-go`, Go vs Rust

Both exit **2**, with identical output after normalising the base URL:
`45 passed / 2 failed / 5 skipped`, failing exactly `hls hevc_aac.mp4` and
`hlsfmp4 hevc_aac.mp4`. Detail: a 3000-tick (33.3 ms) in-stream PTS gap on the
audio track at the segment 1→2 and 2→3 boundaries, with the Go server printing
the same values (450000 vs 447000, 810000 vs 807000). That is Go's own output
reproduced exactly, i.e. a pre-existing oracle expectation (plan V7), not a
port defect. `ci-go` stops at `run_reference.sh`, so its grammar steps were run
separately: **4/4** HLS and **11/11** DASH rules pass on both servers.

### 3. Differential

`tests/differential/compare_servers.py` (11 `.mp4` fixtures × hls/hlsfmp4/dash):
**Go vs Rust 33/33 PASS, 0 allowed, 0 FAIL**. Reference vs either server is
2/33 (31 FAIL) with identical logs once the port is normalised — the
reference's DASH-WebM manifest/init gap (tests/README.md F1) — so the two
implementations are indistinguishable to the tool.

### 4. `vod-test` full suites

`--vod-bin` for each binary, `--corpus` the restored worktree corpus:

| grammar | Go | Rust | failing ids |
|---|---|---|---|
| v2 | 1043 / 15 / 3 / 16 xfail | 1043 / 15 / 3 / 16 | identical set |
| legacy | 924 / 15 / 124 / 14 | 924 / 15 / 124 / 14 | identical set |

The 15 shared ids are `test_h_playback.py::test_expectation_table_records_the_browser_it_was_measured_on`
(Chrome 156 table vs 157 installed), `test_q1_non_hls_ts_is_404_even_with_ffmpeg`
(the server answers 200 for an `hlsfmp4` master with a transcode token), six
`test_q2_malformed_token_is_400[…]` cells (404 with the not-enabled /
`hevc is offered in fMP4 segments only` error instead of the expected 400), and
`test_q7`, `test_q10`, `test_q11`, `test_q12`, `test_q14`, `test_q17`,
`test_q18`, which all count the fake `ffmpeg`'s `-i` runs: vod's startup
hardware probe (B8 probes every candidate backend plus software) runs a real
encode and read-back through `-ffmpeg`, so the count is 2 where the test wants
1 (or 1 where it wants 0). Every id fails with the same assertion on Go, so
this is the suite lagging the server, not the port.

### 5. Database interop, both directions

SQLite (the CLI's `-index-db`, 5 corpus MKVs × 12 artifacts = 60 requests):

- Rust wrote the database while serving; Go served from a copy: **60/60
  artifacts byte-identical** (byte compare plus a summary of status + SHA-256).
  Go's own `LoadEvent.Source` was `index` for all five MKVs on a second copy.
- Go wrote it; Rust served from a copy: **60/60 byte-identical**. Rust's
  `index_stats()` was `(5, 0)` with `index_parse_count() == 0`, and the copy
  was opened read-only so a miss could not repair the oracle.

Postgres (`moss-port-pg` on 55432, one schema per direction, driven through
the public API because the CLI has no Postgres flag; the Go side is an
out-of-tree `go test -overlay` driver, so nothing was added to the tree):

- Go wrote `vod_interop_go` (cold parse of all five MKVs + one
  `vod_transcode_init` row); Rust read it: **5/5 index hits, 0 writes**, 60/60
  statuses, 39/39 body SHA-256, init row byte-identical.
- Rust wrote `vod_interop_rust`; Go read it: `Source == "index"` for all five,
  unchanged row count, the same 60/39 and the same init row. Both writers'
  reports are identical, including the init key hash `67d7487b…`.

Transcode init cache, end to end on SQLite: the ffmpeg path is part of the key,
so one path string was used, switched between a copy of the real ffmpeg and a
wrapper that refuses every encode. Rust pinned the init, Go served
`init-v1-a1-qh480r1000.mp4` from the row with no encode possible (200, 1346
bytes); Go pinned it and Rust served the same. Both pinned identical 1346-byte
inits.

### Bug found and fixed: the transcode stream key lost the inode

The init-cache check failed in both directions at first. The stored keys were
different (`9d79f06f…` vs `6412304e…`) while the served init was identical.
Dumping the transcode `StreamKey` hashes from the debug log (`stream=` on the
segment-upload lines) gave Rust `3a56fbcb030b95e1216e049132b133c9` and Go
`3ac32460c1df8fcaca32ff7d3ee51237`; recomputing Go's 13-field hash from the
fixture showed the only difference was the version field: Go's key used
`3206152-1794851404787636984-480577568` (size-mtime_nanos-**inode**) and the
port used `3206152-1794851404787636984`. Reproducing both hashes exactly
confirmed it.

Rust's `asset_version` rebuilt the version as `size-mtime_nanos`, but Go's
`httpx.AssetVersion` is `asset.file.Version()`, which on unix includes the
inode (`internal/source/version_unix.go`). Dropping it changed every transcode
stream hash — segment cache names, and the init-cache key — so Rust and Go
could never reuse each other's pinned init. Fix:

- `httpx::cache::Asset` carries `version: String`, set from `File::version()`
  on the cold-parse path (`Asset::from_loaded`) and on the index-blob path
  (`engine.rs` decode, since the blob does not store it);
- `transcode::asset_version` returns it (Go's contract);
- `asset_version_is_the_source_file_version` in `cache.rs` pins that the asset
  version equals the file version and, on unix, keeps Go's three components.

Only Rust changed. After the fix the init-cache check passes in both
directions, the full workspace suite is green (**813** library tests), the
differential is 33/33, `ci-go` is unchanged (same 45/2/5), both `vod-test`
grammars give the identical counts and ids, `cargo fmt --all -- --check` is
clean, and clippy is back at 133 warnings, all pre-existing.

### Residual

- The two `ci-go` `hevc_aac.mp4` failures and the 15 `vod-test` ids are
  pre-existing on Go (plan V7): reported, not fixed, not worked around.
- No WebKit build here, so the browser parity case stays Chrome-only.
- Item 6 (moss O28) and Task C (clippy `-D warnings`) are not part of this
  pass.

## Task C: vod clippy clean under `-D warnings` (2026-11-16)

Task C of `docs/plans/vod-completion-plan.md`: `cargo clippy --workspace
--all-targets --offline -- -D warnings` must pass with **no behaviour change**.
Same worktree, same dirty tree, nothing committed and nothing outside Rust
sources touched.

### 1. Result

| gate | before | after |
|---|---|---|
| clippy warnings (workspace, all targets) | 133 pre-existing | **0** |
| `cargo clippy ... -- -D warnings` | failed | **exit 0** |
| `cargo fmt --all -- --check` | clean | clean |

The fixes are code fixes for every lint where the suggested change is
provably equivalent for the operand types. Three item-level allows and the
three crate-level ones remain, each with a one-line reason.

### 2. What was fixed (by lint)

- **`needless_borrow`** (20 sites): `&error.message()` / `&err.message()` where
  `message()` already returns `&str`, in the logger calls of `httpx/{server,
  container,engine}.rs`, `transcode/{initcache,initcache_sql,session}.rs`.
- **`tabs_in_doc_comments`** (9 lines, `capability/mod.rs`): tab-indented Go
  doc block re-indented with spaces; text unchanged.
- **`useless_vec`** (11, `source/httpfile/httpfile_tests.rs`): `&mut vec![0u8;
  N]` → `&mut [0u8; N]` (both coerce to the `&mut [u8]` the reader takes).
- **`unnecessary_map_or`** (7): `map_or(false, f)` → `is_some_and(f)`; the
  `Result` forms (`SystemTime::duration_since`) → `is_ok_and(f)`; one
  `map_or(true, f)` → `is_none_or(f)`.
- **`manual_is_multiple_of`** (9): `x % n ==/!= 0` → `x.is_multiple_of(n)`
  (unsigned operands, same value and no new overflow).
- **`needless_range_loop`** (7): fixed where the index only selected from one
  table (`goflate::bitwriter` literal/codegen loops, `goflate::inflate`
  `CODE_ORDER` loops) by iterating the table/slice. Two kept with an allow: the
  `leafCounts[level][i] = leafCounts[level-1][i]` row copy in
  `goflate::huffman` (a `split_at_mut` rewrite would obscure Go's indexing) and
  the clip-range walk in `segment/ranges.rs`, which drives the duration and
  original-time tables and the `min`/`max` bounds by the same index as Go's
  `for i := min; i <= max; i++`.
- **`unnecessary_cast`** (6) and **`useless_conversion`** (2): identity casts
  (`u32→u32`, `i32→i32`, `u64→u64`) and `String::into()`/`into_iter()` in
  arguments, removed.
- **`field_reassign_with_default`** (4): struct-literal or `..Default::default()`
  initialisers for `Mp4aConfig`, `AudioSpecificConfig`, `hls::Config`,
  `AtomInfo`; every field is still assigned exactly where it was.
- **`manual_range_contains`** (1 of 2): the HEVC `abs_delta` bounds use
  `!(1..=32768).contains(&abs_delta)` (integers). The tone-map luma check in
  `transcode/hw.rs` keeps `luma < TONE_MAP_MIN_LUMA || luma > 235.0` with an
  allow: `RangeInclusive::contains` is false for NaN, so the rewrite would flip
  Go's `case luma < ToneMapMinLuma || luma > 235:` from accept to reject on a
  NaN luma.
- **`manual_pop_if`** (2), **`manual_div_ceil`** (2), **`manual_clamp`** (1),
  **`implicit_saturating_sub`** (1), **`manual_checked_ops`** (1),
  **`manual_contains`** (2), **`int_plus_one`** (1), **`len_zero`** (1),
  **`redundant_field_names`** (1), **`needless_lifetimes`** (1),
  **`collapsible_if`** (1), **`needless_return`** (2), **`io_other_error`**
  (2), **`manual_inspect`** (1), **`err_expect`** (2), **`manual_repeat_n`**
  (2), **`manual_slice_fill`** (2), **`useless_format`** (1),
  **`needless_borrows_for_generic_args`** (1), **`unnecessary_mut_passed`**
  (1), **`assertions_on_constants`** (1): mechanical, all checked for
  equivalence on the concrete operand types (`pop_if` on the tail element,
  `div_ceil`/`saturating_sub`/`checked_div` for unsigned/integer values, the
  same `io::Error` construction, `expect_err` instead of `err().expect`).
  `assertions_on_constants` became a `const _: () = assert!(...)` compile-time
  drift guard, which is stricter (it cannot be optimised out) and still a test
  target concern only.
- **`unused_imports` / `unused_mut` / `unused_variables` / `unused_assignments`**
  (5 + 4 + 1 + 3): imports and `mut`s that the code no longer needed; a dead
  `let not_selected = ...` fixture binding; a dead `count = count
  .saturating_sub(n)` in `mp4::frames` (the value is overwritten by the next
  `stts_entry` before it is read, checked against Go's loop); a dead `end`
  initialiser in `transcode::loopback`; and the `replan` flag in
  `Manager::await_segment`, whose value never reached the caller — the return is
  `Await::Replan` exactly when the match left `out` empty, which is Go's
  `(nil, replan, nil)` split.
- **`large_enum_variant`** (`httpx::container::LoadedFile`): the two large
  variants now hold `Box<ContainerTracks>` and `Box<media::Track>`; the values
  are moved through, so only the allocation site changed.
- **`items_after_test_module`** (`httpx/bodies.rs`): the `mod tests` block moved
  after the functions it exercises; no test body changed.
- **`type_complexity`** (`vod-cli/src/main.rs`, test helper): a
  `ParsedResponse` type alias instead of the inline nested tuple.

### 3. Allows kept, and why

- `crates/vod/src/lib.rs`: `non_upper_case_globals, non_snake_case, dead_code`
  (Go identifier spelling, and Go API ported ahead of an in-crate caller — 34
  items; removing it would delete ported code), `too_many_arguments` (Go
  parameter lists), `type_complexity` (27 sites: Go multi-value returns and
  `func`-typed fields, which become tuples and boxed closures).
- `segment/ranges.rs` and `goflate/huffman.rs`: `needless_range_loop`, as above.
- `transcode/hw.rs`: `manual_range_contains`, as above.
- `vod-cli/src/main.rs`: `too_many_arguments` on `transcode_options` (Go
  signature), already present and now commented.
- `media/mod.rs`: `non_upper_case_globals` on the `CodecId` constants
  (`VOD_CODEC_ID_*` spelling), already present and now commented.
- Removed: two dead `#[allow(unused_imports)] use ... as _x;` shims
  (`codec/mod.rs`, `api/engine.rs`) and a `#[allow(dead_code)]` test helper in
  `api/engine_tests.rs` that nothing called.

### 4. One regression caught and fixed on the way

The first `offset_freq` rewrite used `self.offset_freq[4..num_offsets]`, which
panics when `num_offsets < 4`; Go's `for i := 4; i < numOffsets; i++` is an
empty loop there. Seven tests failed in the first post-change run
(`goflate::*`, `httpx::index_tests`, `httpx::indexblob`) and the rewrite became
`.skip(4).take(num_offsets.saturating_sub(4))`, which keeps the empty-range
behaviour. This is exactly the class of change the plan's "behaviour must not
change" rule is about.

### 5. Verification (all in this worktree)

- `cargo fmt --all -- --check`: exit 0.
- `cargo clippy --workspace --all-targets --offline -- -D warnings`: exit 0,
  0 warnings.
- `VOD_TEST_CORPUS=<worktree>/tests/corpus/files VOD_REQUIRE_GO_ORACLE=1 cargo
  test -q --workspace --offline`: **twice, both green**, no filter, no skips
  added. 813 library tests plus 10 / 1 / 1 / 67 / 1 / 1 / 3 / 3 / 1 / 4 / 1 / 2
  (1 ignored) in the integration binaries.
- `make -C tests ci`: **exit 0**. `corpus-verify: OK - 20 pinned files match`;
  check-oracle `passed 50, failed 0, skipped 0`; `goldens: matched 28, failed
  0`; faithful reference `passed 31, failed 0, skipped 9, known reference
  defects 0`; MKV reference `passed 33, failed 0, skipped 5, known reference
  defects 14`; differential positive control 33/33; selftest 26/0; the Go
  module's `go build`/`go vet`/`go test ./...` green.
- Differential Go vs Rust: `go build -o /tmp/vod-go-c ./cmd/vod`, Rust rebuilt
  with `cargo build --release --offline`, both serving the worktree corpus on
  `127.0.0.1:18951`/`:18952`; `tests/differential/compare_servers.py` over the
  11 `.mp4` fixtures × hls/hlsfmp4/dash: **33/33 PASS, 0 allowed, 0 FAIL** (rc
  0). Both servers were killed afterwards; ports 18951-18952 are free.

### Residual

- The `dead_code`/`type_complexity` crate-level allows are deliberate porting
  policy, not debt to burn down blindly: the items they cover are Go API and Go
  multi-returns. Removing them would delete ported surface, not fix a defect.
- Task B item 6 (moss O28) and the plan V3 decision are unaffected by this
  pass.

## Flaky httpfile counters: foreign loopback traffic, not the port (2026-11-16)

> **Corrected later the same day: this section's fix was incomplete and its
> claim that the flake was gone was wrong.** Filtering *plaintext* probes out of
> the counter left the same defect for a foreign **TLS** client, which is what
> the lead's re-runs hit (about one run in three, alone). See
> "Handshake counters are not attributable: the real cause (2026-11-16, later)"
> at the end of this file. Keep reading this section only for the measurement
> history; the diagnosis below is superseded.

Two tests in `crates/vod/src/source/httpfile/proxy_tests.rs` failed in about one
run in three, including when run alone:

- `production_raw_https_does_not_trust_ssl_cert_file` at the
  `accept_count() == 1` assertion, with 3 recorded ("the production
  configuration never started a TLS handshake");
- `raw_direct_response_framing_matches_go` at `origin.hit_count() == 2`, with 3
  ("one request per client").

Both were harness attribution defects, not production defects. The port is
unchanged.

### Root cause

Both origins inferred what the *client under test* did from a counter on a
loopback listening socket. That counter records every connection or request the
socket receives, and a loopback port is a machine-wide, recyclable resource:

- any local process can connect to the port, whatever the test intends, and
- the kernel recycles port numbers, so a client that outlives its own origin (or
  any local probe/agent that walks loopback ports) can land on a port this test
  now owns.

Nothing in the counter can tell those apart from the two children the tests
spawn. The tests therefore asserted a property of the machine, not of the port.

### Evidence

1. **The client under test makes exactly one connection and one request.**
   Temporary instrumentation (reverted) logged every `raw::connect` attempt and
   every `httpfile::open` in the child processes for both tests: every run was
   one `resolve` (`localhost` → `[::1]:P`, `127.0.0.1:P`), one successful dial
   and one request head, over 200+ runs. There is no retry in the code:
   `raw::connect` returns on the first address that connects, `send_chain` has
   no retry, and `open` issues one ranged GET.
2. **The recorded number is the whole test's traffic.** Instrumenting the TLS
   origin's accept counter showed `accepts=1` at the assertion and `accepts=3`
   at the end of the test: one for the Rust child, one for the Go child, one for
   the trusted-CA control. A value of 3 at the rust-only assertion therefore
   needed two connections that were not the Rust child's.
3. **Reproduced by injecting foreign loopback traffic.** A scratch script that
   finds the test binary's LISTEN sockets (`lsof`) and connects to them:
   - `production_raw_https_does_not_trust_ssl_cert_file` failed **20/20** runs
     at the accept assertion (`left` 5..17);
   - `raw_direct_response_framing_matches_go` failed **3/12** runs with
     `left: 3 right: 2` when the probe also sent an httpfile-shaped request
     (cases `interim_1xx_budget_over_10_mib`, `under_10_mib`,
     `headers_over_the_10_mib_cap`).

   A faster probe that follows the kernel's ephemeral allocation then showed the
   attribution directly, with temporary probes on the two tests:
   `raw=2 handshakes=1` (test 1, one bare foreign connect) and
   `raw=3 attributed=2` (test 2, one foreign request).
4. **Go is not the source of the extra connection.** Go 1.26's
   `net.Dialer.DialContext` partitions addresses (`src/net/dial.go:550`) and
   `dialParallel` starts the fallback only after `FallbackDelay` (300 ms) if the
   primary has not returned; the primary here (IPv4, our origin) connects at
   once. `persistConn.shouldRetryRequest` returns false whenever
   `!pc.isReused()`, so a fresh connection is never retried. Go makes one
   accepted connection per request, so the tests' expectations (one per client)
   were right and only the measurement was wrong.
5. **Platform note (measured, not used by the fix).** On this macOS host
   `SO_REUSEADDR` lets a wildcard listener and a specific listener share a port
   number: `bind("0.0.0.0:P")`, `bind("127.0.0.1:P")` and `bind("[::]:P")` all
   succeed, and a connection to `127.0.0.1:P` is delivered to the specific
   listener. `bind(:0)` allocation itself never handed out a port already bound
   (1500 wildcard + 1500 specific sockets, no overlap), so the practical hazard
   is recycled port numbers and foreign clients, which is what (3) reproduces.

### Fix

Only the two tests' measurement changed; no production code changed.

- `TlsScriptedOrigin` counts **connections that begin a TLS handshake**, not
  bare accepts (`handshake_count`, `count_if_tls_handshake`). A TLS client
  always opens with a handshake record (`0x16 0x03 0x01..0x04`), so one dial by
  the client under test counts exactly once; a bare probe or a foreign
  plaintext client counts zero. `peek` is non-consuming, so rustls still sees
  the header. This is also *stronger* evidence for what the test is about: the
  platform verifier was reached and certificate verification is what failed.
  The other call sites of the old counter (`0` assertions for "the origin name
  was never dialled") keep their meaning.
- `ScriptedOrigin` gains `hit_count_for_target`, and
  `raw_direct_response_framing_matches_go` asks for a target unique to this
  process (`/a/../movie.mp4?run=<pid>-<case>`): only the two clients it spawns
  can match it, so a foreign request is not attributed to them. The `outcomes`
  comparisons are unchanged.

### Verification (this worktree)

- Before/after under injected foreign traffic: test 1 went from **20/20 failing**
  to **0/40** (`lsof` probe), **0/25** (156 foreign connects), **0/15** (fast
  probe) and **0/12** (window probe); test 2 went from **3/12 failing** to
  **0/25** (`lsof` probe with request heads) and **0/10** (window probe, 607
  foreign connects with request heads per sweep). A final 10+10 run with both
  tests under the window probe was green.
- Focused, no injection: each test **200 runs, 0 failures** (the two loops ran
  concurrently, so also under load); the whole `source::httpfile` module **20
  runs, 0 failures**.
- `VOD_TEST_CORPUS=<worktree>/tests/corpus/files VOD_REQUIRE_GO_ORACLE=1
  timeout 2400 cargo test -q --workspace --offline`: **exit 0 twice**, 813
  library tests plus every integration binary, no filter and no skip added.
- `cargo fmt --all -- --check`: clean. `cargo clippy --workspace --all-targets
  --offline -- -D warnings`: exit 0, 0 warnings.

### Residual

- Other harness counters in `proxy_tests.rs` (`Origin::hit_count`,
  `ForwardProxy::hit_count`, the proxies' `accept_count`) still record whatever
  reaches their port. They did not flake here because their assertions also
  require a request or because the tests only assert `0`, but the same
  attribution caveat applies. Count only evidence the client under test could
  have produced when adding such an assertion.
- The two fixed assertions still require **exactly** one handshake / one request
  per client; a real retry in the port would fail them.

## Handshake counters are not attributable: the real cause (2026-11-16, later)

The lead re-ran the two "fixed" httpfile tests and
`production_raw_https_does_not_trust_ssl_cert_file` still failed about one run
in three **when run alone** (`left: 2 right: 1` at the
`handshake_count() == 1` assertion). The section above explained the flakes as
foreign *plaintext* traffic and filtered those out. That was wrong, or at least
incomplete: the two recorded connections were real TLS ClientHellos, and a
ClientHello is exactly what the counter was changed to count.

### The stated hypothesis, tested and refuted

Hypothesis to test first: `localhost` resolves to `[::1]` and `127.0.0.1`; when
the handshake on the first address fails certificate verification, the Rust
client moves on and handshakes the second address, while Go does not, so the
number of handshakes depends on whether `[::1]:port` is also live.

Refuted, three ways:

1. **The code cannot do that.** `raw::connect` walks the resolver's addresses
   and returns the first stream it obtains; the TLS handshake happens after it
   returns (`send_routed` → `start_tls`), and a handshake failure propagates out
   of `send_chain`/`open`. There is no second attempt, and `reqwest`'s connector
   also completes the dial before TLS, so its address loop cannot advance on a
   verification failure either.
2. **The client under test dialled once, in every run.** A temporary trace of
   the child's dialler (resolved addresses, each attempt's outcome, the
   completed connection's local address) over 100+ runs showed
   `localhost` → `[[::1]:P, 127.0.0.1:P]`, `[::1]:P` **connection refused**, one
   successful `127.0.0.1:P` dial, one `tls start`. Never two dials, never a
   second `tls start`.
3. **The regression test now pins it.** See
   `raw_https_tls_failure_does_not_try_the_next_address` below.

Go's behaviour, for the record: `net.Dialer.DialContext` advances to the next
address only when the *dial* fails (`dialSerial`, and `dialParallel`'s fallback
after `FallbackDelay`), and `persistConn.shouldRetryRequest` returns false for
`!pc.isReused()`, so a fresh connection's TLS handshake failure is final. Rust
matches that (point 2).

### The real cause, reproduced

The origin's counter records a property of the *machine*, not of the client: any
local process that dials `127.0.0.1:P` and opens a TLS ClientHello is counted,
and a ClientHello from a foreign client is byte-identical in shape to the client
under test's (same SNI `localhost` here). Nothing in an accept, a handshake or a
request head identifies the peer as ours.

Evidence, on this build:

- Injecting **one** foreign TLS connection (a Python `ssl` client with
  `server_hostname="localhost"`) at the origin's IPv4 port during a run
  reproduced the lead's failure **3/3** with the identical message
  (`left: 2 right: 1`, "the production configuration never started a TLS
  handshake"). The accept log showed two TLS accepts with SNI `localhost`; the
  child's own dial trace showed **one** dial and **one** local port, and the
  second accept's peer was the probe's socket, not the child's.
- That is the whole mechanism: one extra TLS connection to the origin's port
  from anything on the machine. It does not have to be a probe: a client whose
  own listener used that port number before the kernel recycled it, or a
  wildcard listener that shares the number with a specific bind (macOS permits
  `bind(0.0.0.0:P)` and `bind(127.0.0.1:P)` together, and a connection to
  `127.0.0.1:P` then reaches the *specific* listener), produces it.
- Measured so it is not hand-waved: 64 ephemeral loopback listeners for 400 s
  recorded **no** foreign connections, and `bind(:0)` never handed out a port
  held by another listener (3000 trials in each direction, wildcard→specific and
  specific→wildcard). So the extra peer was not a port scanner; it had a
  specific reason to dial that port number. Which one it was is not recoverable
  after the fact — and, for a test, should not matter.
- `raw_direct_response_framing_matches_go` had a weaker version of the same
  defect: its unique `?run=<pid>-<case>` target filters foreign *requests*, but
  the request target is data the peer sends, not an identity, and the count was
  still taken from whatever reached the port. It did not reproduce in **160**
  runs here (30 traced, 30 logged, 100 on the final build), so nothing was
  "fixed" by watching it fail; it was converted to the same peer attribution as
  the rest, which is what makes the assertion independent of what else reaches
  the port.

Production was never wrong. The port (and Go) dial once and handshake once; only
the measurement could not tell whose handshake it was.

### Fix: attribute by peer, not by protocol shape

The client under test is the only thing that can say which sockets are its own,
so it says so:

- Test-only trace: `raw::Dialer::default`'s connect closure (a `#[cfg(test)]`
  call, absent from a shipped build) appends the completed connection's local
  address to `$VOD_PROXY_CHILD_DIAL_TRACE`, and `proxy_child_runner` does the
  same for the dialler it installs from `VOD_PROXY_CHILD_DIAL`. Nothing in a
  release build reads that variable and no non-test code path changed.
- The tests read it with `traced_peers()`. `TlsScriptedOrigin` records every
  accept as `(peer, tls, sni)` and exposes `handshakes_from(&peers)`,
  `requests_from(&peers)` and `foreign_accepts(&peers)`;
  `ScriptedOrigin` records `(peer, target)` and exposes
  `hits_for_target_from(&target, &peers)`. A handshake or request from a peer the
  client under test never opened is reported in failure messages and never
  counted.
- Converted assertions: `production_raw_https_does_not_trust_ssl_cert_file`
  (exactly one dial, exactly one handshake from those peers, no request),
  `raw_direct_response_framing_matches_go` (one dial, one request for the
  target from those peers, per case), `raw_connect_certificate_failure_matches_go`
  (the origin is reached through the tunnel, so the peer set is the proxy
  double's own upstream sockets, now recorded by `ForwardProxy::upstream_peers`),
  `raw_proxy_timeout_and_cancel_match_go`, `raw_https_proxy_tunnel_matches_go`
  and the `NO_PROXY`/`HTTPS_PROXY` bypass test (the "never dialled directly"
  assertions, now over the client's peers, with a non-empty-peers guard so they
  cannot pass vacuously).
- The Go oracle cannot report its sockets (it is the shipped Go implementation,
  and Go files are off limits), so a **Go phase asserts an increment**: the run
  added a handshake / a request. A Go count is never exact any more; exactness
  is asserted where it can be attributed.

### New regression test: `raw_https_tls_failure_does_not_try_the_next_address`

One port number bound on `[::1]` **and** `127.0.0.1`, both serving a leaf signed
by a CA neither client is given (`VOD_PROXY_CHILD_CA_FILE`/`VOD_GO_TLS_CA_FILE`
point at a CA that did not sign it, so both fail verification deterministically
on any platform). Assertions: the child dials once, exactly one handshake across
the two origins from its own peers, no request head from them, and Go's error
text equal. A client that moved on after the handshake failure would be visible
twice over — a second traced peer and a second handshake.

The test has teeth: with a temporary simulated retry in `send_routed` (a second
`connect` + `tls_handshake` after the origin handshake fails) it fails at
"one dial: a TLS failure must not advance the address list; peers: [[::1]:…,
[::1]:…]". The patch was reverted.

### Verification (this worktree)

- `production_raw_https_does_not_trust_ssl_cert_file`: **100/100** runs, 0
  failures, alone.
- `raw_direct_response_framing_matches_go`: **100/100** runs, 0 failures, alone.
- The `SSL_CERT_FILE` test is green **8/8** under the injected foreign TLS
  client that failed it **3/3** before this change (a fresh probe per run,
  including 3 runs on the final build), which is the failure being fixed.
- `raw_https_tls_failure_does_not_try_the_next_address`: fails with a simulated
  retry, green otherwise (also run inside the module loop below, 20 times).
- `source::httpfile` module: **20 runs, 0 failures** on the final build (138
  tests each, `--test-threads=8`); a second set of 20 before the last cosmetic
  edit was also 0 failures.
- Full workspace, `VOD_TEST_CORPUS=<worktree>/tests/corpus/files
  VOD_REQUIRE_GO_ORACLE=1 timeout 2400 cargo test -q --workspace --offline`:
  **five green runs** (814 library tests plus every integration binary, no
  filter and no skip; two of the five on the final build). One earlier run in
  the same sequence failed
  `transcode::ffargs::smoke_tests::smoke_audio_rendition` (813 passed / 1
  failed); that is the pre-existing real-ffmpeg flake already recorded in this
  file and in the handoff as bounded-not-explained, in a module this change does
  not touch, and it did not recur in the runs after it.
- `cargo fmt --all -- --check`: clean. `cargo clippy --workspace --all-targets
  --offline -- -D warnings`: exit 0, 0 warnings.
- Production code changed only by a `#[cfg(test)]` line in `raw.rs`, so the
  project gates were re-run: `make -C tests corpus-restore` (`20 pinned files
  match`) and `make -C tests ci` -- **exit 0**, "ci: all reference-facing gates
  passed" (check-oracle, goldens, reference and reference-mkv, the differential
  positive control, selftest 26/0, `go build`/`go vet`/`go test ./...`). The Go
  vs Rust differential on a rebuilt release binary (ports 18961/18962):
  **33/33 fixture × protocol PASS, 0 allowed, 0 FAIL**. Both servers were
  killed afterwards.

### Residual (superseded 2026-11-16 by the third pass below)

- Counters that still describe the port rather than the client:
  `Origin::hit_count`, the proxies' `accept_count`, the `hit_count() == 0`
  assertions, and the Go phases' increments. They are asserted in tests that did
  not flake here, and a Go phase cannot be attributed without instrumenting Go.
  When adding an assertion about *the client under test*, attribute it by peer
  (`traced_peers` and the `*_from` helpers) rather than by protocol shape or a
  bare count.

**This residual was wrong and is now closed.** The counters named above were
exactly the ones that kept failing the suite, and attribution is now the only way
a test counts anything. See "Attribution covers every counter" below.

## Suite robustness: one child-process limit, load-tolerant timing (2026-11-16)

The full suite (`VOD_TEST_CORPUS=$PWD/tests/corpus/files cargo test -q
--workspace --offline`; a full run is now 915 tests in 15 targets, 6 of them
the new harness's own) failed one or two *different* tests per run on this
10-core Mac while the machine's load average sat between 40 and 141. Every failing test passed alone: `a_disconnected_transcode_request_is_released_without_a_response`
(line count), `go_url_forms_route_like_go` (Rust vs Go outcome/hits),
`raw_socks5_deadline_and_cancel_match_go` (`elapsed < 2 s`), `smoke_audio_rendition`,
and the two httpfile counter tests fixed earlier the same day. None of them was
a port bug: the suite started every test at the same time, each driving child
processes and test servers, and then asserted wall-clock bounds and log counts
against that load. This section records the fix: one shared limit on how many
process-driving tests run at once, and timing assertions that measure what they
mean instead of how busy the machine was. No assertion was weakened — one was
strengthened (the deadline tests now also require the release to happen *after*
the deadline, not before it).

### What the suite spawns

| Where | What it starts | Tests |
|---|---|---|
| `source/httpfile/proxy_tests.rs` | the Rust test binary re-executed (`proxy_child_runner`), the Go `fetch`/`redirect`/`httpfile` oracles (each built once per binary), in-process origin/proxy/SOCKS/TLS/h2 doubles | 73 (69 drive a child) |
| `source/httpfile/raw_tests.rs` | the Go `socks` oracle | 1 |
| `goflate/oracle_tests.rs` | `go run` per call | 4 |
| `httpx/index_tests.rs` | a built Go binary | 1 |
| `transcode/proc.rs` | helper processes of the test binary | 9 |
| `transcode/log.rs` | `go run` | 1 |
| real ffmpeg (encode/decode the test builds its own input with) | `transcode/ffargs.rs` (3), `transcode/session_tests.rs` (1), `transcode/loopback.rs` (1), `transcode/hw.rs` (1), `httpx/audio_transcode_tests.rs` (8), `mkv/subtitle_tests.rs`, `mkv/window_stream.rs`, `mkv/dts_derive.rs`, `mp4/reader_tests.rs`, `api/probe_tests.rs`, `api/subtitle_serve_tests.rs` (2), `api/transcode_wiring_tests.rs` (2), `api/codec_honesty_tests.rs` | 22 |
| fake ffmpeg scripts through the engine | `api/audio_transcode_tests.rs` | 1 |
| `crates/vod-cli/tests/*` | the CLI server binary (one or two), `go build ./cmd/vod` | 14 |
| `crates/vod/tests/{fail_body_semantics,hook_semantics}.rs` | `go build` of a generated oracle program | 2 |

Wall-clock assertions, before this change: thirteen `elapsed < 2 s` checks (all
in `proxy_tests.rs`: twelve around child runs whose configured deadlines are
80–300 ms — the bound included `fork`/exec and libtest startup — and one around
an in-process h2 open), three in-process deadline bounds in `raw_tests.rs`
(300 ms/1 s against 60–100 ms deadlines), one `took < 2 s` in
`httpx/cancel_tests.rs` and one in `httpfile_tests.rs`, four shutdown-drain
bounds around the fixed 10 s drain, and `disconnect.rs`'s 8 s release bound. There were also log-count reads taken once, right after a
response, in `disconnect.rs`, `hook_logs.rs` and `log_level.rs` — the request
line is written *after* the response, so those raced the log.

### The limit: `crates/vod-test-support`

A new workspace member (a dev-dependency of `vod` and `vod-cli`; nothing in a
shipped build uses it) exposes:

- `child_slot()` — a counting semaphore sized `max(2, cpus / 2)` (`VOD_TEST_CHILD_SLOTS`
  overrides it), taken by every test that spawns a child, for the test's whole
  body. At default parallelism that is 5 of the 10 libtest threads doing
  process work at once.
- `serial_slot(name)` — a named single-slot pool. It replaces `ffargs`'s
  `real_encoder_bound()` mutex (every real-ffmpeg test now takes
  `serial_slot("real-encoder")`, so one encoder runs at a time suite-wide) and
  `shutdown.rs`'s `TEST_LOCK` (`serial_slot("shutdown")`).
- The limit holds across test binaries too: each slot is also an `flock`ed file
  under `std::env::temp_dir()/vod-test-slots-<checkout-hash>-<uid>/`, so a
  second test binary (nextest, a second `cargo test`, a test that re-executes
  the binary) shares the same pool. The kernel drops the lock when a holder
  dies, so no stale slot survives a killed run; the directory is scoped to the
  checkout and the user so a run in another worktree is not blocked.
- A slot is not reentrant: taking the same pool twice in one thread panics with
  a message naming the pool instead of waiting for a release that cannot come
  (found the hard way — a duplicated `serial_slot("real-encoder")` line in one
  test made the suite wait 600 s for itself). Any wait longer than 600 s panics
  with the pool, count and the `VOD_TEST_CHILD_SLOTS` hint.
- `prompt_bound(configured)` = `configured * 4 + 2 s`, `wait_until(what,
  timeout, check)` for polling an event, and `child_slot_limit()`.

Children that are themselves tests must not take a slot; `proxy_child_runner`
is the only such test and takes none.

### Timing: measure the child, scale the bound, wait for the event

- **The child's own clock.** Both children print `PROXYCLOCK <i> <ms>` around
  `open`/`Do` and the first read (the Go oracle programs embedded in
  `proxy_tests.rs` do the same). `assert_released_promptly` then checks
  `configured <= elapsed < prompt_bound(configured)` against that clock:
  process startup and scheduling delay no longer count, so a 300 ms request
  deadline against a 30 s dial timeout is still 3.2 s of proof, and the new
  lower bound catches a client that returned before it waited at all. This
  replaced the twelve child-run checks.
- **Scale in-process bounds** the same way (`raw_tests.rs`'s three dial-deadline
  tests also had their "alternative outcome" raised to 5 s of resolver/connect
  sleep, so the 2.2 s bound still distinguishes it from the deadline not
  firing at all; `httpfile_tests.rs`, `httpx/cancel_tests.rs`, the h2 deadline).
- **Shutdown:** an idle keep-alive closes in < 8 s (the alternative is the 10 s
  drain or the 30 s engine budget); a clean in-flight request keeps a 30 s hang
  guard only, because exit 0 plus `stopped` *is* the proof the drain was not
  cut; the drain-deadline tests keep `elapsed >= 9 s` (a fired deadline is
  never early); the `StateNew` grace test bounds `< 10 s`, which a timed-out
  drain cannot produce (it exits 1).
- **Wait for the event.** `disconnect.rs` now waits for the master request's
  log line before counting the lines — the reader thread appends in pipe order,
  so everything written earlier (including any line a cancelled request wrongly
  wrote) is already in — plus a 2 s settle poll for the full-close case, whose
  handler may notice the EOF after the master response. `hook_logs.rs` and
  `log_level.rs` read stderr from a reader thread and poll for the expected
  request line (complete lines only) before the server is killed instead of
  sleeping 500 ms and reading once.
- **Test-double timeouts.** The doubles in `proxy_tests.rs` dropped a connection
  after 5 s without a request head and classified a connection from its first
  bytes within 2 s (`peek_first_bytes`). Those are not assertions but they
  silently emptied a hit list or un-counted a handshake when a starved child
  took longer: `CLIENT_READ_TIMEOUT` is now 60 s and `PEEK_DEADLINE` is 60 s.
- **`disconnect.rs`:** the release bound is 15 s, half the Manager's 30 s
  segment timeout; the `200` + `Content-Length: 0` answer remains what proves
  the cancellation path ran (the timeout path answers 504), and the read
  timeout is 30 s so a broken release reports the bound rather than an empty
  read.

### Findings for the observed failures

- `a_disconnected_transcode_request_is_released_without_a_response` failed on
  `lines.len() == 1`: the request line is written after the response, and
  `master_status` returns as soon as the client has read it, so the count was
  taken before the line reached the log reader. Fixed by the wait above; no
  behaviour was wrong. (`disconnect.rs`, 1.0 s per run.)
- `go_url_forms_route_like_go` failed on the proxy/origin hit counts: both
  doubles are real sockets with a 5 s request-head timeout and a 2 s "is this
  a TLS handshake" peek, and a child starved after `connect` could exceed
  either, so the proxy recorded no hit or the origin recorded no request while
  the other side's did. Raised to 60 s; the counts themselves are unchanged.
- `raw_socks5_deadline_and_cancel_match_go` failed on `elapsed < 2 s`, where
  `elapsed` was the parent's wall clock around a full child exec: on a loaded
  machine that is mostly process startup. Now the child's own clock with
  `prompt_bound(300 ms)`/`(100 ms)`.
- `smoke_audio_rendition` (the pre-existing real-ffmpeg flake): the module-local
  `real_encoder_bound()` is now the suite-wide `serial_slot("real-encoder")`,
  held by every real-ffmpeg test, so two encodes never share the machine.
- `httpx::audio_transcode_tests::audio_source_codecs_convert_to_aac` failed once
  during this work with `make dts source: signal: 10 (SIGBUS)` — the real
  `ffmpeg` building a DTS source crashed while the machine was at 99 % disk
  and out of free pages. That is the same class of resource contention: those
  eight tests now take the encoder slot, and the crash did not recur.

### Verification (this worktree)

- Five consecutive full runs at default parallelism
  (`VOD_TEST_CORPUS=<worktree>/tests/corpus/files timeout 2400 cargo test -q
  --workspace --offline`), on the final build: **exit 0 five times**, 159 s,
  121 s, 121 s, 120 s, 116 s. Every run: 915 tests in 15 targets, 1 ignored, no
  filter added and no test newly skipped.
- One more run on the same build with ten `yes > /dev/null` generators
  saturating the 10 cores for the whole run: **exit 0**, 135 s, the same 915
  tests, 0 failures. libtest printed its "has been running for over 60 seconds"
  warning for the real-encoder tests queueing behind the single encoder slot
  and for `httpx::race_tests::concurrent_ranged_requests`; all of them passed.
  The load generators were killed afterwards (none left) and ports 18971/18972
  are free.
- `cargo fmt --all -- --check`: exit 0.
- `cargo clippy --workspace --all-targets --offline -- -D warnings`: exit 0,
  0 warnings.
- No production code changed — every edit is a test, a `#[cfg(test)]` module or
  the new dev-only crate — so the project gates were re-run unchanged:
  `make -C tests corpus-verify` (`20 pinned files match`) and `make -C tests
  ci` **exit 0**: check-oracle 50 passed / 0 failed / 0 skipped, goldens 28
  matched / 0 failed, grammar 4/4, HTTP 22/22, reference 31/0/9 with 0 known
  defects, reference-mkv 33/0/5 with 14 known reference defects, differential
  positive control 33/33, selftest 26/0, the Go module's `go
  build`/`go vet`/`go test ./...` green. Go vs Rust differential, both
  binaries rebuilt from this tree, ports 18971/18972:
  **33/33 PASS, 0 allowed, 0 FAIL** (rc 0). Both servers were killed; the
  ports are free.

### Residual

- The suite is not faster. It is about two minutes here (116–121 s in the
  steady state, 159 s on a cold rebuild) and 135 s under 10× CPU load;
  `shutdown.rs` is ~37 s of that and is serialized on purpose.
- The encoder slot serializes the ~24 real-ffmpeg tests. Under 10× load some
  wait more than libtest's 60 s warning; they pass, and the whole run still
  fits in three minutes.
- Attribution was still incomplete when this section was written: the doubles'
  bare counters, the in-process clients and every Go phase were not attributed.
  The third pass (below) converts all of them; slotting the tests does not make a
  bare counter attributable, and no bare counter is left to slot.
- `VOD_TEST_CHILD_SLOTS=1` (or `2`) makes the process-driving part of the suite
  fully serial when debugging a harness problem; the default is not a
  correctness requirement, only a load bound.

## Attribution covers every counter; the foreign traffic is real (2026-11-16, third pass)

Full-suite runs on this machine still failed a *different* proxy test each time,
after the two passes above had attributed the handshake counters and the
timing. The captured failure was
`raw_redirect_hops_reroute_and_recompute_proxy_auth` at `proxy_tests.rs:8562`:
the forward proxy double had recorded two hits, the real one and
`ProxyHit { method: "GET", target: "/", authorization: "", host:
"localhost:51670", ... }`. No vod test sends `GET /`. VS Code helpers and the T3
Code app probe newly opened localhost ports with `GET / HTTP/1.1` to detect dev
servers, and those probes are what the second proxy hit was.

So the conclusion the earlier sections had left half-open is simply true: any
exact count of connections, requests, accepts or hits on a test listener is a
property of the *machine*, not of the client under test, and `== 0` assertions
are broken by a probe just as exact counts are. The earlier sections attributed
the handshake and framing counters and left `Origin::hit_count`, every proxy's
`hits()`/`accept_count()`, the `== 0` assertions, the in-process clients and all
Go phases unattributed. That is where the remaining failures came from.

### One mechanism for every double

`crates/vod/src/source/httpfile/testpeers.rs` (test-only; nothing in a shipped
build links it) holds the shared pieces:

- **`Log<T>`** — an append-only record of what a double received. Each entry
  carries the peer that sent it, whether that peer is a socket of *this* process,
  and a monotonic sequence number. The peer and the payload live in one mutex, so
  they cannot drift apart (three parallel vectors pushed from serving threads
  could interleave).
- **`Client`** — the identity a count is taken over. `Client::child(peers)` is a
  child that reported the local address of every connection it completed *plus*
  the connections a test double opened on its behalf (a forward proxy's upstream
  socket, a SOCKS server's tunnel, a TLS proxy's dial to the origin): the second
  kind only exists because of the child's request. `Client::in_process()` is the
  test's own client, whose sockets are in this process's descriptor table and can
  be nobody else's.
- **`Markers`** — the content form, used only for a Go oracle child, which
  cannot report its sockets. A marker is a string only this test's traffic
  carries: the port it opened (an absolute-form target or a `CONNECT` authority
  names it), the path it asked for, a target unique to one case, or a header a
  dev-server probe does not send (`Range: bytes=0-63` — the pathless-URL case
  asks for `/`, which a probe also asks for).

Every double (`Origin`, `ScriptedOrigin`, `TlsScriptedOrigin`, `ForwardProxy`,
`RejectingProxy`, `SocksProxy`, `TlsProxy`, `TlsRedirectOrigin`, `TlsOrigin`,
`H2Origin`, and `httpfile_tests`' `TestServer`/`Fake`) records per connection and
answers only `hits(&client)` / `hits_since(at, &client)` / `hits_since_matching(at,
markers)` style questions. `all_hits()`, `accepts()` and `peer_log()` remain for
*diagnostics only* and appear in failure messages. `Fake` also credits written
bytes only for the test's own connection, so a probe's response cannot move the
"the body was fully consumed" bound.

### How an in-process client is attributed

`vod_test_support::peer_is_own(peer)` scans this process's own descriptors
(`/dev/fd`, or `/proc/self/fd`) and answers whether the accepted connection's
peer address is one of its sockets. A foreign process's socket can never be
there, so an in-process client needs no cooperation at all. Two details that cost
time: `SO_ACCEPTCONN` is **not implemented on macOS** (`getsockopt` returns
`ENOPROTOOPT`), so a listener is identified as a stream socket whose
`getpeername` fails; and compared addresses are canonicalised, because the kernel
reports an IPv4 connection as `127.0.0.1:P` on one side and `[::ffff:127.0.0.1]:P`
on the other.

### How the ordinary route reports its dials

The raw transport's dialler already reported each completed connection. The
ordinary (`reqwest`) route did not, which is why the second pass only covered
half of the tests. `tracedial.rs` (test-only) adds a `tower` connector layer that
reads the local address from hyper's connection info *when the connection is
made* — the same `HttpInfo` `reqwest::Response::remote_addr` reads. Reporting at
connect time matters: a hop that fails before answering (a refused `CONNECT`, a
TLS handshake that never completes) returns no response, and a response-time
hook would have silently under-counted it. `HttpClient::builder()` installs the
layer under `#[cfg(test)]`; `tower` is a dev-dependency.

`https_uses_https_proxy_only` is the one Rust count that is still by content: for
an `https` destination reqwest performs the `CONNECT` **inside** its connector,
so a tunnel whose inner TLS handshake fails produces an `Err` from that future and
no local address at all. The test attributes that `CONNECT` by the origin port in
its authority (a foreign `GET /` cannot carry it) and says so at the call site.

### Why a count is also a window, not only a peer set

The kernel recycles local port numbers. In `h2_tls_origin_through_connect_proxy_matches_go`
the Go child was handed the exact local port the Rust child had just freed, both
dialled the same proxy, and a peer-only count saw **two** `CONNECT`s for one
client. Attribution is therefore always taken over a window: `Client` remembers
the sequence at which it was created and never matches a record made later (that
belongs to the next run), and every call site that asserts after a second run has
touched the same double also passes the sequence at which that run started.
Without the upper bound the Go hit is credited to the Rust client; without the
lower bound an earlier run's recycled port is.

Go phases are windowed the same way (the marker filter is applied from the index
taken before the run). Counts that a Go phase cannot express as content are
asserted as **increments** over the window: the accept log's peers grew by one,
the handshake count grew by one.

### The adversarial prober

`VOD_TEST_FOREIGN_PROBER=1` makes the harness inject the traffic it is now immune
to. `ensure_prober()` (called by every double as it starts) launches this test
binary as a child (`source::httpfile::testpeers::foreign_prober_child`), and a
watcher thread scans this process's listeners every 25 ms and sends each one to
the child, which probes it up to eight times with exactly what a local tool sends
to a newly opened port:

- `GET / HTTP/1.1\r\nHost: localhost:<port>\r\n\r\n`, then
- a real rustls `ClientHello` with SNI `localhost` (the variant that reaches a TLS
  origin's handshake counter with no request behind it).

The probes come from a **child process on purpose**: an in-process prober would
be an in-process client and would be attributed. Proof that it has teeth: with
the prober active, `raw_direct_bodyless_status_has_no_body`'s scripted origin
logged `("127.0.0.1:50563", "/")` from the probe next to the child's
`("127.0.0.1:50565", "/a/../empty.mp4")`, and the attributed count was still
exactly 1. The whole `source::httpfile` module (139 tests) passes with it active;
the run takes ~6.5 s instead of ~7 s of test time plus the probe child's own
work.

### Verification (this worktree, final build)

- `source::httpfile` with `VOD_TEST_FOREIGN_PROBER=1`: **10/10 runs**, 139/139
  tests each, 0 failures.
- Full workspace, `VOD_TEST_CORPUS=$PWD/tests/corpus/files
  VOD_REQUIRE_GO_ORACLE=1 timeout 2400 cargo test -q --workspace --offline`:
  **five consecutive green runs** (815 library tests plus every integration
  binary — 10/1/1/67/1/1/3/3/1/4/1/6/2(1 ignored) — no filter and no skip).
- `cargo fmt --all -- --check`: clean. `cargo clippy --workspace --all-targets
  --offline -- -D warnings`: exit 0, 0 warnings. `cargo build --release` of the
  workspace: clean (the test-only code is `#[cfg(test)]` and a dev-dependency, so
  a shipped build compiles none of it).
- `make -C tests corpus-verify`: `20 pinned files match`. Production behaviour
  did not change (only `#[cfg(test)]` hooks and a dev-only crate), so the full
  `make -C tests ci` and the differential were not re-run for this pass; the
  gates from the two earlier passes above still hold.

### Residual

- A Go phase is attributed by content. A foreign process that sent the test's
  exact target — or, for the pathless case, `GET /` with `Range: bytes=0-63` —
  would still be indistinguishable from the Go client. Nothing on this machine
  does that; the prober's shape is what the filter is built against, and no Rust
  count uses it.
- `raw_direct_response_framing_matches_go`'s Go phase still counts by its
  process-unique `?run=<pid>-<case>` target (unchanged; a probe cannot guess it).
- The probe child lives until its stdin closes, which is when the test process
  exits; it is not in a process group of its own, so a killed run leaves nothing
  behind (checked: no `vod-*` test processes after the runs).
- Every double still records the reading `Drop` probe it makes to unblock its
  accept loop; it is reported as foreign traffic and never counted.

## Clippy 1.100 lint fixes (2026-11-16)

The toolchain is pinned to rustc 1.100.0 (`rust-toolchain.toml`), which reports
three lints/warnings 1.97.1 did not. Fixed without behaviour changes:

- `goflate::huffman::fixed_literal_encoding` (`needless_range_loop`): the
  `for ch in 0..MAX_NUM_LIT` loop now iterates
  `h.codes.iter_mut().enumerate().take(MAX_NUM_LIT)`. `ch` is still the same
  value used by the length selection, and only its own slot is assigned, so the
  generated fixed-literal table is byte-identical.
- `source::httpfile::gourl::should_escape` (`needless_bool`): the trailing
  `if mode == Mode::Fragment && matches!(c, b'!' | b'(' | b')' | b'*') {
  return false; } true` is now the single negated expression, with the earlier
  returns untouched.
- `unused_workspace_package_fields` (Cargo): every crate (`vod`, `vod-cli`,
  `vod-test-support`) now sets `license.workspace = true`, so the workspace
  `license` key is used.

Verification: `cargo fmt --all -- --check` clean; `cargo clippy --workspace
--all-targets --offline -- -D warnings` exit 0, 0 warnings, no cargo manifest
warnings (`cargo metadata --offline --no-deps` silent); full workspace suite
(`VOD_TEST_CORPUS=$PWD/tests/corpus/files VOD_REQUIRE_GO_ORACLE=1`) 916 passed,
0 failed, 1 ignored; `make -C tests ci` exit 0 ("all reference-facing gates
passed").

## Memory investigation closed: jemalloc in the CLI (2026-11-17)

- The standalone vod CLI with the system allocator on macOS retained 860-940
  MiB for one client on frieren-sized files (segments about 19 MB), against
  about 190 MiB for Go. With jemalloc it is 86-94 MiB.
- Through moss (which already uses jemalloc) Rust peaks at 815-841 MiB with 20
  clients on the frieren files, against 2850-3043 MiB for Go moss, with
  identical bytes. The product is unaffected. The earlier "5-10x worse than Go"
  and "grows exponentially with file size" claims were not reproduced.
- `crates/vod-cli` now sets jemalloc as its global allocator (not the library).
- Known optimisations, not done: reserve exact body capacity and drop the
  per-frame `to_vec` in `fragment_body` (httpx/bodies.rs); avoid cloning the
  whole Track including its frame table per request (httpx/tracks.rs); chunked
  reads instead of one contiguous span (httpx/engine.rs `sample_buffer`).
