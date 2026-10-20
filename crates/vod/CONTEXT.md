# nginx-vod-module — Architecture Reference for a Go VOD Server

Source of truth: `reference/nginx-vod-module` (Kaltura, C, nginx module).

This document explains **how the module actually implements HLS and DASH** so we can
rebuild the parts we need in Go. It is not an nginx tutorial; it is a porting map.

---

## 0. The one idea to understand first

The module is **not** a transcoder and **not** a media framework. It is a
*pure remuxer*: it reads length-prefixed elementary-stream frames straight out of
`.mkv`/`.mp4`/`.webm`, and writes them into new containers (MPEG-TS, fMP4, WebM,
WebVTT, TTML) with **zero re-encoding**.

> ⚠️ **Measured correction (2026-10): `.mkv` INPUT is disabled in the shipped
> module.** `ngx_http_vod_module.c:251-253` declares
> `media_formats[] = { &mp4_format, // XXXXX add &mkv_format, &webvtt_format, ... }`.
> Upstream commit `29d5cf2` added Matroska support on 2016-02-04 and commit
> `73a7249` ("leave mkv disabled") turned it back off one week later; it is
> still off in this checkout (1.33+/2024). Concretely:
>
> * the reference implementation **404s on every `.mkv` source**
>   (`failed to identify the file format`), so it cannot be used as an oracle
>   for MKV input, and its own test suite never exercises `vod/mkv/mkv_format.c`;
> * that 2251-line demuxer is therefore **dead code as shipped** — it is the
>   only reference we have for MKV, but it is unfuzzed and unvalidated, so a Go
>   MKV reader is pioneering work rather than a port of a proven component;
> * and it is **demonstrably wrong, not merely untested**: with input enabled,
>   its last-GOP duration estimate produces a 0.99 s frame duration where 33 ms
>   is correct, making the last fragment 1 s too long and the last advertised
>   segment 404. Do not copy it — see §2.1 and `tests/README.md` finding 1b;
> * Matroska/WebM **writing** (`mkv_builder.c`) is live, but with MKV input off
>   the only way to reach it is a VP9/AV1/Opus **MP4** source (§8.2).
>
> Everything else in this document about MP4 input, segmentation and output is
> verified against the running reference — see `tests/README.md`.
>
> **How to get an MKV oracle anyway.** The change is one line
> (`media_formats[]`: uncomment `&mkv_format,` — `mkv_format.h` is already
> included and `mkv_format.c` is already in the build `config`, so nothing else
> is needed). `tests/reference/Dockerfile` does it at build time behind
> `--build-arg ENABLE_MKV=1`, with an assertion that the patch applied and that
> the faithful build still has the line commented out:
>
> ```bash
> docker build -f tests/reference/Dockerfile --build-arg ENABLE_MKV=1 -t vod-reference-mkv .
> docker run -d --name vod-ref-mkv -p 8002:8001 vod-reference-mkv
> REFERENCE_MKV=1 BASE=http://127.0.0.1:8002 bash tests/run_reference.sh
> ```
>
> Measured behaviour of that build (see §2.1 for the last-GOP bug it exposes):
> `.mkv` sources are read; AVC+AAC `.mkv` → HLS/TS and HLS-fMP4 both 200;
> H.264+FLAC `.mkv` → HLS-fMP4 and DASH 200; VP9+Opus `.mkv` → **DASH WebM
> 200** (`mimeType="video/webm"`, `init-$RepresentationID$.webm`), which is the
> path the module was originally designed for; a Matroska file written through a
> pipe is rejected with `mkv_get_file_layout: segment size is unknown` (unknown
> Segment size — §2.1).

Everything else follows from that:

- It must **parse** enough of the source container to build a per-frame table
  (offset, size, duration, pts_delay, key flag) — or *estimate* it.
- It must **segment** that timeline on key frames.
- It must **mux** the frames of a segment into the target container.
- Manifests (m3u8/MPD) are pure text generated from the parsed metadata.

So a Go port is three libraries plus an HTTP router:

```
mkv/ebml demuxer  ->  frame index (per track)  ->  segmenter (key-frame aligned)
                                                    |
                        +---------------------------+---------------------------+
                        |                                                       |
                 DASH: moof/mdat                                         HLS: TS or fMP4
                 + MPD XML                                               + m3u8
```

---

## 1. Two layers: nginx glue vs. `vod/` library

| Layer | Files | Role |
|---|---|---|
| nginx glue | `ngx_http_vod_module.c` (5811 lines), `ngx_http_vod_hls.c`, `ngx_http_vod_dash.c` | URI parsing, config, file open/read, caching, state machine, response |
| media library | `vod/**` (`segmenter.c`, `mkv/`, `mp4/`, `hls/`, `dash/`, `filters/`, `input/`) | All demuxing, segmentation and muxing. **This is what we port.** |

The glue is not interesting for a Go port. Port `vod/`.

Key insight: the glue is only ever doing
`open file → read → hand buffer to vod/* → write returned bytes`. Everything
heavy lives in the library.

---

## 2. Core data model (`vod/media_set.h`, `vod/media_format.h`)

### 2.1 `media_set_t` — the whole playable asset

```c
typedef struct {
    uint32_t clip_count;              // clips relevant to *this request*
    uint32_t sequence_count;
    media_sequence_t* sequences;      // [sequence_count]

    media_clip_timing_t timing;      // clip durations/times in millis
    bool_t use_discontinuity;        // multi-clip => segments restart per clip
    uint32_t type;                   // MEDIA_SET_VOD | MEDIA_SET_LIVE

    uint32_t track_count[MEDIA_TYPE_COUNT];   // after filtering
    uint32_t total_track_count;
    media_track_t* filtered_tracks;   // [total_track_count * clip_count]
    ...
} media_set_t;
```

A **clip** is a chunk of one source file (normally the whole file). A
**sequence** is a stream of clips (Kaltura's multi-asset model). For our use
case — one `.mkv` per request — `clip_count == 1`, `sequence_count == 1`.

**`media_clip_timing_t`** is the master timeline in **milliseconds**:

```c
typedef struct {
    uint32_t* durations;   // [total_count] per-clip durations (ms)
    uint64_t* times;       // [total_count] clip start times (ms)
    uint64_t* original_times;
    uint64_t segment_base_time;  // time of segment 0 (or SEGMENT_BASE_TIME_RELATIVE)
    uint64_t total_duration;
    uint64_t first_time;
} media_clip_timing_t;
```

### 2.2 `media_track_t` — one codec stream

```c
struct media_track_s {
    media_info_t media_info;       // see below
    uint32_t index;               // index *within* its media type
    frame_list_part_t frames;     // linked list of frame arrays
    uint32_t frame_count, key_frame_count;
    uint64_t total_frames_size, total_frames_duration;
    uint64_t first_frame_time_offset;
    uint32_t clip_from_frame_offset;
    raw_atom_t raw_atoms[RTA_COUNT];  // mp4 only (keeps original stsd)
    ...
};
```

`media_info_t` fields that matter:

```c
uint32_t media_type;    // MEDIA_TYPE_VIDEO=0, MEDIA_TYPE_AUDIO=1, MEDIA_TYPE_SUBTITLE=2
uint32_t format;        // 4CC: 'avc1','hev1','mp4a','ac-3','Opus',...
uint32_t timescale;     // media timescale from source (mkv: usually 1000)
uint32_t codec_id;      // VOD_CODEC_ID_AVC / HEVC / AAC / AC3 / ...
vod_str_t extra_data;   // avcC / hvcC / AudioSpecificConfig — codec private blob
uint32_t bitrate, avg_bitrate;
uint64_t duration;
uint32_t min_frame_duration;      // video: ns per frame
union {
  video_media_info_t video;      // width,height,nal_packet_size_length,key_frame_bitrate,...
  audio_media_info_t audio;      // channels,sample_rate,bits_per_sample,...
} u;
```

### 2.3 `input_frame_t` — the per-frame table

This is the crux of the whole design:

```c
struct input_frame_s {
    uint64_t offset;     // byte offset (or pointer!) into the source
    uint32_t size;       // frame payload bytes
    uint32_t key_frame;
    uint32_t duration;   // in media timescale
    uint32_t pts_delay;  // pts - dts
};
```

5 ints per frame. For a 2h 30fps video that's 216k entries * 20 bytes = ~4MB.
That is why the module spends so much effort on **parse flags** and
**estimating instead of parsing** — see §6.

For MKV, `offset` is actually a **raw pointer** into the already-read buffer
(`mkv_format.c`: `cur_frame->offset = (uintptr_t)context->cur_pos`), because MKV
is parsed from one contiguous read. For MP4 it's a real file offset resolved
through `frames_source`.

Model in Go: `[]Frame{Offset, Size, KeyFrame, Duration, PTSDelay}`.

---

## 3. Pipeline stages

### Stage 0 — URI → request descriptor

`ngx_http_vod_parse_uri` splits the URI into path + filename. The filename
carries the *entire* request in a tiny grammar (`ngx_http_vod_parse_uri_file_name`):

```
/video/<path>/index-v1-a1.m3u8        -> HLS index playlist, video track 1, audio track 1
/video/<path>/seg-42-v1-a1.ts         -> HLS segment 42
/video/<path>/manifest-v1.mpd         -> DASH manifest
/video/<path>/fragment-v1-42.m4s      -> DASH fragment 42
```

The filename is matched by **prefix + extension** (`init`/`seg`/`fragment`/
`master`/`index`/`iframes`/`manifest` + `.ts`/`.m4s`/`.mp4`/`.m3u8`/`.mpd`),
which selects one of a set of static request descriptors:

```c
static const ngx_http_vod_request_t hls_ts_segment_request = {
    REQUEST_FLAG_SINGLE_TRACK_PER_MEDIA_TYPE,
    PARSE_FLAG_FRAMES_ALL | PARSE_FLAG_PARSED_EXTRA_DATA | PARSE_FLAG_INITIAL_PTS_DELAY,
    REQUEST_CLASS_SEGMENT, SUPPORTED_CODECS_TS, HLS_TIMESCALE,
    NULL,                                            // no manifest handler
    ngx_http_vod_hls_init_ts_frame_processor,         // segment handler
};
```

**This descriptor is the single most important concept for the port**: it binds
(requested tracks, parse flags, request class) to a handler. Go equivalent:

```go
type RequestDesc struct {
    Flags       uint32   // SINGLE_TRACK, SINGLE_TRACK_PER_MEDIA_TYPE, ...
    ParseType   uint32   // what to parse out of the file
    Class       uint32   // MANIFEST | SEGMENT | THUMB | OTHER
    CodecsMask  uint64   // supported codecs
    Timescale   uint32   // 90000 for HLS/DASH
    HandleMeta  func(*Ctx) ([]byte, string, error)  // manifests, init segments, keys
    InitFrames  func(*Ctx, *SegmentWriter) (FrameProc, error) // segments
}
```

Keep the URL scheme. It is stateless, CDN-friendly, and it is what makes every
manifest self-describing.

### Stage 1 — Map URI to a file path

Trivial for us: `mapped_uri` = the filesystem path. The module supports mapping
via JSON backends / HTTP upstreams (Kaltura's entitlement system); skip it.

Also derived here: `file_key = md5(host + mapped_uri)` — the Host header is
hashed in front of the path (`ngx_http_vod_module.c:3972-3982`, prefix from
`:5492`), so the same file under two hostnames yields two cache entries
(metadata cache key); and
`encryption_key = md5(secret_key or mapped_uri)`.

### Stage 2 — Parse metadata + frames (the read)

`ngx_http_vod_state_machine_parse_metadata` walks `media_set.sources_head`:
open file → `format->init_metadata_reader` → `format->read_metadata` →
`format->parse_metadata` → maybe `format->read_frames`.

Metadata caching is by `file_key = md5(path)`, so **the second request for the
same file skips all parsing**. Worth replicating (any LRU keyed on path).

#### 2.1 MKV demuxing (`vod/mkv/`)

> ⚠️ **This path is disabled in the shipped module** (see §0): the code is real
> and complete, but it is not wired into `media_formats[]`, so it never runs in
> the reference build. Treat it as a *specification* to port, not as validated
> behaviour — and expect to write your own tests for it, because the module's
> test suite has none.

`mkv_format.c` (2251 lines) + `ebml.c` (383). This is what we need for `.mkv`.

**EBML primitives** (`ebml.c`):
- `ebml_read_num(ctx, &result, max_size, remove_first_bit)` — variable-length
  integer. First byte's MSB position gives the length (1..8 bytes). IDs keep
  the marker bit; sizes strip it.
- Unknown-size elements consume the rest of the enclosing scope.
- Type-driven parse (`ebml_spec_t[]` tables): `UINT` accumulates big-endian,
  `FLOAT` is byte-swapped (Matroska is big-endian), `STRING`/`BINARY` produce a
  `vod_str_t` **view into the read buffer** (zero copy), `MASTER` recurses,
  `CUSTOM` calls a parser.
- Unknown element IDs are skipped safely by size.

**Phase 1 — file layout.** `mkv_get_file_layout`:
1. Parse EBML header; doctype must be `matroska` or `webm`.
2. Find `Segment` (`0x18538067`) — **unknown segment size is rejected**.
3. Parse `SeekHead` → positions of `Info`, `Tracks`, `Cues`, all relative to the
   Segment payload. Sort by position so sections are read in file order.

**Phase 2 — multipart read.** For each of Info/Tracks/Cues: issue a read of
`[pos, pos+size)`, parse when the whole body is present. Returns
`metadata_parts[]` = views into the buffer.

**Phase 3 — metadata → tracks.**

Key facts (all in `mkv_metadata_parse`):

```c
timescale = NANOS_PER_SEC / info.timescale;   // TimecodeScale, e.g. 1,000,000ns => 1000
// NOTE: the code does NOT apply the Matroska default. mkv_format.c:729-734
// rejects info.timescale == 0 with BAD_DATA, so a file without TimecodeScale
// fails rather than defaulting to 1,000,000ns.
// => timescale == 1000 for a standard mkv. Must divide 1e9 exactly.
min_frame_duration = rescale_time(track.default_duration, NANOS_PER_SEC, timescale);
```

Codec mapping (`mkv_codec_types[]` in `mkv_defs.c`):

| Matroska CodecID | codec_id | MP4 4CC | needs CodecPrivate |
|---|---|---|---|
| `V_MPEG4/ISO/AVC` | AVC | `avc1` | yes (avcC) |
| `V_MPEGH/ISO/HEVC` | HEVC | `hvc1` | yes (hvcC) |
| `V_VP8/V_VP9/V_AV1` | VP8/VP9/AV1 | — | no |
| `A_AAC` | AAC | `mp4a` | yes (AudioSpecificConfig) |
| `A_MPEG/L3` | MP3 | `mp4a` | no |
| `A_VORBIS`/`A_OPUS` | VORBIS/OPUS | `Opus` | yes |
| `A_AC3`/`A_EAC3` | AC3/EAC3 | `ac-3`/`ec-3` | no (synthesized) |
| `A_DTS`/`A_FLAC` | DTS/FLAC | — / `fLaC` | yes |

Synthesized extra_data when absent (flagged as a hack in the source):
- AC3 → `{0x50,0x11,0xe0}` (dac3)
- EAC3 → `{0x07,0x00,0x20,0x0f,0x00,0x00}` (dec3)
- Opus → `{0x00,0x02,0x01,0x38,0x00,0x00,0xbb,0x80,0x00,0x00,0x00}` (dOps)

Track selection order in the parser (index-stability matters):
1. track type → media type
2. codec lookup
3. codec mask filter
4. language resolution (`Language` → ISO-639-3 → `lang_id`)
5. **sequence tag inheritance** — if the JSON sequence has a `label`, it
   overrides the mkv track name/language
6. `track_index = track_indexes[media_type]++` then required-tracks-mask filter
   → **the counter increments before the language filter**, so filtering by
   language does not shift indexes
7. language mask filter
8. `extra_data_required && codec_private.len == 0` → bad data

**Phase 4 — frames.** `mkv_parse_frames` walks `Cluster` elements:

```
Cluster(0x1F43B675)
  Timecode(0xE7)             uint, track-timescale units
  SimpleBlock(0xA3)          track VInt | int16 timecode | uint8 flags | laced frames
  BlockGroup(0xA0)
    Block(0xA1)              same layout
    ReferenceBlock(0xFB)     presence => NOT a key frame
```

**Key frame rule**: SimpleBlock → bit `0x80` of the flags byte;
BlockGroup → `ReferenceBlock` count == 0.

**Frame selection is gated on the FIRST track only** (`mkv_format.c:1744-1749`):
while the parser is waiting for the start key frame, *every* frame returns early
unless it belongs to `first_track` (video, for a muxed stream). Consequence,
measured: audio frames that appear in the byte stream *before* video's first key
frame are discarded — `avc_aac.mkv` yields 563 packets where ffprobe sees 564, and
the reference's audio starts ~21 ms after its video (fMP4: audio `dts=1890` vs
video `dts=0`) instead of at 0. We do not copy this: it loses media, and it is
registered as deviation **D6** in `PLAN.md` §9. Note the same code path is what
gives the reference its decode pre-roll behaviour, so the state machine must be
ported carefully rather than deleted.

Frame timestamp = `cluster.timecode + int16(relative timecode)`, in **track
timescale** units.

Frame byte layout is a `vod_str_t` view: `[track VInt][2B timecode][1B flags]
[lacing][payload...]`.

**Lacing** (`mkv_parse_laces`, `lace_type = (flags & 0x06) >> 1`):
- `0` no lacing: 1 lace = rest of block
- `1` Xiph: count byte, then sizes as `0xff`-continued runs; last = remainder
- `2` fixed: `size/laces` each
- `3` EBML: first size as VInt, then signed deltas; last = remainder

Each lace becomes its own `input_frame_t`; only the first lace is recorded in
the GOP array.

**No per-frame duration field in MKV.** Durations are derived:

```
mkv_update_frame_timestamps(track_context)   // called at each new key frame
  sort gop_frames (bubble sort over [0, nelts-2])
  for each frame i:
      pts_delay   = unsorted_timecode - timecode
      duration[i] = timecode[i+1] - timecode[i]
      total_frames_duration += duration[i]
```

Then a final fixup makes all `pts_delay` non-negative:
`frame->pts_delay -= min_pts_delay`.

The last (incomplete) GOP uses `mkv_estimate_next_frame_timecode`:
`max_timecode + total_frames_duration/(frame_count-laces)*laces`.

> ⚠️ **Measured: this estimate is wrong in the reference, badly.**
> Enabling MKV input (see the recipe in §0) and serving `avc_aac.mkv` gives, in
> the last fragment, a final sample duration of **89100 ticks (0.99 s)** where
> the true value is ~3000 (33 ms). Consequences, all reproduced:
> the last fragment's decode span is 4.96 s instead of 4.00 s; the playlist
> still advertises 4 segments (EXTINF `4.0, 4.0, 4.0, 0.021`) while only 3
> exist, so **segment 4 returns 404**; and the A/V end check fails by ~0.93 s.
> The MP4 path on the same muxer/code path is clean (it reads `stts`, so it
> never estimates). Normal MKV frames are fine and expected to be
> ms-quantised (2970/3060 ticks) because MKV timecodes are milliseconds.
>
> Port implication: **do not copy this estimate**. Derive the last frame's
> duration the way you derive all the others (from the *next* cluster's
> timecode when one exists, and from the frame's own default duration when the
> file ends), and let the harness catch regressions — the checks that fired
> here were "fragment span vs EXTINF" and "playlist segment count vs segments
> that actually exist".

**Range selection via Cues.** `mkv_get_read_frames_request` scans `Cues`
(`CuePoint`/`CueTime`/`CueTrackPositions` → `CueTrack`, `CueClusterPosition`,
`CueRelativePosition`) to jump to the cluster covering the requested start time,
then reads forward until every track has a cue past the end time (so each track
gets one extra frame to learn its duration). The extra read is **51 bytes**
(`READ_FRAMES_EXTRA_SIZE`, worst-case headers of the next cluster) *only when
every required track appeared in the Cues index*; otherwise it is proportional,
`read_size * 1000 / segment_duration` with `segment_duration =
max(1000, index.time - initial_time)`, i.e. roughly one second of scaled data
(`mkv_format.c:1158-1177`).

#### 2.2 `codec_config.c` — decoder config parsing

- **avcC**: `nal_unit_size_length = (nula_length_size & 3) + 1`; walks the
  SPS/PPS arrays. `codec_config_avcc_get_nal_units` flattens them into a
  4-byte-length-prefixed NAL stream used as `extra_data` when `EXTRA_DATA_PARSE`.
- **hvcC**: bit-reader port of GPAC's `gf_odf_hevc_cfg_read_bs`
  (8,2,1,5,32 | 4 | 44 | 8 | 4+12 | 6+2 | 6+2 | 5+3 | 5+3 | 16 | 2 | 3 | 1 bits).
- **AudioSpecificConfig**: 5-bit object type (31 → escape, `32 + next 6 bits`),
  4-bit sample-rate index (15 → explicit 24 bits), 4-bit channel config.
- **Codec names** (RFC 6381): `avc1.PPCCLL`, `hvc1.[A]P.C.H.L.C.`,
  `mp4a.40.<srIdx>`, `ac-3`, `ec-3`, `opus`. Needed for `CODECS="..."` in m3u8
  and `codecs="..."` in MPD.

#### 2.3 MP4 demuxing (`vod/mp4/`)

`mp4_format.c` (258 lines, the reader) + `mp4_parser.c` (3566 lines) +
`mp4_parser_base.c` (703 lines, validation/iterators) + `mp4_defs.h` (4CCs and
atom structs). This is what we need for `.mp4` — and note it covers **regular
(chunk-table) MP4 only**: there is **no `moof`/fragmented-MP4 input path
anywhere in the parser**; a `.mp4` file whose samples live in moofs is not
readable by this module.

**Key difference vs MKV:** a regular MP4 has *no per-sample durations or keys
marker in the data itself* — instead it has four run-length/sample tables
(`stts` = durations, `ctts` = pts delays, `stsz` = sample sizes,
`stco/co64` + `stsc` = byte offsets, `stss` = key samples). The whole demuxer
is therefore a *table walker*, and random access to segment N comes from these
tables, not from an index like MKV's Cues. Sample identity is a **sample
ordinal index** into these tables; byte offsets are derived, never stored.

**Phase 1 — locating `moov`** (`mp4_format.c`, `mp4_parser_get_moov_atom_info`):

1. Initial read must contain an `ftyp` / `moov` / `mdat` atom, else
   `VOD_NOT_FOUND` (format identification).
2. `ftyp` is captured verbatim (copied into `metadata_parts`), because later the
   module checks its brand: **Microsoft `mp42` files lie about duration in
   `mdhd` — the parser pulls duration from `stts` instead**
   (`mp4_parser.c:2911-2920`).
3. Walk top-level atoms with the walker below; if `moov` is found within the
   buffer, done in one read (faststart files). If the walk ends past the
   buffer, the trick is: **`mdat`'s *declared* size is in its header**, so the
   walker can report a position *past* the unread data. The reader then issues
   up to `MAX_MOOV_START_READS` (4) additional reads at
   `file_offset + moov_start_offset` — that's how it finds the `moov` of
   non-faststart files (where `moov` sits *after* `mdat`) without reading the
   media data.
4. `moov` bigger than `max_moov_size` → reject. `cmov` (compressed moov) is
   handled: `dcom` must be `zlib`, `cmvd` carries the uncompressed size, zlib
   `uncompress`, then re-find `moov` in the inflated buffer
   (`mp4_parser_uncompress_moov`).

**The atom walker** (`mp4_parser_base.c:mp4_parser_parse_atoms`) — 8-byte
header (`size` BE32, `type` LE32), size `1` → 64-bit header (16 bytes), size
`0` → extends to EOF. Two modes coexist:
`validate_full_atom = true` — errors on truncated atoms (used inside `moov`,
where everything must be present), `false` — best-effort skip (used at file
head where atoms hug giant `mdat`s). All parsers get a `atom_info_t{ptr, size,
name, header_size}` where `ptr`-`header_size` is the atom's start (used for
verbatim raw-atom copies).

**Atom collection** is driven by a declarative tree
(`relevant_atoms_trak`, `mp4_parser.c:200-207`): a `trak` must contain

```
trak: tkhd, [edts: elst], [udta: name], mdia: hdlr, mdhd, [minf: dinf,
       stbl: stco|co64, stsc, stsz|stz2, stts, ctts, stss, stsd, saiz, senc]
```

Everything else in the trak is skipped by parse. In Go: walk the box tree
twice — once to collect atom pointers into `trakAtomInfos`, once to interpret.

**Phase 2 — per-trak metadata** (`mp4_parser_process_moov_atom_callback`,
`mp4_parser.c:2685-2988`). Order matters:

1. `hdlr` → media type from handler type: `'vide'`/`'soun'` (LE32), anything
   else → `MEDIA_TYPE_NONE` (track dropped: there is no MP4-subtitle mapping).
   `hdlr` tail is used as track *label*, with a Pascal-style length byte
   (`data[0] == name.len - 1` → skip it) and trailing NULs trimmed.
2. `stsd` → sample entry. Entry header is 8 bytes (`size` BE32, `format`
   **LE32**!), plus 8 more bytes when `size >= 16`. Then a fixed video
   (70-byte, `stsd_video_t` — `sizeof` the struct, not the 78-byte spec body;
  width/height from it; optional QuickTime palette
   skip) or audio (36-byte, `stsd_audio_t`; channels, bits, sample-rate is
   16.16 fixed → `>> 16`; version 1/2 extras) body is skipped, and whatever
   remains *before* the next entry is parsed for the codec atoms below.
3. Codec id from the 4CC (`mp4_defs.h`):

| stsd `format` 4CC | codec_id | notes |
|---|---|---|
| `avc1`/`h264`/`H264`/`dva1` | AVC | `avcc` = extra_data, verbatim |
| `hev1`/`hvc1`/`dvh1` | HEVC | `hvcc` = extra_data; `dvcc`/`dvvc` → dovi profile/level |
| `vp09` | VP9 | `vpcc` = extra_data |
| `av01` | AV1 | `av1c` = extra_data |
| `mp4a` (`esds`) | AAC / MP3 / DTS by `object_type_id` | `0x40,0x66-0x68`→AAC; `0x69,0x6B`→MP3 (no extra data); `0xA9`→DTS (no extra data). `esds` → DecSpecificDescr(tag 5) = AudioSpecificConfig; bitrate from DecConfigDescr |
| `ac-3` | AC3 | `dac3` → channel layout (acmod/lfeon table), no extra data required |
| `ec-3` | EAC3 | `dec3` → channel layout; **`dec3` bytes become `extra_data`** (SAMPLE-AES setup info) |
| `fLaC` | FLAC | extra data not required (CLIM) |
| `Opus` | OPUS | **`dOps` → converted to an `OpusHead` blob** (LE/BE byte swaps), and `codec_delay = initial_padding * 1e9 / 48000` |

   Unsupported 4CC → track silently skipped (debug log only). Same policy as
   MKV: unknown tracks are dropped, not errors.
4. `tkhd` → `track_id` (must be nonzero; width/height come from `stsd`, not
   `tkhd`). `mdhd` → timescale, duration (cap: `MAX_DURATION_SEC`
   = 1,000,000 s), language packed ISO-639-2 → `lang_id`. Duration is then
   clipped to the request's `[clip_from, clip_to)` ms window.
5. `elst` — parsed only when the request asks for `PARSE_FLAG_EDIT_LIST`
   (fragment requests do). Semantics implemented (`mp4_parser.c:362-471`):
   only the "empty edit then real edit" pattern survives — first entry time
   `== -1` → `empty_duration` (in **mvhd** timescale), optional second entry's
   time → `start_time`; more than 2 entries or a negative non-`-1` time is an
   error. Negative media start offsets are **not** supported (TODO in
   source). During the frame walk, `empty_duration - start_time` becomes the
   initial `accum_duration` (so an "silent lead-in" edit pushes the first
   DTS later), rescaled from mvhd→media timescale.
6. Filter by required-tracks mask and language (same indexing scheme as MKV:
   the per-media-type index counter increments *before* the mask/language
   filter, so filtering never shifts track indexes), then
   `media_format_finalize_track` for extra-data policy.

**Phase 3 — frames** (`mp4_parser_parse_frames`, `mp4_parser.c:3189-3442`).
Per track, a static table (`trak_atom_parsers`, `mp4_parser.c:3030-3044`) maps
`parse flag → atom → parser`, run in this order:

| # | parser | flag | product |
|---|---|---|---|
| 1 | `stts` full | `FRAMES_DURATION` | per-sample duration, clipped to range |
| 2 | `stts` duration-only | `DURATION_LIMITS` | min_frame_duration (≤ 20 samples) |
| 3 | `ctts` full | `FRAMES_PTS_DELAY` | per-sample pts_delay |
| 4 | `ctts` initial-only | `INITIAL_PTS_DELAY` | first-frame pts delay |
| 5 | `stsc` | `FRAMES_OFFSET` | map sample ordinals → chunk ordinals |
| 6 | `stsz` full | `FRAMES_SIZE` | per-sample sizes + total size |
| 7 | `stsz` estimate-only | `TOTAL_SIZE_ESTIMATE` | total size from ≤ 100k samples |
| 8 | `stco`/`co64` | `FRAMES_OFFSET` | chunk ordinal → file offset |
| 9 | `stss` | `FRAMES_IS_KEY` | mark key frames in-window |
| 10-11 | `saiz`/`senc` | `FRAMES_OFFSET` | CENC aux info (skip) |

Notes on each:

- **`stts` walk** (the largest function, `mp4_parser.c:669-1163`): entries are
  `(count, duration)` run-length pairs; the walk maintains
  `accum_duration`/`frame_index` and only emits `input_frame_t` entries for
  the requested `[start, end)` range (`range->start/end + parse_params.clip_from`
  rescaled into the *track* timescale — the range travels in ms). If no
  sample matches, it zeroes the range so the segmenter treats the clip as
  empty. **Key-frame alignment**: when `align_to_key_frames` is set and the
  *first video track* has `stss`, tracks are first sorted video-first
  (`mp4_parser_compare_tracks`), and the video walk *rewrites*
  `parse_params.clip_from` / `range->start/end` to the key frame's exact time
  — so audio gets aligned to the same instant (the same role MKV's
  `mkv_get_read_frames_request` Cues-based seek plays).
- **`ctts` → pts_delay**: raw signed offsets are stored straight into
  `frame.pts_delay` while `dts_shift = max(-negative offsets)`; at the end of
  `parse_frames`, every frame does `pts_delay += dts_shift` (the same
  non-negative normalization MKV applies) and
  `initial_pts_delay = dts_shift + first_sample_offset` — precisely the value
  DASH subtracts for trun v1 composition offsets (§5.1). Only video uses
  `ctts`; capped at `MAX_PTS_DELAY_TEST_SAMPLES` = 100 entries for the
  initial variant.
- **`stsc`**: maps sample ordinal → chunk ordinal with run-length
  `(first_chunk, samples_per_chunk)`. Optimization: if the only entry is
  `first_chunk=1, samples_per_chunk=1` ("chunk equals sample"), chunk index ==
  sample index. Otherwise it walks entries, validating strictly-ascending
  chunk indexes, and temporarily stores the chunk ordinal **in
  `frame.key_frame`** (scratch space before `stss` runs). Bounds:
  `first_frame` is reached by skipping whole entries then whole chunks.
- **`stsz`**: `uniform_size != 0` → every sample same size (also gives
  `first_frame_chunk_offset = index_in_chunk * uniform_size` directly).
  Otherwise per-sample sizes, field sizes 32/16/8 supported (`stz2`); 4-bit
  `stz2` is **unimplemented**. `first_frame_chunk_offset` accrues the sizes of
  samples *preceding the first requested sample inside its chunk*.
  `MAX_FRAME_SIZE` = 10 MB per sample.
- **`stco`/`co64`**: walks the chunk-offset array once for the selected
  window: `frame.offset = chunk_offset + first_frame_chunk_offset`, then
  advances `+= frame.size` *within* the chunk until the chunk index changes
  (which must increase exactly by 1). Result: true 64-bit file offsets —
  **unlike MKV, MP4 frame offsets are real file positions** served through
  the same `read_cache` ring (§3 Stage 5).
- **`stss`**: 1-based sample indexes, validated strictly ascending; binary
  search (`mp4_parser_find_stss_entry`) jumps to the entry covering the
  window start; only samples in `[first_frame, last_frame)` are marked.
  If `stss` has fewer entries than samples, the tail samples are non-key.

  ⚠️ **An absent `stss` means NO key frames in the reference, not all of
  them.** `mp4_parser_parse_stss_atom` clears every frame's key flag
  (`mp4_parser.c:1914-1917`) and *then* returns early for the optional atom
  (`:1919-1922`), so an all-intra file ends up with no sync samples at all.
  Measured on the live reference: the `avc_aac_allkey.mp4` HLS-fMP4 segment
  carries `sample_is_non_sync` on all 120 video samples (flags `0x01010000`).
  ISO/IEC 14496-12 and ffprobe both say the opposite (no `stss` = every sample
  is a sync sample), and the practical consequence is that key-frame alignment
  finds nothing to align to on such a file. We follow the spec and treat an
  absent `stss` as all-key: registered as deviation **D7** in `PLAN.md` §9 and
  pinned by `TestAbsentStssAllKey` plus the ffprobe-derived goldens.

**CENC**: the *input* path parses `saiz` and `senc` only — there is **no `saio`
reader** (`mp4_parser.c:172-173`; the `saio_atom_t` struct at `mp4_defs.h:384`
is output-side only, written by `mp4_cenc_encrypt.c` / `mp4_cenc_passthrough.c`
/ `mss_playready.c`). Together with `sinf`/`frma`/`schm`/`tenc` it feeds
fragment copies. (encrypted-sample offsets shift `trun.data_offset`); the
init-segment path strips the `sinf` block from the raw `stsd` and patches back
the original 4CC + entry size (`mp4_parser_strip_stsd_encryption`), so the
init segment advertises the *clear* codec format. Skip for a first pass.

**Raw atoms**: `PARSE_FLAG_SAVE_RAW_ATOMS` copies the *entire* `stsd` atom —
from the byte at `atom_info.ptr - header_size` — into
`track.raw_atoms[RTA_STSD]` so the init segment can reuse source bytes
verbatim (§5.2). This is only ever set for MP4 sources.

**Limits worth replicating** (`media_format.h` / parser constants):
`max_frame_count` and `max_frames_size` arrive in `media_parse_params_t` and
every allocation loop checks them — a defensive bound on pathological
tables. `MAX_TRACK_COUNT` = 64 per set. Duration caps: `MAX_DURATION_SEC`
1,000,000 s per track.

**MKV vs MP4 cheat sheet** (same Go `Frame` struct, different producers):

| Concern | MKV | MP4 (progressive) |
|---|---|---|
| duration per frame | derived by sorting cluster GOPs | `stts` table |
| pts delay | `unsorted - sorted` timecode | `ctts` (+`dts_shift` fixup) |
| key flag | block flags / ReferenceBlock | `stss` (absent ⇒ all key per spec; the reference marks all non-sync — deviation D7) |
| frame size | block size | `stsz`/`stz2` |
| frame offset | pointer into parsed buffer | `stco`/`co64` + `stsc` + intra-chunk sums |
| random access | Cues (`CueTime`/`CueClusterPosition`) | table walks (O(1) entry skips) |
| seeks on incomplete tail | estimate next timecode ⚠️ (the reference's estimate is buggy — §2.1) | not needed (tables are complete) |
| lacing / multi-sample blocks | Xiph/fixed/EBML lacing | n/a |
| fragmented input | (webm passthrough) | **not supported** (no moof reader) |

---

### Stage 3 — Segmenter (`vod/segmenter.c`, 2094 lines)

Pure functions, no state machine. This is very portable.

**Config** (`segmenter_init_config`):
```c
segment_duration        // ms, must be in [500, 600000]
max_segment_duration    // derived: max(segment_duration, max bootstrap duration)
align_to_key_frames     // bool
get_segment_count       // last_short | last_long | last_rounded
get_segment_durations   // estimate | accurate
bootstrap_segments      // optional explicit durations for the first N segments
```

**Three segment-count policies** (`get_segment_count(conf, duration_millis)`):
- `last_short`  → `ceil(duration/seg)` (default; every ms is covered)
- `last_long`   → `floor(duration/seg)` (min 1) — last segment shorter
- `last_rounded`→ `(duration + seg/2)/seg`

**Offset arithmetic** (bootstrap-aware):
```c
get_start_offset(i) = i < boot ? boot_start[i] : boot_total + (i-boot)*seg_dur
get_end_offset(i)   = i < boot ? boot_end[i]   : boot_total + (i-boot+1)*seg_dur
```

**Key-frame alignment** (`segmenter_align_to_key_frames`) walks the
`key_frame_durations` array (durations *between* consecutive key frames) and
accumulates until reaching the target offset, clamped to `limit`. Used when
`align_to_key_frames` is set.

**The core: `segmenter_get_start_end_ranges_*`** — turns a segment index into a
set of `media_range_t{start, end, timescale=1000}` (one per intersected clip).
Three variants:
- `..._gop` — thumbnail/GOP window, key-frame aligned both ends
- `..._no_discontinuity` — single continuous timeline; returns early with
  `clip_count == 0` if `segment_index >= segment_count`
- `..._discontinuity` — multi-clip; **segment numbering restarts per clip**

**Live window** (`segmenter_get_live_window`): snaps the window to segment
boundaries (floor the end, ceil the start), then key-frame aligns, then **trims
the timing arrays in place** so everything downstream sees a clipped asset.

**`segment_durations_t`** — the run-length form consumed by both manifest
writers, which is how they avoid emitting thousands of identical `<S>`/segments:

```c
typedef struct { uint32_t segment_index, repeat_count; uint64_t time, duration;
                 bool_t discontinuity; } segment_duration_item_t;
typedef struct { segment_duration_item_t* items; uint32_t item_count, segment_count,
                 uint32_t timescale, discontinuities;
                 uint64_t start_time, end_time, duration; } segment_durations_t;
```

**Estimate vs accurate**: `estimate` computes durations from the clip timeline
alone (`timescale = 1000`); `accurate` walks real frame durations
(`timescale = track timescale`). This decides whether a manifest request needs a
per-frame table at all — see §6.

---

### Stage 4 — Filters (`vod/filters/`)

`filter_init_filtered_clips` builds `media_set.filtered_tracks` — the tracks
actually selected for this request — and per-clip `filtered_clips[]` ranges
(e.g. audio filtering narrows frames to `[clip_from_frame_offset, clip_to)`).
Skipping this is fine for a single-rendition VOD server; note that when
`filtered_tracks` exists, packagers iterate **clips × tracks**, not files.

---

### Stage 5 — Frame reading + muxing

**Read abstraction** (`vod/input/frames_source.h`):
```c
typedef struct {
    set_cache_slot_id(ctx, id);
    start_frame(ctx, frame, cache_hint);
    read(ctx, &buffer, &size, &frame_done);   // VOD_AGAIN = need I/O
    disable_buffer_reuse(ctx);
    skip_frames(ctx, n);
} frames_source_t;
```

`read()` returns `VOD_AGAIN` when it needs more bytes; the host performs the
read and calls back. `read_cache.c` is the planner: a ring of N buffers
(`MIN_BUFFER_COUNT 2`), each tagged with `start_offset`/`end_offset`, serving
data from whichever buffer contains the requested offset. It also applies a
**look-behind hint** for interleaved streams whose on-disk order is audio-first.

The frame loop (e.g. `mp4_fragment_frame_writer_process`) is:

```c
for (;;) {
    rc = frames_source.read(&buf, &size, &frame_done);
    if (rc == VOD_AGAIN) { flush pending; return VOD_AGAIN; }   // host does I/O, resumes
    write(buf, size);                                          // zero-copy if reuse_buffers
    if (!frame_done) continue;
    advance_to_next_frame();
}
```

**Write abstraction**:
```c
typedef struct { write_callback_t write_tail, write_head; void* context; } segment_writer_t;
```

Encryption wrappers replace `write_tail` (e.g. `aes_cbc_encrypt_write`), so
encryption composes as a wrapper around any muxer.

**HLS has an extra trick worth stealing**: the whole filter chain is implemented
twice — once writing bytes, once *simulating* to compute the exact output size.
That is how the module sets `Content-Length` before muxing and how the iframe
playlist gets byte offsets without a full pass. In Go, simulate by writing into
a counting `io.Writer` — same code path, zero bytes emitted.

---

## 4. HLS implementation

Files: `ngx_http_vod_hls.c` (glue), `vod/hls/m3u8_builder.c`, `vod/hls/hls_muxer.c`,
`vod/hls/mpegts_encoder_filter.c`, `vod/mp4/mp4_muxer.c`.

### 4.1 Three request types (plus keys/subtitles)

| URL | Handler | Produces |
|---|---|---|
| `master-v1-a1.m3u8` | `hls_handle_master_playlist` | multi-variant playlist |
| `index-v1-a1.m3u8` | `hls_handle_index_playlist` | media playlist |
| `seg-1-v1-a1.ts` | `hls_init_ts_frame_processor` | MPEG-TS segment |
| `seg-1-v1-a1.m4s` + `init-v1-a1.mp4` | `hls_init_fmp4_frame_processor` / `hls_handle_mp4_init_segment` | fMP4 segment |
| `iframes-v1.m3u8` | `hls_handle_iframe_playlist` | I-frame-only, byteranges |
| `seg-1-v1-a1.vtt` | `hls_handle_vtt_segment` | subtitle cues for segment 1 (§8.1) |
| `encryption-v1.key` | `hls_handle_encryption_key` | raw 16-byte AES key |

### 4.2 Container selection (`ngx_http_vod_hls_get_container_format`)

```c
if (conf->container_format != AUTO) return conf->container_format;
track = media_set->filtered_tracks;            // the FIRST filtered track
if (track->media_type == MEDIA_TYPE_VIDEO && track->codec_id != VOD_CODEC_ID_AVC)
    return HLS_CONTAINER_FMP4;                 // HEVC / AV1 / ...
if (conf->encryption_method == HLS_ENC_SAMPLE_AES_CENC)
    return HLS_CONTAINER_FMP4;
return HLS_CONTAINER_MPEGTS;                   // audio-only also lands here
```

It inspects `filtered_tracks[0]`, not "any video track in the set" — for a
multi-track set whose first filtered track is audio (or is AVC), the answer is
MPEG-TS even if a later track is HEVC (`ngx_http_vod_hls.c:78-97`).

So **AVC + AAC in a `.mkv` → MPEG-TS; HEVC → fMP4**. For a first Go milestone,
implement **fMP4 only** — it reuses the DASH fragment writer verbatim (the module
literally does this: "for single stream use dash segments", `ngx_http_vod_hls.c:924`).

### 4.3 URL naming scheme (`m3u8_builder`)

Two helpers generate every filename:

```c
// manifest_utils_append_tracks_spec
[-s<seq-id> | -f<seq+1>][-v<video_idx+1>][-a<audio_idx+1>]

// m3u8_builder_append_segment_name
segments_base_url + "seg" + "-" + (segment_index + 1) + name_suffix + ".ts"
```

Result: `seg-1-v1-a1.ts`, `index-v1-a1.m3u8`, `init-v1-a1.mp4`.

**Go port: keep this exactly.** The manifest and the router must agree, and
1-based segment indices in URLs are what players expect.

### 4.4 Index (media) playlist

Order of tags:

```
#EXTM3U
#EXT-X-TARGETDURATION:<n>          // max over items of duration, rescaled to 1s
#EXT-X-ALLOW-CACHE:YES             // always
#EXT-X-PLAYLIST-TYPE:VOD|EVENT     // only if VOD or event; sliding live emits neither
#EXT-X-KEY:...                     // only if encrypted
#EXT-X-VERSION:3|5|6              // 6 whenever fMP4; 5 for byterange/iframes; else 3
#EXT-X-MEDIA-SEQUENCE:<n>          // items[0].segment_index + 1
#EXT-X-MAP:URI="init-...mp4"       // fMP4 only
#EXTINF:<dur>,                     // per segment
seg-N-v1-a1.ts
#EXT-X-ENDLIST                     // if presentation_end
```

Notable details:

- `TARGETDURATION` is computed by rescaling to ms **first**, then to seconds, so
  it is always `round(max(durations))`; then floored by
  `ceil(max_segment_duration/1000)`.
- `#EXTINF` durations are written **float-free** via
  `m3u8_builder_format_double(p, n, 1000)` — integer + 3 decimals.
- The run-length `segment_durations_t` is expanded here: the first segment of a
  run emits a real `#EXTINF`, and the repeats **copy the cached `#EXTINF` bytes
  verbatim**, only swapping the URI. Cheap.
- `#EXT-X-MAP` uses a *different* init segment per discontinuity
  (`init-c2-v1-a1.mp4`), matching the `PARSE_FILE_NAME_ALLOW_CLIP_INDEX`
  handling in the router.
- **`#EXT-X-DISCONTINUITY-SEQUENCE`, `#EXT-X-PROGRAM-DATE-TIME` and
  `#EXT-X-INDEPENDENT-SEGMENTS` are not emitted anywhere in this codebase.**
  Don't port them.

### 4.5 Master playlist

Adaptation sets are built with `ADAPTATION_SETS_FLAG_MUXED` when segments carry
both audio and video (the default). Then for each track group:

```
#EXT-X-STREAM-INF:PROGRAM-ID=1,BANDWIDTH=<video+audio bitrate>,RESOLUTION=<w>x<h>,
    FRAME-RATE=<fixed 3 decimals>,CODECS="avc1.64001f,mp4a.40.2",
    AVERAGE-BANDWIDTH=...,AUDIO="audio1",SUBTITLES="subs0"[,CLOSED-CAPTIONS=...]
index-v1-a1.m3u8
```

Then `#EXT-X-MEDIA` rendition lines for audio/subtitles (TYPE, GROUP-ID, NAME,
LANGUAGE, AUTOSELECT/DEFAULT, CHANNELS, URI).

**CLOSED-CAPTIONS is conditional** (`m3u8_builder.c:1192-1198`): the `cc<N>` group
tag is emitted only when a captions *list* exists and is non-empty, and
`CLOSED-CAPTIONS=NONE` only when the list exists but is **empty** (an explicit
"no captions" request). For an ordinary file the list is NULL and neither tag is
emitted. Measured on the corpus: no `CLOSED-CAPTIONS` in any master playlist.

`FRAME-RATE` is `timescale/min_frame_duration` printed as `%u.%03u` — no floats.

**Key-frame bitrate** for `#EXT-X-I-FRAME-STREAM-INF` comes from
`mp4_parser_parse_stsz_atom_key_frame_bitrate`: closed form when `stsz` has a
uniform size, else sum the first `min(stss_entries, MAX_KEY_FRAME_BITRATE_TEST_SAMPLES)`
sync sample sizes. I-frame variants are emitted only when
`key_frame_bitrate != 0` and the codec is AVC. **For MKV this is not computed** —
so no I-frame playlist from `.mkv`. Fine to skip.

### 4.6 MPEG-TS muxing

Two layers: `hls_muxer.c` (frame selection, interleaving, simulation) and
`mpegts_encoder_filter.c` (packetization).

Constants:
```c
MPEGTS_PACKET_SIZE 188
PCR_PID            0x100    // first track added carries the PCR
FIRST_AUDIO_SID    0xC0
FIRST_VIDEO_SID    0xE0
PRIVATE_STREAM_1_SID 0xBD   // ID3
HLS_TIMESCALE      90000
INITIAL_DTS        9090
INITIAL_PCR        4590
BUFFER_SIZE        188*16*32 = 96256   // multiple of 188 and of the AES block
```

**PAT** is a fixed 21-byte literal with CRC `0x3690e23d`, padded with `0xFF` to
188. **PMT** is a **34-byte** fixed prefix — 4 TS header + 9 PSI + 4 PCR/program-info
(program descriptors length `0x11` = 17) — including an `'ID3 '` registration
descriptor at program level; the total varies with the per-stream entries, which
are 5-byte (or larger) template stubs whose low
PID byte is patched. Stream types: `0x1b` H.264, `0x06` HEVC, `0x0f` AAC,
`0x03` MP3, `0x81` AC-3, `0x82` DTS, `0x15` ID3 private, `0xdb`/`0xcf`/`0xc1`/
`0xc2` private SAMPLE-AES. Section CRC = MPEG-2 CRC-32 (poly `0x04C11DB7`,
init `0xFFFFFFFF`).

**PAT/PMT are emitted at the head of every segment** as a 376-byte
`response_header`, with the continuity counter `|= (segment_index & 0x0F)` so
counters are continuous across segments. This is also why `mpegts_encoder_simulate`
starts `cur_offset` at `2 * 188`.

**PES writing** (`mpegts_write_pes_header`) — for the PCR-carrying video stream:

```
47 | pid_hi|0x40        payload start
pid_lo
0x30                   0x10 payload | 0x20 adaptation | cc
0x07                   adaptation_field_length
0x10                   PCR flag
PCR (6 bytes, 33-bit base, 6 reserved bits, 9-bit ext, +1 pad)
00 00 01 E0            PES start + stream_id
xx xx                  PES_packet_length  (back-patched)
0x84                   data_alignment_indicator set
0xC0                   PTS_DTS_flags = 11
0x0A                   PES_header_data_length = 10
PTS (5 bytes)
DTS (5 bytes)
```

PTS/DTS are 5-byte encodings with marker bits, inherited from `ngx_hls_mpegts`.
Audio writes PTS only (`flags = 0x80`).

**`align_frames`** (default 1) decides the packing strategy:
- `align_frames = 1` → one PES per access unit, each TS packet holds at most one
  frame's payload, packet is always closed. CBR-friendly.
- `align_frames = 0` (video) → PES stays open across frames,
  `PES_packet_length = 0`, trailing bytes re-attributed to the next PES.
  Maximum packing.

Three write paths in `mpegts_encoder_start_frame`/`write`:
- payload fits in the current packet → memmove the PES header forward
- straddles → push the excess into a fresh packet
- full payload → emit straight into whole 188-byte packets

Adaptation-field stuffing inserts `adaptation_field_length`, one `0x00` flags
byte, then `0xFF` fill; it also handles converting a payload-only packet into
adaptation+payload.

At end of stream, null packets (`0xFF` stuffing) are appended until the
continuity counter is 16-aligned — so the next segment starts at CC 0. The ID3
stream is excluded.

**`mp4_to_annexb_filter`** converts length-prefixed NALs to Annex-B and injects
an AUD per frame (`00 00 00 01 09 F0` for AVC, `00 00 00 01 46 01 50` for HEVC),
skipping AUDs already in the source. On key frames it inlines the avcC/hvcC
extradata. `frame->size` and `frame->header_size` are adjusted up-front — this
is how the simulation stays exact.

**Interleaving** (`interleave_frames`, `align_frames`, `align_pts`): with
interleaving, frames are built in a 188-byte `temp_packet` and promoted to the
output queue on flush, and `write_buffer_queue_send(min_offset)` only releases
buffers that *every* stream has committed past — preserving output ordering.

**ID3 timestamps** (`vod_hls_mpegts_output_id3_timestamps`, off by default): a
per-segment ID3 TEXT frame on the private stream, whose payload comes from the
`vod_hls_mpegts_id3_data` template (default
`{"timestamp":$vod_segment_time,"sequenceId":"$vod_sequence_id"}`), materialised
in `ngx_http_vod_hls.c:274` and written via `hls_muxer.c` /
`id3_encoder_filter.c`. There is no `output_id3_timestamps` function and the
payload is not fixed.

### 4.7 fMP4 HLS

`ngx_http_vod_hls_init_fmp4_frame_processor`:
- if `total_track_count > 1` → `mp4_muxer_init_fragment` (interleaved multi-track moof)
- if single track → **literally reuses `dash_packager_build_fragment_header`**

so there is nothing HLS-specific to learn beyond the container selection and the
`#EXT-X-MAP` / `EXT-X-VERSION:6` bookkeeping.

---

## 5. DASH implementation

Files: `ngx_http_vod_dash.c`, `vod/dash/dash_packager.c` (1935 lines),
`vod/mp4/mp4_fragment.c`, `vod/mp4/mp4_init_segment.c`.

```c
#define DASH_TIMESCALE 90000
enum { FORMAT_SEGMENT_LIST, FORMAT_SEGMENT_TIMELINE, FORMAT_SEGMENT_TEMPLATE };
```

Default `manifest_format` is **SegmentTimeline**.

### 5.1 Fragment header bytes — `dash_packager_build_fragment_header`

```
[styp 28 or 24] [sidx 48 or 56] [moof] [mdat header]
```

**styp** (version < 2, 28 bytes) — a static blob:
```
00 00 00 1c 's t y p'
69 73 6f 36  "iso6"  major
00 00 00 01           minor = 1
69 73 6f 6d  "isom"
69 73 6f 36  "iso6"
64 61 73 68  "dash"
```
(version >= 2 uses a 24-byte `msdh`/`msix` variant.)

**sidx** v0 (**44 bytes**) / v1 (**52 bytes** when `earliest_pres_time > UINT_MAX`):
```
size | 'sidx'
0x00000000            version 0 + flags 0   (v1: 0x01000000)
0x00000001            reference_ID
90000                 timescale (DASH_TIMESCALE)
earliest_pres_time    be32 (be64 in v1)
0                     first_offset (be32 v0 / be64 v1)
0x00000001            reserved(16)=0 | reference_count = 1
moof_size+mdat_size   reference_size
total_frames_duration subsegment_duration
0x90000000            starts_with_SAP=1, SAP_type=1, SAP_delta_time=0
```

**moof**:
```
size | 'moof'
  size | 'mfhd' | 0 | segment_index            // sequence_number == segment_index
  size | 'traf'
    tfhd  flags=0x020000 (default-base-is-moof) [|0x02 + sample_description_index]
          track_ID = 1 (hardcoded)
    tfdt  v0: size|0|earliest_pres_time       v1: size|0x01000000|be64 value
    trun  flags=0xF01 (video) / 0x301 (audio) [| version<<24 for video v2]
          sample_count, data_offset = moof_size + 8
          per video frame: duration, size, flags, pts_delay   (16 bytes)
          per audio frame: duration, size                     ( 8 bytes)
    [saiz/saio/senc for CENC]
  size | 'mdat'  <- sample bytes streamed after
```

**trun sample flags**: `0x00000000` for a key frame, `0x00010000`
(`sample_is_non_sync_sample`) otherwise.

**trun version 1** makes `pts_delay` a *signed* composition offset. That's why
fragment requests carry `PARSE_FLAG_INITIAL_PTS_DELAY` — the first frame's ctts
entry is subtracted so the offsets are relative:

```c
pts_delay = frame->pts_delay - initial_pts_delay;
```

**data_offset is relative to the start of `moof`** because of
`default-base-is-moof`. `mdat` size = `8 + sequence.total_frame_size`.

**Measured structure of a reference fragment** (4s AVC+AAC segment, verified by
parsing the bytes — see `tests/README.md` finding 3):

- one `moof` containing **two `traf` boxes** (one per track), each with **one
  `tfhd`, one `tfdt` and many `trun` boxes** — 14 truns per track in this case.
  The reference splits each track's samples into *interleaved runs*, each trun
  carrying its own `data_offset` into the shared `mdat`. Reading only the first
  trun silently loses ~90% of the samples.
- consecutive fragments **tile exactly in decode time** (measured: segment 1 DTS
  0..357000, segment 2 DTS 357000..714000 on a 90k timeline) — there is no decode
  pre-roll duplication. What looks like an overlap in *presentation* time is the
  per-fragment rebasing below: segment 2's first samples carry **negative
  composition offsets** (PTS < DTS), e.g. `trun` v1 cts `[0, 9000, 0, -6000]` for
  `hevc_aac.mp4`, where −6000 = −rescale(1024). A continuity check should treat a
  *gap* as fatal and tolerate a modest overlap only as slack, not because overlap
  is expected here.
- **composition offsets are re-based per fragment** (`PARSE_FLAG_INITIAL_PTS_DELAY`),
  so PTS values are not comparable across fragments: in the same output segment
  1 is PTS 0..360000 while segment 2 is PTS 354000..717000 (a *negative* first
  cts relative to its own `tfdt`). Only DTS is absolute. Players reconstruct the
  presentation timeline per fragment; a validator that compares PTS across
  fragments will report a desync that does not exist.
- with several tracks in one fragment the reference can give each `tfdt` its own
  skew (e.g. video 360000 vs audio 360960); the port's frozen `FragmentParams`
  carries a single earliest-presentation-time, so per-track skew is not
  representable today. It does not affect a segment whose clocks coincide
  (segment 0 is byte-identical), but it is a known limitation of the current API.
- the init segment normalises **both tracks to timescale 90000** (not the
  source's 15360/48000), so per-track rescaling is only needed for other muxers.

`sidx` parameters:
```c
total_frames_duration = Σ clips[0..n] track->total_frames_duration
earliest_pres_time    = rescale(track.clip_start_time, 1000, 90000) + track.first_frame_time_offset
                       [+ first_frame.pts_delay] [- video.initial_pts_delay if version>=1]
                       // taken from the first clip that actually has frames
```

### 5.2 Init segment — `mp4_init_segment_build`

```
ftyp (24 or 28)
moov
  mvhd (108 bytes; 120 for the 64-bit variant — 8-byte header + the struct)
  mvex
    trex × N   {0, track_id=i+1, default_sample_description_index=1, 0,0,0}
  trak × N
    tkhd (92/100)  flags 0x3, volume 0x0100 for audio, width<<16 / height<<16 for video
    mdia
      mdhd (32; 44 for the 64-bit variant)  language = 0 ("und" — source language is NOT preserved)
      hdlr (45 video "VideoHandler" / 45 audio "SoundHandler" / 37 subtitle "subt")
      minf
        vmhd(20) | smhd(16) | sthd(12)
        dinf(36) -> dref -> url  (self-contained, flags=1)
        stbl
          stsd
          stts (entry_count = 0)     <-- empty sample tables!
          stsc (entry_count = 0)
          stsz (uniform=0, count=0)
          stco (entry_count = 0)
```

**The empty sample tables are the trick**: no sample lives in the init segment;
`trex` defaults are all zero and everything comes from `trun`. So `mvhd`'s
timescale/duration are informational only.

**ftyp**: `"isom"` / minor 1 / `"isom"`,`"avc1"` (24 bytes) or
`"iso5"` / `"iso5"`,`"dash"`,`"msix"` (28 bytes) for version >= 2.

**`mvhd.timescale` = the *first track's media timescale*** (the source's), not
90000. `duration = rescale(total_duration_ms, timescale)` i.e. `ms * timescale/1000`.
64-bit variants of mvhd/tkhd/mdhd kick in when the duration overflows uint32.

**`stsd`** — if the source was MP4 and `PARSE_FLAG_SAVE_RAW_ATOMS` was set, the
original `stsd` (with encryption stripped) is reused byte-for-byte. Otherwise it
is synthesized from `media_info` + `extra_data`:
- video: 4CC from `media_info.format`, 70-byte visual sample entry
  (`sizeof(stsd_video_t)`; the ISO visual sample entry is 78 bytes — the C
  struct lacks the 8 trailing bytes and the writer follows the struct), then avcC/hvcC
- audio: mp4a entry + `esds` built from the AudioSpecificConfig

This is why init-segment requests use `PARSE_BASIC_METADATA_ONLY |
PARSE_FLAG_SAVE_RAW_ATOMS` — no frames, just the stsd.

### 5.3 MPD generation

Structure:

```xml
<MPD type="static|dynamic" mediaPresentationDuration/minimumUpdatePeriod
     timeShiftBufferDepth minBufferTime suggestedPresentationDelay
     profiles="urn:mpeg:dash:profile:isoff-main:2011">
  [<UTCTiming .../>]                              <!-- live -->
  [<BaseURL>...</BaseURL>]                         <!-- if use_base_url_tag -->
  <Period id start duration>                      <!-- one per clip when use_discontinuity -->
    <AdaptationSet id lang label segmentAlignment maxWidth maxHeight maxFrameRate>
      <AudioChannelConfiguration schemeIdUri value/>
      <SegmentTemplate timescale="1000" media initialization duration startNumber>
        <SegmentTimeline><S t d r/></SegmentTimeline>
      </SegmentTemplate>
      <Representation id mimeType codecs width height frameRate bandwidth>
        <SegmentList timescale duration startNumber>
          <Initialization sourceURL/>
          <SegmentURL media/>
        </SegmentList>
      </Representation>
    </AdaptationSet>
  </Period>
</MPD>
```

Details that matter:

- **`timescale="1000"` is hardcoded** in every `SegmentTemplate`/`SegmentList`.
  Segment `d` values are rescaled from the track timescale to ms.
- **There is no `presentationTimeOffset` attribute anywhere.** The equivalent
  information lives in the `start` attribute of `<Period>` (discontinuity mode)
  or the `t` attribute of the first `<S>`.
- `frameRate` is derived by GCD-reducing `min_frame_duration` against 90000:
  3000 ticks/90k → `1/30`. `maxFrameRate` uses the *minimum* `min_frame_duration`
  across the set.
- `AudioChannelConfiguration` is hardcoded `value="1"` with
  `schemeIdUri="urn:mpeg:dash:23003:3:audio_channel_configuration:2011"` — with
  a `// TODO: value should be the number of channels?` in the source. For EAC3 it
  uses the Dolby scheme and a channel-layout bitmask in lowercase hex.
- **Adaptation sets are grouped per (media type, codec)** and one addressing
  strategy is chosen per *adaptation set* (so you cannot mix mp4 and webm
  representations of the same media type).
- Video uses `adaptation_set->last[-1]` as the reference track, audio/subtitle
  use `first` — an explicit compatibility hack.
- **Redundant track removal**: `dash_packager_remove_redundant_tracks` drops
  representations whose bitrate differs by <= `duplicate_bitrate_threshold`
  (default 4096) from another with the same codec and resolution, preferring to
  drop the one with no language label.
- WebVTT subtitle tracks bypass segmentation entirely: a
  `<Representation>` with a single `<BaseURL>` to a `.vtt` file.
- For MP4 inputs, `stsd` is copied so the init segment is byte-identical.

**URL templates** (all configurable prefixes):

```xml
<!-- SegmentTemplate -->
media="<base>/fragment-i<N>-<clip_spec>$RepresentationID$.m4s"
initialization="<base>/init-<clip_spec>$RepresentationID$.mp4"
duration="<segment_duration_ms>"  startNumber="<n+1>"

<!-- SegmentList -->
<Initialization sourceURL="<base>/init-<clip_spec>-v1-x3.mp4"/>
<SegmentURL media="<base>/fragment-<n>-v1-x3.m4s"/>
```

Track spec: `v<idx+1>-x3`, `a<idx+1>-x3` (`-x3` is marked `// TODO: remove after
deployment` in the source — keep it if you want URL compat with an existing
deployment). Clip spec: `c<idx+1>-` when discontinuities are used. Index shift:
`i<N>-` when segment numbering is shifted (emitted only in discontinuity mode,
and only while `start_number > clip_relative_index` — `dash_packager.c:427-433`).
`REQUEST_CLASS` also has a `THUMB` value (`0x04`,
`ngx_http_vod_submodule.h:24-27`) used by the `/thumb/` handler.

### 5.4 WebM DASH

`mkv_build_init_segment` + `mkv_builder_frame_writer_process` write a WebM init
segment / media fragment directly, with the track UID derived from
`md5(request_uri)`. For an `.mkv` source this is a shortcut path that avoids fMP4
repackaging entirely — we **support** this output (§8.2), since it is the
natural path for VP8/VP9/AV1/Vorbis/Opus sources.

---

## 6. Parse flags — the performance story

`vod/media_format.h`:
```c
PARSE_FLAG_CODEC_NAME          0x01
PARSE_FLAG_EXTRA_DATA          0x02
PARSE_FLAG_EXTRA_DATA_SIZE     0x04
PARSE_FLAG_EXTRA_DATA_PARSE    0x08
PARSE_FLAG_SAVE_RAW_ATOMS      0x10   // mp4: keep original stsd
PARSE_FLAG_EDIT_LIST / HDLR_NAME / UDTA_NAME / CODEC_TRANSFER_CHAR

PARSE_FLAG_FRAMES_DURATION     0x00010000
PARSE_FLAG_FRAMES_PTS_DELAY    0x00020000
PARSE_FLAG_FRAMES_SIZE         0x00040000
PARSE_FLAG_FRAMES_OFFSET       0x00080000
PARSE_FLAG_FRAMES_IS_KEY       0x00100000
PARSE_FLAG_DURATION_LIMITS     0x00200000
PARSE_FLAG_TOTAL_SIZE_ESTIMATE 0x00400000
PARSE_FLAG_RELATIVE_TIMESTAMPS 0x00800000   // relative to segment (subtitle paths)
PARSE_FLAG_INITIAL_PTS_DELAY   0x01000000
PARSE_FLAG_KEY_FRAME_BITRATE   0x02000000

PARSE_FLAG_FRAMES_ALL = DURATION|PTS_DELAY|SIZE|OFFSET|IS_KEY
PARSE_BASIC_METADATA_ONLY      = 0
```

Per request type:

| Request | Parse type | Class |
|---|---|---|
| HLS master | `DURATION_LIMITS_AND_TOTAL_SIZE \| KEY_FRAME_BITRATE \| CODEC_NAME \| PARSED_EXTRA_DATA_SIZE \| CODEC_TRANSFER_CHAR` | OTHER |
| HLS index | `BASIC_METADATA_ONLY` | MANIFEST |
| HLS iframe | `FRAMES_ALL_EXCEPT_OFFSETS \| PARSED_EXTRA_DATA_SIZE` | OTHER |
| HLS TS segment | `FRAMES_ALL \| PARSED_EXTRA_DATA \| INITIAL_PTS_DELAY` | SEGMENT |
| HLS fMP4 segment | `FRAMES_ALL \| INITIAL_PTS_DELAY` | SEGMENT |
| HLS fMP4 segment (CBCS) | `FRAMES_ALL \| EXTRA_DATA \| INITIAL_PTS_DELAY` | SEGMENT |
| HLS fMP4 segment (CENC) | `FRAMES_ALL \| PARSED_EXTRA_DATA \| INITIAL_PTS_DELAY` | SEGMENT |
| HLS init | `BASIC_METADATA_ONLY \| SAVE_RAW_ATOMS` | OTHER |
| DASH manifest | `DURATION_LIMITS_AND_TOTAL_SIZE \| INITIAL_PTS_DELAY \| CODEC_NAME` | MANIFEST |
| DASH init | `BASIC_METADATA_ONLY \| SAVE_RAW_ATOMS` | OTHER |
| DASH fragment | `FRAMES_ALL \| INITIAL_PTS_DELAY` | SEGMENT |
| DASH fragment (encrypted) | `FRAMES_ALL \| INITIAL_PTS_DELAY \| PARSED_EXTRA_DATA` | SEGMENT |

The one-row form above ("HLS fMP4 segment", "DASH fragment") covers the clear
case; the encrypted variants differ **only in the extra-data flag** and are
separate request descriptors (`ngx_http_vod_hls.c:1068-1084`,
`ngx_http_vod_dash.c:481-489`), so a Go port needs three fMP4 segment
descriptors per protocol family, not one.

The rule:

> **Manifests parse almost nothing. Segments parse the full frame table.**

And one extra switch decides whether even *that* is needed:

```c
// ngx_http_vod_init_parse_params_metadata
if (request->request_class == MANIFEST && media_set.timing.durations == NULL)
    parse_params->parse_type |= segmenter->parse_type;
```

`segmenter->parse_type` is `FRAMES_DURATION (+ FRAMES_IS_KEY if
align_to_key_frames)` only when the segmenter uses **accurate** durations.
Single-clip VOD → manifest needs zero frame parsing.

Also important: **`PARSE_FLAG_TOTAL_SIZE_ESTIMATE` reads only `stsz`**, giving
bitrate without touching chunk offsets. And bitrate falls back to
`total_frames_size * timescale * 8 / full_duration`.

`media_format_finalize_track` then applies the media-info flags: audio always
forces `EXTRA_DATA` ("to support audio filtering"); `EXTRA_DATA_PARSE` rewrites
`extra_data` into a flat NAL stream; otherwise `extra_data` is copied out of the
read buffer (or nulled for size-only).

---

## 7. Clipping to a segment request

`ngx_http_vod_init_parse_params_frames`:
- Manifest/other → `simulation_only = true`, range = whole file
- Segment → `segmenter_get_start_end_ranges_no_discontinuity(segment_index)`,
  which returns **early with `clip_count == 0`** if the index is past the end
  (→ 404/no-op), and otherwise produces one `media_range_t{start,end,timescale=1000}`
  per intersected clip.

`media_set.segment_start_time` / `segment_duration` are then set from that
range, and the parser only reads that window (MKV uses Cues to seek to the right
cluster).

**This is the whole optimization**: a segment request reads a small byte range
around the segment, not the file.

---

## 8. Scope decisions (skip vs support)

| Feature | Decision | Why |
|---|---|---|
| `udrm.c` / DRM / CENC / cbcs / PlayReady / Widevine | skip, maybe later | Large; separate concern |
| `vod/hls` AES-128 + SAMPLE-AES encryption | skip, cheap later | Composes as a `segment_writer_t` wrapper; not needed for a first pass |
| `mss`, `hds` | skip | Separate protocols, no player demand |
| JSON `media_set` parsing (`media_set_parser.c`, 3006 lines) | skip | We control the URL; a single file needs one source, one sequence, one clip |
| Filters (rate, gain, mix, dynamic clips) | skip | Single rendition, no speed change, no ad splicing |
| MPEG-TS muxing | skip | Use fMP4 for HLS; HLS-over-fMP4 is universally supported by hls.js / Safari / ExoPlayer. TS is a second full muxer for no user-visible gain |
| `thumb` (JPEG GOP snapshots) | skip for v1 | Small but separate; valuable only once the player has a scrub bar |
| nginx caching layers (`ngx_buffer_cache`, `ngx_async_open_file_cache`) | skip | Replace with an LRU keyed by file path + `io.ReaderAt` |
| **Subtitles (WebVTT / TTML)** | **SUPPORT** | §8.1 — side-file `.vtt` is small, players expect subs |
| **WebM DASH (VP8/VP9/AV1/Vorbis/Opus)** | **SUPPORT** | §8.2 — `mkv_builder` writes WebM directly; no fMP4 repackaging |
| **Sequences / discontinuities** | **skip v1, keep the shape** | §8.3 — only needed for multi-file assets or an ABR ladder |

### 8.1 Subtitles — what this module can actually do

Correction to the common assumption: **this module cannot read embedded subtitle
tracks.** `mp4_parser.c`'s `hdlr` mapping recognizes only `vide`/`soun` (anything
else → `MEDIA_TYPE_NONE`, track dropped), and `mkv_defs.c` has no Matroska
subtitle CodecID (`S_TEXT/...`) at all. Subtitles therefore always arrive as a
**separate side file** mapped into the same media set, parsed by
`vod/subtitle/*` as if it were a media file with codec `WEBVTT` (or TTML/DFXP/CAP):

- `vod/subtitle/webvtt_format.c` (777 lines) is a full `.vtt` reader with its own
  `FORMAT_ID_WEBVTT` and `WEBVTT_TIMESCALE`. Each cue becomes one `input_frame_t`:
  `offset` = pointer to a copied `cue-id + settings + payload` blob, `key_frame`
  = length of the cue id (reused as a field), `pts_delay` = cue end − cue start,
  `duration` = next cue start − this cue start. The pre-cue header (`WEBVTT\r\n`
  plus any STYLE/NOTE blocks) is kept in `extra_data` and re-emitted verbatim.
  → **Same `Frame` model as A/V. A Go `.vtt` reader is a small, self-contained win.**
- **HLS**: no subtitle playlist exists. Subtitles are advertised in the *master*
  playlist as `#EXT-X-MEDIA:TYPE=SUBTITLES,GROUP-ID="subs<N>",NAME=,LANGUAGE=,AUTOSELECT=,DEFAULT=,URI=`
  and each variant references them with `,SUBTITLES="subs0"`. The media URLs are
  then the *same segment names with a `.vtt` extension*
  (`seg-1-v1-a1.vtt`, request `hls_vtt_segment_request`,
  `WEBVTT_TIMESCALE`). `webvtt_builder.c` (154 lines) renders one segment's cues
  and emits `X-TIMESTAMP-MAP=MPEGTS:0,LOCAL:00:00:00.000` whenever a non-zero
  base time must be communicated (HLS otherwise has no way to express subtitle
  timestamps relative to media start), quantizing the base time to the 33-bit
  MPEG-TS wrap: `base_time = (start*90/2^33) * 2^33/90`. It also **pads the
  segment to 10 bytes because iOS 11 refuses to play a smaller first `.vtt`
  segment** (`WEBVTT_MIN_SEGMENT_SIZE`).
- **DASH**: `vod_dash_subtitle_format` = `webvtt` (a `<Representation>` whose
  `<BaseURL>` points at a single `.vtt` file — the cheapest option) or
  `smpte-tt` (cues converted to fragmented MP4 with an `stpp` SMPTE-TT sample
  entry: `smpte_tt_stsd_atom` in `mp4_init_segment.c`, `codecs="stpp"` in the
  MPD, TTML fragments). `.ttml` sources have their own request descriptor
  (`dash_ttml_request`, `TTML_TIMESCALE`).
- `cap_format.c` (CEA-608/708 captions) and `dfxp_format.c` / `ttml_builder.c`
  also exist if ever needed.

Port implication: for HLS, subtitle support is *not* muxing — cues are copied,
so a subtitle track is just another track whose "frames" are text blobs. Pick
one DASH form (whole-file `<BaseURL>` unless you need segmented subtitles).

### 8.2 WebM DASH for VP9/AV1/Opus — support it

Worth promoting out of "skip": the §5.4 shortcut (`vod/mkv/mkv_builder.c`,
931 lines) is genuinely cheaper than extending the fMP4 writer to those codecs,
and for `.mkv`/`.webm` sources it avoids repackaging entirely.

- Request descriptors exist and are tiny: `dash_webm_init_request`
  (`PARSE_BASIC_METADATA_ONLY`, codecs = VP8|VP9|AV1|VORBIS|OPUS) and
  `dash_webm_fragment_request` (`FRAMES_ALL | INITIAL_PTS_DELAY`); URLs are
  `init-….webm` / `fragment-….webm`, content types `video/webm` / `audio/webm`
  chosen per media type.
- The MPD writer is **untouched** — only the segment writer differs
  (`mkv_builder_frame_writer_*` instead of `mp4_fragment`). This is the same
  "one manifest, several segment writers" property as HLS reusing the DASH
  fragment header (§4.7).
- Single track only (`REQUEST_FLAG_SINGLE_TRACK`): no multi-track WebM muxing,
  so audio and video are separate representations — which is normal for DASH.
- Track UID = first 8 bytes of `md5(request_uri)`, so the init segment is
  deterministic per URL.
- MKV frames are already WebM-compatible `SimpleBlock` payloads, so this is the
  only output path that skips NAL/extradata rewriting entirely.
- **Reachability caveat (measured):** because MKV input is disabled (§0), the
  reachable sources for this path are **VP9/AV1/Vorbis/Opus inside MP4**. Tested:
  a VP9+Opus `.mp4` makes the reference emit
  `mimeType="video/webm" codecs="vp9"` with
  `init-$RepresentationID$.webm` / `fragment-$Number$-$RepresentationID$.webm`.
  The same file on HLS returns **400 "no matching streams were found"** — VP9 is
  not in any HLS codec mask.
- **Codec masks are per request type** (`ngx_http_vod_hls.c:19-37`,
  `ngx_http_vod_dash.c:18-20`) and are the first thing that decides whether a
  source is servable at all:

  | Request type | Accepted codecs |
  |---|---|
  | HLS fMP4 | AVC, HEVC, AV1, AAC, AC-3, E-AC-3, MP3, DTS, FLAC |
  | HLS MPEG-TS | AVC, HEVC, AAC, AC-3, E-AC-3, MP3, DTS (no AV1, no FLAC) |
  | DASH MP4 | AVC, HEVC, AAC, AC-3, E-AC-3 |
  | DASH WebM | VP8, VP9, AV1, Vorbis, Opus |

  Consequences worth designing around: FLAC is servable **only** via HLS-fMP4;
  AV1 only via HLS-fMP4 or DASH-WebM; VP9/Opus/Vorbis only via DASH-WebM; a
  `.mkv` with VP9+Opus would be a DASH-WebM asset.
- **Existing installations need one more test:** the WebM DASH output has no
  verifier coverage yet (`tests/README.md` "Known gaps").

### 8.3 Sequences, clips, and discontinuities — the concept

The module's asset model (README definitions, in increasing abstraction):
**source clip** (tracks out of one file) → **clip** (a source clip after zero or
more filters) → **sequence** (clips played one after another) → **set** (several
sequences played together as an adaptive set, each with the same clip count).
A JSON `media_set` describes this as `{sequences: [{clips: [{type:"source", path}]}]}`.
Two distinct features hide behind the phrase "multi-sequence / discontinuity":

1. **Multi-sequence = an ABR ladder.** Two or more sequences, one per rendition
   (bitrate/resolution/language variant), each with an identical clip layout.
   The master playlist / MPD then lists them as variants of one presentation
   (`#EXT-X-STREAM-INF` per rendition, or one `<Representation>` set in an
   `<AdaptationSet>`). This is *not* about time — every rendition covers the same
   timeline.
2. **Discontinuity = one sequence made of several clips** (a playlist of files,
   ad breaks, or per-file sources). Each clip restarts its own timeline:
   `use_discontinuity` (default TRUE when the set has >1 clip, `media_set_parser.c:2541`)
   makes segment numbering **restart per clip** inside
   `segmenter_get_start_end_ranges_discontinuity` (segment index space is the
   concatenation of per-clip segment counts), each clip gets its own init
   segment and a `c<clip+1>` URL infix (`init-c2-v1-a1.mp4`), HLS emits a plain
   `#EXT-X-DISCONTINUITY` before each clip's first segment, and DASH emits one
   `<Period>` per clip. `force_continuous_timestamps` keeps the per-clip segment
   numbering but makes timestamps continuous instead (`original_use_discontinuity`).

For a single-file VOD server both are dead weight: one file = one clip = one
sequence, so nothing consumes them. **Keep the shape anyway** — `clip_count`,
`sequence_count`, `initial_clip_index` in your `MediaSet` and the
`c<idx+1>` URL infix cost nothing — because they are the only path to two
features you may want later: serving multiple qualities of the same asset from
one URL (multi-sequence), and stitching a "playlist" of files (discontinuity).
If you ever add ABR, note that multi-sequence does *not* require transcoding —
it only needs several already-encoded files per asset.

---

## 9. Go architecture sketch

```
cmd/vod            the binary (flags + graceful shutdown only)
vod                public package: New(Options) -> http.Handler (the import surface)
internal/
  ebml/         VInt, spec-driven parser (port of ebml.c)
  mkv/          layout, tracks, cues, cluster/block/frame parse → FrameTable
  mp4/          box writer (init segment, moof+mdat), reader for future .mp4
  codec/        avcC/hvcC/AudioSpecificConfig parse, RFC-6381 codec names
  segment/      segment count, key-frame alignment, ranges, segment_durations
  media/        MediaSet, Track, Frame, MediaInfo
  dash/         MPD writer, fragment header, init segment
  hls/          m3u8 writer (master/index/iframes), fMP4 segments
  httpx/        router: URI grammar → RequestDesc → handler
  cache/        LRU metadata cache keyed by file path
```

### Suggested milestones

**M1 — fMP4 segments + m3u8 index from `.mkv` (AVC + AAC)**
1. EBML reader + MKV layout/tracks parse → `MediaInfo` (no frames yet).
   Note the caveat in §0: there is no reference oracle for MKV input, so write
   tests for this reader from the spec.
2. Frame index: walk clusters from t=0 (skip Cues for v1), produce
   `[]Frame{Offset,Size,KeyFrame,Duration,PTSDelay}` per track.
   **Derive the last GOP's duration from the next cluster's timecode (or the
   frame's default duration at EOF), not with the reference's
   `mkv_estimate_next_frame_timecode` formula — that formula is measurably
   wrong and yields a 0.99 s final frame (§2.1 warning, `tests/README.md` 1b).
   Check it with the harness the moment an endpoint exists: a bad final
   duration shows up as a fragment span that disagrees with `#EXTINF` and a
   last playlist segment that 404s.**
3. Segmenter: fixed `segment_duration`, **duration not key-frame aligned**
   until you can measure it. Measured on the reference: the default
   (alignment off) configuration is the one that is internally consistent for
   every corpus file; key-frame alignment either drops a frame at HEVC
   boundaries (with accurate durations) or produces a manifest that disagrees
   with the actual fragments (with estimated durations). If you do align, make
   the manifest durations *accurate* and test HEVC boundaries explicitly.
4. `init-<spec>.mp4`: synthesize stsd from `extra_data` (avcC + AudioSpecificConfig).
5. `fragment` writer: moof (one traf per track, **several truns per traf** for
   interleaved output) + mdat, streaming from the frame table with `io.ReaderAt`.
   Include decode pre-roll and re-base composition offsets per fragment exactly
   as §5.1 describes — the reference does (verified from its bytes).
6. `index` + `master` m3u8.
7. Endpoints: `/{path}/index.m3u8`, `/{path}/init.mp4`, `/{path}/seg{N}.m4s`.

This is ~2–3k lines of Go and is a genuinely working VOD server. Every step
above has a check waiting for it in `tests/` (see the test strategy below).

**M2** — multi-track muxed fMP4 (audio+video in one moof), discontinuity-free
multi-segment playlists, Cues-based seeking so segment N doesn't parse from 0,
and the **MP4 (`.mp4`) demuxer** (§2.3) so both source formats feed the same
segmenter. Also the **WebVTT side-file reader + HLS subtitle segments**
(§8.1): `.vtt` → cue frames → `seg-N-….vtt` + `#EXT-X-MEDIA` in the master.
That combination is the real "player-ready" server: video + audio + subs from
either container.

**M3** — DASH (SegmentTimeline MPD + the same moof writer), audio-only
renditions, WebM init/fragment writer for VP8/VP9/AV1/Vorbis/Opus sources
(§8.2), and one DASH subtitle form (whole-file `.vtt` `<BaseURL>`, or
`smpte-tt`/`stpp` if segmented subtitles are required).

**M4** — MPEG-TS output, AES-128 HLS encryption, `thumb` snapshots for a scrub
bar, multi-sequence ABR ladder (§8.3) if you ever get multiple encodes per asset.

### Things to get right

1. **`pts_delay` sign.** MKV gives signed `pts-dts`; the module normalizes to
   non-negative (`-= min_pts_delay`) and DASH then subtracts
   `initial_pts_delay` and emits signed composition offsets via `trun` v1.
   Getting this wrong produces videos that stutter or freeze on the first frames.
2. **Zero-padded buffers.** `VOD_BUFFER_PADDING_SIZE` exists so parsers can read
   a few bytes past the end — it is **32** with FFmpeg
   (`AV_INPUT_BUFFER_PADDING_SIZE`). Reserve at least 32 bytes of slack.
3. **Size before writing.** Either compute moof/mdat sizes analytically (as the
   module does, and as needed for `Content-Length`/HEAD) or buffer the fragment.
   Analytic sizing is easy here: `total_frame_size` and `total_frame_count` are
   already known from the frame table.
4. **`trun.data_offset` is relative to the start of `moof`**, not its end.
5. **PAT/PMT continuity counters must be 16-aligned at segment end** if you ever
   do MPEG-TS, or players will reject the stream.
6. **Filter vs. path.** Sanitize the request path before touching the filesystem.
   `mapped_uri` in this module is a raw path join.
7. **The MKV last-frame duration.** MKV has no per-frame duration field, so the
   final frame of the last GOP has to be *inferred*. The reference infers it
   badly (a 0.99 s frame instead of 33 ms, §2.1), which corrupts the last
   fragment and makes the last advertised segment 404. Use the next cluster's
   timecode / the frame's default duration, and assert fragment span vs
   `#EXTINF` plus "every advertised segment exists" in your tests.

---

## 10. Quick file map

| Concern | File |
|---|---|
| request lifecycle | `ngx_http_vod_module.c` |
| HLS glue | `ngx_http_vod_hls.c` |
| DASH glue | `ngx_http_vod_dash.c` |
| EBML | `vod/mkv/ebml.c` |
| MKV demux | `vod/mkv/mkv_format.c` |
| element IDs / codecs | `vod/mkv/mkv_defs.{h,c}` |
| MP4 reader | `vod/mp4/mp4_format.c`, `vod/mp4/mp4_parser_base.c` |
| MP4 demux | `vod/mp4/mp4_parser.c`, `vod/mp4/mp4_defs.h` |
| data model | `vod/media_set.h`, `vod/media_format.h` |
| codec config | `vod/codec_config.c`, `vod/avc_parser.c`, `vod/hevc_parser.c` |
| segmenter | `vod/segmenter.c` |
| m3u8 | `vod/hls/m3u8_builder.c` |
| MPEG-TS | `vod/hls/mpegts_encoder_filter.c`, `vod/hls/hls_muxer.c` |
| Annex-B / ADTS / ID3 filters | `vod/hls/*_filter.c` |
| MPD | `vod/dash/dash_packager.c` |
| moof/mdat | `vod/mp4/mp4_fragment.c` |
| init segment | `vod/mp4/mp4_init_segment.c` |
| fMP4 muxing | `vod/mp4/mp4_muxer.c` |
| WebM writer | `vod/mkv/mkv_builder.c` |
| subtitles | `vod/subtitle/webvtt_format.c` (reader), `vod/subtitle/webvtt_builder.c` (per-segment HLS), `vod/subtitle/ttml_builder.c` |
| frame IO | `vod/input/frames_source_cache.c`, `vod/input/read_cache.c` |
| writer chain | `vod/write_buffer_queue.c`, `vod/common.h` (`segment_writer_t`) |

The Python test harness in `test/` (`hls_compare.py`, `stream_compare.py`,
`validate_timestamps.py`, `print_mp4_atoms.py`, `mpeg_ts_defs.py`,
`mp4_utils.py`) is the best spec-by-example available — worth reading before
and after each milestone to know what "correct" means.

---

## 11. Test strategy — how correctness is decided

`tests/` in this repository is the quality gate. It has **three oracles**, and
the point of having three is that each catches a different class of mistake:

1. **The reference** (nginx + this module, built in a container from
   `reference/nginx-vod-module`) — the thing we are porting. `run_reference.sh`
   drives every corpus file through HLS/TS, HLS/fMP4 and DASH.
   *Current state: 28 pass, 0 fail, 4 documented skips.*
2. **ffmpeg** — an independent implementation. `make -C tests check-oracle`
   runs the same checks against ffmpeg's output, which proves the *verifier* is
   correct before it is pointed at our own code, and gives a byte-diff target
   later. *Current state: 33 pass, 0 fail.*
3. **The Go server** (to come) — `run_checks.sh <base-url>` with the same
   corpus, checks and thresholds, so a green run means the same thing.

The verifier is deliberately independent: pure Python 3, no third-party
packages, its own MP4/TS parsers, never sharing code with the thing it tests.
It re-derives per-fragment timing from the bytes and asserts DTS continuity,
pre-roll-aware overlap, PTS spans, alignment-agnostic A/V coverage and
monotonicity.

**Rules that came out of running it for real** (see `tests/README.md` for the
evidence):

* Never tune a tolerance until something goes green. Every threshold here is
  derived from something measurable: timestamp granularity (GCD of decode
  deltas), frame duration (from ADTS/AC-3/Opus headers or trun), reorder depth,
  or the container's own quantisation. When the reference and ffmpeg disagreed,
  the resolution was always "one of them is doing something legitimate that the
  check did not model" — twice a check had to be *removed* because the
  container does not promise it (cross-fragment PTS continuity in fMP4) and
  twice it had to be *scoped* (A/V comparison only when streams are
  segment-aligned; PTS spans only for video).
* A skip is not a pass. Anything not verified is printed as `SKIPPED` with the
  reason and counted separately, so the known gaps (WebM/EBML timing, subtitle
  timing, differential byte-compare) stay visible.
* Buffer/allocator hygiene from the module's own suite is worth copying: patch
  the allocator to fill with `0xBD` (their `test/README.md`) so tests catch
  uninitialised reads. In Go, fill frame tables and reused buffers with garbage
  in tests.
