// Package segment ports vod/segmenter.c — pure functions, no I/O.
//
// The segmenter turns a clip timeline (media.ClipTiming, milliseconds) into
// per-segment ranges and into the run-length segment_durations form consumed
// by both manifest writers. It never touches frames except through the
// accurate-durations walk, and it never performs I/O.
package segment

import (
	"errors"
	"math"

	"github.com/kownip/vod/internal/media"
)

// Status-class errors. The C returns VOD_BAD_DATA / VOD_BAD_REQUEST /
// VOD_BAD_MAPPING here; the HTTP mapping of those lives in internal/httpx,
// so this package only preserves the class.
var (
	ErrBadData          = errors.New("segment: bad data")
	ErrBadRequest       = errors.New("segment: bad request")
	ErrBadMapping       = errors.New("segment: bad mapping")
	ErrFallbackEstimate = errors.New("segment: falls back to estimate")
)

// Constants transcribed from vod/segmenter.h:9-12 and vod/media_set.h:10-20.
const (
	InvalidSegmentCount = math.MaxUint32 // vod/segmenter.h:9
	InvalidClipIndex    = math.MaxUint32 // vod/media_set.h:14

	MaxSegmentCount    = 100000 // vod/segmenter.c:4
	MaxClipsPerRequest = 16     // vod/media_set.h:20
)

// CountPolicy selects the segment-count rule. The wire names are
// last_short / last_long / last_rounded (ngx_http_vod_conf.c:163).
type CountPolicy int

const (
	CountLastShort CountPolicy = iota
	CountLastLong
	CountLastRounded
)

// DurationsMode selects estimate vs accurate manifest durations
// (ngx_http_vod_conf.c:164).
type DurationsMode int

const (
	DurationsEstimate DurationsMode = iota
	DurationsAccurate
)

// DurationPolicy selects the multi-track manifest duration rule
// (vod/segmenter.h:16-19, ngx_http_vod_conf.c:165).
type DurationPolicy int

const (
	DurationMax DurationPolicy = iota
	DurationMin
)

// Conf ports segmenter_conf_t (vod/segmenter.h:81-103).
//
// The Align and ParseFlags fields keep the C names align_to_key_frames and
// parse_type; the AlignToKeyFrames/ParseType methods expose them through the
// media.SegmenterConf interface (Go forbids a field and a method sharing a
// name, hence the split).
type Conf struct {
	SegmentDuration        uint64 // ms
	BootstrapDurations     []uint32
	Align                  bool
	CountPolicy            CountPolicy
	DurationsMode          DurationsMode
	ManifestDurationPolicy DurationPolicy
	GopLookBehind          uint64
	GopLookAhead           uint64

	// Derived fields, filled by InitConfig.
	ParseFlags                  uint32
	BootstrapCount              uint32
	BootstrapStart              []uint32
	BootstrapMid                []uint32
	BootstrapEnd                []uint32
	MaxSegmentDuration          uint32
	MaxBootstrapSegmentDuration uint32
	BootstrapTotal              uint32
}

// AlignToKeyFrames implements media.SegmenterConf.
func (c *Conf) AlignToKeyFrames() bool { return c.Align }

// ParseType implements media.SegmenterConf.
func (c *Conf) ParseType() uint32 { return c.ParseFlags }

// DefaultConf returns the reference's merged defaults
// (ngx_http_vod_conf.c:159-167): 10 s segments, no alignment, last_short,
// estimate, max, gop look behind 10000 / ahead 1000.
func DefaultConf() *Conf {
	return &Conf{
		SegmentDuration:        10000,
		CountPolicy:            CountLastShort,
		DurationsMode:          DurationsEstimate,
		ManifestDurationPolicy: DurationMax,
		GopLookBehind:          10000,
		GopLookAhead:           1000,
	}
}

// InitConfig ports segmenter_init_config (vod/segmenter.c:35).
//
// It validates segment_duration against [MIN_SEGMENT_DURATION,
// MAX_SEGMENT_DURATION] (vod/segmenter.h:11-12, mirrored in Go as
// media.MinSegmentDuration / media.MaxSegmentDuration), derives parse_type
// from the durations mode, and expands the bootstrap durations into the
// start/mid/end tables. Each bootstrap duration must be >=
// MIN_SEGMENT_DURATION; note the C checks only the lower bound, so an
// oversized bootstrap duration is accepted here exactly as there.
func InitConfig(c *Conf) error {
	if c.SegmentDuration < media.MinSegmentDuration ||
		c.SegmentDuration > media.MaxSegmentDuration {
		return ErrBadData
	}

	if c.DurationsMode == DurationsAccurate {
		c.ParseFlags = media.ParseFlagFramesDuration
		if c.Align {
			c.ParseFlags |= media.ParseFlagFramesIsKey
		}
	} else {
		c.ParseFlags = 0
	}

	c.MaxBootstrapSegmentDuration = 0

	if len(c.BootstrapDurations) == 0 {
		c.MaxSegmentDuration = uint32(c.SegmentDuration)
		c.BootstrapCount = 0
		c.BootstrapStart = nil
		c.BootstrapMid = nil
		c.BootstrapEnd = nil
		c.BootstrapTotal = 0
		return nil
	}

	n := len(c.BootstrapDurations)
	c.BootstrapCount = uint32(n)
	c.BootstrapStart = make([]uint32, n)
	c.BootstrapMid = make([]uint32, n)
	c.BootstrapEnd = make([]uint32, n)

	var curPos uint32
	for i, d := range c.BootstrapDurations {
		if d < media.MinSegmentDuration {
			return ErrBadData
		}
		c.BootstrapStart[i] = curPos
		c.BootstrapMid[i] = curPos + d/2
		curPos += d
		c.BootstrapEnd[i] = curPos
		if d > c.MaxBootstrapSegmentDuration {
			c.MaxBootstrapSegmentDuration = d
		}
	}

	if c.SegmentDuration > uint64(c.MaxBootstrapSegmentDuration) {
		c.MaxSegmentDuration = uint32(c.SegmentDuration)
	} else {
		c.MaxSegmentDuration = c.MaxBootstrapSegmentDuration
	}
	c.BootstrapTotal = curPos
	return nil
}

// divCeil ports vod_div_ceil (vod/common.h:16).
func divCeil(x, y uint64) uint64 { return (x + y - 1) / y }

// SegmentCount dispatches to the configured count policy.
func (c *Conf) SegmentCount(durationMillis uint64) uint32 {
	switch c.CountPolicy {
	case CountLastLong:
		return SegmentCountLastLong(c, durationMillis)
	case CountLastRounded:
		return SegmentCountLastRounded(c, durationMillis)
	default:
		return SegmentCountLastShort(c, durationMillis)
	}
}

// SegmentCountLastShort ports segmenter_get_segment_count_last_short
// (vod/segmenter.c:119): ceil(duration/seg), i.e. every millisecond is
// covered. This is the default and the only policy allowed for live.
func SegmentCountLastShort(c *Conf, durationMillis uint64) uint32 {
	if durationMillis == 0 {
		return 0
	}
	if durationMillis > uint64(c.BootstrapTotal) {
		durationMillis -= uint64(c.BootstrapTotal)
		if durationMillis > c.SegmentDuration*(uint64(InvalidSegmentCount)-uint64(c.BootstrapCount)-2) {
			return InvalidSegmentCount
		}
		return c.BootstrapCount + uint32(divCeil(durationMillis, c.SegmentDuration))
	}
	var result uint32 = 1
	for result < c.BootstrapCount && durationMillis > uint64(c.BootstrapStart[result]) {
		result++
	}
	return result
}

// SegmentCountLastLong ports segmenter_get_segment_count_last_long
// (vod/segmenter.c:148): floor(duration/seg) with a minimum of 1, so the
// last segment absorbs the remainder.
func SegmentCountLastLong(c *Conf, durationMillis uint64) uint32 {
	if durationMillis == 0 {
		return 0
	}
	if durationMillis >= uint64(c.BootstrapTotal) {
		durationMillis -= uint64(c.BootstrapTotal)
		if durationMillis > c.SegmentDuration*(uint64(InvalidSegmentCount)-uint64(c.BootstrapCount)-2) {
			return InvalidSegmentCount
		}
		result := c.BootstrapCount + uint32(durationMillis/c.SegmentDuration)
		if result < 1 {
			result = 1
		}
		return result
	}
	var result uint32 = 1
	for result < c.BootstrapCount && durationMillis >= uint64(c.BootstrapEnd[result]) {
		result++
	}
	return result
}

// SegmentCountLastRounded ports segmenter_get_segment_count_last_rounded
// (vod/segmenter.c:181): (duration + seg/2)/seg.
func SegmentCountLastRounded(c *Conf, durationMillis uint64) uint32 {
	if durationMillis == 0 {
		return 0
	}
	if durationMillis >= uint64(c.BootstrapTotal) {
		durationMillis -= uint64(c.BootstrapTotal)
		if durationMillis > c.SegmentDuration*(uint64(InvalidSegmentCount)-uint64(c.BootstrapCount)-2) {
			return InvalidSegmentCount
		}
		result := c.BootstrapCount + uint32((durationMillis+c.SegmentDuration/2)/c.SegmentDuration)
		if result < 1 {
			result = 1
		}
		return result
	}
	var result uint32 = 1
	for result < c.BootstrapCount && durationMillis >= uint64(c.BootstrapMid[result]) {
		result++
	}
	return result
}

// StartOffset ports segmenter_get_start_offset (vod/segmenter.c:214).
func (c *Conf) StartOffset(segmentIndex uint32) uint64 {
	if segmentIndex < c.BootstrapCount {
		return uint64(c.BootstrapStart[segmentIndex])
	}
	return uint64(c.BootstrapTotal) +
		uint64(segmentIndex-c.BootstrapCount)*c.SegmentDuration
}

// EndOffset ports segmenter_get_end_offset (vod/segmenter.c:228).
func (c *Conf) EndOffset(segmentIndex uint32) uint64 {
	if segmentIndex < c.BootstrapCount {
		return uint64(c.BootstrapEnd[segmentIndex])
	}
	return uint64(c.BootstrapTotal) +
		uint64(segmentIndex-c.BootstrapCount+1)*c.SegmentDuration
}

// StartEndOffsets ports segmenter_get_start_end_offsets (vod/segmenter.c:242).
func (c *Conf) StartEndOffsets(segmentIndex uint32) (uint64, uint64) {
	if segmentIndex < c.BootstrapCount {
		return uint64(c.BootstrapStart[segmentIndex]), uint64(c.BootstrapEnd[segmentIndex])
	}
	start := uint64(c.BootstrapTotal) +
		uint64(segmentIndex-c.BootstrapCount)*c.SegmentDuration
	return start, start + c.SegmentDuration
}

// AlignContext ports align_to_key_frames_context_t (vod/segmenter.h:105-110).
//
// Deviation: the C walks a chain of vod_array_part_t parts with a cur_pos
// pointer; Go holds the same durations as one flat slice with a Pos cursor.
// The walk order and the clamping are identical.
type AlignContext struct {
	Offset    int64
	Durations []uint32
	Pos       int
}

// AlignToKeyFrames ports segmenter_align_to_key_frames (vod/segmenter.c:258).
//
// It accumulates key_frame_durations until reaching offset, clamped to
// limit: the segment boundary snaps forward to the next key frame at or
// past the nominal boundary, and never past limit.
func AlignToKeyFrames(ctx *AlignContext, offset, limit int64) int64 {
	for ctx.Offset < offset {
		if ctx.Pos >= len(ctx.Durations) {
			return limit
		}
		ctx.Offset += int64(ctx.Durations[ctx.Pos])
		ctx.Pos++
		if ctx.Offset >= limit {
			return limit
		}
	}
	if ctx.Offset < limit {
		return ctx.Offset
	}
	return limit
}

// SegmentIndexNoDiscontinuity ports
// segmenter_get_segment_index_no_discontinuity (vod/segmenter.c:291).
func (c *Conf) SegmentIndexNoDiscontinuity(timeMillis uint64) uint32 {
	if timeMillis >= uint64(c.BootstrapTotal) {
		return c.BootstrapCount +
			uint32((timeMillis-uint64(c.BootstrapTotal))/c.SegmentDuration)
	}
	var result uint32
	for result = 0; timeMillis >= uint64(c.BootstrapEnd[result]); result++ {
	}
	return result
}

// SegmentIndexDiscontinuity ports segmenter_get_segment_index_discontinuity
// (vod/segmenter.c:315): segment numbering restarts per clip, so the index
// space is the concatenation of the per-clip counts.
func (c *Conf) SegmentIndexDiscontinuity(initialSegmentIndex uint32, timing *media.ClipTiming, timeMillis uint64) (uint32, error) {
	durations := timing.Durations
	clipCount := len(durations)
	segmentIndex := initialSegmentIndex
	clipTimeIdx := 0
	for i := 0; ; i++ {
		if i >= clipCount {
			return 0, ErrBadRequest // invalid segment time (1)
		}
		clipTime := timing.Times[clipTimeIdx]
		clipTimeIdx++
		if timeMillis < clipTime {
			return 0, ErrBadRequest // invalid segment time (2)
		}
		if timeMillis < clipTime+uint64(durations[i]) {
			break
		}
		var clipStartOffset uint64
		clipStartOffset = c.StartOffset(segmentIndex)
		clipSegmentLimit := c.SegmentCount(clipStartOffset + uint64(durations[i]))
		if clipSegmentLimit == InvalidSegmentCount {
			return 0, ErrBadData
		}
		if clipSegmentLimit <= segmentIndex {
			clipSegmentLimit = segmentIndex + 1
		}
		segmentIndex = clipSegmentLimit
	}

	timeMillis -= timing.Times[clipTimeIdx-1]

	for ; segmentIndex < c.BootstrapCount; segmentIndex++ {
		if timeMillis < uint64(c.BootstrapDurations[segmentIndex]) {
			return segmentIndex, nil
		}
		timeMillis -= uint64(c.BootstrapDurations[segmentIndex])
	}

	return segmentIndex + uint32(timeMillis/c.SegmentDuration), nil
}

// ClipRangesParams ports get_clip_ranges_params_t (vod/segmenter.h:43-60)
// reduced to the fields the three range variants read.
type ClipRangesParams struct {
	Conf                *Conf
	Timing              media.ClipTiming
	SegmentIndex        uint32
	FirstKeyFrameOffset int64
	KeyFrameDurations   []uint32 // nil when the sequence has none
	AllowLastSegment    bool

	// No-discontinuity only.
	LastSegmentEnd uint64 // 0 means "end of timeline"

	// Discontinuity only.
	InitialSegmentIndex uint32

	// GOP only.
	Time uint64
}

// ClipRangesResult ports get_clip_ranges_result_t (vod/segmenter.h:62-69).
type ClipRangesResult struct {
	MinClipIndex             uint32
	MaxClipIndex             uint32
	ClipTime                 uint64
	Ranges                   []media.Range
	ClipCount                uint32
	ClipRelativeSegmentIndex uint32
}

// StartEndRangesGOP ports segmenter_get_start_end_ranges_gop
// (vod/segmenter.c:395): the thumbnail/GOP window [time-look_behind,
// time+look_ahead], key-frame aligned on both ends and clipped to the clip.
func StartEndRangesGOP(p *ClipRangesParams) (*ClipRangesResult, error) {
	durations := p.Timing.Durations
	end := len(durations)
	var clipDuration uint32
	var clipTime uint64
	clipIndex := -1
	for i, curClipTime := range p.Timing.Times {
		if i >= end {
			break
		}
		if p.Time < curClipTime {
			return nil, ErrBadRequest // invalid time (2)
		}
		if p.Time < curClipTime+uint64(durations[i]) {
			clipIndex = i
			clipTime = curClipTime
			clipDuration = durations[i]
			break
		}
	}
	if clipIndex < 0 {
		return nil, ErrBadRequest // invalid time (1)
	}

	var start uint64
	relTime := p.Time - clipTime
	if relTime > p.Conf.GopLookBehind {
		start = relTime - p.Conf.GopLookBehind
	} else {
		start = 0
	}
	gopEnd := relTime + p.Conf.GopLookAhead
	if gopEnd > uint64(clipDuration) {
		gopEnd = uint64(clipDuration)
	}

	if p.KeyFrameDurations != nil {
		align := &AlignContext{
			Offset:    int64(p.Timing.FirstTime) + p.FirstKeyFrameOffset - int64(clipTime),
			Durations: p.KeyFrameDurations,
		}
		if start > 0 {
			start = uint64(AlignToKeyFrames(align, int64(start), int64(clipDuration)))
		}
		gopEnd = uint64(AlignToKeyFrames(align, int64(gopEnd), int64(clipDuration)))
	}

	r := &ClipRangesResult{
		ClipTime:     clipTime,
		MinClipIndex: uint32(clipIndex),
		MaxClipIndex: uint32(clipIndex),
		ClipCount:    1,
		Ranges: []media.Range{{
			Timescale:        1000,
			Start:            start,
			End:              gopEnd,
			OriginalClipTime: int64(p.Timing.OriginalTimes[clipIndex]),
		}},
	}
	return r, nil
}

// StartEndRangesNoDiscontinuity ports
// segmenter_get_start_end_ranges_no_discontinuity (vod/segmenter.c:495).
//
// A segment index past the end returns clip_count == 0 (the caller turns
// that into a 404 / no-op); it is not an error.
func StartEndRangesNoDiscontinuity(p *ClipRangesParams) (*ClipRangesResult, error) {
	segmentBaseTime := p.Timing.SegmentBaseTime
	if segmentBaseTime == media.SegmentBaseTimeRelative {
		segmentBaseTime = 0
	}
	startTime := p.Timing.FirstTime - segmentBaseTime
	endTime := startTime + p.Timing.TotalDuration

	lastSegmentEnd := p.LastSegmentEnd
	if lastSegmentEnd == 0 {
		lastSegmentEnd = endTime
	}

	segmentCount := p.Conf.SegmentCount(endTime)
	if segmentCount == InvalidSegmentCount {
		return nil, ErrBadData
	}

	r := &ClipRangesResult{}
	if p.SegmentIndex >= segmentCount {
		r.ClipCount = 0
		r.MinClipIndex = 1
		r.MaxClipIndex = 0
		return r, nil
	}

	start, end := p.Conf.StartEndOffsets(p.SegmentIndex)

	if end < startTime {
		return nil, ErrBadRequest
	}
	if end > endTime && !p.AllowLastSegment {
		return nil, ErrBadRequest // live: request for the last segment (1)
	}
	if start < startTime {
		start = startTime
	}

	if p.KeyFrameDurations != nil {
		align := &AlignContext{
			Offset:    int64(startTime) + p.FirstKeyFrameOffset,
			Durations: p.KeyFrameDurations,
		}
		start = uint64(AlignToKeyFrames(align, int64(start), int64(lastSegmentEnd)))
		limit := lastSegmentEnd
		if lastSegmentEnd != math.MaxUint64 {
			limit = lastSegmentEnd + 1
		}
		end = uint64(AlignToKeyFrames(align, int64(end), int64(limit)))
		if end > lastSegmentEnd {
			if !p.AllowLastSegment {
				return nil, ErrBadRequest // live: request for the last segment (2)
			}
			end = lastSegmentEnd
		}
	}

	if p.SegmentIndex+1 >= segmentCount {
		end = lastSegmentEnd
	}

	// Find min/max clip indexes and the initial sequence offset.
	durations := p.Timing.Durations
	minClip := uint32(InvalidClipIndex)
	maxClip := uint32(len(durations) - 1)
	var clipTime uint64
	clipStartOffset := startTime
	for i, d := range durations {
		nextStartOffset := clipStartOffset + uint64(d)
		if start >= nextStartOffset {
			clipStartOffset = nextStartOffset
			continue
		}
		if start >= clipStartOffset {
			minClip = uint32(i)
			clipTime = clipStartOffset
		}
		if end <= nextStartOffset {
			maxClip = uint32(i)
			break
		}
		clipStartOffset = nextStartOffset
	}

	if minClip == InvalidClipIndex {
		r.ClipCount = 0
		r.MinClipIndex = 1
		r.MaxClipIndex = 0
		return r, nil
	}

	r.MinClipIndex = minClip
	r.MaxClipIndex = maxClip
	r.ClipTime = clipTime
	r.ClipCount = maxClip - minClip + 1
	r.Ranges = make([]media.Range, r.ClipCount)

	relStart := start - clipTime
	relEnd := end - clipTime
	for i := minClip; ; i++ {
		dst := &r.Ranges[i-minClip]
		dst.Timescale = 1000
		dst.OriginalClipTime = int64(p.Timing.OriginalTimes[i])
		dst.Start = relStart
		if i >= maxClip {
			dst.End = relEnd
			break
		}
		dst.End = uint64(durations[i])
		relStart = 0
		relEnd -= uint64(durations[i])
	}

	r.ClipTime += segmentBaseTime

	clipInitial := p.Conf.SegmentIndexNoDiscontinuity(
		uint64(r.Ranges[r.ClipCount-1].OriginalClipTime) - segmentBaseTime)
	r.ClipRelativeSegmentIndex = p.SegmentIndex - clipInitial

	return r, nil
}

// StartEndRangesDiscontinuity ports
// segmenter_get_start_end_ranges_discontinuity (vod/segmenter.c:679).
// Segment numbering restarts per clip: the result carries exactly one clip
// range plus the segment index relative to the clip start.
func StartEndRangesDiscontinuity(p *ClipRangesParams) (*ClipRangesResult, error) {
	conf := p.Conf
	durations := p.Timing.Durations
	clipCount := len(durations)
	segmentIndex := p.SegmentIndex

	var clipIndex int
	var clipTime uint64
	var clipDuration uint32
	var clipStartOffset uint64
	var clipInitialSegmentIndex uint32
	var curSegmentLimit uint32

	if p.Timing.SegmentBaseTime == media.SegmentBaseTimeRelative {
		lastSegmentLimit := p.InitialSegmentIndex
		for i := 0; ; i++ {
			if i >= clipCount {
				return nil, ErrBadRequest // invalid segment index (1)
			}
			clipStartOffset = conf.StartOffset(lastSegmentLimit)
			clipDuration = durations[i]
			curSegmentLimit = conf.SegmentCount(clipStartOffset + uint64(clipDuration))
			if curSegmentLimit == InvalidSegmentCount {
				return nil, ErrBadData
			}
			if curSegmentLimit <= lastSegmentLimit {
				curSegmentLimit = lastSegmentLimit + 1
			}
			if segmentIndex < curSegmentLimit {
				clipIndex = i
				break
			}
			lastSegmentLimit = curSegmentLimit
		}

		if segmentIndex < lastSegmentLimit {
			return nil, ErrBadRequest
		}

		var start, end uint64
		start, end = conf.StartEndOffsets(segmentIndex)

		clipTime = p.Timing.Times[clipIndex]
		clipInitialSegmentIndex = lastSegmentLimit
		return finishDiscontinuityRange(p, uint32(clipIndex), clipTime, clipStartOffset, clipInitialSegmentIndex, curSegmentLimit, start, end)
	}

	var start, end uint64
	start, end = conf.StartEndOffsets(segmentIndex)
	start += p.Timing.SegmentBaseTime
	end += p.Timing.SegmentBaseTime

	found := false
	for i, ct := range p.Timing.Times {
		if i >= clipCount {
			break
		}
		clipDuration = durations[i]
		if end > ct && start < ct+uint64(clipDuration) {
			clipIndex = i
			clipTime = ct
			found = true
			break
		}
	}
	if !found {
		return nil, ErrBadRequest // invalid segment index (2)
	}

	clipStartOffset = clipTime
	clipInitialSegmentIndex = conf.SegmentIndexNoDiscontinuity(
		uint64(p.Timing.OriginalTimes[clipIndex]) - p.Timing.SegmentBaseTime)
	curSegmentLimit = conf.SegmentCount(clipTime + uint64(clipDuration) - p.Timing.SegmentBaseTime)
	if curSegmentLimit == InvalidSegmentCount {
		return nil, ErrBadData
	}

	return finishDiscontinuityRange(p, uint32(clipIndex), clipTime, clipStartOffset, clipInitialSegmentIndex, curSegmentLimit, start, end)
}

func finishDiscontinuityRange(p *ClipRangesParams, clipIdx uint32, clipTime, clipStartOffset uint64, clipInitialSegmentIndex, curSegmentLimit uint32, start, end uint64) (*ClipRangesResult, error) {
	durations := p.Timing.Durations
	clipCount := len(durations)
	clipDuration := durations[clipIdx]
	segmentIndex := p.SegmentIndex

	if start <= clipStartOffset {
		start = 0
	} else {
		start -= clipStartOffset
	}

	if segmentIndex+1 >= curSegmentLimit {
		if end > clipStartOffset+uint64(clipDuration) &&
			int(clipIdx)+1 >= clipCount &&
			!p.AllowLastSegment {
			return nil, ErrBadRequest // live last segment (1)
		}
		end = uint64(clipDuration)
	} else {
		end -= clipStartOffset
		if end > uint64(clipDuration) {
			end = uint64(clipDuration) // last segment in clip
		}
	}

	if p.KeyFrameDurations != nil {
		align := &AlignContext{
			Offset:    int64(p.Timing.FirstTime) + p.FirstKeyFrameOffset - int64(clipTime),
			Durations: p.KeyFrameDurations,
		}
		if start > 0 {
			start = uint64(AlignToKeyFrames(align, int64(start), int64(clipDuration)))
		}
		end = uint64(AlignToKeyFrames(align, int64(end), int64(clipDuration)+1))
		if end > uint64(clipDuration) {
			if int(clipIdx)+1 >= clipCount && !p.AllowLastSegment {
				return nil, ErrBadRequest // live last segment (2)
			}
			end = uint64(clipDuration)
		}
	}

	return &ClipRangesResult{
		ClipTime:     clipTime,
		MinClipIndex: clipIdx,
		MaxClipIndex: clipIdx,
		ClipCount:    1,
		Ranges: []media.Range{{
			Timescale:        1000,
			Start:            start,
			End:              end,
			OriginalClipTime: int64(p.Timing.OriginalTimes[clipIdx]),
		}},
		ClipRelativeSegmentIndex: segmentIndex - clipInitialSegmentIndex,
	}, nil
}
