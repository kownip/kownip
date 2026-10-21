package segment

import (
	"math"

	"github.com/kownip/vod/internal/media"
)

// SegmentDurationItem ports segment_duration_item_t (vod/segmenter.h:24-30):
// one run of identical-duration segments.
type SegmentDurationItem struct {
	SegmentIndex  uint32
	RepeatCount   uint32
	Time          uint64
	Duration      uint64
	Discontinuity bool
}

// SegmentDurations ports segment_durations_t (vod/segmenter.h:32-41): the
// run-length form consumed by both manifest writers.
type SegmentDurations struct {
	Items           []SegmentDurationItem
	SegmentCount    uint32
	Timescale       uint32
	Discontinuities uint32
	StartTime       uint64
	EndTime         uint64
	Duration        uint64
}

// Expand returns the per-segment (start, end) offsets by expanding the
// run-length items. It is a test/consumer helper; the C expands runs inline
// in each manifest writer.
func (s *SegmentDurations) Expand() (starts, ends []uint64) {
	for _, it := range s.Items {
		t := it.Time
		for k := uint32(0); k < it.RepeatCount; k++ {
			starts = append(starts, t)
			t += it.Duration
			ends = append(ends, t)
		}
	}
	return starts, ends
}

// SequenceInfo carries the per-sequence key-frame state the estimate and
// live-window paths read (media_sequence_t fields used by vod/segmenter.c:
// first_key_frame_offset, key_frame_durations, last_key_frame_time).
type SequenceInfo struct {
	FirstKeyFrameOffset int64
	KeyFrameDurations   []uint32 // nil when the sequence has none
	LastKeyFrameTime    uint64
}

type durationsContext struct {
	result        *SegmentDurations
	items         []SegmentDurationItem
	discontinuity bool
	segmentIndex  uint32

	align       AlignContext
	alignActive bool
	curTime     uint64
	clipEndTime uint64
	alignedTime uint64
}

// durationsAdd ports segmenter_get_segment_durations_add
// (vod/segmenter.c:1313).
func durationsAdd(ctx *durationsContext, segmentDuration uint32, segmentCount uint32) {
	curTime := ctx.curTime
	ctx.curTime = curTime + uint64(segmentDuration)*uint64(segmentCount)

	if ctx.alignActive {
		nextAligned := uint64(AlignToKeyFrames(&ctx.align, int64(ctx.curTime), int64(ctx.clipEndTime)))
		curTime = ctx.alignedTime
		segmentDuration = uint32(nextAligned - ctx.alignedTime)
		ctx.alignedTime = nextAligned
	}

	if len(ctx.items) == 0 ||
		uint64(segmentDuration) != ctx.items[len(ctx.items)-1].Duration ||
		ctx.discontinuity {
		ctx.items = append(ctx.items, SegmentDurationItem{
			SegmentIndex:  ctx.segmentIndex,
			Time:          curTime,
			Duration:      uint64(segmentDuration),
			RepeatCount:   segmentCount,
			Discontinuity: ctx.discontinuity,
		})
		ctx.discontinuity = false
	} else {
		ctx.items[len(ctx.items)-1].RepeatCount += segmentCount
	}

	ctx.result.SegmentCount += segmentCount
	ctx.segmentIndex += segmentCount
}

// EstimateParams are the inputs to the estimate path.
type EstimateParams struct {
	Conf                *Conf
	Timing              media.ClipTiming
	CurClipDuration     uint64 // durations[0] on entry; advanced per clip
	InitialSegmentIndex uint32
	Seq                 SequenceInfo
}

// EstimateSegmentDurations ports
// segmenter_get_segment_durations_estimate_internal (vod/segmenter.c:1364).
//
// Durations come from the clip timeline alone (timescale 1000); no frame
// table is consulted. When key-frame alignment is on, every emitted
// boundary snaps forward to a key-frame time, so the manifest can disagree
// with the fragments the demuxer actually produces — that inconsistency is
// the reference's documented behaviour (README: vod_align_segments_to_key_frames),
// pinned by TestEstimateAlignManifestMismatch, not "fixed" here.
func EstimateSegmentDurations(p EstimateParams) (*SegmentDurations, error) {
	conf := p.Conf
	timing := p.Timing
	durations := timing.Durations
	clipCount := len(durations)
	if clipCount == 0 {
		return nil, ErrBadData
	}

	result := &SegmentDurations{}
	ctx := &durationsContext{result: result, segmentIndex: p.InitialSegmentIndex}

	if p.Seq.KeyFrameDurations != nil {
		ctx.align = AlignContext{
			Offset:    int64(timing.FirstTime) + p.Seq.FirstKeyFrameOffset,
			Durations: p.Seq.KeyFrameDurations,
		}
		ctx.alignActive = true
	}

	alignmentOffset := timing.FirstSegmentAlignmentOffset
	curClipDuration := p.CurClipDuration
	curClipTimeIdx := 0

	for {
		// Update time fields.
		curClipTime := timing.Times[curClipTimeIdx]
		ctx.curTime = curClipTime - uint64(alignmentOffset)
		ctx.alignedTime = curClipTime
		ctx.clipEndTime = ctx.alignedTime + curClipDuration

		var clipSegmentLimit uint32
		if timing.SegmentBaseTime != media.SegmentBaseTimeRelative {
			// Get the segment index.
			newSegmentIndex := conf.SegmentIndexNoDiscontinuity(curClipTime - timing.SegmentBaseTime)
			if newSegmentIndex < ctx.segmentIndex {
				return nil, ErrBadMapping // timing gap smaller than segment duration
			}
			ctx.segmentIndex = newSegmentIndex

			// Get the last segment index for this clip.
			clipSegmentLimit = conf.SegmentCount(ctx.clipEndTime - timing.SegmentBaseTime)
			if clipSegmentLimit == InvalidSegmentCount {
				return nil, ErrBadData
			}
			if clipSegmentLimit > ctx.segmentIndex {
				clipSegmentLimit--
			} else {
				clipSegmentLimit = ctx.segmentIndex
			}

			if ctx.segmentIndex < clipSegmentLimit {
				// Align-to-boundary segment.
				segmentEnd := conf.EndOffset(ctx.segmentIndex)
				segmentDuration := uint32(timing.SegmentBaseTime + segmentEnd - curClipTime)
				durationsAdd(ctx, segmentDuration, 1)
			}
		} else {
			// Find the clip start offset.
			segmentStart := conf.StartOffset(ctx.segmentIndex)

			// Get segment limit for the current clip.
			clipSegmentLimit = conf.SegmentCount(segmentStart + uint64(alignmentOffset) + curClipDuration)
			if clipSegmentLimit == InvalidSegmentCount {
				return nil, ErrBadData
			}
			if clipSegmentLimit > ctx.segmentIndex {
				clipSegmentLimit--
			} else {
				clipSegmentLimit = ctx.segmentIndex
			}
		}

		curClipTimeIdx++

		// Bootstrap segments.
		bootstrapLimit := conf.BootstrapCount
		if clipSegmentLimit < bootstrapLimit {
			bootstrapLimit = clipSegmentLimit
		}
		for ctx.segmentIndex < bootstrapLimit {
			durationsAdd(ctx, conf.BootstrapDurations[ctx.segmentIndex], 1)
		}

		// Regular segments. Note: when key frame alignment is used, the
		// segments must be added one by one since they can have different
		// durations.
		segmentDuration := uint32(conf.SegmentDuration)
		segmentCount := clipSegmentLimit - ctx.segmentIndex
		if ctx.alignActive {
			segmentCount = 1
		}
		for ctx.segmentIndex < clipSegmentLimit {
			durationsAdd(ctx, segmentDuration, segmentCount)
		}

		// Last segment.
		durationsAdd(ctx, uint32(ctx.clipEndTime-ctx.curTime), 1)

		// There may be zero duration segments at the end due to key frame
		// alignment; if so, strip them off.
		if last := len(ctx.items) - 1; last >= 0 && ctx.items[last].Duration == 0 {
			ctx.result.SegmentCount -= ctx.items[last].RepeatCount
			ctx.items = ctx.items[:last]
		}

		// Move to the next clip.
		if curClipTimeIdx >= clipCount {
			break
		}
		curClipDuration = uint64(durations[curClipTimeIdx])

		ctx.discontinuity = true
		alignmentOffset = 0
	}

	if result.SegmentCount > MaxSegmentCount {
		return nil, ErrBadMapping
	}

	result.Items = ctx.items
	result.Timescale = 1000
	result.Discontinuities = uint32(clipCount - 1)

	return result, nil
}

// EstimateForSet ports segmenter_get_segment_durations_estimate
// (vod/segmenter.c:1672) for one sequence.
//
// When the set carries a clip timeline (len(timing.Durations) > 0, i.e. a
// playlist / multi-clip mapping), durations come from it; otherwise the
// caller supplies the track-derived total (the C reads it off the filtered
// tracks via segmenter_get_total_duration) and the timeline is synthesized
// as a single clip.
func EstimateForSet(conf *Conf, timing media.ClipTiming, useDiscontinuity bool, initialSegmentIndex uint32, seq SequenceInfo, singleDurationMillis uint64) (*SegmentDurations, error) {
	result, err := estimateForSet(conf, timing, useDiscontinuity, initialSegmentIndex, seq, singleDurationMillis)
	if err != nil {
		return nil, err
	}
	return result, nil
}

func estimateForSet(conf *Conf, timing media.ClipTiming, useDiscontinuity bool, initialSegmentIndex uint32, seq SequenceInfo, singleDurationMillis uint64) (*SegmentDurations, error) {
	if len(timing.Durations) > 0 {
		if useDiscontinuity {
			result, err := EstimateSegmentDurations(EstimateParams{
				Conf:                conf,
				Timing:              timing,
				CurClipDuration:     uint64(timing.Durations[0]),
				InitialSegmentIndex: initialSegmentIndex,
				Seq:                 seq,
			})
			if err != nil {
				return nil, err
			}
			result.StartTime = timing.FirstTime
			last := len(timing.Durations) - 1
			result.EndTime = timing.Times[last] + uint64(timing.Durations[last])
			result.Duration = timing.TotalDuration
			return result, nil
		}
		// No discontinuity: treat it like a single clip.
		durationMillis := timing.TotalDuration
		synth := media.ClipTiming{
			Durations:       []uint32{uint32(durationMillis)},
			Times:           []uint64{timing.FirstTime},
			SegmentBaseTime: timing.SegmentBaseTime,
			FirstTime:       timing.FirstTime,
		}
		result, err := EstimateSegmentDurations(EstimateParams{
			Conf:                conf,
			Timing:              synth,
			CurClipDuration:     durationMillis,
			InitialSegmentIndex: initialSegmentIndex,
			Seq:                 seq,
		})
		if err != nil {
			return nil, err
		}
		result.StartTime = timing.FirstTime
		result.EndTime = timing.FirstTime + durationMillis
		result.Duration = durationMillis
		return result, nil
	}

	synth := media.ClipTiming{
		Durations:       []uint32{uint32(singleDurationMillis)},
		Times:           []uint64{timing.FirstTime},
		SegmentBaseTime: timing.SegmentBaseTime,
		FirstTime:       timing.FirstTime,
	}
	result, err := EstimateSegmentDurations(EstimateParams{
		Conf:                conf,
		Timing:              synth,
		CurClipDuration:     singleDurationMillis,
		InitialSegmentIndex: initialSegmentIndex,
		Seq:                 seq,
	})
	if err != nil {
		return nil, err
	}
	result.StartTime = timing.FirstTime
	result.EndTime = timing.FirstTime + singleDurationMillis
	result.Duration = singleDurationMillis
	return result, nil
}

// AccurateTrack is the per-track input to the accurate path: the media type
// and durations the C reads off media_track_t / media_info_t, plus the frame
// table it walks.
type AccurateTrack struct {
	MediaType      media.MediaType
	Timescale      uint32
	DurationMillis uint32
	Duration       uint64 // total_frames_duration, in Timescale units
	Frames         []media.Frame
}

// TotalDuration ports segmenter_get_total_duration (vod/segmenter.c:1557)
// over flat track lists (seqs = sequences of tracks). A filter of
// media.MediaTypeNone means "all types", in which case subtitle durations
// are ignored whenever audio/video tracks exist.
func TotalDuration(seqs [][]AccurateTrack, policy DurationPolicy, filter media.MediaType) uint64 {
	var result uint64
	consider := func(t AccurateTrack) {
		switch policy {
		case DurationMin:
			if t.DurationMillis > 0 && (result == 0 || uint64(t.DurationMillis) < result) {
				result = uint64(t.DurationMillis)
			}
		default:
			if uint64(t.DurationMillis) > result {
				result = uint64(t.DurationMillis)
			}
		}
	}
	if filter != media.MediaTypeNone {
		for _, seq := range seqs {
			for _, t := range seq {
				if t.MediaType != filter {
					continue
				}
				consider(t)
			}
		}
		return result
	}
	avCount := 0
	for _, seq := range seqs {
		for _, t := range seq {
			if t.MediaType == media.MediaTypeVideo || t.MediaType == media.MediaTypeAudio {
				avCount++
			}
		}
	}
	for _, seq := range seqs {
		for _, t := range seq {
			if avCount > 0 && t.MediaType == media.MediaTypeSubtitle {
				continue
			}
			consider(t)
		}
	}
	return result
}

// boundaryIterator ports the segmenter_boundary_iterator_* helpers
// (vod/segmenter.c:1749-1792): successive nominal segment boundaries in ms.
type boundaryIterator struct {
	conf         *Conf
	segmentIndex uint32
	segmentCount uint32
	lastBoundary uint64
}

func newBoundaryIterator(conf *Conf, segmentCount uint32) *boundaryIterator {
	return &boundaryIterator{
		conf:         conf,
		segmentCount: segmentCount,
		lastBoundary: uint64(conf.BootstrapTotal),
	}
}

func (it *boundaryIterator) next() uint64 {
	if it.segmentIndex+1 >= it.segmentCount {
		return math.MaxUint32
	}
	var result uint64
	if it.segmentIndex < it.conf.BootstrapCount {
		result = uint64(it.conf.BootstrapEnd[it.segmentIndex])
	} else {
		it.lastBoundary += it.conf.SegmentDuration
		result = it.lastBoundary
	}
	it.segmentIndex++
	return result
}

func (it *boundaryIterator) skip(count uint32) {
	it.segmentIndex += count
	if it.segmentIndex > it.segmentCount {
		it.segmentIndex = it.segmentCount
	}
	if it.segmentIndex > it.conf.BootstrapCount {
		it.lastBoundary = uint64(it.conf.BootstrapTotal) +
			uint64(it.segmentIndex-it.conf.BootstrapCount)*it.conf.SegmentDuration
	}
}

// AccurateSegmentDurations ports segmenter_get_segment_durations_accurate
// (vod/segmenter.c:1794).
//
// The main track is the first video track, else the first audio track; the
// reference duration is the max/min track duration per policy. A main track
// that is neither video nor (unfiltered) audio, or a set that still carries
// a clip timeline, falls back to estimate in the C — here that surfaces as
// ErrFallbackEstimate so the caller can implement the fallback explicitly.
// TimingPresent must be true when the media set has a clip timeline
// (media_set.timing.durations != NULL).
func AccurateSegmentDurations(conf *Conf, seqs [][]AccurateTrack, filter media.MediaType, timingPresent bool, audioFilteringNeeded bool) (*SegmentDurations, error) {
	if timingPresent {
		// In case of a playlist fall back to estimate.
		return nil, ErrFallbackEstimate
	}

	var mainTrack *AccurateTrack
	var refTrack *AccurateTrack
	for _, seq := range seqs {
		for i := range seq {
			t := &seq[i]
			if filter != media.MediaTypeNone && t.MediaType != filter {
				continue
			}
			if mainTrack == nil || t.MediaType < mainTrack.MediaType {
				mainTrack = t
			}
			if refTrack == nil {
				refTrack = t
			} else {
				switch conf.ManifestDurationPolicy {
				case DurationMin:
					if t.DurationMillis > 0 &&
						(refTrack.DurationMillis == 0 || t.DurationMillis < refTrack.DurationMillis) {
						refTrack = t
					}
				default:
					if t.DurationMillis > refTrack.DurationMillis {
						refTrack = t
					}
				}
			}
		}
	}
	if mainTrack == nil {
		return nil, ErrBadData // didn't get any tracks
	}

	switch mainTrack.MediaType {
	case media.MediaTypeVideo:
	case media.MediaTypeAudio:
		if audioFilteringNeeded {
			return nil, ErrFallbackEstimate
		}
	default:
		return nil, ErrFallbackEstimate
	}

	durationMillis := uint64(refTrack.DurationMillis)

	result := &SegmentDurations{}
	result.SegmentCount = conf.SegmentCount(durationMillis)
	if result.SegmentCount > MaxSegmentCount {
		return nil, ErrBadData
	}
	result.Timescale = mainTrack.Timescale
	result.Discontinuities = 0

	frames := mainTrack.Frames
	// lastIdx is the open run's index, never a pointer: append may move
	// the backing array and invalidate pointers into it.
	lastIdx := -1
	emit := func(segmentIndex uint32, segmentStart, curDuration uint64) {
		if lastIdx < 0 || curDuration != result.Items[lastIdx].Duration {
			result.Items = append(result.Items, SegmentDurationItem{
				SegmentIndex: segmentIndex,
				Time:         segmentStart,
				Duration:     curDuration,
			})
			lastIdx = len(result.Items) - 1
		}
		result.Items[lastIdx].RepeatCount++
	}

	var segmentIndex uint32
	var accumDuration uint64
	var segmentStart uint64
	var segmentLimit uint64
	var segmentLimitMillis uint64

	alignToKeyFrames := conf.Align && mainTrack.MediaType == media.MediaTypeVideo

	frameIdx := 0
	// Bootstrap segments.
	if conf.BootstrapCount > 0 {
		segmentLimit = media.RescaleTime(uint64(conf.BootstrapEnd[0]), 1000, result.Timescale)
		for ; frameIdx < len(frames); frameIdx++ {
			for accumDuration >= segmentLimit && segmentIndex+1 < result.SegmentCount &&
				(!alignToKeyFrames || frames[frameIdx].KeyFrame != 0) {
				emit(segmentIndex, segmentStart, accumDuration-segmentStart)
				segmentStart = accumDuration
				segmentIndex++
				if segmentIndex >= conf.BootstrapCount {
					goto postBootstrap
				}
				segmentLimit = media.RescaleTime(uint64(conf.BootstrapEnd[segmentIndex]), 1000, result.Timescale)
			}
			accumDuration += uint64(frames[frameIdx].Duration)
		}
	}

postBootstrap:

	// Remaining segments.
	segmentLimitMillis = uint64(conf.BootstrapTotal) + conf.SegmentDuration
	segmentLimit = media.RescaleTime(segmentLimitMillis, 1000, result.Timescale)

	for ; frameIdx < len(frames); frameIdx++ {
		for accumDuration >= segmentLimit && segmentIndex+1 < result.SegmentCount &&
			(!alignToKeyFrames || frames[frameIdx].KeyFrame != 0) {
			emit(segmentIndex, segmentStart, accumDuration-segmentStart)
			segmentIndex++
			segmentStart = accumDuration
			segmentLimitMillis += conf.SegmentDuration
			segmentLimit = media.RescaleTime(segmentLimitMillis, 1000, result.Timescale)
		}
		accumDuration += uint64(frames[frameIdx].Duration)
	}

	// In case the main video track is shorter than the audio track, add the
	// estimated durations of the remaining audio-only segments.
	if mainTrack.DurationMillis < refTrack.DurationMillis && !alignToKeyFrames {
		it := newBoundaryIterator(conf, result.SegmentCount)
		it.skip(segmentIndex)

		totalDuration := media.RescaleTime(refTrack.Duration, refTrack.Timescale, result.Timescale)

		for accumDuration < totalDuration && segmentIndex+1 < result.SegmentCount {
			segmentLimitMillis = it.next()
			segmentLimit = media.RescaleTime(segmentLimitMillis, 1000, result.Timescale)
			if segmentLimit > totalDuration {
				segmentLimit = totalDuration
			}
			accumDuration = segmentLimit
			emit(segmentIndex, segmentStart, accumDuration-segmentStart)
			segmentIndex++
			segmentStart = accumDuration
		}
		accumDuration = totalDuration
	}

	// Add the last segment / empty segments after the last keyframe (in case
	// align to key frames is on).
	for segmentIndex < result.SegmentCount {
		emit(segmentIndex, segmentStart, accumDuration-segmentStart)
		segmentIndex++
		segmentStart = accumDuration
	}

	// Remove any empty segments from the end.
	if n := len(result.Items); n > 0 && result.Items[n-1].Duration == 0 {
		result.SegmentCount -= result.Items[n-1].RepeatCount
		result.Items = result.Items[:n-1]
	}

	result.StartTime = 0
	result.EndTime = durationMillis
	result.Duration = durationMillis

	return result, nil
}
