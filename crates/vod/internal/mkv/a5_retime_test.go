package mkv

import (
	"testing"

	"github.com/kownip/vod/internal/media"
)

// mkvEntry builds a GOP entry the way parseBlock does on arrival: sorted and
// unsorted timecodes both start at the block timecode, and the frame linkage
// is recorded once the laces are parsed.
func mkvEntry(tc uint64, frame int) gopEntry {
	return gopEntry{
		timecode:         tc,
		unsortedTimecode: tc,
		frameIdx:         frame,
		unsortedIdx:      frame,
		laces:            1,
	}
}

// feedFrame mimics parseBlock's GOP bookkeeping (vod/mkv/mkv_format.c:1700-1742)
// for a single-frame block: append the entry, close the GOP on a keyframe and
// repush it, then record the frame. tc.frames parallels tc.frameTCs /
// tc.blockFirst exactly as parseBlock maintains them.
func feedFrame(tc *trackParseCtx, timecode uint64, key bool) {
	tc.gop = append(tc.gop, gopEntry{timecode: timecode, unsortedTimecode: timecode, frameIdx: -1, unsortedIdx: -1})
	gopFrame := &tc.gop[len(tc.gop)-1]
	if key {
		updateFrameTimestamps(tc)
		tc.gop = append(tc.gop, gopEntry{timecode: timecode, unsortedTimecode: timecode, frameIdx: -1, unsortedIdx: -1})
		gopFrame = &tc.gop[len(tc.gop)-1]
	}
	tc.frames = append(tc.frames, media.Frame{})
	tc.frameTCs = append(tc.frameTCs, timecode)
	tc.blockFirst = append(tc.blockFirst, true)
	gopFrame.frameIdx = len(tc.frames) - 1
	gopFrame.unsortedIdx = len(tc.frames) - 1
	gopFrame.laces = 1
	if tc.frameCount == 0 {
		tc.firstTimecode = timecode
	}
	tc.frameCount++
}

// TestSortGOPFramesBFrameTail pins the A5 sort contract against
// mkv_sort_gop_frames (vod/mkv/mkv_format.c:1191-1238): decode order
// I(0), P(126), B(42), B(84) plus the unsorted tail keyframe must sort to
// presentation order, the (frameIdx, laces) linkage must follow the timecode,
// and the unsorted (decode-order) fields must stay at their index. A
// high-to-low inner loop with the C's shrinking bound strands the (126, 84)
// inversion at the top of the range and wraps a duration to 4294967254.
func TestSortGOPFramesBFrameTail(t *testing.T) {
	g := []gopEntry{
		mkvEntry(0, 0),
		mkvEntry(126, 1),
		mkvEntry(42, 2),
		mkvEntry(84, 3),
		{timecode: 168, unsortedTimecode: 168, frameIdx: -1, unsortedIdx: -1},
	}
	sortGOPFrames(g)
	wantTC := []uint64{0, 42, 84, 126, 168}
	wantFrame := []int{0, 2, 3, 1, -1}
	// Unsorted fields never move: index = decode order.
	wantUnsorted := []uint64{0, 126, 42, 84, 168}
	wantUnsortedIdx := []int{0, 1, 2, 3, -1}
	for i := range g {
		if g[i].timecode != wantTC[i] {
			t.Fatalf("gop[%d].timecode = %d, want %d (%v)", i, g[i].timecode, wantTC[i], wantTC)
		}
		if g[i].frameIdx != wantFrame[i] {
			t.Fatalf("gop[%d].frameIdx = %d, want %d", i, g[i].frameIdx, wantFrame[i])
		}
		if g[i].unsortedTimecode != wantUnsorted[i] || g[i].unsortedIdx != wantUnsortedIdx[i] {
			t.Fatalf("gop[%d] unsorted = (%d, idx %d), want (%d, idx %d)",
				i, g[i].unsortedTimecode, g[i].unsortedIdx, wantUnsorted[i], wantUnsortedIdx[i])
		}
	}
}

// TestUpdateFrameTimestampsBFrameDurations drives one B-frame GOP through
// updateFrameTimestamps (port of mkv_update_frame_timestamps,
// mkv_format.c:1278-1327): every delta is non-negative, each frame gets its
// presentation interval, and pts_delay/min_pts_delay follow the C.
func TestUpdateFrameTimestampsBFrameDurations(t *testing.T) {
	tc := &trackParseCtx{}
	feedFrame(tc, 0, true)
	feedFrame(tc, 126, false)
	feedFrame(tc, 42, false)
	feedFrame(tc, 84, false)
	// Closing keyframe, still unparsed (frameIdx -1) as in parseBlock.
	tc.gop = append(tc.gop, gopEntry{timecode: 168, unsortedTimecode: 168, frameIdx: -1, unsortedIdx: -1})
	updateFrameTimestamps(tc)
	wantDur := []uint32{42, 42, 42, 42} // decode order f0..f3
	for i, f := range tc.frames {
		if f.Duration != wantDur[i] {
			t.Fatalf("frames[%d].Duration = %d, want %d", i, f.Duration, wantDur[i])
		}
	}
	if tc.totalDuration != 168 {
		t.Fatalf("totalDuration = %d, want 168", tc.totalDuration)
	}
	if tc.minPtsDelay != -42 {
		t.Fatalf("minPtsDelay = %d, want -42", tc.minPtsDelay)
	}
	// Raw (pre-normalisation) delays: decode TC minus presentation TC.
	// f1 arrived 2nd (TC 126) but presents 3rd (TC 126 sorts 3rd): +84.
	// f2 arrived 3rd (TC 42) but presents 2nd: -42.
	if got := int32(tc.frames[1].PTSDelay); got != 84 {
		t.Fatalf("frames[1].PTSDelay = %d, want 84", got)
	}
	if got := int32(tc.frames[2].PTSDelay); got != -42 {
		t.Fatalf("frames[2].PTSDelay = %d, want -42", got)
	}
}

// TestRetimeOpenGOPBoundary synthesises the A5 pathological shape without the
// 277 MB fixture: an open GOP whose leading B-frame (TC 100) decodes after
// the keyframe (TC 126) that closed the previous GOP, i.e. decode order
// I(0), P(84), B(42), I(126), B(100), P(168), I(210). The GOP-local rule
// stretches P(84) to I(126) and then counts B(100)'s [100,126) again
// (per-GOP total 278 for a 252-tick timeline); retimePresentations must tile
// the presentation order exactly.
func TestRetimeOpenGOPBoundary(t *testing.T) {
	tc := &trackParseCtx{}
	feedFrame(tc, 0, true)    // f0 I
	feedFrame(tc, 84, false)  // f1 P
	feedFrame(tc, 42, false)  // f2 B
	feedFrame(tc, 126, true)  // f3 I: closes GOP 1
	feedFrame(tc, 100, false) // f4 leading B: presents before I(126)
	feedFrame(tc, 168, false) // f5 P
	feedFrame(tc, 210, true)  // f6 I: closes GOP 2
	// Trailing close as in parseClusters: dummy past the last timecode.
	tc.gop = append(tc.gop, gopEntry{timecode: 252, unsortedTimecode: 252, frameIdx: -1, unsortedIdx: -1})
	updateFrameTimestamps(tc)

	if tc.totalDuration != 278 {
		t.Fatalf("per-GOP totalDuration = %d, want 278 (the 26-tick double count 126-100)", tc.totalDuration)
	}

	retimePresentations(tc)

	// Exact presentation tiling in decode order f0..f6; exact equality
	// subsumes non-negativity (no uint32 wrap).
	wantDur := []uint32{42, 16, 42, 42, 26, 42, 42}
	for i, f := range tc.frames {
		if f.Duration != wantDur[i] {
			t.Fatalf("frames[%d].Duration = %d, want %d", i, f.Duration, wantDur[i])
		}
	}
	if tc.totalDuration != 252 {
		t.Fatalf("retimed totalDuration = %d, want 252 (dummy - first)", tc.totalDuration)
	}
}

// TestRetimeOrderedUnchanged pins that the retime pass is a no-op for ordered
// (no B-frame) tracks: the successors match the GOP-local rule, so the
// synthetic corpus fixtures keep bit-identical tables.
func TestRetimeOrderedUnchanged(t *testing.T) {
	tc := &trackParseCtx{}
	feedFrame(tc, 0, true)
	feedFrame(tc, 42, false)
	feedFrame(tc, 83, false)
	feedFrame(tc, 126, true)
	feedFrame(tc, 168, false)
	feedFrame(tc, 210, true)
	tc.gop = append(tc.gop, gopEntry{timecode: 252, unsortedTimecode: 252, frameIdx: -1, unsortedIdx: -1})
	updateFrameTimestamps(tc)

	before := append([]media.Frame(nil), tc.frames...)
	beforeTotal := tc.totalDuration

	retimePresentations(tc)

	for i, f := range tc.frames {
		if f != before[i] {
			t.Fatalf("frames[%d] changed by retime: %+v was %+v", i, f, before[i])
		}
	}
	if tc.totalDuration != beforeTotal {
		t.Fatalf("totalDuration changed by retime: %d was %d", tc.totalDuration, beforeTotal)
	}
	if tc.totalDuration != 252 {
		t.Fatalf("totalDuration = %d, want 252", tc.totalDuration)
	}
}
