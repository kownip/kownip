// Bodies: init-segment and media-fragment assembly over the pipeline.
//
// This is the "run the writer" step: slice each track's frames for the
// segment window, then emit through the verified writer in internal/mp4
// (BuildInitSegment / BuildFragmentHeader / WriteFragment, workstream T4,
// byte-verified against the reference). The selection semantics — which
// tracks, which frames, which tfdt — are pinned here:
//
//   - init: the request's tracks (muxed A/V for HLS, one track for DASH),
//     rescaled to 90 kHz by ServeTracks, with the source's raw stsd verbatim
//     when captured (PARSE_FLAG_SAVE_RAW_ATOMS) or synthesised entries
//     otherwise (handled inside the writer);
//   - HLS segment: multi-track muxer path (moof + mdat, interleaved truns,
//     no styp/sidx), one FragmentTrack per request track;
//   - DASH fragment: single-track path (styp + sidx + moof + mdat, one trun).
package httpx

import (
	"bytes"

	"github.com/kownip/vod/internal/media"
	"github.com/kownip/vod/internal/mp4"
)

// InitMode selects the init-segment flavour. It maps 1:1 onto the writer's
// InitSegmentMode: the HLS EXT-X-MAP init and the DASH init share one builder
// in the reference (ngx_http_vod_hls.c:742 and ngx_http_vod_dash.c:153 both
// call mp4_init_segment_build directly), so Mode selects track scope at the
// call site while the version (media_set->version, from the -x<N> token)
// selects the ftyp brands inside the writer.
type InitMode int

const (
	InitModeHLS InitMode = iota
	InitModeDASH
)

// initMP4Mode maps the request flavour onto the writer's mode. The writer
// documents that Mode selects track scope, not bytes (the ftyp brand follows
// Version alone); passing the right mode keeps the call honest if the writer
// ever distinguishes them.
func initMP4Mode(mode InitMode) mp4.InitSegmentMode {
	if mode == InitModeDASH {
		return mp4.InitModeDASH
	}
	return mp4.InitModeHLSFMP4
}

// initDurationMillis derives the writer's DurationMillis input: the maximum,
// over the INCLUDED tracks only, of the rescaled frame-table duration in ms.
//
// Port of the reference's duration input to mp4_init_segment_build: the
// media set behind a DASH init request holds a single track, so a video-only
// init carries the video duration (avc_aac.mp4: 12000 ms) while the muxed HLS
// init carries the max (12021 ms). Passing the asset-wide max for every
// request overstates single-track durations (measured: mvhd 1081890 ticks
// instead of 1080000). The writer then encodes
// duration = millis * (timescale/1000), i.e. mp4_rescale_millis
// (mp4_init_segment.c:10,775).
// TrackSetDurationMillis is the duration of a set of SERVED tracks: the max over
// them of their frame extent, in milliseconds. It is what a manifest and an init
// segment must report for the tracks in this request - not the asset duration,
// which is the max over ALL tracks and differs for a single-track request
// (measured: video-only DASH on avc_aac.mp4 is 12.000 s while the asset is
// 12.021 s because of the longer audio track).
func TrackSetDurationMillis(tracks []media.Track) uint64 {
	var max uint64
	for i := range tracks {
		ms := uint64(media.RescaleTime(
			tracks[i].TotalFramesDuration,
			tracks[i].MediaInfo.Timescale, 1000))
		if ms > max {
			max = ms
		}
	}
	return max
}

// AVTracks returns the asset's audio and video tracks in demuxer order. It is
// the track set that defines the media timeline: an embedded subtitle
// rendition segments on the same grid (task B1b), and manifests keep the media
// duration when subtitle tracks are also served.
func AVTracks(asset *Asset) []media.Track {
	if asset == nil {
		return nil
	}
	out := make([]media.Track, 0, len(asset.Tracks))
	for i := range asset.Tracks {
		switch asset.Tracks[i].MediaInfo.MediaType {
		case media.MediaTypeVideo, media.MediaTypeAudio:
			out = append(out, asset.Tracks[i])
		}
	}
	return out
}

func initDurationMillis(tracks []media.Track) uint64 {
	var max uint64
	for i := range tracks {
		ms := uint64(media.RescaleTime(
			tracks[i].TotalFramesDuration,
			tracks[i].MediaInfo.Timescale, 1000))
		if ms > max {
			max = ms
		}
	}
	return max
}

// InitBody builds an init segment for the request's tracks via the verified
// writer. Track IDs are i+1 in init order, matching the fragment tfhds.
func (e *Engine) InitBody(mode InitMode, route *Route, asset *Asset) ([]byte, string, error) {
	tracks, err := e.ServeTracks(route, asset)
	if err != nil {
		return nil, "", err
	}
	if route.ClipIndex != invalidClipIndex && route.ClipIndex != 0 {
		return nil, "", BadRequest("invalid clip index")
	}
	body, err := mp4.BuildInitSegment(mp4.InitSegmentParams{
		Tracks:         tracks,
		Version:        route.Version,
		DurationMillis: initDurationMillis(tracks),
		Mode:           initMP4Mode(mode),
	})
	if err != nil {
		return nil, "", err
	}
	return body, FragmentContentType(tracks), nil
}

// fileSampleReader wires a sample reader to serving bytes. Offsets are always
// absolute file positions (MP4 tables resolve them from moov,
// mp4_parser_parse_stco_atom; MKV tables are rebased at parse time, C1 stage
// 2): for a span read base is the span start, so every slice below is
// src[f.Offset-base : ...] — byte-identical to slicing the whole file; for
// retained whole-file sources base is 0. C1 ports the read_cache.c planner
// in this reduced form: the reference reads through a ring of buffers with a
// look-behind hint for interleave order (read_cache_get_from_cache); a single
// VOD segment's samples are near-contiguous, so one span read (interleaved
// gaps included) replaces the ring without an extra syscall per sample.
type fileSampleReader struct {
	src  []byte
	base uint64
}

func (r fileSampleReader) ReadFrame(f *media.Frame) ([]byte, error) {
	if f.Offset < r.base {
		return nil, NotFound("frame at offset %d below span base %d", f.Offset, r.base)
	}
	lo := f.Offset - r.base
	end := lo + uint64(f.Size)
	if end < lo || end > uint64(len(r.src)) {
		return nil, NotFound("frame at offset %d size %d beyond buffer", f.Offset, f.Size)
	}
	return r.src[lo:end], nil
}

// fragmentTrackTiming returns one sliced track's tfdt (baseMediaDecodeTime)
// and its video initial PTS delay.
//
// tfdt is the DECODE time of the fragment's first sample in decode order, so
// it is the window's first DTS and nothing else. It must NOT be adjusted by
// the first sample's composition offset: the trun writer already rebases
// every composition offset by InitialPTSDelay (mp4_fragment.c:138), and
// adding that offset here applies the rebase a second time (G10). The
// adjustment is invisible for zero-reorder streams, whose first sample's
// offset equals the initial one at every boundary; on hevc_aac.mp4 (B-frames,
// initial delay 6000) the I-frame starting each 4 s segment carries offset
// 3000, so the old formula put tfdt 3000 ticks (one frame) early — 357000
// instead of 360000 — repeating the previous segment's last DTS and leaving a
// one-frame hole at the next boundary.
//
// A track with no samples in the window still gets a value here (0), but it
// no longer reaches the wire: multiTrackHeader omits its traf entirely (J2).
func fragmentTrackTiming(t *media.Track, frames []media.Frame, firstDTS uint64) (tfdt uint64, initial uint32) {
	if len(frames) == 0 {
		return 0, 0
	}
	if t.MediaInfo.MediaType == media.MediaTypeVideo && t.MediaInfo.Video != nil {
		initial = t.MediaInfo.Video.InitialPTSDelay
	}
	return firstDTS, initial
}

// fragmentPresentationEPT is the SIDX earliest_presentation_time of one
// sliced track (dash_packager_get_earliest_pres_time,
// dash_packager.c:1645, for a single clip without discontinuity): the first
// sample's decode time plus its composition offset, minus the video initial
// PTS delay, matching the trun's rebased composition offsets. This is a
// presentation time and differs from tfdt whenever the fragment starts on a
// frame whose composition offset is not the stream's initial one (G10:
// hevc_aac.mp4 segment 1 is 357000 here, 360000 as tfdt).
func fragmentPresentationEPT(frames []media.Frame, tfdt uint64, initial uint32) uint64 {
	if len(frames) == 0 {
		return 0
	}
	return tfdt + uint64(frames[0].PTSDelay) - uint64(initial)
}

// hlsSegmentsAligned reports whether the HLS segment bodies for this request
// use the key-frame-aligned grid. It mirrors the container selection the
// server makes for the same request (handleHLSIndex -> hlsContainer ->
// hls.SelectContainerForTracks): /hlsfmp4/ forces fMP4; /hls/ is AUTO and
// selects fMP4 when the first track is a non-AVC video or when any A/V track
// carries a codec MPEG-TS cannot (HEVC video, FLAC audio). DASH fragments are
// always single-track and keep the nominal grid.
//
// The rule is restated here because internal/hls imports this package, so the
// selector cannot be called from here (same reason the codec masks in
// router.go are restated); the server grid test pins the mirror against
// hlsContainer/hls.SelectContainerForTracks over the whole corpus.
func hlsSegmentsAligned(route *Route, tracks []media.Track) bool {
	if route.Proto == ProtoHLSFMP4 {
		return true
	}
	if route.Proto != ProtoHLS || len(tracks) == 0 {
		return false
	}
	first := &tracks[0].MediaInfo
	if first.MediaType == media.MediaTypeVideo && first.CodecID != media.CodecAVC {
		return true
	}
	for i := range tracks {
		mi := &tracks[i].MediaInfo
		if mi.MediaType != media.MediaTypeVideo && mi.MediaType != media.MediaTypeAudio {
			continue
		}
		if !media.CodecInMask(mi.CodecID, hlsSupportedCodecsTS) {
			return true
		}
	}
	return false
}

// FragmentBody slices each track's frames for the segment window and streams
// the fragment through the verified writer. One track takes the single-track
// DASH path (styp+sidx+moof+mdat, one trun); several tracks take the HLS
// muxer path (moof+mdat, interleaved truns) — the same entry point, because
// that is how the reference reuses one writer for HLS-fMP4 and DASH (frozen
// writer API, PLAN.md section 14). The returned body is the exact wire bytes,
// so Content-Length is len(body).
func (e *Engine) FragmentBody(route *Route, asset *Asset) ([]byte, string, error) {
	tracks, err := e.ServeTracks(route, asset)
	if err != nil {
		return nil, "", err
	}
	// fMP4 segments start on a video key frame (aligned grid); every other
	// container keeps the nominal grid the reference emits. The choice must
	// follow the container actually resolved for the request, not the URL:
	// /hls/ serves fMP4 for non-AVC video (HEVC) and for audio codecs TS
	// cannot carry (FLAC), and the media playlist is built on the aligned
	// grid for exactly those sets (handleHLSIndex -> hlsContainer).
	var startMs, endMs uint64
	var ok bool
	if hlsSegmentsAligned(route, tracks) {
		startMs, endMs, ok = e.SegmentRangeAligned(asset, initDurationMillis(tracks), route.SegmentIndex)
	} else {
		startMs, endMs, ok = e.SegmentRange(initDurationMillis(tracks), route.SegmentIndex)
	}
	if !ok {
		// A well-formed but out-of-range segment has no clip ranges; with
		// no frames no tracks survive, which validate_streams reports as
		// VOD_NO_STREAMS (404 for segments).
		return nil, "", NotFound("no matching streams were found, probably invalid segment index")
	}
	startTick := startMs * uint64(route.Desc.Timescale) / 1000
	endTick := endMs * uint64(route.Desc.Timescale) / 1000
	ft := make([]mp4.FragmentTrack, len(tracks))
	// epts holds the per-track SIDX presentation times, kept distinct from
	// tfdt: the writer's single-track path takes its tfdt from the track
	// (decode time) and its sidx value from the params (presentation time).
	epts := make([]uint64, len(tracks))
	initials := make([]uint32, len(tracks))
	for i := range tracks {
		frames, first, firstIndex, _ := sliceFrames(&tracks[i], startTick, endTick)
		tfdt, initial := fragmentTrackTiming(&tracks[i], frames, first)
		epts[i], initials[i] = fragmentPresentationEPT(frames, tfdt, initial), initial
		var size, dur uint64
		for _, f := range frames {
			size += uint64(f.Size)
			dur += uint64(f.Duration)
		}
		ft[i] = mp4.FragmentTrack{
			Info:                tracks[i].MediaInfo,
			Frames:              frames,
			FirstFrameIndex:     firstIndex,
			TotalFrameCount:     uint32(len(frames)),
			TotalFrameSize:      size,
			TotalFramesDuration: dur,
			// per-traf tfdt (the C writes one per traf; tracks differ by A/V
			// start skew). Zero for a track with no samples here, as the
			// reference emits.
			EarliestPresentationTime: tfdt,
		}
	}
	params := mp4.FragmentParams{
		SegmentIndex: route.SegmentIndex,
		Version:      route.Version,
		Tracks:       ft,
		// SampleDescriptionIndex 0 selects the single-stream tfhd form
		// (no sample_description_index field, dash_packager.c:1883 note).
		SampleDescriptionIndex: 0,
		// The muxer path ignores InitialPTSDelay (per-track Info values
		// drive the trun rebasing); the single-track path subtracts it
		// (mp4_fragment.c:138). initials is non-zero only for video.
		InitialPTSDelay: initials[0],
	}
	if len(ft) == 0 {
		return nil, "", NotFound("no matching streams were found, probably invalid segment index")
	}
	// The SIDX earliest-presentation-time is taken from the first track that
	// ACTUALLY HAS FRAMES in this segment (port of the C: "taken from the first
	// clip that actually has frames", CONTEXT.md 5.1). Using track 0 blindly is
	// what put tfdt=0 on the audio traf of a tail segment where video has no
	// samples - a 12s backwards jump that the timing checks caught.
	params.EarliestPresentationTime = 0
	for i := range ft {
		if len(ft[i].Frames) > 0 {
			params.EarliestPresentationTime = epts[i]
			break
		}
	}
	// C1: one span read covers every selected sample (MP4); MKV/WebVTT
	// slice the retained bytes as before.
	groups := make([][]media.Frame, len(ft))
	for i := range ft {
		groups[i] = ft[i].Frames
	}
	src, base, err := e.sampleBuffer(asset, groups)
	if err != nil {
		return nil, "", err
	}
	var buf bytes.Buffer
	sw := &media.SegmentWriter{WriteTail: func(p []byte) error { _, err := buf.Write(p); return err }}
	if err := mp4.WriteFragment(sw, params, fileSampleReader{src: src, base: base}); err != nil {
		return nil, "", err
	}
	return buf.Bytes(), FragmentContentType(tracks), nil
}

// FragmentContentType ports mp4_fragment_get_content_type
// (vod/mp4/mp4_fragment.c:416): video/mp4 when the set has a video track,
// audio/mp4 otherwise.
func FragmentContentType(tracks []media.Track) string {
	for _, t := range tracks {
		if t.MediaInfo.MediaType == media.MediaTypeVideo {
			return "video/mp4"
		}
	}
	return "audio/mp4"
}

// sampleSource returns the buffer frame payloads are sliced from for
// retained-byte assets: the whole file for legacy whole-file assets (MP4
// test callers, MKV absolute offsets index it directly since C1 stage 2).
// ReadAt assets (MP4/MKV, Path set, no retained bytes) never reach here —
// sampleBuffer reads their span from the file.
func sampleSource(asset *Asset) []byte {
	if len(asset.FrameWindow) > 0 {
		return asset.FrameWindow
	}
	return asset.Data
}

// sampleSpan computes the union [minOff, maxEnd) of the selected sample
// byte ranges: the one extent a segment body must read. Interleaved gaps
// stay inside the span (read_cache.c likewise reads through them rather
// than seeking per sample).
func sampleSpan(groups [][]media.Frame) (lo, hi uint64, ok bool) {
	lo = ^uint64(0)
	for _, frames := range groups {
		for _, f := range frames {
			if f.Size == 0 {
				continue
			}
			end := f.Offset + uint64(f.Size)
			if end < f.Offset {
				continue
			}
			if f.Offset < lo {
				lo = f.Offset
			}
			if end > hi {
				hi = end
			}
		}
	}
	if hi <= lo {
		return 0, 0, false
	}
	return lo, hi, true
}

// sampleBuffer returns the bytes covering every selected frame with the
// minimum reads: one span ReadAt through the cache entry's held File (MP4
// stage 1, MKV stage 2 — both record absolute file offsets, so every slice
// below is src[f.Offset-base : ...], byte-identical to slicing the whole
// file), the retained bytes otherwise (legacy whole-file callers, WebVTT side
// files). The returned base is the file offset of src[0] (0 for retained
// whole-file sources). No frames selected (empty traf) needs no bytes and
// returns nil, 0, nil.
//
// The read goes through the SAME File the metadata was parsed from (stage 3):
// the source is never reopened per segment, so an atomic replacement cannot
// produce a hybrid, and N warm segment requests cost no Source.Open. A File
// that reports source.ErrChanged (remote object replaced mid-read) retires the
// entry and fails the request as 503; the next request reparses.
func (e *Engine) sampleBuffer(asset *Asset, groups [][]media.Frame) (src []byte, base uint64, err error) {
	if asset.ID == "" || len(asset.FrameWindow) > 0 || len(asset.Data) > 0 {
		return sampleSource(asset), 0, nil
	}
	lo, hi, ok := sampleSpan(groups)
	if !ok {
		return nil, 0, nil
	}
	if asset.file == nil {
		// Only legacy assets built without a Source handle reach this; a
		// cache-loaded asset always carries its File.
		return nil, 0, NotFound("no source handle for %q", asset.ID)
	}
	buf, err := e.readAt(asset.file, lo, hi-lo, true, 0)
	if err != nil {
		return nil, 0, e.sourceError(asset.ID, err)
	}
	return buf, lo, nil
}
