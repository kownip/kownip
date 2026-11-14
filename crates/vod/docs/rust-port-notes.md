# Rust port notes

Written while porting; the parent decides on anything under "Decisions".

## Go bugs ported as they are

(none yet)

## Go tests not ported

| Go test | Reason |
|---|---|
| `httpfile_test.go` `TestStatsOfNonPackageFile`, the `StatsOf(nil)` half | A Rust reference is never nil; the foreign-file half is ported. |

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
