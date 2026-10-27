# Embedding vod in another Go program

`github.com/kownip/vod` (package `vod`) is the supported library entry point.
`vod.New` returns an `*Engine` whose `Handler()` serves the same URL grammar,
manifests and segment bytes as the `vod` binary — the binary and the library
share one code path, so byte parity with the reference covers both.

Everything else in this module is under `internal/`, which Go makes unreachable
from another module. That is deliberate: the public surface is this package,
and the media maths stays free to change.

## The import

```go
import "github.com/kownip/vod"
```

Until the repository is pushed, a local checkout is consumed with a `replace`
directive:

```
require github.com/kownip/vod v0.0.0
replace github.com/kownip/vod => ../vod
```

## Quick start

```go
e, err := vod.New(vod.Options{
    Source:            vod.DirSource{Root: "/srv/vod"}, // exactly one of Root/Source
    SegmentDurationMS: 4000,                            // 0 => 4000
    RevalidateAfter:   2 * time.Second,                // 0 => 2s
    CacheSize:         64,                              // 0 => 64 parsed assets
    CacheBytes:        0,                               // optional byte cap on top; 0 = none
    Logger:            slog.Default(),                  // nil => slog.Default()
    CloseTimeout:      30 * time.Second,                // 0 => 30s
})
if err != nil {
    log.Fatal(err)
}
defer e.Close() // waits for in-flight requests, bounded by CloseTimeout

mux := http.NewServeMux()
mux.Handle("/video/", http.StripPrefix("/video", e.Handler()))
mux.Handle("/", catalog)
```

`Options.Root` is shorthand for a `DirSource` over that directory and is
resolved to an absolute path; a missing or non-directory root fails `New`
loudly. `Root` and `Source` are mutually exclusive.

## The surface

| Member | What it does |
|---|---|
| `New(Options) (*Engine, error)` | build one instance per source |
| `(*Engine).Handler() http.Handler` | the HTTP handler; serves paths without a prefix |
| `(*Engine).Probe(ctx, id) (*MediaInfo, error)` | read one item's tracks; never touches the serving cache, fires no hook |
| `(*Engine).Capabilities() Capabilities` | the advertised (Target, codec) matrix |
| `(*Engine).CanServe(info, Target) (Verdict, error)` | per-track served/refused verdict |
| `(*Engine).Location(id, Target) (string, error)` | relative manifest path, e.g. `hls/9f3a/master-v1-a2.m3u8` |
| `(*Engine).Invalidate(id)` | drop cached metadata; in-flight requests finish on their own File |
| `(*Engine).Close() error` | refuse new loads, wait for leases/index writes, close Files |
| `vod.OpenURL(ctx, url, client)` | ranged-HTTP `File` (WebDAV, presigned links) |
| `vod.CanServe`, `vod.Location`, `vod.CapabilityMatrix` | the same decisions without an Engine |

The DTOs (`MediaInfo`, `Track`, `Target`, `Verdict`, `Capabilities`,
`RequestEvent`, `LoadEvent`) are flat structs with JSON tags, deliberately not
re-exports of `internal/media`. See `docs/api.md` for the exact declarations.

## Source and File

```go
type Source interface {
    Open(ctx context.Context, id string) (File, error) // ErrNotFound for unknown IDs
}
type File interface {
    io.ReaderAt
    io.Closer
    Size() int64
    ModTime() time.Time
    Version() string // equal Version => identical bytes; keys the cache
}
```

A media server maps its own storage:

- local files — `vod.DirSource{Root: dir}`;
- remote files — a `Source` that maps an ID to a URL and returns
  `vod.OpenURL(ctx, url, client)`. The URL is a bearer credential: it is never
  part of an error, a log line or a cache key.

`Version` is required, not optional, so cache correctness never depends on mtime
alone. `DirSource` derives it from size, mtime and inode; `OpenURL` from the
ETag, or size + Last-Modified. A server without Range support is refused with
`vod.ErrRangeUnsupported`.

## Track selection and Location

A `Target` carries the choice the library page made:

```go
target := vod.Target{
    Protocol: vod.ProtocolHLS,   // "hls" | "dash"
    Packager: vod.PackagerFMP4,  // "mpegts" | "fmp4" | "webm"
    Video: 1, Audio: 2,          // Track.Number, per type, 1-based; 0 = default
    OnlySelected: false,          // true: only those tracks; false: audio 2 is the default
}
if v, err := e.CanServe(info, target); err != nil || !v.OK {
    // unsupported protocol/packager or codec — show the reason, do not retry
}
path, err := e.Location(id, target) // relative, escape-safe, signable
```

`Location` returns a path with **no leading slash and no mount prefix**. The
media server prepends its own origin/mount and signs the result; the manifest it
names carries exactly that selection (the selection travels in the URL, so a
signed link works). `Subtitle > 0` returns an error until MKV/MP4 subtitle
packaging exists (backlog B4).

## Authorizer

```go
Authorizer: func(r *http.Request, id string) error {
    if r.URL.Query().Get("token") == "" {
        return vod.ErrUnauthorized // 401
    }
    if !verify(r.URL.Query().Get("token"), id) {
        return vod.ErrForbidden // 403
    }
    return nil
}
```

It runs on every request the handler serves — manifests, segments, `Range`,
`HEAD`, conditional `304` — after the ID is parsed and **before** the source is
opened, so a denial cannot leak whether an item exists. `ErrNotFound` maps to
404; any other error is a 500. The server sends no `WWW-Authenticate`; the
media server owns the authentication challenge.

## Hooks

```go
Hooks: vod.Hooks{
    OnRequest: func(ev vod.RequestEvent) { /* master/index/segment/... */ },
    OnLoad:    func(ev vod.LoadEvent)    { /* only on a memory-cache miss */ },
}
```

`OnRequest` fires after the response is written: kind, segment number, status,
bytes actually written, `Range`, media time (`StartMS`/`EndMS`) and a typed
error for failures. `OnLoad` reports how the metadata was obtained (`"parse"` or
`"index"`), the bytes read, the duration and, for a cold MKV parse with an index
database, whether the save succeeded.

Events carry no URLs, tokens or storage identifiers. Hooks run synchronously and
outside every engine lock; a panic is recovered, logged through `Logger`, and
never fails the request.

## Persistent MKV index

```go
db, _ := sql.Open("sqlite", "/var/lib/vod/index.db") // your driver, your handle
e, _ := vod.New(vod.Options{
    Source:       src,
    IndexDB:      db,
    IndexDialect: vod.IndexSQLite, // or vod.IndexPostgres
})
```

The lookup order is memory cache → index database → cold parse. Only a cold MKV
parse writes, off the response path, best effort; a bad or stale blob is a miss,
never an error. `IndexDialect` is required whenever `IndexDB` is set. vod creates
and owns its tables but imports no SQL driver.

## Transcoding

A `Target` with `Transcode` asks for a re-encoded stream instead of a remux:
H.264 video and AAC audio, software only, written into either HLS container.

```go
target := vod.Target{
    Protocol:     vod.ProtocolHLS,
    Packager:     vod.PackagerFMP4, // or vod.PackagerMPEGTS
    Video:        1,                // required: a transcode names its video
    Audio:        2,                // 0 means "no audio", not "default audio"
    Subtitle:     3,                // optional WebVTT rendition
    OnlySelected: true,
    Transcode: &vod.TranscodeSpec{
        VideoCodec:    "h264", // the only output codec
        MaxHeight:     720,    // 0 = keep the source height (never upscales)
        MaxBitrateBPS: 3_000_000,
        BurnSubtitle:  0, // Track.Number of a PGS or VobSub track to draw in
    },
}
```

`CanServe` answers with `Mode "transcode"` and per-track verdicts; HDR video and
burn-in of a text subtitle are refused (`hdr_tonemap_unsupported`,
`burn_in_unsupported`), and other A/V tracks are `not_selected`. With no ffmpeg
configured every transcode Target is refused with `transcode_unavailable` and
`Capabilities().Transcode` is nil.

The URL grammar follows from `Location`: the `-q<c><H>r<K>[b<B>]` token rides
after the selection tokens, e.g. `hlsfmp4/9f3a/master-v1-a2-qh720r3000.m3u8`.
The packager picks the artifact names:

| Artifact | `/hls/` | `/hlsfmp4/` |
|---|---|---|
| media playlist | `index-v1-a2-qh720r3000.m3u8` | same |
| init segment | none (MPEG-TS) | `init-v1-a2-qh720r3000.mp4`, `video/mp4` |
| segment N | `seg-N-v1-a2-qh720r3000.ts`, `video/mp2t` | `seg-N-v1-a2-qh720r3000.m4s`, `video/mp4` |

Configuring the engine (plan §7.4b):

```go
Transcode: vod.TranscodeOptions{
    FFmpegPath:     "/usr/bin/ffmpeg", // "" disables transcoding
    Storage:        vod.StorageDisk,   // or vod.StorageMemory
    WorkDir:        "/var/cache/vod",  // disk only; "" = os.TempDir()/vod-transcode
    MaxConcurrent:  2,                 // ffmpeg processes; over the cap is 503
    IdleTimeout:    60 * time.Second,  // stop a run no request has used
    SegmentTimeout: 30 * time.Second,  // a request waiting longer gets 503
    CacheBytes:     0,                 // 0 = disk: min(4 GiB, ¼ of the filesystem)
    MaxAhead:       15,                // segments a run may get ahead before pausing
    Threads:        0,                 // ffmpeg's default
    Preset:         "veryfast",        // x264 preset
}
```

Segments are a cache, never a library: nothing survives `Close`, and the disk
tier evicts by the byte budget. The startup log line
`transcode enabled` names the ffmpeg version, the storage and the work
directory; `transcode init cache` names the init tiers.

`New` fails rather than start half a stack: a missing binary, libx264, the AAC
encoder, the filter `subtitles` or one of the decoders `CanServe` advertises is a
configuration error at startup. The library runs ffmpeg as a subprocess with one
argument vector per run; the source is fed over a loopback HTTP listener, so a
remote `Source` works without a local copy.

## Transcode init cache

An fMP4 stream needs its init segment before any media segment, and every segment
of the stream depends on that one init. Its lookup order is memory → index
database → generate (a run started at segment 0, stopped once the init is
pinned), and it is kept apart from the segment cache:

- The first init of a stream is **pinned**: the segment cache's byte budget never
  evicts it, so a player that already holds segments cannot be handed a
  different init.
- A later run whose init differs byte for byte ends the run with `Reason
  "error"`; the next segment request is a 502 and the `end` event carries `Err`.
- The key is the stream (item id, version, transcode spec, track positions and
  grid) + the ffmpeg version + a hash of the arguments that do not depend on the
  start segment. An ffmpeg upgrade or a preset change misses the old rows
  instead of mixing timelines.
- The database tier is `Options.IndexDB`/`IndexDialect`, the same handle as the
  MKV index and the same driver-free ownership (vod creates the table). Rows are
  bounded by a 30-day TTL and a 10,000-row cap.
- `IndexDB == nil` is memory only and never an error: the library does not
  require a database.

A run started only to produce an init ends with `Reason "init"` once the init is
pinned; a segment request that arrives meanwhile keeps it alive.

## Close

```go
if err := e.Close(); err != nil {
    log.Printf("close: %v", err) // errors.Is(err, vod.ErrCloseTimeout)
}
```

`Close` refuses new loads immediately, then waits for outstanding request leases
and background index writes up to `CloseTimeout`. When that expires it
force-closes the remaining `File`s and returns an error wrapping
`vod.ErrCloseTimeout`; a normal close returns as soon as the leases drain.

## What the media server still owns

| Concern | Owner | Why |
|---|---|---|
| scanning, catalog, search, posters | media server | the handler has no directory listing |
| users, auth, signed URLs | media server / proxy | pass an `Authorizer`; query strings pass through untouched |
| TLS termination | media server or proxy | manifests are relative and carry no scheme, so a TLS proxy is fine |
| thumbnails | media server | not implemented (backlog) |
| per-file protocol choice | media server | ask `CanServe`; HLS refuses VP9/Opus, DASH WebM carries them |
| naming files `seg-…`, `init-…` | avoid | those are artifact names inside a directory |

## Hard constraints, measured

1. **One path segment per ID.** The grammar is
   `/<hls|hlsfmp4|dash>/<id>/<artifact>`, and the ID is one percent-decoded path
   segment. `Movies/nested.mp4` needs `url.PathEscape`, and `DirSource` is
   stricter still (a plain file name). Keep a human tree elsewhere and hardlink
   into the published root.
2. **Everything under `Root` is public.** The handler streams any file a client
   names. It is not an ACL; do not root it at your library. Use your own
   `Source`/`Authorizer` for anything private.
3. **Content is sniffed, not extension-checked.** `.mov` containing MP4 bytes
   serves fine; filter your catalog by probing, not by suffix.
4. **Mount anywhere.** Manifests contain bare artifact names, so
   `http.StripPrefix("/video", e.Handler())` works at any depth. `Location`
   returns the path under that mount.
5. **Memory:** the cache holds frame tables (plus the moov for MP4), never media
   bytes. `CacheSize` bounds entries (default 64); `CacheBytes` adds an optional estimated-byte cap (default 0 = none).
   MP4 manifests read metadata only and segments read one span; a cold Matroska
   parse still reads the whole file (backlog C1), then serves samples on demand.
   With `IndexDB`, a second process reads the index from the database instead.
6. **One engine per source.** Multiple roots mean multiple engines (pick one by
   `r.Host` before delegating) or multiple processes.
7. **Revalidation is always on.** A replaced file is visible within
   `RevalidateAfter` (default 2 s), or immediately after `Invalidate(id)`.
   Sample bytes always come from the same `File` the metadata was parsed from,
   so a response is never a mix of old tables and new bytes.

## Verified from a separate module

`testdata/consumer` is exactly that test: its own `go.mod`, a `replace` to this
checkout, and imports of only the public package. It implements a custom
`Source`, probes a two-audio MP4 and an MKV, calls `CanServe`/`Location` for
every supported target, mounts the handler under `StripPrefix`, verifies an
HMAC-signed query token (401 without, 403 wrong, 200 with, `Range` included),
walks every relative URL of a master playlist, collects hooks, uses `OpenURL`
behind a `Source`, exercises the SQLite index through `IndexDB`, and replaces a
file followed by `Invalidate`. Run it with:

```bash
cd testdata/consumer && go test -race ./...
```

## Licensing, before you ship

This repository has no `LICENSE` file, and the reference it reproduces
(`reference/nginx-vod-module`) is **AGPLv3**. If the port is treated as a
derivative work — it was written by reading that source and reproducing its
output — the AGPL's network-use clause may apply to a hosted service. Decide
this deliberately, with advice, before embedding it in a product. Nothing in
the code prevents it; it is a licensing question, not a technical one.
