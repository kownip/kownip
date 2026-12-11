# C → Go port map: file-and-function inventory

Source tree: `reference/nginx-vod-module/`. All LOC are `wc -l` (lines, not SLOC),
measured 2026-10-16. All `file:line` citations are the line of the function
*name* (nginx style puts the return type on the previous line), verified by
`grep -nE '^[a-zA-Z_][a-zA-Z0-9_]*\('` over every file listed — i.e. every
function below was machine-confirmed to exist at that line, not copied from
memory. Claims taken from CONTEXT.md rather than from reading C are marked
`[doc]`.

Milestones M1–M4 are CONTEXT.md §9. Note a deliberate wrinkle: the task brief
lists `mp4` and `dash` among "M1 packages", but CONTEXT.md §9 puts the MP4
demuxer in **M2** and the DASH MPD writer in **M3** (M1 is MKV-source-only;
the moof/mdat *fragment* writer is shared and needed already in M1 for
HLS-fMP4). The milestone column below follows CONTEXT.md, and §2 covers all
ten requested packages regardless.

Measured tree totals (`cat <scope> | wc -l`):

| Scope | LOC |
|---|---|
| M1–M3 port scope (§1 table, .c + .h) | 29,656 |
| nginx glue + file/cache helpers (mostly replaced, §1b) | 12,330 |
| SKIP scope (mss/hds/thumb/udrm/media_set_parser/filters/encryption/clipper/edash/...) | 22,364 |

`docs/port-map.md` is the only file written by this inventory (hard constraint).

---

## 1. File table (port scope)

`Go target` uses CONTEXT.md §9 package names (`ebml mkv mp4 codec segment media
dash hls httpx cache`; `media` = MediaSet/Track/Frame model, `httpx` = router +
request descriptors, `cache` = metadata LRU + read cache).

| path | LOC | role (one line) | Go target | milestone | priority | depends-on |
|---|---|---|---|---|---|---|
| `vod/mkv/ebml.c` | 383 | EBML VInt/size/uint/float readers + spec-driven element parser | ebml | M1 | must | media |
| `vod/mkv/ebml.h` | 56 | `ebml_spec_t`, context, header structs | ebml | M1 | must | — |
| `vod/mkv/mkv_format.c` | 2251 | Matroska demuxer: layout → tracks → cues → cluster/block/frame tables | mkv | M1 | must | ebml, media, codec |
| `vod/mkv/mkv_format.h` | 10 | Exports `mkv_format` (`media_format_t`) | mkv | M1 | must | media |
| `vod/mkv/mkv_defs.c` | 25 | Matroska CodecID → codec_id/4CC table | mkv | M1 | must | — |
| `vod/mkv/mkv_defs.h` | 97 | Element IDs, codec map structs | mkv | M1 | must | — |
| `vod/mkv/mkv_builder.c` | 931 | WebM init-segment + fragment writer (DASH WebM output) | mkv (or mp4) | M3 | must | media, ebml |
| `vod/mkv/mkv_builder.h` | 36 | Builder public API | mkv | M3 | must | — |
| `vod/mp4/mp4_format.c` | 258 | MP4 `media_format_t`: identify, moov-locating metadata reader | mp4 | M2 | must | media |
| `vod/mp4/mp4_format.h` | 17 | `MP4_METADATA_PART_*`, exports `mp4_format` | mp4 | M2 | must | — |
| `vod/mp4/mp4_parser.c` | 3566 | MP4 demuxer: trak atoms → per-track tables → frame windows | mp4 | M2 | must | media, codec |
| `vod/mp4/mp4_parser.h` | 48 | Parser entry points | mp4 | M2 | must | — |
| `vod/mp4/mp4_parser_base.c` | 703 | Atom walker + stts/stss/ctts/stsc/stsz/stco validators & iterators | mp4 | M2 | must | media |
| `vod/mp4/mp4_parser_base.h` | 152 | `atom_info_t`, iterator states | mp4 | M2 | must | — |
| `vod/mp4/mp4_defs.h` | 475 | 4CCs + all atom structs | mp4 | M1 | must | — |
| `vod/mp4/mp4_fragment.c` | 429 | mfhd/tfhd/tfdt/trun atom writers (shared by DASH + HLS-fMP4 + muxer) | mp4 | M1 | must | media |
| `vod/mp4/mp4_fragment.h` | 97 | `TRUN_VIDEO_FLAGS 0xF01`, `TRUN_AUDIO_FLAGS 0x301`, writer decls | mp4 | M1 | must | — |
| `vod/mp4/mp4_init_segment.c` | 1248 | ftyp/moov init-segment synthesizer (or verbatim stsd reuse) | mp4 | M1 | must | media, codec |
| `vod/mp4/mp4_init_segment.h` | 38 | Init-segment public API | mp4 | M1 | must | — |
| `vod/mp4/mp4_muxer.c` | 925 | Multi-track interleaved moof writer (per-stream truns, DTS interleave) | mp4 | M1 | must | media |
| `vod/mp4/mp4_muxer.h` | 28 | Muxer public API | mp4 | M1 | must | — |
| `vod/segmenter.c` | 2094 | Segment counts, offsets, key-frame align, ranges, durations (est/acc) | segment | M1 | must | media |
| `vod/segmenter.h` | 188 | Segmenter public API | segment | M1 | must | — |
| `vod/media_format.c` | 165 | `media_format_finalize_track` (extra-data policy) | media | M1 | must | media |
| `vod/media_format.h` | 408 | `media_format_t`, `input_frame_t`, `media_info_t`, parse/request flags | media | M1 | must | — |
| `vod/media_set.c` | 25 | `media_set_get_segment_time_millis` | media | M1 | must | — |
| `vod/media_set.h` | 193 | `media_set_t`, sequences, timing, filtered tracks | media | M1 | must | — |
| `vod/media_clip.h` | 109 | Clip/source/filtered-clip structs + clipper callback shape | media | M1 | optional | — |
| `vod/codec_config.c` | 645 | avcC/hvcC/ASC parse + RFC-6381 codec names + dOps already handled in parser | codec | M1 | must | media |
| `vod/codec_config.h` | 99 | Codec-config public API | codec | M1 | must | — |
| `vod/avc_parser.c` | 1047 | H.264 SPS/PPS/slice-header bit-reader (transfer chars, slice sizes) | codec | M1 | optional | — |
| `vod/avc_parser.h` | 28 | AVC parser decls | codec | M1 | optional | — |
| `vod/hevc_parser.c` | 1961 | H.265 SPS/PPS/slice-header bit-reader | codec | M1 | optional | — |
| `vod/hevc_parser.h` | 28 | HEVC parser decls | codec | M1 | optional | — |
| `vod/avc_hevc_parser.c` | 205 | Shared RBSP/emulation-prevention/bit-reader helpers | codec | M1 | optional | — |
| `vod/avc_hevc_parser.h` | 81 | Shared parser decls + contexts | codec | M1 | optional | — |
| `vod/dash/dash_packager.c` | 1935 | MPD writer + single-track styp/sidx/moof fragment header | dash | M3 | must | media, segment, mp4, codec |
| `vod/dash/dash_packager.h` | 82 | Packager public API, `DASH_TIMESCALE 90000` | dash | M3 | must | — |
| `vod/hls/m3u8_builder.c` | 1556 | Master/index/iframe playlist writer, EXT-X-MEDIA, segment naming | hls | M1 | must | media, segment, codec |
| `vod/hls/m3u8_builder.h` | 69 | Builder public API | hls | M1 | must | — |
| `vod/hls/hls_muxer.c` | 1228 | TS frame select/interleave/simulate + iframe-size simulation | hls | M4 | later | media |
| `vod/hls/hls_muxer.h` | 115 | Muxer state, `HLS_TIMESCALE 90000` | hls | M4 | later | — |
| `vod/hls/mpegts_encoder_filter.c` | 1368 | TS packetizer: PAT/PMT/PES/PCR/stuffing/CC-align, + simulated twin | hls | M4 | later | — |
| `vod/hls/mpegts_encoder_filter.h` | 103 | Encoder public API | hls | M4 | later | — |
| `vod/input/frames_source.h` | 18 | `frames_source_t` read abstraction (set_slot/start/read/skip) | media | M1 | must | — |
| `vod/input/frames_source_cache.c` | 109 | File-backed frame reader via read cache | cache | M1 | must | media |
| `vod/input/frames_source_cache.h` | 29 | Its decls | cache | M1 | must | — |
| `vod/input/frames_source_memory.c` | 76 | Buffer-backed frame reader (MKV frames are buffer views) | cache | M1 | must | media |
| `vod/input/frames_source_memory.h` | 15 | Its decls | cache | M1 | must | — |
| `vod/input/read_cache.c` | 170 | Ring of read buffers keyed by file offset + look-behind hint | cache | M1 | must | — |
| `vod/input/read_cache.h` | 74 | Read-cache state + hint structs | cache | M1 | must | — |
| `vod/write_buffer.c` | 139 | Growable output buffer (`write_buffer_state_t`) | media | M1 | must | — |
| `vod/write_buffer.h` | 40 | Its decls | media | M1 | must | — |
| `vod/write_buffer_queue.c` | 175 | Ordered multi-stream output queue (`send(max_offset)`) | media | M1 | optional | — |
| `vod/write_buffer_queue.h` | 42 | Its decls | media | M1 | optional | — |
| `vod/common.c` | 60 | int-print-len, popcount, hex append helpers | media | M1 | must | — |
| `vod/common.h` | 477 | `segment_writer_t`, status codes, request context, pool/log shims | httpx | M1 | must | — |
| `vod/manifest_utils.c` | 1082 | Track-spec strings, track groups → adaptation sets, muxed-set logic | hls/dash | M1 | must | media |
| `vod/manifest_utils.h` | 69 | Its decls | hls/dash | M1 | must | — |
| `vod/parse_utils.c` | 212 | GUID/base64/track-token parsers (URL + JSON plumbing) | httpx | M1 | optional | — |
| `vod/parse_utils.h` | 19 | Its decls | httpx | M1 | optional | — |
| `vod/language_code.c` | 154 | ISO-639-2 packed ↔ 639-3 ↔ RFC-5646 language table | media | M1 | optional | — |
| `vod/language_code.h` | 39 | Its decls | media | M1 | optional | — |
| `vod/buffer_pool.c` | 109 | nginx pool-backed output buffer pool (replace with sync.Pool) | cache | M1 | optional | — |
| `vod/buffer_pool.h` | 11 | Its decls | cache | M1 | optional | — |
| `vod/dynamic_buffer.c` | 50 | Growable buffer (manifest sizing) | media | M1 | optional | — |
| `vod/dynamic_buffer.h` | 20 | Its decls | media | M1 | optional | — |
| `vod/subtitle/webvtt_format.c` | 777 | Side-file `.vtt` reader → cue `input_frame_t`s | media | M2 | must | media |
| `vod/subtitle/webvtt_format.h` | 14 | Exports `webvtt_format` | media | M2 | must | — |
| `vod/subtitle/webvtt_builder.c` | 154 | Per-segment HLS `.vtt` renderer + X-TIMESTAMP-MAP + 10B pad | hls | M2 | must | media |
| `vod/subtitle/webvtt_builder.h` | 17 | `WEBVTT_TIMESCALE 1000`, decls | hls | M2 | must | — |

### 1b. nginx glue + helpers (do not port; replace)

| path | LOC | role | Go replacement |
|---|---|---|---|
| `ngx_http_vod_module.c` | 5811 | URI→file state machine, parse orchestration, caching, responses | httpx router + net/http handlers |
| `ngx_http_vod_hls.c` | 1344 | HLS request descriptors, container select, segment dispatch | httpx `RequestDesc` table |
| `ngx_http_vod_dash.c` | 683 | DASH request descriptors + dispatch | httpx `RequestDesc` table |
| `ngx_http_vod_request_parse.c` | 1156 | Filename grammar parser (`seg-`/`index-`/`fragment-`/`-v`/`-a`/...) | httpx URL parser |
| `ngx_http_vod_submodule.c` | 21 | Submodule vtable stub | — (drop) |
| `ngx_buffer_cache.c` | 609 | nginx shm response/metadata cache | cache LRU keyed by path |
| `ngx_file_reader.c` | 445 | Async file read abstraction | `io.ReaderAt` / `os.File` |
| `ngx_child_http_request.c` | 799 | Subrequest to upstream mappers (Kaltura entitlement) | drop (direct fs map) |
| `ngx_async_open_file_cache.c` | 1390 | Async open-file cache | drop (`os.Open` + LRU) |
| `ngx_perf_counters.c` | 72 | Perf counters | drop / expvar later |

### 1c. SKIP (one clause each)

| path(s) | LOC | why SKIP |
|---|---|---|
| `vod/mss/*` (mss_packager 816, mss_playready 340), `ngx_http_vod_mss.c` (397) | ~1610 | Separate Smooth-Streaming protocol with no player demand [doc]. |
| `vod/hds/*` (manifest 757, fragment 1492, amf0 203), `ngx_http_vod_hds.c` (309) | ~2560 | Separate HDS protocol with no player demand [doc]. |
| `vod/thumb/thumb_grabber.c` (808), `ngx_http_vod_thumb.c` (332) | ~1140 | JPEG GOP snapshots need libavcodec and serve only a future scrub bar [doc]. |
| `vod/udrm.c` (256) | 256 | DRM signalling (PlayReady/Widevine); separate concern, maybe later [doc]. |
| `vod/media_set_parser.c` (3006) | 3006 | JSON multi-clip/sequence/filter graph; single-file server needs one source, one clip [doc]. |
| `vod/filters/*` (~10 files, ~4300) | ~4300 | Rate/gain/mix/concat/dynamic/volume/audio-filter chains; no speed change or ad splicing in v1 [doc]. |
| `vod/mp4/mp4_cenc_encrypt.c` (1020), `mp4_cenc_passthrough.c` (99), `mp4_cbcs_encrypt.c` (934), `mp4_aes_ctr.c` (194), `mp4_cenc_decrypt.c`, `vod/hls/aes_cbc_encrypt.c` (183), `sample_aes_avc_filter.c` (241), `eac3_encrypt_filter.c`, `frame_encrypt_filter.c` | ~2800 | CENC/CBCS/SAMPLE-AES encryption composes as a `segment_writer_t` wrapper; cheap later [doc]. |
| `vod/mp4/mp4_clipper.c` (1938), `vod/media_clip.h` clipper side | 1938 | Moov-rewriting clipper for byte-range MP4 downloads; not a streaming milestone [doc]. |
| `vod/dash/edash_packager.c` (594) | 594 | Encrypted-DASH variant of the fragment path; follows encryption later. |
| `vod/subtitle/cap_format.c` (488), `dfxp_format.c` (954), `subtitle_format.c` (147), `ttml_builder.c` (288) | ~1877 | CEA-608/TTML/DFXP subtitle forms; WebVTT side-file covers v1 subs [doc]. |
| `vod/hls/adts_encoder_filter.c` (111), `mp4_to_annexb_filter.c` (395), `id3_encoder_filter.c` (93), `frame_joiner_filter.c` (148), `buffer_filter.c` (490) | ~1237 | TS-only muxing filters; obsolete once TS is deferred to M4 (Annex-B/ADTS return with M4). |
| `vod/avc_parser.c` (1047), `vod/hevc_parser.c` (1961), `vod/avc_hevc_parser.c` (205) | ~3213 | SPS/PPS/slice parsing feeds only thumb bitrate/seeking and transfer-characteristics; needed at most for codec-name fidelity, not for remuxing. Kept as optional. |
| `vod/input/silence_generator.c`, `vod/json_parser.c` (1121) | — | Silence filler for audio filters; JSON parser serves only media_set_parser — both SKIP with their consumers. |

---

## 2. Per-package function inventory (M1 packages)

One-line contracts. Gotchas quoted from code with `file:line`; `[doc]` = from
CONTEXT.md/tests, confirmed against code where a line is given.

### 2a. ebml (`vod/mkv/ebml.c`, 383 lines)

| function | contract | gotcha |
|---|---|---|
| `ebml.c:55` `ebml_read_num` | Read EBML VInt; first-byte MSB position sets length 1–8; optionally strip marker bit | IDs keep the marker bit, sizes strip it (`remove_first_bit`) [doc, matches signature + call sites] |
| `ebml.c:100` `ebml_read_size` | VInt size with unknown-size (all-1s) → rest of enclosing scope | Unknown-size consumes scope remainder; Segment unknown size is rejected downstream [doc] |
| `ebml.c:138` `ebml_read_uint` | Big-endian accumulate of `size` bytes | — |
| `ebml.c:154` `ebml_read_float` | Byte-swapped float (Matroska is big-endian) | 4-byte vs 8-byte selected by `size` [doc] |
| `ebml.c:199` `ebml_parse_element` | Dispatch one element by `ebml_spec_t` type: UINT/FLOAT/STRING/BINARY→buffer view, MASTER→recurse, CUSTOM→callback | STRING/BINARY are zero-copy views into the read buffer [doc] |
| `ebml.c:304` `ebml_parse_single` | Parse a lone typed value (used for Timecode etc.) | — |
| `ebml.c:338` `ebml_parse_master` | Walk all children of a MASTER element via its spec table | Unknown IDs are skipped safely by size [doc] |
| `ebml.c:357` `ebml_parse_header` | Parse EBML header, return doctype | Doctype must be `matroska`/`webm`, checked by caller `mkv_format.c:347` |

### 2b. mkv (`vod/mkv/mkv_format.c` 2251, `mkv_defs.c` 25, `mkv_builder.c` 931)

| function | contract | gotcha |
|---|---|---|
| `mkv_format.c:347` `mkv_is_doctype_supported` | Accept only `matroska`/`webm` doctypes | — |
| `mkv_format.c:364` `mkv_metadata_reader_init` | Init layout reader from first buffer | — |
| `mkv_format.c:410` `mkv_parse_seek_entry` | CUSTOM parser: record one SeekHead entry (ID → position) | Positions are Segment-relative; sorted into file order (`:454` comparator) |
| `mkv_format.c:472` `mkv_get_file_layout` | Parse header → find Segment → SeekHead → Info/Tracks/Cues positions | **Unknown Segment size rejected** (`mkv_get_file_layout: segment size is unknown` — piped files 404 by design [doc]); `info.timescale == 0` rejected rather than defaulting to 1,000,000ns [doc §2.1] |
| `mkv_format.c:561` `mkv_metadata_reader_read` | Multipart read planner: emit `[pos,pos+size)` requests for Info/Tracks/Cues | Returns views into the buffer (`metadata_parts[]`) [doc] |
| `mkv_format.c:693` `mkv_metadata_parse` | Info/Tracks → `media_info_t` per track: timescale, codec map, language, extra_data | `timescale = 1e9/info.timescale` (usually 1000); per-media-type index counter increments **before** language/mask filters so filtering never shifts indexes [doc]; synthesized extra_data: AC3 `{50,11,e0}`, EAC3 6B, Opus dOps 11B [doc §2.1]; `extra_data_required && codec_private.len==0` → BAD_DATA |
| `mkv_format.c:1018` `mkv_get_read_frames_request` | Cues scan → cluster covering start time; read until every track has a cue past end time | Extra read is 51B (`READ_FRAMES_EXTRA_SIZE`) only if all tracks are in Cues, else ~1s scaled (`:1158-1177`) [doc] |
| `mkv_format.c:1191` `mkv_sort_gop_frames` | Bubble-sort GOP frames by timecode (all but last) | Bubble sort is fine: GOPs are small; `MAX_GOP_FRAMES 600` (`:11`) caps it |
| `mkv_format.c:1241` `mkv_update_laces_duration` | Spread a lace-group duration across its laces | — |
| `mkv_format.c:1278` `mkv_update_frame_timestamps` | Per-GOP: sort, `duration[i]=tc[i+1]-tc[i]`, `pts_delay=unsorted-sorted`, fixup to non-negative | Final `frame->pts_delay -= min_pts_delay` normalization [doc] |
| `mkv_format.c:1330` `mkv_estimate_next_frame_timecode` | Last-GOP tail estimate: `max_tc + total_dur/(frames-laces)*laces` | **DO NOT PORT — measurably wrong** (0.99s vs 33ms, last segment 404s; see §5). Note the loop `for (; cur_frame < last_frame; ...)` *excludes* the last pending frame from `laces`/`max_timecode`, biasing the average |
| `mkv_format.c:1371` `mkv_parse_frame_estimate_bitrate` | CUSTOM block parser for bitrate estimation (min/max timecode + sizes) | Timecode path: `read_be16` then `cur_pos++` skips flags — flags byte is *after* the int16 timecode |
| `mkv_format.c:1437` `mkv_parse_frames_estimate_bitrate` | Whole-file bitrate estimate without building frame tables | Manifest-only path (`TOTAL_SIZE_ESTIMATE`) |
| `mkv_format.c:1498` `mkv_parse_laces` | Split a block into lace sizes: none/Xiph-fixed-EBML (`(flags&0x06)>>1`) | Xiph uses `0xff`-continued runs, last lace = remainder; EBML uses first-size + signed deltas [doc] |
| `mkv_format.c:1637` `mkv_parse_frame` | One block → `input_frame_t`s; key rule + timestamp = cluster.tc + int16 | Key: SimpleBlock flags bit `0x80`; BlockGroup ⇔ `ReferenceBlock` count==0 [doc]; `offset` is a **pointer into the buffer**, not a file offset [doc] |
| `mkv_format.c:1878` `mkv_block_group` | CUSTOM parser for BlockGroup (Block + ReferenceBlock) | — |
| `mkv_format.c:1920` `mkv_reference_block` | CUSTOM parser: presence marks non-key | Signed value ignored, count only [doc] |
| `mkv_format.c:1933` `mkv_simple_block` | CUSTOM parser: SimpleBlock → `mkv_parse_frame` | — |
| `mkv_format.c:1945` `mkv_parse_frames` | Walk Clusters in the read window, GOP-close on each new key frame | Tail GOP closed via the (buggy) estimate at `:2052-2057` — replace with next-cluster/default-duration |
| `mkv_format.c:2102` `mkv_prepare_read_frames_request` | Compute byte range for the frame window | — |
| `mkv_format.c:2188` `mkv_read_frames` | `media_format_t.read_frames` entry: range → frames + next read request | — |
| `mkv_builder.c:133` `ebml_num_size` / `:148` `ebml_uint_size` | VInt encoded-size calculators (sizing before writing) | Analytic sizing = how Content-Length is known upfront [doc §9.3] |
| `mkv_builder.c:157` `ebml_write_num` / `:176` `ebml_write_uint` / `:191` `ebml_write_float` / `:208` `ebml_write_string` | EBML scalar writers | Mirror of `ebml.c` readers — share table tests |
| `mkv_builder.c:216` `mkv_write_info` / `:300` `mkv_write_track_video` / `:324` `mkv_write_track_audio` / `:354` `mkv_write_track` / `:437` `mkv_write_tracks` / `:457` `mkv_write_init_segment` | WebM init-segment writers | Track UID = first 8B of `md5(request_uri)` [doc §8.2]; single track only (`REQUEST_FLAG_SINGLE_TRACK`) [doc] |
| `mkv_builder.c:484` `mkv_build_init_segment` | Assemble init segment, return bytes + content type | `video/webm` vs `audio/webm` per media type [doc] |
| `mkv_builder.c:521` `mkv_builder_init_track` / `:538` `mkv_builder_frame_writer_init` | Init per-track fragment state | — |
| `mkv_builder.c:713` `mkv_builder_write_clear_frame_header` / `:730` `mkv_builder_write_frame_header` | SimpleBlock header for output frames | MKV frames are already WebM payloads — no NAL/extradata rewrite [doc] |
| `mkv_builder.c:796` `mkv_builder_start_frame` / `:849` `mkv_builder_frame_writer_process` | Stream frames into WebM clusters | Same frame-loop shape as `mp4_muxer_process_frames` |

### 2c. mp4 (`mp4_format.c` 258, `mp4_parser.c` 3566, `mp4_parser_base.c` 703, `mp4_fragment.c` 429, `mp4_init_segment.c` 1248, `mp4_muxer.c` 925)

Reader/entry:

| function | contract | gotcha |
|---|---|---|
| `mp4_format.c:24` `mp4_reader_identify_callback` | First buffer must contain `ftyp`/`moov`/`mdat` or `VOD_NOT_FOUND` | Format identification = atom scan, not extension [doc] |
| `mp4_format.c:41` `mp4_metadata_reader_init` | Init moov-finder state | — |
| `mp4_format.c:80` `mp4_metadata_reader_read` | Locate moov: direct hit (faststart) or up to 4 follow-up reads past `mdat` via declared size | `MAX_MOOV_START_READS 4`; `moov > max_moov_size` rejected; `cmov`/zlib inflate path (`mp4_parser.c:3445`) [doc] |

Metadata atoms (`mp4_parser.c`):

| function | contract | gotcha |
|---|---|---|
| `mp4_parser.c:237` `mp4_parser_find_atom_callback` | Generic atom finder used by moov-location | — |
| `mp4_parser.c:253` `mp4_parser_parse_hdlr_atom` | `vide`/`soun` → media type; tail = label (Pascal-length skip + NUL trim) | Anything else → `MEDIA_TYPE_NONE`, track dropped — **no MP4 subtitle mapping** [doc §8.1] |
| `mp4_parser.c:324` `mp4_parser_parse_tkhd_atom` | `track_id` (must be nonzero); dims come from stsd, not tkhd | — |
| `mp4_parser.c:363` `mp4_parser_parse_elst_atom` | Empty-edit (`time==-1`) → `empty_duration` (mvhd timescale) + optional `start_time`; 1–2 entries only | **Logs-but-continues**: `entries>2`, 2-entries-without-empty-first, and negative-non-`-1` time all `vod_log_error` yet still `return VOD_OK` — parser *accepts* what it calls unsupported (§5 candidate); negative media start offsets unsupported (`TODO`, `:715`) [doc] |
| `mp4_parser.c:474` `mp4_parser_parse_mdhd_atom` | Timescale, duration (cap 1,000,000s), packed ISO-639-2 → `lang_id`; clip to `[clip_from,clip_to)` | Microsoft `mp42` brand lies in mdhd → duration re-derived from stts (`:2911-2920`) [doc] |
| `mp4_parser.c:2424` `mp4_parser_parse_stsd_atom` | Sample entry: 8B header (`size` BE32, `format` **LE32**!) + 8B if size≥16, then 78B video / 36B audio body skip, remainder = codec atoms | Entry `format` is LE32 while `size` is BE32 — endianness trap; QuickTime palette skip in video path [doc] |
| `mp4_parser.c:2001` `mp4_parser_parse_video_extra_data_atom` | `avcc`/`hvcc`/`vpcc`/`av1c` verbatim → extra_data; `dvcc`/`dvvc` → DOVI profile/level | Unsupported 4CC → track silently skipped, not an error [doc] |
| `mp4_parser.c:2042` `mp4_parser_read_descriptor_length` / `:2059` `mp4_parser_read_descriptor` / `:2066` `mp4_parser_parse_es_descriptor` / `:2088` `mp4_parser_read_config_descriptor` | `esds` box → ES/DecoderConfig descriptors → AudioSpecificConfig | `object_type_id`: `0x40,0x66-0x68`→AAC, `0x69,0x6B`→MP3 (no extra data), `0xA9`→DTS [doc, confirmed `:2787-2797`] |
| `mp4_parser.c:2124` `mp4_parser_parse_get_ac3_channel_layout` | acmod/lfeon → channel layout bitmask | `dac3`/`dec3` synthesized when absent per [doc §2.1] table |
| `mp4_parser.c:2171` `mp4_parser_parse_dops_atom` | **`dOps` → `OpusHead` blob** (BE→LE swaps: `write_swap16/32`) + `codec_delay = initial_padding*1e9/48000` | Byte-order conversion, not a copy; result length asserted == `sizeof(opus_extra_data_t)` |
| `mp4_parser.c:2216` `mp4_parser_parse_audio_atoms` / `:2314` `mp4_parser_parse_audio_extra_data_atom` | Audio sample-entry dispatch | **`dec3` bytes become `extra_data`** (SAMPLE-AES setup) [doc]; FLAC needs no extra data |
| `mp4_parser.c:2652` `mp4_parser_parse_mvhd_atom` | Movie timescale for elst rescale (mvhd→media) | elst times are in mvhd timescale, not media timescale [doc] |
| `mp4_parser.c:2686` `mp4_parser_process_moov_atom_callback` | Per-trak orchestration: hdlr→stsd→tkhd/mdhd→elst→filters→finalize | Order matters [doc]; video-first sort (`:3176` comparator) rewrites audio clip range to video key frame when aligning |
| `mp4_parser.c:2991` `mp4_parser_get_ftyp_atom_into` / `:3011` `mp4_parser_get_moov_atom_info` | Capture ftyp verbatim (brand check); moov offset/size | ftyp copied into `metadata_parts` for the mp42 hack [doc] |
| `mp4_parser.c:3047` `mp4_parser_parse_basic_metadata` | `parse_metadata` entry: moov walk → `media_base_metadata_t` | Declarative trak tree `relevant_atoms_trak` (`:200-207`); unknown trak children skipped [doc] |
| `mp4_parser.c:3105` `mp4_parser_copy_raw_atoms` | Copy whole `stsd` (from `ptr-header_size`) → `raw_atoms[RTA_STSD]` | Only under `PARSE_FLAG_SAVE_RAW_ATOMS`; init segment reuses source bytes verbatim [doc] |
| `mp4_parser.c:3145` `mp4_parser_parse_strip_stsd_encryption` | Strip `sinf`, restore clear 4CC + entry size for init segment | Init advertises the *clear* codec [doc] |
| `mp4_parser.c:3190` `mp4_parser_parse_frames` | `read_frames` entry: run the 11-parser flag table in order | Table at `:3030-3044` [doc §2.3]; CENC input without openssl → error at `:3374` |

Frame-table atoms:

| function | contract | gotcha |
|---|---|---|
| `mp4_parser.c:670` `mp4_parser_parse_stts_atom` (+`:579` total-duration-only, `:622` frame-duration-only ≤20 samples) | Run-length `(count,duration)` walk emitting durations only inside `[start,end)` (ms→track-timescale range) | Zero-match zeroes the range (clip treated empty); key-frame align rewrites `clip_from`/range on first video track [doc] |
| `mp4_parser.c:1216` `mp4_parser_parse_ctts_atom` (+`:1166` initial-only, ≤100 samples) | Signed offsets → `pts_delay`; `dts_shift=max(-neg)` added to all; `initial_pts_delay=dts_shift+first_offset` | Only video uses ctts; v1 trun re-subtracts it per fragment [doc] |
| `mp4_parser.c:1428` `mp4_parser_parse_stsc_atom` | Sample ordinal → chunk ordinal; chunk ordinal stashed in `frame.key_frame` as scratch | Strictly-ascending chunk validation; `first_chunk=1,samples_per_chunk=1` fast path [doc] |
| `mp4_parser.c:1809` `mp4_parser_parse_stsz_atom` (+`:1740` ≤100k-sample estimate, `:1615` key-frame bitrate) | Per-sample sizes + `first_frame_chunk_offset` (sizes preceding first sample in its chunk) | Field sizes 32/16/8 only; **4-bit `stz2` unimplemented** (`case 4: // TODO`, `:1891` falls into BAD_DATA); `MAX_FRAME_SIZE` 10MB |
| `mp4_parser.c:1327` `mp4_parser_parse_stco_atom` | Chunk ordinal → file offset; `offset=chunk_off+intra_chunk`, advance by sizes, chunk index must +1 | **Real 64-bit file offsets** (unlike MKV pointers), served via read cache [doc] |
| `mp4_parser.c:1903` `mp4_parser_parse_stss_atom` | 1-based sync indexes, strictly ascending, binary-search window start | Missing `stss` ⇒ **every sample is a key frame**; tail beyond last entry = non-key [doc] |
| `mp4_parser.c:2520` `mp4_parser_parse_saiz_atom` / `:2613` `mp4_parser_parse_senc_atom` | CENC aux info sizes/offsets | **No `saio` reader** (`:172-173`; `saio_atom_t` in `mp4_defs.h:384` is output-side only) [doc] |
| `mp4_parser.c:3445` `mp4_parser_uncompress_moov` | `cmov`: `dcom` must be `zlib`, `cmvd` = inflated size, re-find moov | Needs zlib; else explicit error (`:3563`) [doc] |

Base walker/iterators (`mp4_parser_base.c`):

| function | contract | gotcha |
|---|---|---|
| `mp4_parser_base.c:5` `mp4_parser_parse_atoms` | 8B header (BE32 size, LE32 type); size `1`→16B 64-bit; size `0`→EOF; full vs best-effort modes | `ptr-header_size` = atom start for verbatim copies [doc]; `validate_full_atom=true` inside moov, `false` at file head |
| `mp4_parser_base.c:100` `mp4_parser_save_relevant_atoms_callback` | Declarative-tree atom collector | Two-pass Go equivalent: collect pointers, then interpret [doc] |
| `mp4_parser_base.c:139/172/205/245/285/359` `mp4_parser_validate_*` | Bound/overflow checks for stts/stss/ctts/stsc/stsz/stco | Port all — the defensive bound on pathological tables [doc] |
| `mp4_parser_base.c:410/424` stts iterator, `:484` `mp4_parser_find_stss_entry` (binary search), `:521/533` ctts iterator, `:576/611` stsc iterator | O(1)-skip table cursors | Reuse for both full and estimate walks |

Fragment/init/muxer writers:

| function | contract | gotcha |
|---|---|---|
| `mp4_fragment.c:9` `mp4_fragment_write_mfhd_atom` | `sequence_number == segment_index` | 0-based index on the wire [doc §5.1] |
| `mp4_fragment.c:20` `mp4_fragment_write_tfhd_atom` | flags `0x020000` (default-base-is-moof) [+`0x02` + sdi]; **track_ID is the FIRST field after flags** | Field-order trap [doc §9.4]: flags, track_ID, [sdi]. Single-track DASH path hardcodes `track_id=1` (`dash_packager.c:1883`); multi-track muxer uses `index+1` (`mp4_muxer.c:671`) — verified, not uniform |
| `mp4_fragment.c:44/55` `mp4_fragment_write_tfdt_atom`/`_tfdt64_atom` | v0 u32 / v1 (`0x01000000`) u64 earliest presentation time | v1 selected when `earliest_pres_time > UINT_MAX` [doc] |
| `mp4_fragment.c:66` `mp4_fragment_get_trun_atom_size` | 16B/video frame, 8B/audio frame, 1×audio-size/subtitle sample | Analytic sizing [doc] |
| `mp4_fragment.c:83` `mp4_fragment_write_video_trun_atom` / `:146` audio / `:189` subtitle | Single-traf trun(s): `flags 0xF01` video (data-off,dur,size,key,delay) / `0x301` audio; `data_offset = moof_size + 8`; video key→`0`, non-key→`0x00010000`; **v1: `pts_delay − initial_pts_delay`** (signed) | **Frags carry several trun boxes per traf** in the muxer path — read all truns, never just the first [doc finding 3]; `data_offset` relative to **moof start**, not end [doc §9.4]; composition offsets re-based per fragment, PTS not comparable across fragments [doc finding 4] |
| `mp4_fragment.c:211` `mp4_fragment_init_track` / `:226` `mp4_fragment_frame_writer_init` / `:259` `mp4_fragment_move_to_next_frame` / `:284` `mp4_fragment_frame_writer_process` | Single-track fragment writer + frame pump | One-frame decode pre-roll ⇒ consecutive fragments overlap in DTS (legitimate) [doc finding 3] |
| `mp4_fragment.c:416` `mp4_fragment_get_content_type` | `video/mp4` vs `audio/mp4` | — |
| `mp4_init_segment.c:301` trex / `:316` matrix / `:332` mvhd constants / `:350/:366` mvhd/v64 / `:382/:408/:429` tkhd / `:450/:466` mdhd/v64 | Fixed-layout full-box writers; 64-bit variants on uint32 overflow | `mvhd.timescale` = **first track's media timescale**, `duration = ms*timescale/1000` [doc]; `mdhd` language = 0 ("und", source language dropped) [doc]; tkhd flags `0x3`, audio volume `0x0100`, video `width<<16` [doc] |
| `mp4_init_segment.c:482` avcc / `:492` hvcc / `:502` stsd video entry / `:547` esds-from-ASC / `:582/:601` stsd audio entry | Synthesized sample entries from `media_info` + extra_data | Used only when no raw atoms (non-MP4 source); audio path builds `esds` from AudioSpecificConfig [doc] |
| `mp4_init_segment.c:655/:675` stsd atom size/write / `:694` `mp4_init_segment_calc_size` / `:754` `mp4_init_segment_write` | Full moov assembly with **empty sample tables** (`stts/stsc/stsz/stco` entry_count 0) + `trex×N` zeroed | Empty tables are the trick: all samples come from trun; mvhd timescale/duration informational [doc] |
| `mp4_init_segment.c:910` `mp4_init_segment_build_stsd_atom` / `:942` `mp4_init_segment_build` | Top: ftyp(24: `isom/1/isom+avc1`; 28 with `iso5/dash/msix` if version≥2) + moov | Raw MP4 stsd reused byte-for-byte when `SAVE_RAW_ATOMS` [doc] |
| `mp4_init_segment.c:1031/:1096/:1184` encrypted-stsd writer trio | CENC `sinf` wrapping for encrypted init | SKIP with encryption (M4/later) |
| `mp4_muxer.c:62` `mp4_muxer_write_trun_header` / `:82` video frame / `:101` audio frame / `:109` video truns / `:198` audio truns | **Interleaved multi-trun writer**: split each track into DTS-ordered runs, each with own `data_offset` | This is the code that produces 14 truns/track [doc finding 3]; `first_frame_offset = moof_size + MDAT_HEADER_SIZE` passed in (`:575-750` init) |
| `mp4_muxer.c:286` `mp4_muxer_init_track` / `:311` `mp4_muxer_reinit_tracks` / `:327` `mp4_muxer_choose_stream` | Per-stream state; earliest-DTS stream selection | Interleave keyed on DTS, not PTS [doc §4.6 analogue] |
| `mp4_muxer.c:381` `mp4_calculate_output_offsets` | Precompute mdat size + trun count (analytic sizing for Content-Length/HEAD) | `size_only` fast path (`:575-750`) [doc §9.3] |
| `mp4_muxer.c:458` `mp4_muxer_init_state` / `:544` `mp4_muxer_get_earliest_pres_time` / `:575` `mp4_muxer_init_fragment` / `:747` `mp4_muxer_start_frame` / `:803` `mp4_muxer_process_frames` | Fragment assembly: moof (mfhd + traf×N: tfhd/tfdt64/truns) + mdat header; then frame pump | `tfdt` always 64-bit here; empty-frame case returns `processor_state=NULL` (nothing to do) |

### 2d. codec (`vod/codec_config.c` 645; avc/hevc parsers optional)

| function | contract | gotcha |
|---|---|---|
| `codec_config.c:37` `codec_config_avcc_get_nal_units` | Flatten SPS/PPS arrays to 4B-length-prefixed NAL stream | `nal_unit_size_length = (nula_length_size & 3) + 1`; feeds `EXTRA_DATA_PARSE` rewrite [doc] |
| `codec_config.c:146` `codec_config_hevc_config_parse` / `:213` `codec_config_hevc_get_nal_units` | hvcC bit-reader (GPAC port) + NAL flatten | Exact bit layout in [doc §2.2]: 8,2,1,5,32\|4\|44\|8\|4+12\|6+2\|6+2\|5+3\|5+3\|16\|2\|3\|1 |
| `codec_config.c:339` avc / `:380` hevc / `:431` av1 / `:492` dovi / `:512` video / `:549` mp4a / `:575` audio codec-name getters | RFC-6381 strings: `avc1.PPCCLL`, `hvc1.[A]P.C.H.L.C`, `mp4a.40.<srIdx>`, `ac-3/ec-3/opus` | Needed for m3u8 `CODECS=` and MPD `codecs=` [doc]; `:366` `codec_config_flip_bits_32` serves the hevc name |
| `codec_config.c:605` `codec_config_mp4a_config_parse` | AudioSpecificConfig: 5b object-type (31→escape `32+next6`), 4b srate-idx (15→explicit 24b), 4b channels | Escape rules [doc §2.2] |
| `avc_parser.c:463` `avc_parser_parse_extra_data` / `hevc_parser.c:1319` `hevc_parser_parse_extra_data` | avcC/hvcC → width/height/profile/`min_frame_duration` inputs | Only needed for codec-name/`FRAME-RATE` fidelity; remuxing doesn't need SPS (optional) |
| `avc_parser.c:797` / `hevc_parser.c:1576` `*_get_slice_header_size`, `:997/:1929` `*_is_slice`, `:1024/:1938` `*_get_transfer_characteristics` | Slice-size estimation + transfer-characteristics for rendition metadata | Thumb/seek support; defer |
| `avc_hevc_parser.c:73/:93` emulation-prevention encode/decode, `:158` ceil_log2, `:172` init_ctx, `:4` rbsp trailing | Shared bit-reader substrate | — |

### 2e. segment (`vod/segmenter.c` 2094)

| function | contract | gotcha |
|---|---|---|
| `segmenter.c:36` `segmenter_init_config` | Validate `segment_duration ∈ [500,600000]`; derive max/bootstrap/align/mode | Out-of-range duration is config error [doc] |
| `segmenter.c:120/149/182` `..._last_short/_last_long/_last_rounded` | `ceil` / `max(1,floor)` / `(d+seg/2)/seg` segment counts | Default `last_short` covers every ms [doc] |
| `segmenter.c:215/229/243` start/end/start-end offsets | Bootstrap-aware offset arithmetic | `boot_start[i]` / `boot_total + (i-boot)*seg` [doc] |
| `segmenter.c:259` `segmenter_align_to_key_frames` | Accumulate `key_frame_durations` to target offset, clamp to limit | Only under `align_to_key_frames`; measured HEVC frame drop with accurate durations [doc finding 5] — default alignment OFF |
| `segmenter.c:292` `segmenter_get_segment_index_no_discontinuity` / `:316` discontinuity | time_ms → segment index (concat of per-clip counts) | Single-file server uses no-discontinuity only |
| `segmenter.c:396` `..._gop` / `:496` `..._no_discontinuity` / `:680` `..._discontinuity` start-end ranges | Segment index → per-clip `media_range_t{start,end,timescale=1000}` | no-discontinuity returns `clip_count==0` past end → 404 [doc]; discontinuity restarts numbering per clip [doc] |
| `segmenter.c:891/:1145` live window start-end + application | Snap window to segment bounds, key-align, trim timing arrays in place | Live only; VOD ignores |
| `segmenter.c:1314` `segmenter_get_segment_durations_add` / `:1365` estimate-internal / `:1558` total-duration / `:1673` estimate / `:1795` accurate | Run-length `segment_durations_t` for manifests: estimate (`timescale=1000`, no frames) vs accurate (walk frame durations, track timescale) | Estimate = why manifests parse almost nothing; accurate pulls `FRAMES_DURATION(+IS_KEY)` even for manifests [doc §6] |
| `segmenter.c:1750/:1759/:1783` boundary iterator init/next/skip | Cursor over segment boundaries for the accurate walk | — |

### 2f. media (`vod/media_format.h` 408, `vod/media_set.h` 193, `vod/media_format.c` 165, `vod/media_set.c` 25, `vod/common.h` 477, `vod/common.c` 60, `vod/write_buffer*.c`, `vod/manifest_utils.c` 1082, `vod/language_code.c` 154)

| function | contract | gotcha |
|---|---|---|
| `media_format.h:349-400` `media_format_t` | **Demuxer interface**: `init_metadata_reader` → `read_metadata` (AGAIN/OK) → `parse_metadata` → `read_frames` (AGAIN/OK), + optional clipper pair | Mirrors §3 Go `Demuxer` proposal; `read_frames` gets `parse_params` only on first call; `frame_data==NULL` on first call |
| `media_format.h:272-276` `input_frame_t` | `{offset,size,key_frame,duration,pts_delay}` — the per-frame table | MKV `offset` = buffer pointer; MP4 = file offset [doc]; ~20B/frame |
| `media_format.h:231-258` `media_info_t` | Codec/stream metadata incl. `extra_data`, `min_frame_duration` (video ns/frame), `codec_delay` (Opus ns), `empty/start_time` parse scratch | `frames_timescale` vs `timescale` both exist — use correctly in rescale |
| `media_format.c:7` `media_format_finalize_track` | Extra-data policy: audio always forces `EXTRA_DATA`; `EXTRA_DATA_PARSE` flattens to NAL stream; size-only nulls it | [doc §6] |
| `media_set.c:4` `media_set_get_segment_time_millis` | Segment time helper | — |
| `manifest_utils.c:352` `manifest_utils_append_tracks_spec` | `-v1-a1` / `-s /-f /-c /-i` URL infixes | 1-based indexes on the wire [doc]; `-x3` track-spec suffix marked `TODO: remove after deployment` — keep for URL compat [doc §5.3] |
| `manifest_utils.c:83/:105/:232` tracks-mask + request-params-string builders | Which tracks a URL names | — |
| `manifest_utils.c:406-759` track-group rbtree (init/hash/compare/match/insert/lookup/create/add/to-adaptation-set/from-media-set) | Group tracks → adaptation sets per (media type, codec) | One addressing strategy per adaptation set — no mixed mp4+webm [doc]; video uses `last`, audio/subtitle `first` as reference (compat hack) [doc] |
| `manifest_utils.c:789/:818/:924` multi-audio / muxed-set / adaptation-sets | `ADAPTATION_SETS_FLAG_MUXED` default for HLS | [doc §4.5] |
| `manifest_utils.c:1178` (dash) `dash_packager_remove_redundant_tracks` | Drop reps within `duplicate_bitrate_threshold` (4096), prefer dropping unlanguaged | [doc §5.3] |
| `language_code.c:41` `language_code_process_init` / `:106` `:135` `:141` `:151` | Language table init + ISO-639-3/RFC-5646/native-name lookups | MKV `Language` → 639-3 → `lang_id`; mdhd packed 639-2 [doc] |
| `common.c:4/:17/:26/:33/:49` print-len, popcounts, trailing-zeroes, hex-append | Manifest sizing + bitmask utils | `vod_get_int_print_len` sizes every manifest buffer |
| `write_buffer.c:8/:23/:70/:108` init/flush/get-bytes/write | Output byte assembly | In Go: `bytes.Buffer` + counting writer for the simulate pass [doc §3-Stage 5] |
| `write_buffer_queue.c:7/:27/:103/:147` init/get-buffer/send/flush | Ordered multi-stream queue; `send(max_offset)` releases only what *every* stream committed past | Ordering primitive for interleave [doc §4.6] |
| `parse_utils.c:5-158` hex/guid/base64/uint32-token/track-token helpers | URL + JSON token parsing | httpx URL parser reuses tokenizers |

### 2g. dash (`vod/dash/dash_packager.c` 1935)

| function | contract | gotcha |
|---|---|---|
| `dash_packager.c:307` `dash_packager_compare_tracks` | Bitrate-threshold track equality | — |
| `dash_packager.c:338` clip-spec / `:355` track-spec | `c<idx+1>-` and `v/a<idx+1>-x3` URL fragments | Clip spec only with discontinuities; `i<N>-` index shift likewise [doc] |
| `dash_packager.c:386` cur-clip-segment-count / `:1233` segment-time / `:1259` presentation-delay | Timeline math helpers | — |
| `dash_packager.c:414` segment-template / `:459` segment-timeline (`<S t d r>`) / `:544` list-base-url / `:576` segment-list / `:1084` list-total-size | The three addressing formats (default Timeline) | **`timescale="1000"` hardcoded** in Template+List (`:150,:159,:183`); `d` rescaled track→ms; **no `presentationTimeOffset` anywhere** — equivalent info in Period `start` / first `S.t` [doc] |
| `dash_packager.c:635` `dash_packager_find_gcd` / `:653` write-frame-rate | GCD-reduce `min_frame_duration` vs 90000 → `1/30` style rates | `maxFrameRate` uses min across set [doc] |
| `dash_packager.c:675` eac3-channel-config | Dolby scheme + hex channel bitmask | Generic audio uses hardcoded `value="1"` + `TODO: channels?` (§5 deviation) |
| `dash_packager.c:713` `dash_packager_write_mpd_period` | Period + AdaptationSet + Representation emission | One Period per clip in discontinuity mode; WebVTT = single-`<BaseURL>` rep [doc] |
| `dash_packager.c:1281` `dash_packager_build_mpd` | Full MPD: static/dynamic, UTCTiming/BaseURL, profiles `isoff-main:2011` | [doc §5.3] |
| `dash_packager.c:1645` earliest-pres-time / `:1724` init-sidx-params | `Σ track.total_frames_duration`; `ept = rescale(clip_start,1000,90000)+first_frame_time_offset [+first pts_delay] [−video initial_pts_delay if v1]` from first clip with frames | Exact formula [doc §5.1] |
| `dash_packager.c:1682/:1703` sidx/sidx64 writers | v0 44B / v1 52B; ref_ID 1, timescale 90000, first_offset 0, refcount 1, `size=moof+mdat`, `dur=total`, `0x90000000` SAP flags | Byte template [doc §5.1]; sidx `reference_size == moof+mdat` is a transport invariant the verifier checks [doc tests] |
| `dash_packager.c:1765` `dash_packager_build_fragment_header` | `[styp 28|24][sidx 48|56][moof][mdat hdr]` single-track fragment | styp blobs at `:264/:274` (`iso6/1/isom/iso6/dash`, v2 `msdh/msix`); `first_frame_offset = moof_size + 8`; subtitle variant writes one sample (§2c) |

### 2h. hls (`vod/hls/m3u8_builder.c` 1556; muxer/TS deferred to M4)

| function | contract | gotcha |
|---|---|---|
| `m3u8_builder.c:89` `m3u8_builder_format_double` | Float-free `%u.%03u` formatting | EXTINF + FRAME-RATE never use floats [doc] |
| `m3u8_builder.c:118` append-segment-name / `:159` tracks-spec | `seg-<N+1><spec>.ts/.m4s`, `index-`, `init-` names | 1-based segment numbers; manifest and router must agree [doc] |
| `m3u8_builder.c:134` extinf tag / `:144` iframe string | `#EXTINF:<dur>,` + URI lines | Run repeats copy cached EXTINF bytes verbatim, swapping URI [doc] |
| `m3u8_builder.c:223` iframe playlist / `:342` psshs | I-frame-only byterange playlist; PSSH emission | I-frame variants only if `key_frame_bitrate != 0` and AVC — **never for MKV** (not computed) [doc] |
| `m3u8_builder.c:386` `m3u8_builder_build_index_playlist` | Media playlist: tag order `#EXTM3U,TARGETDURATION,ALLOW-CACHE,PLAYLIST-TYPE?,KEY?,VERSION,MEDIA-SEQUENCE,MAP?,EXTINF*…,ENDLIST?` | Literal header at `:11-14`; TARGETDURATION rescales ms→s then floors by `ceil(max_seg/1000)` [doc]; VERSION 6 for fMP4, 5 for byterange/iframes, else 3; MAP per discontinuity [doc]; **no DISCONTINUITY-SEQUENCE / PROGRAM-DATE-TIME / INDEPENDENT-SEGMENTS emitted** [doc] |
| `m3u8_builder.c:744-944` audio-codec-count, index-url, closed-captions, EXT-X-MEDIA tags | Rendition lines (TYPE/GROUP-ID/NAME/LANGUAGE/AUTOSELECT/DEFAULT/CHANNELS/URI) | Subtitles advertised only in master via `#EXT-X-MEDIA:TYPE=SUBTITLES` + `SUBTITLES="subs0"` on variants [doc §8.1] |
| `m3u8_builder.c:1057` video-range / `:1081` variants / `:1219` iframe-variants / `:1292` master | `#EXT-X-STREAM-INF` per rendition: BANDWIDTH vid+aud, RESOLUTION, FRAME-RATE, CODECS, AUDIO/SUBTITLES refs, CLOSED-CAPTIONS=NONE | `FRAME-RATE = timescale/min_frame_duration` [doc]; muxed adaptation sets default [doc] |
| `m3u8_builder.c:1534` init-config | Playlist config defaults | — |
| `hls_muxer.c:37-1195` (M4) init-track/stream/id3/base/segment, reinit, choose-stream, start-frame, send, process, simulation set | TS frame selection + interleave + exact-size simulation + iframe data | Whole chain implemented twice (write vs simulate) — in Go, one code path over `io.Writer` vs counting writer [doc]; `align_frames` packing modes [doc §4.6] |
| `mpegts_encoder_filter.c:178-1314` (M4) crc/pcr/pts/packet/pes/stuffing/stream-add/finalize + simulated twins | 188B packetizer; PAT 21B lit CRC `0x3690e23d`; PMT 34B prefix + per-stream stubs; PCR pid `0x100`; SIDs audio `0xC0`/video `0xE0`/private `0xBD`; `INITIAL_DTS 9090`, `INITIAL_PCR 4590`; CC `|= segment_index & 0x0F`; null-pad to 16-align | Byte templates + invariants [doc §4.6]; Annex-B+AUD injection (`mp4_to_annexb_filter.c:395`) and ADTS re-framing return with M4 |

### 2i. httpx (glue-derived: `ngx_http_vod_request_parse.c`, `ngx_http_vod_hls.c:1006-1110`, `ngx_http_vod_dash.c:450-512`, `ngx_http_vod_module.c:251`, `ngx_http_vod_hls.c:78-97`)

| element | contract | gotcha |
|---|---|---|
| `request_parse.c:210` `ngx_http_vod_parse_uri_file_name` (+`:557` prefix capture, `:263` 1-based→0-based index, `:347` seq-index−−) | Filename grammar → `{prefix, segment_index, clip/sequence/track specs, version}` | Grammar is prefix+extension match (`init/seg/fragment/master/index/iframes/manifest` + `.ts/.m4s/.mp4/.m3u8/.mpd/.vtt/.key`) [doc]; default prefixes configurable (`master`, `iframes`, ...) |
| `module.c:251` `media_formats[]` | `{mp4, /*XXXXX mkv,*/ webvtt, dfxp?, cap}` — MKV commented out as shipped | One-line uncomment enables MKV input [doc §0] |
| `hls.c:1006-1110` 10 request descriptors (master/index/iframes/enc-key/ts-seg/mp4-seg/mp4-cbcs/mp4-cenc/vtt-seg/mp4-init) | Each binds `{request_flags, parse_type, class, codecs_mask, timescale, meta-handler, frame-processor}` | Three fMP4 segment descriptors differing only in extra-data flag [doc §6]; `hls_vtt_segment_request` uses `WEBVTT_TIMESCALE` + `REQUEST_FLAG_SINGLE_TRACK` |
| `dash.c:450-512` 7 descriptors (manifest/mp4-init/mp4-frag/edash-frag/webm-init/webm-frag/webvtt-file) | Same binding for DASH families | edash frag adds `PARSED_EXTRA_DATA`; webm frag uses `SUPPORTED_CODECS_WEBM` |
| `hls.c:78` `ngx_http_vod_hls_get_container_format` | AUTO ⇒ fMP4 iff `filtered_tracks[0]` is non-AVC video or SAMPLE-AES-CENC, else TS | Inspects **first** filtered track, not any [doc] |
| Codec masks `hls.c:19-37`, `dash.c:18-20` | HLS-fMP4: AVC/HEVC/AV1/AAC/AC3/EAC3/MP3/DTS/FLAC; HLS-TS: minus AV1/FLAC; DASH-MP4: AVC/HEVC/AAC/AC3/EAC3; DASH-WebM: VP8/VP9/AV1/Vorbis/Opus | VP9+Opus ⇒ DASH-WebM only; HLS 400s "no matching streams" by design; FLAC only via HLS-fMP4 [doc §8.2] |
| `module.c:3972-3982,5492` file-key + encryption-key derivation | `file_key = md5(host + mapped_uri)`; same file under two hosts = two cache entries | Key the Go LRU on `host + path` to match [doc] |

### 2j. cache (`vod/input/read_cache.c` 170, `frames_source_cache.c` 109, `frames_source_memory.c` 76, + LRU to build)

| function | contract | gotcha |
|---|---|---|
| `read_cache.c:7` init / `:16` allocate-buffer-slots | Ring of N buffers (`MIN_BUFFER_COUNT 2`) tagged `[start_offset,end_offset)` | `BUFFER_SIZE 188*16*32` for TS; fMP4 path sizes from frame table |
| `read_cache.c:49` `read_cache_get_from_cache` | Serve `[offset,offset+size)` from whichever slot contains it; else issue read | Look-behind hint for audio-first interleave [doc §3-Stage 5] |
| `read_cache.c:138` disable-buffer-reuse / `:144` get-read-buffer / `:158` read-completed | Buffer lifecycle across `VOD_AGAIN` resumes | In Go: plain `io.ReaderAt` reads; no AGAIN state machine needed |
| `frames_source_cache.c:5/32/40/59/89/97` init/set-slot/start-frame/read/disable/skip | File-backed `frames_source_t`: `start_frame` positions by `frame.offset`, `read` returns `VOD_AGAIN` when short | MP4 frames flow through here [doc] |
| `frames_source_memory.c:11/31/36/47/59/64` same six | Buffer-backed `frames_source_t`: views, never AGAIN | MKV frames flow through here (offsets are pointers) [doc] |
| (to build) metadata LRU | `map[key]MediaSet-parsed`, key = md5(host+path), second request skips all parsing | [doc §3-Stage 2]; any LRU is fine |

---

## 3. Dependency order (DAG) + Go interface boundaries

### 3a. DAG

```
                        ┌──────── media ────────┐
                        │ Frame/MediaInfo/Track │
                        │ Set, flags, frames_   │
                        │ source, segment_writer│
                        └───────────┬───────────┘
        ┌───────────────┼───────────┼───────────────┐
        ▼               ▼           ▼               ▼
      ebml            codec      segment          cache
   (VInt+spec     (avcC/hvcC/  (counts,       (read-cache,
    parser)       ASC, names)   ranges,         frame-srcs,
        │                       durations)      metadata LRU)
        ▼               │           │               │
       mkv ◄────────────┘           │               │
   (layout,tracks,                  │               │
    cues,clusters)    ┌─────────────┘               │
                      ▼                             │
              ┌────── mp4 ──────┐                    │
              │ demux + moof/   │                    │
              │ mdat + initseg  │◄───────────────────┘
              └───────┬─────────┘   (frame bytes via ReaderAt)
                      ▼
        ┌─────────────┴─────────────┐
        ▼                           ▼
       hls                         dash
  (m3u8, fMP4 segs;            (MPD, same frag
   WebVTT segs M2;               writer; WebM M3)
   TS M4)
        └─────────────┬─────────────┘
                      ▼
                    httpx
           (URL grammar, RequestDesc,
            handlers wiring all above)
```

Parallel workstreams (acyclic; nothing in a later tier starts until its
dependencies' *interfaces*, not implementations, freeze):

- **W1 `media` first, alone.** Frame/MediaInfo/MediaTrack/format-flags/frames-source/segment-writer types. Everything imports it. Unblocks all.
- **W2a `ebml` + W2b `codec` + W2c `segment` + W2d `cache`, in parallel** once W1 types exist. No interdependencies (segment needs only `media`; codec needs `media`; cache needs `media`).
- **W3 `mkv`** after W1+W2a(+W2b for extra-data policy). Cues-seeking (M2 scope) can land after basic cluster walk.
- **W4 `mp4`** after W1+W2b(+W2d). Demuxer (M2 per CONTEXT) and moof/mdat/init writers (needed M1 for HLS-fMP4 — build writers first, demuxer second).
- **W5a `hls` (m3u8 + fMP4 segs) + W5b `dash` (MPD + frag header)** in parallel after W4 writers + W2c. Both consume `segment_durations_t` and the fragment writer; neither imports the other.
- **W6 `httpx`** after W3+W4+W5 interfaces. Router + RequestDesc table + handlers.
- **Later: WebVTT (M2) needs only `media`; WebM writer (M3) needs `media`+`ebml`; TS (M4) needs `media`+`hls`.**

M1 package checklist from the brief — all named in the DAG: mkv ✓ mp4 ✓
(writers M1, demuxer M2) ebml ✓ codec ✓ segment ✓ media ✓ dash ✓ (MPD M3,
fragment header shared M1) hls ✓ httpx ✓ cache ✓.

### 3b. Go interface boundaries (consistent with CONTEXT.md §9 + §3-Stage 0)

```go
// ---- media: data model (from media_format.h:231-276, media_set.h) ----
type MediaType uint32 // Video=0, Audio=1, Subtitle=2
type Frame struct {
    Offset    uint64 // file offset (MP4) or buffer id+off (MKV: resolve via MemorySource)
    Size      uint32
    KeyFrame  bool
    Duration  uint32 // in track timescale
    PTSDelay  int32  // normalized non-negative; signed only inside trun v1 write
}
type VideoInfo struct {
    Width, Height uint16; NalLengthSize uint32
    InitialPTSDelay, KeyFrameBitrate uint32; TransferCharacteristics uint8
}
type AudioInfo struct {
    ObjectTypeID uint8; Channels uint16; ChannelLayout uint64
    BitsPerSample, PacketSize uint16; SampleRate uint32
}
type Track struct {
    Info      MediaInfo // MediaType, Format4CC, TrackID, Timescale, CodecID,
                        // ExtraData, Bitrate, DurationMs, MinFrameDuration, CodecDelay...
    Index     uint32
    Frames    []Frame
    KeyCount  uint32
    TotalSize uint64; TotalDuration uint64
    FirstTimeOffset uint64
    RawStsd   []byte // mp4 only, SAVE_RAW_ATOMS (nil for MKV)
}
type MediaSet struct {
    Clips []Clip; Sequences int // v1: 1 clip, 1 sequence; keep shape for ABR later
    Tracks []*Track
    SegmentStartMs, SegmentDurationMs uint64
}

// ---- media: demuxer interface (mirrors media_format_t, media_format.h:349-400) ----
type ParseType uint32 // bitmask: FramesDuration|PTS Delay|Size|Offset|IsKey|...|SaveRawAtoms
type Range struct{ Start, End uint64; Timescale uint32 } // ms window for segments
type Demuxer interface {
    Identify(head []byte) bool
    ReadMetadata(ctx context.Context, src ReaderAt, need uint64) (parts [][]byte, next ReadReq, done bool, err error)
    ParseMetadata(parts [][]byte, p ParseParams) (*MediaSet, error)
    ReadFrames(ctx context.Context, base *MediaSet, p ParseParams, seg *segment.Config,
        data []byte, req *ReadReq) (tracks []*Track, next ReadReq, again bool, err error)
}
type ReadReq struct{ Offset uint64; Size uint64 } // replaces VOD_AGAIN plumbing

// ---- segment: inputs (from segmenter.h API) ----
type Config struct {
    SegmentDurationMs uint64 // [500,600000]
    AlignToKeyFrames  bool   // v1: false (measured default) [doc]
    CountMode         int    // LastShort|LastLong|LastRounded
    DurationsMode     int    // Estimate|Accurate
}
func SegmentCount(c Config, totalMs uint64) uint32
func StartEndRanges(c Config, segIdx uint32, totalMs uint64, keys []KeySpan) []Range
func DurationsEstimate(c Config, totalMs uint64, segCount uint32) []SegSpan
func DurationsAccurate(c Config, tracks []*Track) []SegSpan  // timescale = track timescale

// ---- cache: frame reader abstraction (from frames_source.h) ----
type FrameReader interface {
    StartFrame(f Frame) error
    Read() (buf []byte, done bool, err error) // err==ErrNeedMore replaced by plain ReaderAt reads
    Skip(n int)
}
// FileFrames (frames_source_cache.c) backed by io.ReaderAt; MemFrames
// (frames_source_memory.c) backed by the parsed buffer. Plus:
//   type MetaCache struct{ Get(host, path string) (*MediaSet, bool); Put(...) }

// ---- mp4/dash/hls: segment writer abstraction (from common.h:350 segment_writer_t) ----
type Writer struct {
    WriteTail func([]byte) error // bytes (encryption wraps this later)
    WriteHead func([]byte) error
}
func BuildFragmentHeader(set *MediaSet, segIdx uint32, w *Writer) (moof []byte, mdatSize uint64, err error)
func StreamFrames(r FrameReader, tracks []*Track, w *Writer) error
// HLS simulate-for-size = same funcs with a counting Writer [doc].

// ---- httpx: request descriptor (from §3-Stage 0 + hls.c:1006/dash.c:450 tables) ----
type RequestDesc struct {
    Flags      uint32 // SingleTrack | SingleTrackPerMediaType | ...
    Parse      ParseType
    Class      uint32 // Manifest | Segment | Other
    CodecsMask uint64
    Timescale  uint32 // 90000; WebVTT segs use 1000
    HandleMeta func(*Ctx) (body []byte, contentType string, err error)
    InitFrames func(*Ctx, *Writer) (FrameProc, error)
}
```

---

## 4. Fidelity contract

**Methodology note:** CONTEXT.md + tests/ assert *structural/timing* fidelity
via independent re-parsing (verifier has its own MP4/TS parsers), not byte
diffs — "No differential byte-compare yet" (tests/README Known gaps). So
"BYTE-IDENTICAL" below means *evidence-backed byte templates in code/tests*,
and everything else is graded by the listed checks.

### 4a. Must be byte-identical (static templates / verbatim reuse in code)

| artifact | bytes | evidence |
|---|---|---|
| DASH `styp` v1/v2 | 28B `iso6…` / 24B `msdh/msix`, static blobs | `dash_packager.c:264-282` (pasted in §2g) |
| `sidx`/`sidx64` field order + values | ref_ID 1, timescale 90000, first_offset 0, refcount 1, `size=moof+mdat`, SAP `0x90000000` | `dash_packager.c:1682-1723` + §5.1 template [doc] |
| `mfhd` (`sequence_number == segment_index`), `tfhd` field order (flags, track_ID, [sdi]), `tfdt` v0/v1 layouts | as coded | `mp4_fragment.c:9-64` (verified above) |
| `trun` flags `0xF01` video / `0x301` audio; key→`0`, non-key→`0x00010000`; `data_offset = moof_size + 8` | as coded | `mp4_fragment.h:10-11`, `mp4_fragment.c:83-160` |
| Init-segment `stsd` for MP4 sources with `SAVE_RAW_ATOMS` | source bytes verbatim (sinf stripped, 4CC restored) | `mp4_parser.c:3105,3145` [doc §5.2] |
| TS PAT (21B, CRC `0x3690e23d`, `0xFF` pad) + PMT 34B prefix w/ `'ID3 '` program descriptor; stream-type bytes (`0x1b/0x06/0x0f/0x03/0x81/0x82/0x15/...`); MPEG-2 CRC-32 (`0x04C11DB7`, init `0xFFFFFFFF`) | as coded | `mpegts_encoder_filter.c` + [doc §4.6]; verifier asserts PAT/PMT presence per segment |
| TS PES header shape (PCR 6B + `00 00 01 E0` + back-patched length + 5B PTS/DTS w/ marker bits; audio PTS-only) | as coded | [doc §4.6] |
| URL filename grammar (`seg-<N+1>-v1-a1.ts`, `index-…m3u8`, `init-…mp4`, `fragment-…m4s`, `-x3` suffix, `c<N>-`/`i<N>-` infixes) | exact strings | `manifest_utils.c:352`, `m3u8_builder.c:118`, `dash_packager.c:338-355` [doc] |
| m3u8 tag order + `#EXTINF` float-free `%u.%03u` + `FRAME-RATE %u.%03u` | exact | `m3u8_builder.c:11-14,89` [doc §4.4] |
| MPD `timescale="1000"`, no `presentationTimeOffset`, `frameRate` GCD form, profiles string | exact | `dash_packager.c:150-183,635-653` [doc §5.3] |
| WebVTT `X-TIMESTAMP-MAP` + 10B minimum segment pad | exact behavior | `webvtt_builder.c:154` [doc §8.1] |

### 4b. Must match structurally/timing-wise (verifier checks, tests/README)

DTS continuity (gap fatal, pre-roll overlap tolerated); video PTS-span vs
decode span; monotonic DTS; A/V per-second coverage; manifest-vs-served
consistency (every advertised segment exists — the check that caught the MKV
bug); fragment-span vs declared duration (`EXTINF`, `S@d`); `mdat size == Σ
samples`; `sidx size == moof+mdat`; `data_offset == moof_size + 8`; empty
sample tables in init; TS CC-continuity + 16-align; timescale normalization to
90000 before any cross-track comparison.

### 4c. May legitimately differ

`mvhd` timescale/duration (informational only — empty tables); `mdhd` language
(`"und"`, source language dropped); init `ftyp` brand set for synthesized (non-MP4-source) segments; `AudioChannelConfiguration value="1"` (hardcoded upstream); redundant-track pruning within 4096 bps; `TARGETDURATION` ceiling effects; gzip/chunked framing; `Server`/`ETag` headers; cache `max-age` values.

### 4d. Unproven — must be measured (no byte-equality established)

- Exact `moov` box order/optional boxes in synthesized init segments beyond stsd (no byte-compare exists yet).
- Multi-`trun` split points (interleave run boundaries are an implementation choice; only Σ-sizes and offsets are asserted).
- `trex` defaults interplay with players (all-zero trex + full trun is what ships; players accept, but no byte oracle).
- WebM init/fragment bytes (verifier has no EBML timing parser — SKIPPED upstream).
- Subtitle cue timing (served but timing-unverified upstream).
- `tfdt`/`tfdt64` threshold behavior at exactly `UINT_MAX`.
- Anything about MKV *input* bytes: the shipped reference 404s MKV, so no oracle exists; MKV-enabled build is the only reference and is itself buggy (§5).

---

## 5. Deviations (deliberately NOT copying the reference)

1. **MKV last-GOP duration estimate** (`mkv_format.c:1330-1369`). `result =
   max_timecode + total_frames_duration/(frame_count-laces)*laces`, with the
   accumulation loop excluding the last pending frame. Measured 0.99 s vs true
   ~33 ms → last fragment 4.96 s instead of 4.00 s, advertised-but-missing 4th
   segment (404), A/V end mismatch ~0.93 s (tests/README 1b, CONTEXT §2.1).
   **Replace with:** next cluster's timecode when a further cluster exists,
   else the track's `default_duration` (already parsed into
   `min_frame_duration`, `mkv_format.c:729-734` context). Gate with checks 6+7
   (advertised-vs-served, span-vs-EXTINF).
2. **`elst` error paths that log-but-continue** (`mp4_parser.c:418-421`,
   `:442-444`, `:458-461` region — `entries > 2`, two-entries-without-empty,
   negative-non-`-1` time all `vod_log_error` then fall through to `VOD_OK`).
   The code *says* "unsupported edit" and succeeds anyway, leaving
   `empty_duration`/`start_time` half-set. **Fail closed** (`VOD_BAD_DATA`) or
   explicitly ignore-and-document; never warn-and-apply. (Found by reading
   code; CONTEXT does not mention it.)
3. **MKV `TimecodeScale == 0` rejection** (`mkv_format.c:729-734` per [doc
   §2.1]). Spec default is 1,000,000 ns. Reference fails the file; **apply the
   default** (log a warning). Divergence is safe: reference 404s such files,
   so no oracle output changes.
4. **`AudioChannelConfiguration value="1"` hardcoded** (`dash_packager.c:675`
   context + `TODO` in source [doc §5.3]). **Emit the real channel count**
   from `media_info.u.audio.channels`.
5. **Video reference track = `last`, audio/subtitle = `first`** in MPD
   adaptation sets ([doc §5.3], "explicit compatibility hack"). Re-examine:
   keep only if a player needs it; otherwise use `first` uniformly and let the
   verifier confirm.
6. **MP4 `offset` vs MKV pointer conflation.** In C both live in
   `input_frame_t.offset`; in Go use distinct types (`FileOffset uint64` vs
   buffer-view reader) so the two `FrameReader` impls cannot be mixed up.
7. **`rescale_time` rounding** (`media_format.h`: `(t*ns + cs/2)/cs`). Keep the
   formula (timing checks assume it) but property-test the `uint64` overflow
   boundary the C never hits in practice (t≈2^64/nscale).
8. **Track-spec `-x3` suffix** ([doc §5.3], `TODO: remove after deployment`).
   Keep for URL compat now; flag for removal — do not extend the hack to new
   URL forms.

## 6. Uncertainties (could not verify / needs measurement)

1. `mkv_defs.c` codec table is only 25 lines — confirm it covers all of
   Table [doc §2.1] (VP8? DTS?); several rows may live in `mkv_format.c`
   itself (`grep CodecID` follow-up needed).
2. `mp4_parser.c:715` "TODO: support negative offsets" sits in the elst
   *apply* path (not the parse path verified above) — behavior of negative
   `start_time` on frame windows is unconfirmed; needs a crafted `elst` test file.
3. `mp4_parser.c:24` "TODO: use iterators…" — the stts full-walk duplicates
   iterator logic; port should use one walk, but equivalence with the
   duplicated code needs a fuzz diff on `stts` edge cases (empty runs,
   zero-duration entries).
4. `hds_fragment.c:36-37` redefines trun-size macros independently of
   `mp4_fragment.h` — irrelevant (SKIP), noted only so nobody "unifies" them.
5. `vod/cli/` and `vod/test/` directories were not inventoried (build/test
   utilities, not shipped code) — confirm nothing in `config` references them
   for the Go build.
6. Exact `moov` child order emitted by `mp4_init_segment_write` (`:754-910`)
   was read but not transcribed box-by-box; transcribing it is a W4 writer task
   with a byte-diff against the reference init segment as acceptance.
7. `ngx_http_vod_hls.c:543` says iframe playlists are rejected for fMP4 — so
   HLS-fMP4 has no iframe playlist by construction; don't plan one for M1.
8. `frame_list_part_t.clip_to` + `clip_from_frame_offset` multi-clip fields
   are dead weight for single-file VOD but kept in the Go structs per §8.3 —
   verify they stay zero in v1 with an assertion, not just convention.
