// HLS iframe playlist data: the served tracks, the TS simulation points
// and the header target duration.
//
// Engine side of ngx_http_vod_hls_handle_iframe_playlist
// (reference/nginx-vod-module/ngx_http_vod_hls.c:504-571) with
// m3u8_builder_build_iframe_playlist (vod/hls/m3u8_builder.c:223-340):
// the estimate-path segment grid over the served tracks (align_to_key_frames
// is off under this server's config, so the accurate path is dead —
// m3u8_builder.c:259), simulated by internal/mpegts, rendered by
// internal/hls. Byte rendering lives in internal/hls (which this package
// cannot import: hls imports httpx), so this file stops at the simulation
// points and the server wires them into the builder.
package httpx

import (
	"errors"

	"github.com/kownip/vod/internal/media"
	"github.com/kownip/vod/internal/mpegts"
)

// IframePlaylist runs the iframe simulation for the request: filtered +
// rescaled tracks, the per-request segment grid, and one point per video
// keyframe. It returns the served tracks (for the container gate and the
// playlist's track spec), the simulation points, and the header target
// duration in seconds (vod_div_ceil(max_segment_duration, 1000),
// m3u8_builder.c:1551-1555).
func (e *Engine) IframePlaylist(route *Route, asset *Asset) ([]media.Track, []mpegts.IframePoint, uint32, error) {
	tracks, err := e.ServeTracks(route, asset)
	if err != nil {
		return nil, nil, 0, err
	}
	durs, err := e.ManifestDurationsForTracksAligned(asset, tracks)
	if err != nil {
		return nil, nil, 0, err
	}
	simTracks := make([]mpegts.SimTrack, len(tracks))
	for i := range tracks {
		simTracks[i] = mpegts.SimTrack{
			MediaType: tracks[i].MediaInfo.MediaType,
			CodecID:   tracks[i].MediaInfo.CodecID,
			ExtraData: tracks[i].MediaInfo.ExtraData,
			Frames:    tracks[i].Frames,
			Base:      tracks[i].FirstFrameTimeOffset,
			ClipFrom:  int64(tracks[i].ClipFromFrameOffset),
		}
	}
	segs := make([]mpegts.SimSegment, len(durs.Items))
	for i, it := range durs.Items {
		segs[i] = mpegts.SimSegment{Index: it.SegmentIndex, Repeat: it.RepeatCount, Duration: it.Duration}
	}
	points, err := mpegts.SimulateIframes(simTracks, segs, durs.Timescale, iframeVideoDurationMillis(tracks))
	if err != nil {
		if errors.Is(err, mpegts.ErrSimulationUnsupported) {
			return nil, nil, 0, BadRequest("%s", err.Error())
		}
		return nil, nil, 0, err
	}
	target := (e.segConf.MaxSegmentDuration + 999) / 1000
	return tracks, points, target, nil
}

// iframeVideoDurationMillis ports the video_duration ruler kept by
// hls_muxer_init_base (vod/hls/hls_muxer.c:340-362): the max video track
// duration in ms. media_set.timing.durations is NULL for a single file, so
// the timing.total_duration override (hls_muxer.c:406-410) is dead here and
// the MDP_MAX video duration stands — measured: the trailing keyframe of
// avc_aac.mp4 runs 11.000 -> 12.000 (video extent), not 12.021 (audio).
func iframeVideoDurationMillis(tracks []media.Track) uint32 {
	var max uint64
	for i := range tracks {
		if tracks[i].MediaInfo.MediaType != media.MediaTypeVideo {
			continue
		}
		ms := uint64(media.RescaleTime(
			tracks[i].TotalFramesDuration,
			tracks[i].MediaInfo.Timescale, 1000))
		if ms > max {
			max = ms
		}
	}
	return uint32(max)
}
