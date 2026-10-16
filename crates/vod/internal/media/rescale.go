package media

// Time rescaling. Ports the two macros in vod/media_format.h:11-12 — the
// rounding rule is a contract, not an implementation detail: every manifest
// duration, segment boundary and trun duration flows through it, and the
// reference's own test suite compares these values.

// RescaleTime ports rescale_time (vod/media_format.h:11):
//
//	(((uint64_t)time) * new_scale + cur_scale / 2) / cur_scale
//
// i.e. round-half-up on the half-scaling addition, which is NOT the same as
// rounding to nearest at the end: the bias is added before the division.
func RescaleTime(time uint64, curScale, newScale uint32) uint64 {
	if curScale == 0 {
		return 0
	}
	return (time*uint64(newScale) + uint64(curScale)/2) / uint64(curScale)
}

// RescaleTimeNeg ports rescale_time_neg (vod/media_format.h:12). The sign is
// applied around the call, so a negative input rounds its MAGNITUDE half-up and
// is then negated — it is not a symmetric round-toward-zero.
func RescaleTimeNeg(time int64, curScale, newScale uint32) int64 {
	if time >= 0 {
		return int64(RescaleTime(uint64(time), curScale, newScale))
	}
	return -int64(RescaleTime(uint64(-time), curScale, newScale))
}

// MillisecondsToTicks is the operation the segmenter and the demuxers perform
// constantly (the C spells out time*timescale/1000 in several places, e.g.
// mp4_parser.c:738 and :833). Kept separate from RescaleTime because the C does
// not consistently use the rounding macro here, and mixing the two would shift
// segment boundaries by a tick.
func MillisecondsToTicks(millis uint64, timescale uint32) uint64 {
	return millis * uint64(timescale) / 1000
}

// TicksToMilliseconds ports the reverse: (ticks * 1000) / timescale.
func TicksToMilliseconds(ticks uint64, timescale uint32) uint32 {
	if timescale == 0 {
		return 0
	}
	return uint32(ticks * 1000 / uint64(timescale))
}
