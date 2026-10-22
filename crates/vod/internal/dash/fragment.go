// DASH fragment parameters: earliest-presentation-time math and the
// single-track FragmentParams builder.
//
// This file ports the fragment-header half of vod/dash/dash_packager.c that
// is not moof bytes: dash_packager_get_earliest_pres_time (:1644) and
// dash_packager_init_sidx_params (:1723). The moof/sidx/styp bytes themselves
// live in internal/mp4 (BuildFragmentHeader), which this package drives for
// the single-track DASH (and HLS-fMP4 single-stream) path.
//
// Inputs are post-timescale-normalisation tracks
// (ngx_http_vod_update_timescale, ngx_http_vod_module.c:2833): timescales,
// frame durations/pts_delays and initial_pts_delay are already in
// DASH_TIMESCALE (90000). Only single-clip VOD is modelled (no
// use_discontinuity branches); multi-clip stays with T6/T8.
package dash

import (
	"github.com/kownip/vod/internal/media"
	"github.com/kownip/vod/internal/mp4"
)

// EarliestPresentationTime ports dash_packager_get_earliest_pres_time
// (vod/dash/dash_packager.c:1644) for single-clip VOD:
//
//	result = (clip_start_time - segment_base_time) * 90 + first_frame_time_offset
//	       [+ first_frame.pts_delay] [- video.initial_pts_delay if version>=1]
//
// clipStartMs is the track's clip_start_time (ms), segBaseMs the media set's
// segment base time (ms, 0 when SEGMENT_BASE_TIME_RELATIVE), and track the
// already-rescaled segment-window track. version is media_set->version: the
// initial_pts_delay compensation applies for version >= 1 (the "TODO: remove
// after deployment" branch, dash_packager.c:1669-1675, is the live behaviour
// and is ported literally).
func EarliestPresentationTime(clipStartMs, segBaseMs uint64, track *media.Track, version uint32) uint64 {
	result := (clipStartMs-segBaseMs)*uint64(media.DASHTimescale/1000) + track.FirstFrameTimeOffset
	if len(track.Frames) > 0 {
		result += uint64(track.Frames[0].PTSDelay)
		if track.MediaInfo.MediaType == media.MediaTypeVideo && version >= 1 && track.MediaInfo.Video != nil {
			result -= uint64(track.MediaInfo.Video.InitialPTSDelay)
		}
	}
	return result
}

// SidxDuration ports the total_frames_duration half of
// dash_packager_init_sidx_params (vod/dash/dash_packager.c:1723): the sum of
// the window tracks' total_frames_duration.
func SidxDuration(tracks []media.Track) uint64 {
	var total uint64
	for i := range tracks {
		total += tracks[i].TotalFramesDuration
	}
	return total
}

// SingleTrackParams builds the mp4.FragmentParams for one DASH fragment
// (one representation): tfhd without sample_description_index, sidx from the
// earliest PRESENTATION time, tfdt from the track's decode time, and trun
// composition offsets rebased by the track's initial pts delay.
func SingleTrackParams(segmentIndex, version uint32, clipStartMs, segBaseMs uint64, track media.Track) mp4.FragmentParams {
	var initial uint32
	if track.MediaInfo.MediaType == media.MediaTypeVideo && track.MediaInfo.Video != nil {
		initial = track.MediaInfo.Video.InitialPTSDelay
	}
	// tfdt is baseMediaDecodeTime: the decode time of the window's first
	// sample, with no composition-offset adjustment (the trun offsets carry
	// that rebase). Empty windows keep 0, as the reference emits.
	var tfdt uint64
	if len(track.Frames) > 0 {
		tfdt = track.FirstFrameTimeOffset
	}
	frames := append([]media.Frame(nil), track.Frames...)
	return mp4.FragmentParams{
		SegmentIndex: segmentIndex,
		Version:      version,
		Tracks: []mp4.FragmentTrack{{
			Info:                track.MediaInfo,
			Frames:              frames,
			FirstFrameIndex:     track.FirstFrameIndex,
			TotalFrameCount:     track.FrameCount,
			TotalFrameSize:      track.TotalFramesSize,
			TotalFramesDuration: track.TotalFramesDuration,

			EarliestPresentationTime: tfdt,
		}},
		SampleDescriptionIndex:   0,
		EarliestPresentationTime: EarliestPresentationTime(clipStartMs, segBaseMs, &track, version),
		InitialPTSDelay:          initial,
	}
}
