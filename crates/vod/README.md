# vod

A video-on-demand engine for serving HLS and DASH from MP4, MKV and WebM files.
The current Rust CLI and library remux compressed frames without re-encoding;
optional H.264/AAC transcoding is available when ffmpeg is configured. The
original Go implementation remains the compatibility oracle while the Rust
port is validated against it and the pinned nginx-vod-module reference.

## Build and run (Rust)

Install the toolchain pinned by `rust-toolchain.toml` (including rustfmt and
clippy), then build the CLI:

```bash
cargo build --locked --release -p vod-cli
```

The executable is `target/release/vod` (the Go and Rust CLIs use the same
`vod` command name). Run it against a media directory:

```bash
target/release/vod --help
target/release/vod --root /srv/media --listen 127.0.0.1:8000
```

The Rust workspace gates are `make rust-build` and `make rust-check`. The
latter requires the pinned local corpus and runs its verification before Rust
format, lint and unit checks; it also requires the Go compatibility oracle.
See `make -C tests help` and `tests/README.md` for reference and corpus gates. The
corpus-dependent checks remain local because the pinned media corpus is not
available in CI.

## Go oracle and compatibility implementation

The Go CLI and embeddable library below remain available as the compatibility
oracle during the Rust port.

A video-on-demand engine in Go: it serves HLS and DASH from MP4, MKV and WebM
files by **remuxing** — the compressed frames are copied out of the source, never
re-encoded. An optional transcode mode re-encodes to H.264/AAC HLS (MPEG-TS or
fMP4) on demand, segment by segment, when a client cannot play the source. One
process, no database unless you opt in to the persistent MKV index (`-index-db`),
and no ffmpeg unless transcoding is enabled.

It is both a CLI and an embeddable library (`github.com/kownip/vod`), sharing one
code path. The output is byte-verified against the reference implementation
(`reference/nginx-vod-module`, see `docs/parity-report.md`).

## Run the server

```bash
go run ./cmd/vod -root tests/corpus/files -listen 127.0.0.1:8000
```

Then ask for what a player asks for:

```bash
# URL grammar: /<hls|hlsfmp4|dash>/<id>/<artifact>
curl -s http://127.0.0.1:8000/hls/avc_aac.mp4/master.m3u8
curl -s http://127.0.0.1:8000/hls/avc_aac.mp4/index-v1-a1.m3u8
curl -o seg1.ts http://127.0.0.1:8000/hls/avc_aac.mp4/seg-1-v1-a1.ts
curl -o sub.sup http://127.0.0.1:8000/hls/avc_aac_pgs.mkv/sub-t1.sup
```

Manifests contain only relative URLs (bare artifact names such as
`index-v1-a1.m3u8`), so they work behind any mount path or TLS terminator. The
binary also accepts the pre-library grammar `/local/<proto>/content/<id>/<x>` as
a compatibility shim; the library handler does not.

Flags: `-root`, `-listen`, `-segment-duration`, `-revalidate`, `-index-db`
(SQLite file for the persistent MKV index), `-close-timeout`, `-pprof`,
`-log-level` (`debug`, `info`, `warn` or `error`; `debug` logs every request),
and the transcode flags `-ffmpeg`, `-transcode-storage` (`disk` or `memory`),
`-transcode-dir`, `-transcode-cache` (bytes) and `-transcode-max` (concurrent
encoders).

Transcoding is off unless `-ffmpeg` names a binary (a bare name is resolved
through `PATH`). With it on, an HLS URL carrying the `-q` token is encoded on
demand:

```bash
go run ./cmd/vod -root tests/corpus/files -ffmpeg ffmpeg
curl -s http://127.0.0.1:8080/hls/avc_aac.mp4/master-v1-a1-qh480r1000.m3u8
```

Finished segments are a cache, never kept; see `docs/library.md` for the
storage and resource options.

## Embed it

```go
e, err := vod.New(vod.Options{
    Source:            vod.DirSource{Root: "/srv/vod"}, // or your own Source
    SegmentDurationMS: 4000,                            // 0 => 4000
    CacheSize:         64,                              // 0 => 64 parsed assets
    Logger:            slog.Default(),                  // nil => slog.Default()
})
if err != nil {
    log.Fatal(err)
}
defer e.Close()

mux := http.NewServeMux()
mux.Handle("/video/", http.StripPrefix("/video", e.Handler()))
```

`Options.Root` is shorthand for a `DirSource`; set exactly one of `Root` and
`Source`. IDs are opaque strings (one path segment); a `Source` for remote
storage maps an ID to a URL and returns `vod.OpenURL(ctx, url, client)`.

### Decide, then play

```go
info, err := e.Probe(ctx, "9f3a")                 // no cache side effects
verdict, err := e.CanServe(info, target)          // per-track served/refused
path, err := e.Location("9f3a", target)           // "hls/9f3a/master-v1-a2.m3u8"
roster := e.Capabilities()                        // the advertised codec matrix
```

A `Target` is a protocol (`hls`, `dash`), a packager (`mpegts`, `fmp4`, `webm`)
and a track selection (`Video`, `Audio`, `Subtitle`, `OnlySelected`). A
`Transcode` on the Target asks for a re-encoded stream instead: the packager then
picks the HLS container (`mpegts` or `fmp4`) and the URL gains the `-q` token
(`master-v1-a2-qh720r3000.m3u8`). `Location` returns a path relative to the
mount, with no leading slash and no ID in the artifacts.

### Authorize requests

```go
e, _ := vod.New(vod.Options{
    Source: src,
    Authorizer: func(r *http.Request, id string) error {
        if !verify(r.URL.Query().Get("token"), id) {
            return vod.ErrForbidden       // 401: ErrUnauthorized, 404: ErrNotFound
        }
        return nil
    },
})
```

The Authorizer runs on every request — manifests, segments, `Range`, `HEAD`,
`304` — after the ID is parsed and before the source is opened, so a denial
cannot reveal whether an item exists.

### Observe it

```go
Hooks: vod.Hooks{
    OnRequest: func(ev vod.RequestEvent) { /* kind, status, bytes, range, media window */ },
    OnLoad:    func(ev vod.LoadEvent)    { /* "index" or "parse", bytes read, duration */ },
}
```

Events carry no URLs or tokens. `OnLoad` fires once per memory-cache miss, never
per request; a panic in a hook is recovered and logged.

### Persistent MKV index

```go
db, _ := sql.Open("sqlite", "/var/lib/vod/index.db") // your driver, your handle
e, _ := vod.New(vod.Options{
    Source:       src,
    IndexDB:      db,
    IndexDialect: vod.IndexSQLite, // or vod.IndexPostgres
})
```

vod creates and owns its table but imports no driver. The lookup order is memory
→ database → cold parse; a cold MKV parse warms the database for the next
process. The same handle also stores the pinned fMP4 init segments of transcoded
streams (30-day TTL, 10,000-row cap); with `IndexDB` nil both caches are memory
only.

## Documentation

- `docs/library.md` — embedding guide, hard constraints, what the media server owns
- `docs/api.md` — exact public declarations
- `docs/request-flow.md` — a guided tour from file to playing stream
- `docs/backlog.md` — known gaps and planned work

## Requirements

Go 1.26+. MP4, Matroska/WebM and WebVTT side files are read; HLS (MPEG-TS and
fMP4) and DASH (fMP4 and WebM) are written. ffmpeg is needed only when
transcoding is enabled (`-ffmpeg`); transcoded output is H.264/AAC in HLS, as
MPEG-TS or fMP4. No live, no DRM.
