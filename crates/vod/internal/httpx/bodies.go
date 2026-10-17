// Bodies: init-segment and media-fragment assembly over the pipeline.
// These are the v1 "run the writer" step: slice each track's frames for the
// segment window, then emit through the local fmp4.go builders (pending T4's
// internal/mp4 writer bodies, which take over this path without changing the
// selection semantics pinned here).
package httpx

import "vodserver/internal/media"

// InitBody builds an init segment for the request's tracks: raw source stsd
// verbatim when captured (MP4 sources — byte-identical stsd), synthesized
// entries otherwise. Track IDs are i+1 in init order, matching the fragment
// tfhds.
func (e *Engine) InitBody(mode InitMode, route *Route, asset *Asset) ([]byte, string, error) {
	tracks, err := e.ServeTracks(route, asset)
	if err != nil {
		return nil, "", err
	}
	if route.ClipIndex != invalidClipIndex && route.ClipIndex != 0 {
		return nil, "", BadRequest("invalid clip index")
	}
	raws := make([][]byte, len(tracks))
	for i := range tracks {
		raws[i] = tracks[i].RawStsd
	}
	return BuildInitSegment(mode, tracks, raws, asset.DurationMillis), FragmentContentType(tracks), nil
}

// FragmentBody slices each track's frames for the segment window and
// assembles the fragment: header (styp+sidx+moof for DASH, moof for HLS)
// plus the mdat payload.
func (e *Engine) FragmentBody(dashFrag bool, route *Route, asset *Asset) ([]byte, string, error) {
	tracks, err := e.ServeTracks(route, asset)
	if err != nil {
		return nil, "", err
	}
	startMs, endMs, ok := e.SegmentRange(asset, route.SegmentIndex)
	if !ok {
		// A well-formed but out-of-range segment has no clip ranges; with
		// no frames no tracks survive, which validate_streams reports as
		// VOD_NO_STREAMS (404 for segments).
		return nil, "", NotFound("no matching streams were found, probably invalid segment index")
	}
	startTick := startMs * uint64(route.Desc.Timescale) / 1000
	endTick := endMs * uint64(route.Desc.Timescale) / 1000
	ft := make([]FragTrack, len(tracks))
	for i := range tracks {
		frames, first, _ := sliceFrames(&tracks[i], startTick, endTick)
		ft[i] = FragTrack{Info: &tracks[i].MediaInfo, Frames: frames, FirstDTS: first}
		// tfdt carries the earliest PRESENTATION time, not the first DTS:
		// mp4_muxer writes mp4_muxer_get_earliest_pres_time
		// (mp4_muxer.c:684-688) and dash_packager writes
		// sidx_params.earliest_pres_time (dash_packager.c:1871-1878).
		// For content without composition offsets both coincide with the
		// first DTS; with B-frame reordering they differ by the rebased
		// first cts (hevc_aac.mp4 seg-2: tfdt 357000 for frames starting
		// at dts 360000 — proven by matching sample bytes).
		ft[i].FirstDTS = earliestPresTime(&ft[i])
	}
	sizes := SizeFragment(dashFrag, ft)
	header := BuildFragmentHeader(dashFrag, route.SegmentIndex, ft, sizes)
	body := make([]byte, 0, uint64(len(header))+sizes.MdatSize)
	body = append(body, header...)
	mdatSize := sizes.MdatSize
	body = append(body, byte(mdatSize>>24), byte(mdatSize>>16), byte(mdatSize>>8), byte(mdatSize))
	body = append(body, 'm', 'd', 'a', 't')
	src := sampleSource(asset)
	for i := range ft {
		for _, f := range ft[i].Frames {
			if uint64(len(src)) < f.Offset+uint64(f.Size) {
				return nil, "", NotFound("frame at offset %d size %d beyond buffer", f.Offset, f.Size)
			}
			body = append(body, src[f.Offset:f.Offset+uint64(f.Size)]...)
		}
	}
	return body, FragmentContentType(tracks), nil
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

// sampleSource returns the buffer frame payloads are sliced from: the file
// bytes for MP4 (offsets are file positions), the parsed cluster window for
// MKV (offsets are buffer indexes, mkv_format.c:1836).
func sampleSource(asset *Asset) []byte {
	if len(asset.FrameWindow) > 0 {
		return asset.FrameWindow
	}
	return asset.Data
}
