# vod-server: how a request becomes HLS/DASH bytes

A step-by-step map of the running server. It complements `CONTEXT.md` (what the
C reference does) and `port-map.md` (what to port) by showing **what actually
executes**, in order, for each request shape.

Source of truth is the code; every step below names the file it lives in.

---

## 1. Startup

```
cmd/vod -root <dir> -listen <addr> [-segment-duration 4000] [-cache-validate]
        │
        ▼
httpx.NewEngine(root, segmentDuration)                    internal/httpx/engine.go
  · segment.DefaultConf()                                 internal/segment/segment.go
  · SegmentDuration = flag (default 4000 ms)
  · CountPolicy     = last_short
  · DurationsMode   = estimate
  · ManifestDurationPolicy = max
  · segment.InitConfig  → MaxSegmentDuration
  · newMetaCache(64)     → LRU of parsed assets
        │
        ▼
server.New(engine, logger).Mux()                          internal/httpx/server/server.go
  · rejects anything not prefixed /local/ with 404
        │
        ▼
http.Server{Handler: mux, ReadHeaderTimeout: 10s, IdleTimeout: 60s}
```

The binary holds no catalog, index, or database. A file is "registered" by
existing under `-root`.

---

## 2. URL grammar → Route

Every servable URL has exactly five path components:

```
/local/<hls | hlsfmp4 | dash>/content/<file>/<request-file>
       └── proto ──┘           │      └── one flat name, no "/"
                               └── content root is the other half
```

`splitPath` (`internal/httpx/router.go:577`) 404s anything else — including
nested directories such as `Movies/2024/foo.mp4`.

The `<request-file>` is matched by **prefix + extension** against a static
descriptor table (`router.go:219`, `router.go:289`), then its tokens are parsed
(`router.go:396`: segment index, `-c<N>` clip, `-v<N>`/`-a<N>` tracks, `-x<N>`
version).

| Request file                  | Kind              | Produces                          |
|-------------------------------|-------------------|-----------------------------------|
| `master.m3u8`                 | `KindHLSMaster`   | multi-variant playlist            |
| `index-v1-a1.m3u8`            | `KindHLSIndex`    | media playlist                    |
| `init-v1-a1.mp4`              | `KindHLSInit`     | fMP4 init segment                 |
| `seg-1-v1-a1.m4s`             | `KindHLSFMP4`     | fMP4 media segment                |
| `seg-1-v1-a1.ts`              | `KindHLSTS`       | MPEG-TS (not implemented → 501)   |
| `seg-1-v1-a1.vtt`             | `KindHLSVTT`      | subtitle cues                     |
| `iframes-v1.m3u8`             | `KindHLSIframes`  | I-frame playlist (→ 404, needs TS)|
| `encryption-v1.key`           | `KindHLSEncKey`   | AES key (no encryption → 400)     |
| `manifest.mpd`                | `KindDASHManifest`| DASH MPD                          |
| `init-v1-x3.mp4`              | `KindDASHInit`    | fMP4 init                         |
| `fragment-1-v1-x3.m4s`        | `KindDASHFragment`| fMP4 fragment                     |
| `init-v1-x3.webm`             | `KindDASHWebMInit`| WebM init                         |
| `fragment-1-v1-x3.webm`       | `KindDASHWebMFragment` | WebM fragment                |
| `sub-en.vtt`                  | `KindDASHVTT`     | side-file subtitles               |
| `fragment-1-v1-x3.ttml`       | `KindDASHTTML`    | TTML (not implemented → 404)      |

Unknown prefixes/extensions are `400 unidentified request`.

---

## 3. Full request lifecycle

```mermaid
flowchart TD
    A["HTTP request"] --> B{"GET or HEAD?"}
    B -- no --> E405["405 Method Not Allowed"]
    B -- yes --> C{"path starts /local/ ?"}
    C -- no --> E404a["404"]
    C -- yes --> D["httpx.ParseRoute"]
    D -->|"splitPath: exactly 5 parts"| D1{"5 parts and known proto?"}
    D1 -- no --> E404b["404 no location"]
    D1 -- yes --> D2["selectDescriptor: prefix + extension"]
    D2 -->|"no match"| E400a["400 unidentified request"]
    D2 --> D3["tokenize: seg index, -c, -v/-a, -x"]
    D3 -->|"bad token"| E400b["400"]
    D3 --> F["engine.MappedPath(file)"]
    F -->|"traversal / bad name"| E404c["404"]
    F --> G["engine.LoadAsset(host, mappedPath)"]
    G --> H{"LRU hit?"}
    H -- yes --> J["Asset: Data + frame tables"]
    H -- no --> I["os.ReadFile + parseAsset"] --> J
    I -->|"not mp4/mkv/vtt"| E404d["404 failed to identify format"]
    J --> K["engine.ServeTracks(route, asset)"]
    K -->|"no streams / bad track mix"| E404e["404 (segment) or 400 (manifest)"]
    K --> L["dispatch on Route.Kind"]
    L --> M["build body + content type"]
    M --> N["writeResponse: ETag, CORS, Range, 304"]
    N --> O["200 / 206 / 304 / 416"]
```

---

## 4. The parse pipeline (cache miss)

`Engine.parseAsset` (`internal/httpx/engine.go:166`) is the only expensive step.
It runs **once per (Host, absolute path)** and its result is immutable.

```
source file bytes
      │
      ▼
head = first 64 KiB
      │
      ▼
for each demuxer in [mp4, mkv]:            ← order is media_formats[]
    InitMetadataReader(head)
        ErrNotThisFormat → next
        success          → selected
        other error      → 400/404
      │
      ├── no demuxer matched
      │      ├── WebVTT sniff? → parseSubtitleAsset (one subtitle track)
      │      └── else 404 "failed to identify the file format"
      ▼
ReadMetadata loop (max 8 iterations)
      · offsets are FILE POSITIONS, so each retry is a slice of the whole buffer
      · returns metadata parts: ftyp/moov for MP4, Info/Tracks/Cues for MKV
      ▼
ParseMetadata(params)   params = fullParseType, all codecs, no clip bound
      · MP4: box tree, trak tables, stsd→codec, timescale, language
      · MKV: EBML layout, track entries, codec private, Cues
      ▼
ReadFrames(params)
      · MP4: stts/ctts/stsc/stsz/stco/stss walk → real file offsets
      · MKV: Cues-selected cluster window → may return ErrAgain + ReadRequest
      │        └── engine re-calls ReadFrames with windowFor(data, req)
      ▼
Asset{
  Data        = whole file bytes
  FrameWindow = MKV cluster buffer (nil for MP4)
  Tracks      = []media.Track with []media.Frame
  DurationMillis = max non-subtitle track duration
                   (subtitle-only assets fall back to the subtitle track)
}
      · fillBitrate() when the container gave none
      ▼
metaCache.put(md5(host + absPath), asset)     64-entry LRU
```

`fullParseType` (`engine.go:115`) = `FramesAll | DurationLimits |
InitialPTSDelay | ExtraData | SaveRawAtoms` — a superset so one cached parse
serves manifests and segments alike.

### The frame model

Everything downstream is driven by this table, never by the container again:

```go
type Frame struct {
    Offset   uint64  // byte position in Data (MP4) or FrameWindow (MKV)
    Size     uint32
    KeyFrame uint32
    Duration uint32  // track timescale
    PTSDelay uint32  // pts - dts
}
```

---

## 5. Per-request track selection

`Engine.ServeTracks` (`engine.go:444`) turns the cached asset into the request's
view, without mutating the cache:

1. keep tracks whose codec is in the descriptor's codec mask;
2. keep tracks selected by the `-v`/`-a` masks;
3. validate: no tracks → 404 for segments, 400 for manifests; `SINGLE_TRACK`
   and `SINGLE_TRACK_PER_MEDIA_TYPE` constraints;
4. copy the frame slice and `Video`/`Audio` info (cache stays immutable);
5. attach the RFC 6381 codec name (`avc1.64001f`, `mp4a.40.2`, …);
6. resolve the 3-letter language to its RFC 5646 form;
7. rescale to the descriptor timescale by walking the running DTS: **90 000**
   for HLS/DASH, **1 000** for WebVTT/TTML.

---

## 6. Serving a media segment (`seg-N-*.m4s`)

```mermaid
sequenceDiagram
    participant C as HLS client
    participant S as server.Server
    participant E as httpx.Engine
    participant W as internal/mp4

    C->>S: GET .../seg-1-v1-a1.m4s
    S->>S: ParseRoute → KindHLSFMP4
    S->>E: MappedPath(file)
    S->>E: LoadAsset(host, path)
    E-->>S: cached Asset (parse on first request)
    S->>E: ServeTracks(route, asset)
    E-->>S: tracks @ 90 kHz
    S->>E: FragmentBody(route, asset)
    E->>E: SegmentRange(total, 0) → [0 ms, 4000 ms)
    E->>E: sliceFrames per track (ticks = ms × 90)
    E->>W: WriteFragment(tracks, frames, tfdt, …)
    W-->>E: moof + mdat bytes
    E-->>S: body, "video/mp4"
    S->>S: writeResponse (ETag, CORS, Range)
    S-->>C: 200 (or 206 on Range)
```

Shape rule (`internal/httpx/bodies.go:139`):

- **one track** → DASH fragment layout `styp + sidx + moof + mdat` (one `trun`);
- **several tracks** → HLS muxer layout `moof + mdat` with interleaved `trun`s.

`sliceFrames` (`engine.go:546`) includes the first frame whose **start** is
`>= range start`, and stops when a frame's start reaches `range end` — an empty
selection is legal (the reference emits an empty `traf` with `tfdt 0`).

### Init segment (`init-*.mp4`)

`Engine.InitBody` (`bodies.go:75`) → `mp4.BuildInitSegment` with the request
tracks, the `-x<N>` version, and duration = max included-track extent. For MP4
sources the original `stsd` is reused verbatim (`SaveRawAtoms`); MKV entries are
synthesised from codec private data.

---

## 7. Serving playlists

### `index-*.m3u8` (media playlist)

```
ServeTracks                      → track metadata for CODECS/FRAME-RATE/CHANNELS
ManifestDurations(asset)         → segment.ClipTiming{one clip = asset duration}
                                 → EstimateForSet (4 s grid, last_short)
hls.BuildIndexPlaylist           → internal/hls/m3u8.go
```

Emitted tags, in order: `EXTM3U`, `TARGETDURATION`, `ALLOW-CACHE`,
`PLAYLIST-TYPE:VOD`, `VERSION` (6 for fMP4), `MEDIA-SEQUENCE`, `EXT-X-MAP`,
repeated `EXTINF` + `seg-N-…m4s`, `ENDLIST`.

### `master.m3u8` (multi-variant)

`hls.BuildMasterPlaylist` groups tracks into adaptation sets (muxed by default),
then emits `EXT-X-STREAM-INF` (bandwidth/resolution/frame-rate/codecs) followed
by the absolute `index-*.m3u8` URL.

### `manifest.mpd` (DASH)

`dash.BuildMPD` over the same rescaled tracks and segment config, with
SegmentTimeline/Template/List per config.

Both manifest builders emit **absolute URLs** built from `r.Host` + the request
directory (`server.go:285`), so a client only needs the entry URL.

---

## 8. Segment timeline math

```
asset duration = 10.5 s, segment duration = 4 s, policy = last_short

segment index (URL, 1-based)   1        2        3
segment index (internal)       0        1        2
range                          [0,4)    [4,8)    [8,10.5)   seconds
ticks @ 90 kHz                 0..360k  360k..720k 720k..945k
```

- `SegmentRange` (`engine.go:515`) uses the **request tracks'** extent, not the
  asset duration: a single-track request past its own track's end 404s even if
  another track runs longer.
- MKV and MP4 both feed the same `Frame` model; only the producer differs.
- Durations in playlists are **estimated** from the timeline (`DurationsMode =
  estimate`), which is why manifests need no frame table in the reference.

---

## 9. Response contract

`writeResponse` (`server.go:224`) reproduces nginx-vod's header behaviour:

| Case | Status | Headers |
|---|---|---|
| normal | 200 | Content-Type, Content-Length, Accept-Ranges, ETag, CORS `*` |
| HEAD | 200 | same, no body |
| `If-None-Match` match | 304 | ETag + CORS only |
| single `Range` | 206 | Content-Range, full-object ETag, CORS (no Accept-Ranges) |
| stale `If-Range` | 200 | Range ignored |
| unsatisfiable `Range` | 416 | `Content-Range: bytes */<len>` |

ETag is `"-1-<hex body length>"` — length-derived, mirroring the reference's
unset mtime. Bodies are assembled in memory, so `Content-Length` is exact.

---

## 10. What is served today

| Output | Status |
|---|---|
| HLS fMP4 (init + `seg-*.m4s` + index + master) | implemented |
| DASH fMP4 (init + `fragment-*.m4s` + MPD) | implemented |
| DASH WebM (init + `fragment-*.webm`) | implemented (W7) |
| WebVTT side-file subtitles (HLS `.vtt`, DASH `sub-*.vtt`) | implemented |
| HLS MPEG-TS (`seg-*.ts`) | **501** — needs the TS muxer (W11) |
| HLS iframe playlist | **404** — needs TS simulation sizes (W11) |
| HLS encryption key / AES-128 | **400** — no encryption configured |
| TTML subtitles | **404** — not implemented |

Deployment constraints that shape the flow: whole-file reads with a 64-entry
asset LRU (no range-bounded reads), single file / single clip / VOD only, flat
file names under `-root`, and metadata cached by path only unless
`-cache-validate` is set.

---

## 11. Where a library scanner plugs in

```
scanner finds /media/movies/foo.mp4
        │
        ├── make it addressable as one flat name under -root
        │      /srv/media/foo.mp4   (symlink/hardlink/copy)
        │
        ├── hand the client:
        │      http://host/local/hls/content/foo.mp4/master.m3u8
        │
        └── done — the server parses it on first request
```

No registration call exists by design: presence in the content root *is* the
registration, and the URL grammar is the entire API.
