package segment

import (
	"github.com/kownip/vod/internal/media"
)

// LiveWindow is the snapped [start, end) window plus the clip positions of
// its ends. Ports live_window_start_end_t (vod/segmenter.c:6-14).
type LiveWindow struct {
	StartTime       uint64
	StartClipOffset uint32
	StartClipIndex  uint32
	EndTime         uint64
	EndClipOffset   uint32
	EndClipIndex    uint32
}

// LiveWindowStartEnd ports segmenter_get_live_window_start_end
// (vod/segmenter.c:890).
//
// nowMillis stands in for vod_time(request_context)*1000 so the function
// stays pure and testable. presentationEnd and liveWindowDuration are the
// media set's fields; a non-positive liveWindowDuration counts back from
// the end of the mapping instead of from now, and is returned normalized
// (negated) through newLiveWindowDuration.
func LiveWindowStartEnd(conf *Conf, timing *media.ClipTiming, liveWindowDuration int64, presentationEnd bool, originalUseDiscontinuity bool, seq *SequenceInfo, nowMillis uint64) (LiveWindow, bool, int64, error) {
	var window LiveWindow

	// Validate the configuration for live.
	if conf.BootstrapCount != 0 {
		return window, presentationEnd, liveWindowDuration, ErrBadMapping // bootstrap not supported with live
	}
	if conf.CountPolicy != CountLastShort {
		return window, presentationEnd, liveWindowDuration, ErrBadMapping // policy must be last_short in live
	}

	clipCount := len(timing.Durations)

	// Find the end time.
	endClipIndex := -1
	var endClipOffset uint32
	var endTime uint64
	if liveWindowDuration <= 0 {
		// Set the end time to the end of the last clip.
		endClipIndex = clipCount - 1
		endClipOffset = timing.Durations[endClipIndex]
		endTime = timing.Times[endClipIndex] + uint64(endClipOffset)

		liveWindowDuration = -liveWindowDuration
	} else {
		// Set the end time to current time.
		endTime = nowMillis
		endClipIndex = -1
		endClipOffset = 0
	}

	if !presentationEnd && seq != nil && seq.KeyFrameDurations != nil {
		// Make sure end time does not exceed the last key frame time.
		if seq.LastKeyFrameTime < endTime {
			endTime = seq.LastKeyFrameTime
			endClipIndex = -1
		}
	}

	if endClipIndex < 0 {
		// Find the clip of the end time.
		if endTime <= timing.FirstTime {
			return window, presentationEnd, liveWindowDuration, ErrBadMapping // end before first clip
		}
		for i := clipCount - 1; ; i-- {
			if endTime > timing.Times[i] {
				endClipIndex = i
				break
			}
		}
		if endTime < timing.Times[endClipIndex]+uint64(timing.Durations[endClipIndex]) {
			endClipOffset = uint32(endTime - timing.Times[endClipIndex])
		} else {
			endClipOffset = timing.Durations[endClipIndex]
			endTime = timing.Times[endClipIndex] + uint64(endClipOffset)
		}
	}

	// Snap end to segment boundary.
	if !presentationEnd ||
		endClipIndex < clipCount-1 ||
		endClipOffset < timing.Durations[endClipIndex] {
		presentationEnd = false

		var segmentBaseTime uint64
		if timing.SegmentBaseTime == media.SegmentBaseTimeRelative {
			segmentBaseTime = timing.Times[endClipIndex]
		} else {
			segmentBaseTime = timing.SegmentBaseTime
		}

		endTime = segmentBaseTime +
			((endTime-segmentBaseTime)/conf.SegmentDuration)*conf.SegmentDuration

		if endTime <= timing.Times[endClipIndex] {
			// End slipped to the previous clip.
			if endClipIndex <= 0 {
				return window, presentationEnd, liveWindowDuration, ErrBadMapping // empty window (2)
			}
			endClipIndex--
			endClipOffset = timing.Durations[endClipIndex]
			endTime = timing.Times[endClipIndex] + uint64(endClipOffset)
		} else {
			// Align to key frames.
			if seq != nil && seq.KeyFrameDurations != nil {
				align := &AlignContext{
					Offset:    int64(timing.FirstTime) + seq.FirstKeyFrameOffset,
					Durations: seq.KeyFrameDurations,
				}
				clipEndTime := timing.Times[endClipIndex] + uint64(timing.Durations[endClipIndex])
				endTime = uint64(AlignToKeyFrames(align, int64(endTime), int64(clipEndTime)))
			}
			endClipOffset = uint32(endTime - timing.Times[endClipIndex])
		}
	}

	// Find the start time.
	var startTime uint64
	var startClipOffset uint32
	var startClipIndex int
	if liveWindowDuration == 0 ||
		uint64(liveWindowDuration) >= timing.TotalDuration ||
		(endClipIndex <= 0 && uint64(endClipOffset) < uint64(liveWindowDuration)) {
		startTime = timing.Times[0]
		startClipIndex = 0
		startClipOffset = 0
	} else if uint64(endClipOffset) >= uint64(liveWindowDuration) {
		startTime = endTime - uint64(liveWindowDuration)
		startClipIndex = endClipIndex
		startClipOffset = endClipOffset - uint32(liveWindowDuration)
	} else {
		remaining := liveWindowDuration - int64(endClipOffset)
		startClipIndex = endClipIndex - 1
		for {
			clipDuration := int64(timing.Durations[startClipIndex])
			if clipDuration >= remaining {
				startClipOffset = uint32(clipDuration - remaining)
				startTime = timing.Times[startClipIndex] + uint64(startClipOffset)
				break
			}
			if startClipIndex <= 0 {
				startClipOffset = 0
				startTime = timing.Times[0]
				break
			}
			remaining -= clipDuration
			startClipIndex--
		}
	}

	if !originalUseDiscontinuity ||
		startClipOffset > 0 ||
		(startClipIndex <= 0 && timing.FirstClipStartOffset > 0) {
		// Snap start to segment boundary.
		var segmentBaseTime uint64
		if timing.SegmentBaseTime == media.SegmentBaseTimeRelative {
			segmentBaseTime = timing.Times[startClipIndex]
		} else {
			segmentBaseTime = timing.SegmentBaseTime
		}

		startTime = segmentBaseTime +
			divCeil(startTime-segmentBaseTime, conf.SegmentDuration)*conf.SegmentDuration

		// Align start to key frames.
		clipEndTime := timing.Times[startClipIndex] + uint64(timing.Durations[startClipIndex])
		if seq != nil && seq.KeyFrameDurations != nil &&
			startTime > timing.Times[startClipIndex] {
			align := &AlignContext{
				Offset:    int64(timing.FirstTime) + seq.FirstKeyFrameOffset,
				Durations: seq.KeyFrameDurations,
			}
			startTime = uint64(AlignToKeyFrames(align, int64(startTime), int64(clipEndTime)))
		}

		if startTime >= clipEndTime {
			// Start slipped to the next clip.
			startClipIndex++
			if startClipIndex > endClipIndex {
				return window, presentationEnd, liveWindowDuration, ErrBadMapping // empty window (1)
			}
			startClipOffset = 0
			startTime = timing.Times[startClipIndex]
		} else {
			startClipOffset = uint32(startTime - timing.Times[startClipIndex])
		}
	}

	if endTime <= startTime {
		return window, presentationEnd, liveWindowDuration, ErrBadMapping // empty window (3)
	}

	window.StartTime = startTime
	window.StartClipOffset = startClipOffset
	window.StartClipIndex = uint32(startClipIndex)
	window.EndTime = endTime
	window.EndClipOffset = endClipOffset
	window.EndClipIndex = uint32(endClipIndex)

	return window, presentationEnd, liveWindowDuration, nil
}

// LiveSet is the mutable media-set state the live window trims, mirroring
// the fields of media_set_t that segmenter_get_live_window touches.
type LiveSet struct {
	Timing                          media.ClipTiming
	UseDiscontinuity                bool
	OriginalUseDiscontinuity        bool
	PresentationEnd                 bool
	LiveWindowDuration              int64
	InitialSegmentIndex             uint32
	InitialSegmentClipRelativeIndex uint32
	InitialClipIndex                uint32
	HasInitialClipIndex             bool
	Sequences                       []SequenceInfo
}

// GetLiveWindow ports segmenter_get_live_window (vod/segmenter.c:1144).
//
// It snaps the window, trims the timing arrays in place (durations, times),
// recalculates the total duration, shifts the sequences' first-key-frame
// offsets, and updates the initial segment/clip indexes. parseAllClips
// selects whether all trimmed clips are parsed or only the last one per
// sequence. It returns the resulting clip range and the base clip index
// delta (*baseClipIndex in the C is incremented by window.start_clip_index).
func GetLiveWindow(conf *Conf, s *LiveSet, parseAllClips bool, baseClipIndex uint32, nowMillis uint64) (ClipRangesResult, uint32, error) {
	var clipRanges ClipRangesResult
	timing := &s.Timing

	if s.UseDiscontinuity {
		var seq *SequenceInfo
		if len(s.Sequences) > 0 {
			seq = &s.Sequences[0]
		}
		window, presentationEnd, liveWindowDuration, err := LiveWindowStartEnd(
			conf, timing, s.LiveWindowDuration, s.PresentationEnd,
			s.OriginalUseDiscontinuity, seq, nowMillis)
		if err != nil {
			return clipRanges, baseClipIndex, err
		}
		s.PresentationEnd = presentationEnd
		s.LiveWindowDuration = liveWindowDuration

		// Update the initial segment index.
		if timing.SegmentBaseTime == media.SegmentBaseTimeRelative {
			timing.FirstSegmentAlignmentOffset = window.StartClipOffset % uint32(conf.SegmentDuration)

			for _, d := range timing.Durations[:window.StartClipIndex] {
				s.InitialSegmentIndex += uint32(divCeil(uint64(d), conf.SegmentDuration))
			}

			s.InitialSegmentClipRelativeIndex = window.StartClipOffset / uint32(conf.SegmentDuration)
			s.InitialSegmentIndex += s.InitialSegmentClipRelativeIndex
		} else {
			clipInitial := conf.SegmentIndexNoDiscontinuity(
				timing.Times[window.StartClipIndex] - timing.SegmentBaseTime)
			initial := conf.SegmentIndexNoDiscontinuity(
				window.StartTime - timing.SegmentBaseTime)
			s.InitialSegmentClipRelativeIndex = initial - clipInitial
		}

		trimLiveTiming(s, window, baseClipIndex, &clipRanges, parseAllClips)
		baseClipIndex += window.StartClipIndex
		return clipRanges, baseClipIndex, nil
	}

	// No discontinuity: treat it like a single clip.
	totalDuration := timing.TotalDuration
	temp := *timing
	temp.Durations = []uint32{uint32(totalDuration)}

	var seq *SequenceInfo
	if len(s.Sequences) > 0 {
		seq = &s.Sequences[0]
	}
	window, presentationEnd, liveWindowDuration, err := LiveWindowStartEnd(
		conf, &temp, s.LiveWindowDuration, s.PresentationEnd,
		s.OriginalUseDiscontinuity, seq, nowMillis)
	if err != nil {
		return clipRanges, baseClipIndex, err
	}
	s.PresentationEnd = presentationEnd
	s.LiveWindowDuration = liveWindowDuration

	// Calculate the clip indexes / offsets of start / end in the real
	// (multi-clip) timing.
	durations := timing.Durations
	di := 0
	for window.StartClipOffset >= durations[di] {
		window.StartClipOffset -= durations[di]
		window.EndClipOffset -= durations[di]
		window.StartClipIndex++
		di++
	}
	window.EndClipIndex = window.StartClipIndex
	for window.EndClipOffset > durations[di] {
		window.EndClipOffset -= durations[di]
		window.EndClipIndex++
		di++
	}

	s.InitialSegmentClipRelativeIndex = conf.SegmentIndexNoDiscontinuity(
		window.StartTime - timing.SegmentBaseTime)

	trimLiveTiming(s, window, baseClipIndex, &clipRanges, parseAllClips)
	baseClipIndex += window.StartClipIndex
	return clipRanges, baseClipIndex, nil
}

// trimLiveTiming performs the shared tail of segmenter_get_live_window:
// trims the durations/times arrays, recalculates the total, shifts key
// frame offsets, and fills the clip range result.
func trimLiveTiming(s *LiveSet, window LiveWindow, baseClipIndex uint32, clipRanges *ClipRangesResult, parseAllClips bool) {
	timing := &s.Timing

	// Update the initial clip index.
	if s.UseDiscontinuity && s.HasInitialClipIndex {
		s.InitialClipIndex += window.StartClipIndex
	}

	// Trim the durations array. Note: start_clip_index and end_clip_index
	// can be identical. The C advances the durations pointer by
	// start_clip_index and gates every reader by total_count, leaving the
	// tail physically present but unread; Go reslices to the logical span,
	// which every len()-based reader observes identically. OriginalTimes
	// is deliberately left untouched, exactly as in the C.
	timing.Durations[window.EndClipIndex] = window.EndClipOffset
	timing.Durations = timing.Durations[window.StartClipIndex : window.EndClipIndex+1]
	timing.Durations[0] -= window.StartClipOffset

	oldFirstTime := timing.FirstTime

	// Recalculate the total duration.
	var total uint64
	for _, d := range timing.Durations {
		total += uint64(d)
	}
	timing.TotalDuration = total

	// Adjust the first key frame offsets.
	for i := range s.Sequences {
		s.Sequences[i].FirstKeyFrameOffset -= int64(window.StartTime - oldFirstTime)
	}

	// Trim the clip times array.
	timing.Times = timing.Times[window.StartClipIndex : window.EndClipIndex+1]
	timing.OriginalFirstTime = timing.Times[0]
	if window.StartClipIndex == 0 {
		timing.OriginalFirstTime -= timing.FirstClipStartOffset
	}
	timing.Times[0] = window.StartTime
	timing.FirstTime = window.StartTime

	if parseAllClips {
		clipRanges.ClipCount = uint32(len(timing.Durations))
		clipRanges.MinClipIndex = 0
	} else {
		// Parse only the last clip in each sequence, assume subsequent
		// clips have the same media info.
		clipRanges.ClipCount = 1
		clipRanges.MinClipIndex = window.EndClipIndex - window.StartClipIndex
	}

	clipRanges.MaxClipIndex = window.EndClipIndex - window.StartClipIndex
	clipRanges.ClipTime = timing.FirstTime

	_ = baseClipIndex
}
