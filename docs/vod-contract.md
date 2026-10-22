# moss — vod contract (brief for a build agent)

Status: vod stage 8 has shipped and moss uses the real engine. `internal/vodengine` now holds the
`Engine` interface plus aliases of vod's public types (no copies), `go.mod` has
`replace github.com/kownip/vod => ../vod` until vod is tagged, and `internal/app` builds `vod.New(...)`
over `storage/local`. The text below is the original brief and is kept for the rules in §3-§5.
moss = media operations server suite.

## 1. What you are building
A Plex/Jellyfin-style media server in Go. It owns: library (scan, catalog, metadata,
posters), users and auth, watch state ("resume at"), client profiles, and the HTTP/API
and UI. It does NOT parse containers, remux, or package HLS/DASH: that is the `vod` module
(`github.com/kownip/vod`, sibling repo `../vod`). vod is the layer between bytes and the server.

## 2. The vod contract you code against (a Go copy of docs/api.md; authoritative source is
`../vod/docs/api.md`, compiled DTOs in `../vod/api_types.go`)

Define this in your repo as `internal/vodengine/engine.go` (an interface your code depends on)
and implement `internal/vodengine/stub` (a fake used until vod's stage 8 ships `vod.Engine`):

```go
package vodengine

type Engine interface {
    Handler() http.Handler                                  // serves /<hls|hlsfmp4|dash>/<id>/<artifact>, NO prefix; mount with http.StripPrefix
    Probe(ctx context.Context, id string) (*MediaInfo, error) // ingest: container facts + tracks; never cached by vod; warms vod's MKV index
    Capabilities() Capabilities
    CanServe(info *MediaInfo, t Target) (Verdict, error)
    Location(id string, t Target) (string, error)           // relative path, e.g. "hls/9f3a/master.m3u8"; you prepend mount/origin and sign it
    Invalidate(id string)                                   // call when a file changes/is replaced/deleted
    Close() error
}

type Source interface { Open(ctx context.Context, id string) (File, error) }   // YOU implement this
type File interface { io.ReaderAt; io.Closer; Size() int64; ModTime() time.Time; Version() string }

type Authorizer func(r *http.Request, id string) error   // YOU implement; ErrUnauthorized=>401, ErrForbidden=>403, ErrNotFound=>404
type Hooks struct { OnRequest func(RequestEvent); OnLoad func(LoadEvent) }
```
Types `MediaInfo, Track, VideoInfo, AudioInfo, Target, Verdict, TrackVerdict, Reason, Capabilities,
CapabilityEntry, RequestEvent, LoadEvent` and the errors: copy from `../vod/api_types.go` verbatim
(same JSON tags). When vod stage 8 lands you replace the copies with `import "github.com/kownip/vod"`
and delete the stub; keep your interface so tests keep working.

Options you will pass: `Source`, `SegmentDurationMS`(0=4000), `IndexDB *sql.DB` (SQLite/Postgres,
vod owns its own tables; opt-in), `Authorizer`, `Hooks`, `Logger *slog.Logger`.

## 3. Rules of the contract
- IDs are opaque strings (use UUIDs per video item). YOU map id -> storage inside `Source.Open`
  (local path -> os.File-backed File, or remote -> `vod.OpenURL(ctx,url,client)`; remote URLs are credentials: never log them).
- `File.Version()` must change whenever content changes (ETag, or size+mtime+inode). vod re-checks it about every 2 s while serving.
- Manifests are relative-only (after vod stage 6). Mount path is yours: `mux.Handle("/video/", http.StripPrefix("/video", eng.Handler()))`.
- Track selection is done BEFORE streaming: from `MediaInfo` pick tracks (user's preferred audio/subtitle language, default flags),
  put numbers in `Target{Video,Audio,Subtitle,OnlySelected}` (`Track.Number`, per-type 1-based), call `CanServe`, then `Location`.
- `ClientProfile` (what a given player can decode) is YOURS, not vod's: intersect it with `Capabilities()` / `CanServe` to pick a Target.
  Image-based subtitles are refused with `ReasonSubtitleImageBased` until vod has transcode; show them as unavailable.
- `Probe` at library scan/ingest; store the returned `MediaInfo` (JSON) in your DB keyed by item id + `Version`; re-probe on Version change.
- Hooks are synchronous and must not block: push to a channel/queue. `RequestEvent.StartMS/EndMS` is a rough position signal only;
  real watch progress comes from player heartbeats to YOUR API.
- vod's `Handler` verifies every request (segments, Range, HEAD) through your `Authorizer`: issue short-lived signed links
  (path + expiry + HMAC, or JWT) and verify them there. You may instead proxy the handler behind your own routes.
- Error mapping: ErrNotFound 404, ErrUnsupportedFormat/ErrUnsupportedCodec -> tell the client "cannot play", never a retry loop.
- Not available yet / do not rely on: transcode, thumbnails (backlog B5), subtitle extraction (B4), chapters/tags/attachments (B1),
  MKV files with no Duration element (probe fails), FLAC over HLS/DASH, HEVC over `hls`+`mpegts`.

## 4. Suggested build order (each step testable without vod)
1. Module skeleton, config, logging, SQLite (default) / Postgres DB layer with migrations.
2. `Source` implementation (library path -> File) + scanner calling `Probe` via the Engine interface (use the stub, with canned MediaInfo
   from `../vod/testdata/probe/*.json`: real shapes for 15 files).
3. Library model: items, tracks (store MediaInfo JSON + queryable columns), scan/rescan with Version-change detection.
4. Users, sessions, signed-link issuing + the `Authorizer`.
5. Playback API: choose Target (profile x Capabilities x user prefs), `CanServe`, `Location`, return signed URL; resume position API.
6. Hooks consumer (request log / activity), `Invalidate` on file change.
7. Swap the stub for the real `vod.Engine` when vod stage 8 is done; run an end-to-end test with `../vod/tests/corpus/files`.

## 5. Test approach
Contract tests against the stub AND (later) the real engine using the same table: scan -> probe -> choose target -> fetch master
manifest via httptest -> fetch first segment -> 200. Corpus: `../vod/tests/corpus/files` (16 small files; gitignored there; generate with
`make -C ../vod/tests corpus`). Black-box regression for vod itself lives in `../vod-test` and is not your concern.
