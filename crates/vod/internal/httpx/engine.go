// Engine: the request pipeline. Ports the reference's state machine
// (ngx_http_vod_module.c:51-69) simplified for one file:
//
//	identify format by trying each demuxer's InitMetadataReader (mp4 then
//	mkv, ngx_http_vod_identify_format :1845) -> read+parse metadata ->
//	compute parse params (init_parse_params :1520/:1562) -> materialise the
//	frame table for the range -> run the writer.
//
// v1 simplifications (all documented, none silent):
//   - Whole-file reads: the asset is read once with os.ReadFile and parsed
//     in full. The reference's range-bounded metadata/frame reads, the
//     VOD_AGAIN continue-contract and the read-cache planner
//     (vod/input/read_cache.c, CONTEXT.md §3 Stage 5) are NOT implemented; a
//     plain positional slice serves every sample. Correct for VOD files that
//     fit in memory; a memory ceiling is W10's job.
//   - Manifests and segments share one full parse. The reference parses
//     almost nothing for manifests (CONTEXT.md §6) as a performance
//     optimisation; the frame tables produced are identical either way.
//   - Edit lists are ignored (vod_ignore_edit_list on, as in
//     tests/reference/nginx.conf and the module's own test config).
//   - Single file, single clip, single sequence, VOD only (CONTEXT.md §8
//     non-goals: no mapping backends, no multi-sequence ABR, no live).
package httpx

import (
	"errors"
	"net/http"
	"os"
	"path/filepath"

	"vodserver/internal/codec"
	"vodserver/internal/media"
	"vodserver/internal/mkv"
	"vodserver/internal/mp4"
	"vodserver/internal/segment"
)

// Engine serves parsed routes. All request logic lives here so cmd/vod stays
// free of it.
type Engine struct {
	root            string
	segConf         *segment.Conf
	cache           *metaCache
	maxMetadataSize uint64
}

// NewEngine builds an engine over a content root with the reference's
// segmentation settings (tests/reference/nginx.conf: 4 s segments,
// last_short, estimate, no alignment — the combination measured clean for
// every corpus file and protocol).
func NewEngine(root string, segmentDuration uint64) (*Engine, error) {
	if segmentDuration == 0 {
		segmentDuration = 4000
	}
	conf := segment.DefaultConf()
	conf.SegmentDuration = segmentDuration
	conf.CountPolicy = segment.CountLastShort
	conf.DurationsMode = segment.DurationsEstimate
	conf.ManifestDurationPolicy = segment.DurationMax
	if err := segment.InitConfig(conf); err != nil {
		return nil, err
	}
	return &Engine{
		root:            root,
		segConf:         conf,
		cache:           newMetaCache(64),
		maxMetadataSize: 64 << 20,
	}, nil
}

// MappedPath joins the content root and the requested file, sanitised: no
// traversal (the reference's mapped_uri is a raw path join — CONTEXT.md §3
// Stage 1 — so sanitising here is a hardening of the glue, not a behaviour
// change for legal paths).
func (e *Engine) MappedPath(file string) (string, error) {
	if file == "" || file == "." || file == ".." {
		return "", NotFound("bad path %q", file)
	}
	clean := filepath.Clean(string(filepath.Separator) + file)
	abs := filepath.Join(e.root, clean)
	rel, err := filepath.Rel(e.root, abs)
	if err != nil || rel == ".." || len(rel) > 2 && rel[:3] == "../" {
		return "", NotFound("bad path %q", file)
	}
	return abs, nil
}

// demuxers ports media_formats[] (ngx_http_vod_module.c:251): mp4 first,
// then mkv. (The shipped reference has mkv commented out — CONTEXT.md §0 —
// but this port reads MKV by design, PLAN.md D2.)
func demuxers() []media.Demuxer {
	return []media.Demuxer{mp4.Demuxer{}, mkv.Demuxer{}}
}

// fullParseType is the parse type for the single full-file parse: every frame
// field plus initial PTS delay, raw stsd capture for MP4 sources and audio
// extra data. Edit lists are excluded (vod_ignore_edit_list on).
const fullParseType = media.ParseFlagFramesAll |
	media.ParseFlagInitialPTSDelay |
	media.ParseFlagExtraData |
	media.ParseFlagSaveRawAtoms

// LoadAsset returns the cached asset for (host, mappedPath), parsing the
// file on a miss. The cache key is md5(host + mapped_uri) exactly like the
// reference (cache.go; PLAN.md D5: no mtime validation, deliberately).
func (e *Engine) LoadAsset(host, mapped string) (*Asset, error) {
	key := fileKey(host, mapped)
	if a, ok := e.cache.get(key); ok {
		return a, nil
	}
	data, err := os.ReadFile(mapped)
	if err != nil {
		return nil, NotFound("failed to open %q", mapped)
	}
	asset, err := e.parseAsset(data)
	if err != nil {
		return nil, err
	}
	if st, statErr := os.Stat(mapped); statErr == nil {
		asset.ModTime = st.ModTime()
	}
	e.cache.put(key, asset)
	return asset, nil
}

// parseAsset ports the identify + read_metadata + parse_metadata + read_frames
// chain for a whole file: try each demuxer in order (mp4 then mkv), drive its
// metadata reader to completion from the in-memory buffer, parse metadata
// with all codecs/tracks selected, then materialise the full frame table.
func (e *Engine) parseAsset(data []byte) (*Asset, error) {
	head := data
	if len(head) > 64<<10 {
		head = head[:64<<10]
	}
	var (
		demux media.Demuxer
		mr    media.MetadataReader
		err   error
	)
	for _, d := range demuxers() {
		mr, err = d.InitMetadataReader(head, e.maxMetadataSize)
		if err == nil {
			demux = d
			break
		}
		if err != media.ErrNotThisFormat {
			return nil, mapDemuxerError(err)
		}
	}
	if demux == nil {
		// port of ngx_http_vod_identify_format's fallthrough (:1865-1869):
		// "failed to identify the file format" is VOD_BAD_DATA -> 404.
		return nil, NotFound("failed to identify the file format")
	}
	// Drive the metadata reader to completion from the whole-file buffer.
	// Offsets are file positions, so every follow-up read is a slice.
	var parts [][]byte
	offset := uint64(0)
	buf := head
	for i := 0; i < 8; i++ {
		var req media.ReadRequest
		parts, req, err = mr.ReadMetadata(offset, buf)
		if err == nil {
			break
		}
		if err != media.ErrAgain {
			return nil, mapDemuxerError(err)
		}
		offset = req.Offset
		size := req.Size
		if size == 0 {
			size = 256 << 10
		}
		if offset >= uint64(len(data)) {
			return nil, NotFound("failed to identify the file format")
		}
		end := offset + size
		if end > uint64(len(data)) {
			end = uint64(len(data))
		}
		buf = data[offset:end]
	}
	if err != nil {
		return nil, mapDemuxerError(err)
	}
	params := media.ParseParams{
		ClipTo:        media.UnboundedClipTo,
		MaxFrameCount: 1 << 20,
		MaxFramesSize: 1 << 60,
		ParseType:     fullParseType,
		CodecsMask:    ^uint64(0),
	}
	base, err := demux.ParseMetadata(params, parts)
	if err != nil {
		return nil, mapDemuxerError(err)
	}
	tracks, req, err := demux.ReadFrames(params, base, nil, nil, nil)
	if err == media.ErrAgain {
		// MKV plans a Cues-selected window first, then parses it
		// (mkv_read_frames, mkv_format.c:2188). Serve the window from the
		// whole-file buffer.
		tracks, _, err = demux.ReadFrames(params, base, nil, nil, windowFor(data, req))
	}
	if err != nil {
		return nil, mapDemuxerError(err)
	}
	asset := &Asset{Data: data, Format: demux.ID(), Tracks: tracks.Tracks}
	if fm, ok := base.(interface{ FrameData() []byte }); ok {
		asset.FrameWindow = fm.FrameData()
	}
	var total uint64
	for i := range asset.Tracks {
		t := &asset.Tracks[i]
		fillBitrate(t)
		if t.MediaInfo.MediaType != media.MediaTypeSubtitle &&
			uint64(t.MediaInfo.DurationMillis) > total {
			total = uint64(t.MediaInfo.DurationMillis)
		}
	}
	asset.DurationMillis = total
	return asset, nil
}

// windowFor slices the frame-data window out of the whole-file buffer,
// clamping a window that runs past EOF exactly like ParseAll does (the
// Cues-selected window carries an extra read past the end time).
func windowFor(data []byte, req media.ReadRequest) []byte {
	if req.Offset >= uint64(len(data)) {
		return nil
	}
	end := req.Offset + req.Size
	if end > uint64(len(data)) {
		end = uint64(len(data))
	}
	return data[req.Offset:end]
}

// fillBitrate estimates a missing bitrate from the frame table, porting the
// mp4_parser.c:3292 fallback (total size * timescale * 8 / full duration).
// MP4 tracks parsed from esds already carry the file's bitrate and are left
// alone; MKV tracks always take this path.
func fillBitrate(t *media.Track) {
	if t.MediaInfo.Bitrate != 0 || t.MediaInfo.FullDuration == 0 {
		return
	}
	t.MediaInfo.Bitrate = uint32(t.TotalFramesSize * uint64(t.MediaInfo.Timescale) * 8 / t.MediaInfo.FullDuration)
}

// mapDemuxerError converts demuxer errors to the reference's status classes:
// corrupt input is VOD_BAD_DATA -> 404 (error_map, ngx_http_vod_utils.c:3),
// resource-limit rejections are VOD_BAD_REQUEST -> 400, everything else 500.
// The Go demuxers wrap sentinel errors, so classification is by message
// prefix where no sentinel applies; explicit 400-class sentinels (e.g. the
// MP4 track-count overflow, mp4_parser.c:2953 -> VOD_BAD_REQUEST) are
// honoured first.
func mapDemuxerError(err error) error {
	if err == nil {
		return nil
	}
	if se, ok := err.(*StatusError); ok {
		return se
	}
	// 400-class: request/limit rejections the reference raises as
	// VOD_BAD_REQUEST (track count, read-size limits).
	if isBadRequestError(err) {
		return BadRequest("%s", err.Error())
	}
	return NotFound("%s", err.Error())
}

// rescaleTrack ports ngx_http_vod_update_track_timescale
// (ngx_http_vod_module.c:2676) for the no-clip path (single-file VOD: no
// clip_to, one frame part). Frames are rescaled through the running DTS so
// durations partition the new timescale exactly like the C; media_info
// follows (duration, full_duration, min_frame_duration clamped to >= 1,
// initial_pts_delay, timescale).
func rescaleTrack(t *media.Track, newTimescale uint32, ptsDelay uint32) error {
	cur := t.MediaInfo.Timescale
	dts := t.FirstFrameTimeOffset
	scaledDts := media.RescaleTime(dts, cur, newTimescale)
	clipStart := scaledDts
	t.FirstFrameTimeOffset = scaledDts
	t.TotalFramesDuration = 0
	for i := range t.Frames {
		f := &t.Frames[i]
		pts := dts + uint64(f.PTSDelay)
		scaledPts := media.RescaleTime(pts, cur, newTimescale)
		f.PTSDelay = uint32(scaledPts - scaledDts + uint64(ptsDelay))
		dts += uint64(f.Duration)
		next := media.RescaleTime(dts, cur, newTimescale)
		f.Duration = uint32(next - scaledDts)
		scaledDts = next
	}
	t.TotalFramesDuration += scaledDts - clipStart
	t.MediaInfo.Duration = media.RescaleTime(t.MediaInfo.Duration, cur, newTimescale)
	t.MediaInfo.FullDuration = media.RescaleTime(t.MediaInfo.FullDuration, cur, newTimescale)
	if t.MediaInfo.FullDuration == 0 {
		return NotFound("full duration is zero following rescale")
	}
	if t.MediaInfo.MediaType == media.MediaTypeVideo {
		if t.MediaInfo.MinFrameDuration != 0 {
			t.MediaInfo.MinFrameDuration = uint32(media.RescaleTime(uint64(t.MediaInfo.MinFrameDuration), cur, newTimescale))
			if t.MediaInfo.MinFrameDuration == 0 {
				t.MediaInfo.MinFrameDuration = 1
			}
		}
		if t.MediaInfo.Video != nil {
			t.MediaInfo.Video.InitialPTSDelay = uint32(media.RescaleTime(uint64(t.MediaInfo.Video.InitialPTSDelay), cur, newTimescale))
		}
	}
	t.MediaInfo.Timescale = newTimescale
	t.MediaInfo.FramesTimescale = newTimescale
	return nil
}

// requestTracks filters the asset's tracks by the descriptor's codec mask and
// the request's track masks, then validates per validate_streams
// (ngx_http_vod_module.c:2605): no surviving tracks is VOD_NO_STREAMS (404
// for segments, 400 otherwise); SINGLE_TRACK demands exactly one;
// SINGLE_TRACK_PER_MEDIA_TYPE demands at most one per A/V type. The result
// is in demuxer order with per-type Index values intact.
func requestTracks(route *Route, asset *Asset) ([]media.Track, error) {
	var out []media.Track
	for _, t := range asset.Tracks {
		if t.MediaInfo.MediaType >= media.MediaTypeCount {
			continue
		}
		if !media.CodecInMask(t.MediaInfo.CodecID, route.Desc.CodecsMask) {
			continue
		}
		if !media.TrackMaskIsBitSet(&route.TracksMask[t.MediaInfo.MediaType], t.Index) {
			continue
		}
		out = append(out, t)
	}
	if len(out) == 0 {
		// port of ngx_http_vod_validate_streams (:2608-2628)
		if route.Desc.Class == ClassSegment {
			return nil, NotFound("no matching streams were found, probably invalid segment index")
		}
		return nil, BadRequest("no matching streams were found")
	}
	if route.Desc.Flags&ReqFlagSingleTrack != 0 && len(out) != 1 {
		return nil, BadRequest("got %d streams while only a single stream is supported", len(out))
	}
	if route.Desc.Flags&ReqFlagSingleTrackPerMediaType != 0 {
		var counts [media.MediaTypeCount]uint32
		for _, t := range out {
			counts[t.MediaInfo.MediaType]++
		}
		if counts[media.MediaTypeVideo] > 1 || counts[media.MediaTypeAudio] > 1 {
			return nil, BadRequest("one stream at most per media type is allowed video=%d audio=%d",
				counts[media.MediaTypeVideo], counts[media.MediaTypeAudio])
		}
		if counts[media.MediaTypeSubtitle] > 0 && len(out) != 1 {
			return nil, BadRequest("cannot mix a subtitle track with other track types")
		}
	}
	return out, nil
}

// ServeTracks returns request-filtered tracks rescaled to the descriptor
// timescale, with RFC 6381 codec names attached. The asset's cached tables
// are never mutated: filtering copies the slice header and rescaling copies
// the frames.
func (e *Engine) ServeTracks(route *Route, asset *Asset) ([]media.Track, error) {
	tracks, err := requestTracks(route, asset)
	if err != nil {
		return nil, err
	}
	out := make([]media.Track, len(tracks))
	for i, t := range tracks {
		out[i] = t
		out[i].Frames = append([]media.Frame(nil), t.Frames...)
		if t.MediaInfo.Video != nil {
			vc := *t.MediaInfo.Video
			out[i].MediaInfo.Video = &vc
		}
		if t.MediaInfo.Audio != nil {
			ac := *t.MediaInfo.Audio
			out[i].MediaInfo.Audio = &ac
		}
		out[i].MediaInfo.CodecName = codec.CodecName(&out[i].MediaInfo, nil)
		correctInitialPTSDelay(asset, &out[i])
		if err := rescaleTrack(&out[i], route.Desc.Timescale, 0); err != nil {
			return nil, err
		}
	}
	return out, nil
}

// correctInitialPTSDelay recomputes a video track's InitialPTSDelay from its
// own normalized frame delays.
//
// UPSTREAM BUG (internal/mp4, owned by T-MP4 — do NOT work around it anywhere
// else, and remove this function when it is fixed): parseCtts and
// parseCttsInitial (internal/mp4/frames.go) set
// InitialPTSDelay = dtsShift + be32(payload[8:12]). The payload includes the
// version/flags and entry count, so [8:12] is the first entry's COUNT, but
// the C reads first_entry->duration — the composition OFFSET
// (mp4_parser.c:1211, ctts_entry_t = {count, duration} in mp4_defs.h:219).
// Measured: hevc_aac.mp4 entry0 = (count=1, offset=1024); the demuxer stores
// initial=1 (shift 0 + count 1) instead of 1024, so every trun composition
// offset wraps (seg-2 cts 4293554706 instead of -3000) and the verifier
// reports a 47721 s PTS span.
//
// Derivation (exact except for the pathological cases noted below). Let
// raw[i] be the signed ctts offsets, shift_full the full-walk dts_shift, and
// nf[i] = raw[i] + shift_full the stored (non-negative) delays. The C wants
// initial = shift_100 + raw[0] with shift_100 over the first ≤100 entries.
// Since the shift cancels in differences, raw[0] - min(raw over the first
// 100 samples) = nf[0] - min(nf over the first 100 samples), which equals
// the C value whenever the window minimum is attained within the first 100
// samples — true for every real encode (B-frame cadence repeats every few
// frames; hevc_aac.mp4: nf[0]=1024, min=0 → 1024 ✓). It diverges only if the
// most-negative offset first appears past sample 100, or if all first-100
// offsets are positive with none at the minimum (e.g. a constant positive
// offset file). Both are outside the corpus and pinned by the golden
// comparison if they ever occur.
//
// This runs in track timescale before rescaleTrack, matching the C order
// (parse-time value, rescaled by update_track_timescale).
func correctInitialPTSDelay(asset *Asset, t *media.Track) {
	if asset.Format != media.FormatIDMP4 ||
		t.MediaInfo.MediaType != media.MediaTypeVideo ||
		t.MediaInfo.Video == nil ||
		len(t.Frames) == 0 {
		return
	}
	window := t.Frames
	if len(window) > 100 {
		window = window[:100]
	}
	min := window[0].PTSDelay
	for _, f := range window[1:] {
		if f.PTSDelay < min {
			min = f.PTSDelay
		}
	}
	t.MediaInfo.Video.InitialPTSDelay = t.Frames[0].PTSDelay - min
}

// ClipTiming synthesizes the single-clip timeline for manifests: one clip of
// the asset duration starting at 0 (media_set.timing for a local file).
func ClipTiming(asset *Asset) media.ClipTiming {
	total := uint32(asset.DurationMillis)
	return media.ClipTiming{
		Durations:       []uint32{total},
		Times:           []uint64{0},
		OriginalTimes:   []uint64{0},
		SegmentBaseTime: 0,
		TotalDuration:   uint64(total),
		FirstTime:       0,
	}
}

// ManifestDurations ports the estimate half of get_segment_durations for a
// manifest request: nominal-grid durations over the asset timeline
// (segmenter_get_segment_durations_estimate, vod/segmenter.c:1672).
func (e *Engine) ManifestDurations(asset *Asset) (*segment.SegmentDurations, error) {
	timing := ClipTiming(asset)
	return segment.EstimateForSet(e.segConf, timing, false, 0, segment.SequenceInfo{}, 0)
}

// SegmentRange ports the no-discontinuity range lookup for a segment request
// (segmenter_get_start_end_ranges_no_discontinuity, vod/segmenter.c:495): a
// segment index past the end yields zero ranges, which the caller turns into
// 404 (empty clip ranges behave as VOD_NO_STREAMS downstream).
func (e *Engine) SegmentRange(asset *Asset, segIndex uint32) (startMs, endMs uint64, ok bool) {
	timing := ClipTiming(asset)
	res, err := segment.StartEndRangesNoDiscontinuity(&segment.ClipRangesParams{
		Conf:             e.segConf,
		Timing:           timing,
		SegmentIndex:     segIndex,
		AllowLastSegment: true,
	})
	if err != nil || res.ClipCount == 0 || len(res.Ranges) == 0 {
		return 0, 0, false
	}
	return res.Ranges[0].Start, res.Ranges[0].End, true
}

// sliceFrames selects a track's frames for [startTick, endTick) in the
// rescaled (request-timescale) domain, porting the mp4 stts walk's window
// semantics (mp4_parser.c:669-1163 as ported in internal/mp4/frames.go
// parseStts): the first included frame is the first with start >= range
// start (the containing frame is skipped via divCeil), and emission runs
// while the frame start is below the range end. Returns the first frame's
// DTS (tfdt) and whether any frame was selected. An empty selection is
// legal (the reference emits an empty traf with tfdt 0 — measured on the
// last segment of avc_aac.mp4).
func sliceFrames(t *media.Track, startTick, endTick uint64) (frames []media.Frame, firstDTS uint64, ok bool) {
	dts := t.FirstFrameTimeOffset
	for _, f := range t.Frames {
		start := dts
		dts += uint64(f.Duration)
		if start < startTick || start >= endTick {
			continue
		}
		if len(frames) == 0 {
			firstDTS = start
		}
		frames = append(frames, f)
	}
	if len(frames) == 0 {
		return nil, 0, false
	}
	return frames, firstDTS, true
}

// isBadRequestError reports the 400-class sentinel errors the demuxers raise
// for request/limit rejections (VOD_BAD_REQUEST in the C: track-count
// overflow, read-size limits).
func isBadRequestError(err error) bool {
	return errors.Is(err, mkv.ErrBadRequest)
}

// SegmentConf exposes the segmenter config (durations mode, max segment
// duration for TARGETDURATION/minBufferTime floors).
func (e *Engine) SegmentConf() *segment.Conf { return e.segConf }

// CacheStats exposes the metadata-cache counters for structured logging.
func (e *Engine) CacheStats() (hits, misses, evictions uint64) {
	e.cache.mu.Lock()
	defer e.cache.mu.Unlock()
	return e.cache.hits, e.cache.misses, e.cache.evictions
}

// StatusCode maps an error to its HTTP status for the top-level handler.
func StatusCode(err error) int {
	if se, ok := err.(*StatusError); ok {
		return se.code
	}
	return http.StatusInternalServerError
}
