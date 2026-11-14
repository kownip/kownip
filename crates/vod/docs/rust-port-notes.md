# Rust port notes

Written while porting; the parent decides on anything under "Decisions".

## Go bugs ported as they are

- MP4 track-count guard checks `> MAX_TRACK_COUNT` before insertion, so it admits 65 tracks and rejects the 66th.
- Segment estimated durations with keyframe alignment can disagree with frame-derived segment durations; the port retains this manifest/fragment mismatch.
- MKV `retimePresentations` sums all decode-order frames after the last presentation block when tallying its trailing duration; if that block is not last in decode order, durations can be counted twice.

## Go tests not ported

| Go test | Reason |
|---|---|
| `httpfile_test.go` `TestStatsOfNonPackageFile`, the `StatsOf(nil)` half | A Rust reference is never nil; the foreign-file half is ported. |
| `mp4/edge_test.go` `TestInterfaceSeats`, nil metadata case | Rust trait references cannot be nil; the wrong-metadata type case is tested instead. |
| `mp4/mp4_fuzz_test.go` `FuzzMP4`, generated fuzz cases | Checked-in seeds run as tests; no Rust fuzzing harness has been set up yet. |
| `mkv/mkv_fuzz_test.go` `FuzzMKV`, generated fuzz cases | Both checked-in seeds run as tests; no Rust fuzzing harness has been set up yet. |
| `mkv/extras_fuzz_test.go` `FuzzMKVExtra` | No Rust fuzzing harness has been set up; analogous seed invariants run, but the exact Go seed fixture is not yet reproduced. |

## Differences from Go that are not bugs

- `context.Context` is `vod::context::Context` (cancel, deadline, `without_cancel`,
  `after_func`). `ctx.Value` is not provided; `loopback` is the only Go user and
  will carry its connection another way.
- `File::read_at` returns Go's `(n, err)` pair as `(usize, Option<Error>)`.
- `httpfile` drives `reqwest` on a private two-thread runtime from a blocking
  `read_at`, and races each request against the file's Context. The system
  proxy variables (`HTTP_PROXY` and friends) are not read; Go's default client
  reads them.
- `httpfile` sends `User-Agent: Go-http-client/1.1` to match Go's default client.
- `DirSource` omits the `filepath.Rel` escape check: `valid_id` leaves a single
  path element, so the check cannot fire.
- `gofmt::quote` approximates `unicode.IsPrint` (no general-category tables in
  std); it differs from `strconv.Quote` only for rare non-printable code points.

- Track language codes, labels and titles use `media::ByteString` to retain the arbitrary bytes that Go strings can carry.

## Decisions

- MP4 `uncompress_moov` still approximates Go zlib error text for some malformed streams; exact diagnostics require a Go-compatible deflate decoder. Decide whether to port one for diagnostic parity.
