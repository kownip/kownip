# Embedding vod-server in another Go program

`vodserver/vod` is the supported library entry point. It returns an
`http.Handler` that serves the same URL grammar, the same manifests and the same
segment bytes as the `vod` binary — the binary and the library share one code
path, so byte parity with the reference covers both.

Everything else in this module is under `internal/`, which Go makes unreachable
from another module. That is deliberate: the public surface is one package with
one function, and the media maths stays free to change.

## The import

```go
handler, err := vod.New(vod.Options{
    Root:              "/srv/vod",   // required; flat directory of publishable files
    SegmentDurationMS: 4000,         // zero means 4000
    CacheValidation:   false,        // default: faithful to the reference (see D5)
    Logger:            logger,       // nil means log.Default()
})
if err != nil {
    log.Fatal(err)
}

mux := http.NewServeMux()
mux.Handle("/local/", handler)       // the handler owns /local/, nothing else
mux.Handle("/", catalog)
```

`Options.Root` is resolved to an absolute path and must be an existing
directory; `New` fails loudly otherwise. The handler is stateless after
construction — one instance per content root, shared by all requests.

### Module path

The module is currently named `vodserver`, which is not a fetchable path. Two
ways to consume it:

```go
// local checkout, no publishing
require vodserver v0.0.0
replace vodserver => ../vod-server
```

or rename the module to a real path (`github.com/you/vod-server`) and `go get`
it. Renaming is mechanical: the module line in `go.mod` plus the import
prefixes. Do it before the first external consumer, not after.

## What the media server still owns

| Concern | Owner | Why |
|---|---|---|
| scanning, catalog, search, posters | media server | the handler has **no directory listing** (measured: `/` and `/local/hls/content/` are 404) |
| users, auth, signed URLs | media server / proxy | the handler has no token features; query strings pass through untouched, so signatures verified in front work |
| TLS termination | media server or proxy | see the scheme caveat below |
| thumbnails | media server | not implemented (backlog) |
| per-file protocol choice | media server | HLS refuses VP9/Opus (400); those must use DASH |
| naming files `seg-…`, `init-…`, `index…` | avoid | those are the artifact names inside a directory, not conflicts — but keep source names boring |

## Hard constraints, measured

1. **One path component.** The grammar is
   `/local/{hls,hlsfmp4,dash}/content/<file>/<artifact>` — exactly five
   segments. `Movies/nested.mp4` is a 404; the content root must be flat.
   Keep a human tree elsewhere and hardlink into the published root:
   `ln "library/Films/Foo (2020)/foo.mkv" /srv/vod/01HX8Z6Q.mkv`.
2. **Everything under `Root` is public.** The handler streams any file a
   client names. It is not an ACL; do not root it at your library.
3. **Content is sniffed, not extension-checked.** `.mov` containing MP4 bytes
   serves fine (measured); so does `.MP4`. Filter for your catalog by probing,
   not by suffix.
4. **Mount at `/local/` on the host clients use.** Manifests contain absolute
   URLs built from the request Host and the request directory. Mounting under
   a prefix (e.g. `/vod/`) without stripping produces URLs that miss the
   prefix. `/local/` on the same host, or a dedicated hostname, both work.
5. **The scheme is `http` unless this process terminates TLS.** `r.TLS` is the
   only input; `X-Forwarded-Proto` is ignored (the reference ignores it too).
   Behind a TLS-terminating proxy the playlists advertise `http://` and
   browsers block them. Terminate TLS in-process, or patch `baseURL` to honour
   the header as an opt-in.
6. **Memory:** the cache holds frame tables (plus the moov for MP4), not media
   bytes, for both containers since 2026-10-20 — RSS no longer scales with the
   size of cached files. **Read cost differs:** MP4 manifests read metadata only
   and segments read one span; a cold **Matroska** parse still reads the whole
   file (its per-request window and metadata-only manifest are blocked on
   byte-equivalence, see docs/backlog.md C1), then serves samples on demand.
7. **One root per handler.** Multiple roots mean multiple engines (pick one by
   `r.Host` before delegating) or multiple processes.

## Verified from a separate module

A throwaway module (`module mediaserver`, `replace vodserver => …`) importing
`vodserver/vod`, serving beside its own catalog route:

```
catalog: media catalog: 15 titles
master.m3u8 -> 200 application/vnd.apple.mpegurl
seg-2-v1-a1.ts  library 03abe702…685e
                ref     03abe702…685e   IDENTICAL
```

The package's own tests (`go test ./vod/`) assert the grammar (master, media
playlist, TS segment starting 0x47, DASH MPD), query-string pass-through,
`Range` → 206 with `Content-Range`, bodyless `HEAD`, 404 outside `/local/`,
traversal refusal, and loud failure on a missing or non-directory root.

## Licensing, before you ship

This repository has no `LICENSE` file, and the reference it reproduces
(`reference/nginx-vod-module`) is **AGPLv3**. If the port is treated as a
derivative work — it was written by reading that source and reproducing its
output — the AGPL's network-use clause may apply to a hosted service. Decide
this deliberately, with advice, before embedding it in a product. Nothing in
the code prevents it; it is a licensing question, not a technical one.
