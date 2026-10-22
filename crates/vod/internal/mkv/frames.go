package mkv

import (
	"encoding/binary"
	"errors"
	"fmt"
	"sort"

	"github.com/kownip/vod/internal/ebml"
	"github.com/kownip/vod/internal/media"
)

// errAllDone unwinds the cluster walk once every track reached a key frame
// past the end time (VOD_DONE out of mkv_parse_frames, mkv_format.c:1782).
var errAllDone = errors.New("mkv: all tracks done")

// readRequest ports the outcome of mkv_get_read_frames_request
// (vod/mkv/mkv_format.c:1018-1188): the byte range to read for the frame
// window, plus the Cues-aligned time bounds (which replace the requested
// ones, in track-timescale ticks).
type readRequest struct {
	offset    uint64
	size      uint64
	startTime uint64
	endTime   uint64
	hasFrames bool
}

// getReadFramesRequest ports mkv_get_read_frames_request. It scans the Cues
// index for the cluster covering startTime, then reads forward until every
// track has a cue past endTime (so each track yields one extra frame to learn
// its duration). The extra read is readFramesExtraSize (51) bytes when every
// required track appeared in the index, else a proportional ~1s window
// (mkv_format.c:1156-1177). The endMargin parameter of the C is dead (never
// read in the function body) and is not ported.
func getReadFramesRequest(md *baseMetadata, startTime, endTime uint64) (readRequest, error) {
	const maxUint64 = ^uint64(0)
	var out readRequest
	out.startTime, out.endTime = startTime, endTime

	// Backlog G6: a pipe-written MKV has no Cues and/or no Duration. Without
	// a time index the window is the whole Segment payload (unknown Segment
	// size already resolved to EOF by GetFileLayoutSize); the cluster walk
	// then scans it, and the duration is derived from the parsed frames.
	// With a known Duration the walk still stops at the end keyframe.
	if len(md.cues) == 0 || md.durationUnknown {
		if md.layout.segmentSize == 0 {
			return out, nil
		}
		out.offset = md.layout.positionReference
		out.size = md.layout.segmentSize
		out.startTime = 0
		out.endTime = md.duration
		if md.durationUnknown {
			out.endTime = maxUint64
		}
		out.hasFrames = true
		return out, nil
	}

	readOffset := maxUint64
	var initialTime uint64
	var prevClusterPos = maxUint64
	var prevTime uint64

	var seenMask, doneMask uint64
	trackMask := func(trackID uint32) uint64 {
		for i := range md.tracks {
			if md.tracks[i].MediaInfo.TrackID == trackID {
				return uint64(1) << uint(i)
			}
		}
		return 0
	}

	align := true
	done := false
	var index cueEntry
	i := 0
	for {
		var curMask uint64
		if i < len(md.cues) {
			index = md.cues[i]
			i++
			curMask = trackMask(uint32(index.track))
			seenMask |= curMask
		} else {
			// Sentinel: end of index (mkv_format.c:1092-1097).
			index = cueEntry{time: md.duration, clusterPos: md.layout.segmentSize}
			done = true
		}

		if readOffset == maxUint64 {
			if align && out.startTime <= index.time && !done {
				out.startTime = index.time
				readOffset = index.clusterPos
				initialTime = index.time
			} else if out.startTime < index.time && prevClusterPos != maxUint64 {
				readOffset = prevClusterPos
				initialTime = prevTime
			} else if done && prevClusterPos != maxUint64 && out.startTime <= index.time {
				// Tail past the last cue but within the file: the sentinel
				// is not a real cue (nothing is stored at segmentSize), so
				// aligning to it reads nothing and errors below. The last
				// cued cluster still holds servable frames (e.g. an audio
				// tail past the last video keyframe), so read from there.
				//
				// Deviation from mkv_get_read_frames_request
				// (vod/mkv/mkv_format.c:1107-1120): the C takes the align
				// branch for the sentinel and fails with "end cue pos is
				// less than start cue pos", 404ing servable tail frames.
				// That code is dead upstream (Matroska input is disabled in
				// the shipped build, CONTEXT.md §0) and never validated; no
				// working behaviour changes, only the error becomes a read.
				// Cues are optional since backlog G6 (a pipe-written file
				// has none; getReadFramesRequest then plans the whole
				// Segment payload), so with no cues at all this still yields
				// no-frames here instead of the C's error.
				readOffset = prevClusterPos
				initialTime = prevTime
			}
		}

		if done {
			break
		}

		if out.endTime <= index.time {
			if align {
				out.endTime = index.time
				align = false
			}
			doneMask |= curMask
			if seenMask&^doneMask == 0 {
				break
			}
		}

		prevClusterPos, prevTime = index.clusterPos, index.time
	}

	if readOffset == maxUint64 {
		return out, nil // no frames
	}
	if index.clusterPos <= readOffset {
		return out, fmt.Errorf("mkv_get_read_frames_request: end cue pos is less than start cue pos: %w", ErrBadData)
	}
	out.offset = readOffset
	out.size = index.clusterPos + index.relativePos - readOffset
	out.offset += md.layout.positionReference

	// Since MKV has no per-frame duration, the window must cover one
	// additional frame per track (mkv_format.c:1156-1157).
	var allTracksMask uint64
	if len(md.tracks) < 64 {
		allTracksMask = uint64(1)<<uint(len(md.tracks)) - 1
	} else {
		allTracksMask = ^uint64(0)
	}
	var extra uint64
	if allTracksMask&^seenMask != 0 {
		// Some required tracks were not in the index: widen by ~1s of
		// scaled data (mkv_format.c:1159-1168).
		segmentDuration := uint64(1000)
		if index.time > initialTime+segmentDuration {
			segmentDuration = index.time - initialTime
		}
		extra = out.size * 1000 / segmentDuration
	} else {
		extra = readFramesExtraSize
	}
	out.size += extra
	out.hasFrames = true
	return out, nil
}

// gopEntry ports mkv_frame_timecode_t (vod/mkv/mkv_format.c:276-281): one
// pending GOP frame — its sorted timecode, its unsorted (decode-order)
// timecode, and the recorded frame indexes. Only the first lace of a block
// is recorded (mkv_format.c:1840-1848); frameIdx -1 means "not in the parsed
// frames" (a skipped pre-roll GOP, mkv_format.c:1311-1323).
type gopEntry struct {
	timecode         uint64
	unsortedTimecode uint64
	frameIdx         int
	unsortedIdx      int
	laces            uint32
	clusterTC        uint64 // cluster holding this block; feeds the D1 rule
}

// trackParseCtx ports mkv_frame_parse_track_context_t
// (vod/mkv/mkv_format.c:283-297).
type trackParseCtx struct {
	trackNumber   uint64
	done          bool
	frames        []media.Frame
	frameCount    uint32
	keyFrameCount uint32
	totalSize     uint64
	totalDuration uint64
	firstTimecode uint64
	gop           []gopEntry
	minPtsDelay   int64
	// frameTCs parallels frames: the block (presentation) timecode of each
	// recorded lace, in decode order. blockFirst marks each block's first
	// lace. They feed retimePresentations (defect A5); the C keeps no such
	// record because it assigns durations GOP-locally.
	frameTCs   []uint64
	blockFirst []bool

	// Subtitle tracks (task B1a) do not use the frame/GOP machinery: they
	// record one SubtitleBlock per lace with its own start and BlockDuration.
	// mdIndex is the track's position in md.tracks, needed because subtitle
	// contexts are kept out of frameParser.tracks (which stays the A/V list
	// the state machine and finishTracks operate on).
	subtitle  bool
	mdIndex   int
	subBlocks []media.SubtitleBlock
	truncated bool
	// Task B1c: copy the cue payload bytes out of the frame window the parser
	// already holds, so the engine's WebVTT conversion performs no extra
	// ReadAt. captureSubtitle is enabled only for the text codecs that are
	// converted; subData is parallel to subBlocks and dropped (nil) if any
	// block cannot be captured, leaving the extractor's read path in charge.
	captureSubtitle bool
	subData         [][]byte
	subDataBytes    uint64
}

// subtitleTextCodec reports whether an MKV subtitle codec is converted to
// WebVTT by the engine (and therefore worth capturing during the parse).
func subtitleTextCodec(id media.CodecID) bool {
	switch id {
	case media.CodecSRT, media.CodecASS, media.CodecSSA, media.CodecWebVTT:
		return true
	}
	return false
}

// frameParser ports mkv_frame_parse_context_t (vod/mkv/mkv_format.c:299-307)
// plus the buffer the offsets point into. buf is the frame data at file
// position bufBase; Frame.Offset is the absolute file position (bufBase +
// buffer index). The C records buffer indexes (mkv_format.c:1836); this port
// repins them at parse time (C1 stage 2) so a cached table is servable later
// by ReadAt without retaining the window.
//
// The whole-window parser (parseClusters) sets buf once and leaves bufBase
// fixed. The bounded-memory parser (parseClustersStream) loads one element at
// a time and sets bufBase to that element's base before each block, so both
// paths record identical absolute offsets.
type frameParser struct {
	buf     []byte // frame data currently loaded; Frame.Offset indexes into it
	bufBase uint64 // file offset of buf[0]
	tracks  []*trackParseCtx
	// subs holds the subtitle track contexts, keyed by Matroska track number.
	// They are deliberately not in tracks: the reader state machine and
	// finishTracks operate on A/V tracks only, so adding subtitle tracks to a
	// file cannot change an A/V frame table.
	subs map[uint64]*trackParseCtx
	// byIndex is aligned with md.tracks and includes every context (A/V and
	// subtitle), so applyTo can copy tables back without index arithmetic.
	byIndex    []*trackParseCtx
	timescale  uint32
	state      int
	startTime  uint64
	endTime    uint64
	maxFrames  uint32
	clusterTCs []uint64 // cluster timecodes in file order; feeds the D1 rule
}

// Reader states (vod/mkv/mkv_format.c:225-229).
const (
	frsWaitStartKeyFrame = iota
	frsWaitEndKeyFrame
	frsDone
)

// parseLaces ports mkv_parse_laces (vod/mkv/mkv_format.c:1498-1634): split a
// block payload into lace sizes. laceType = (flags & 0x06) >> 1: 0 none, 1
// Xiph (0xff-continued runs, last = remainder), 2 fixed-size, 3 EBML
// (first size + signed deltas, last = remainder).
//
// The returned header length is how many bytes the lace header occupies at
// the start of payload. The C advances context->cur_pos past it before
// recording the first frame (mkv_format.c:1838); callers must add it to the
// frame offset or every laced frame starts inside its header.
func parseLaces(payload []byte, flags uint8) ([]uint32, int, error) {
	switch laceType := (flags & 0x06) >> 1; laceType {
	case 0:
		return []uint32{uint32(len(payload))}, 0, nil
	case 2:
		laces, sizes := fixedLaces(payload)
		if laces < 0 {
			return nil, 0, fmt.Errorf("mkv_parse_laces: invalid fixed size lace: %w", ErrBadData)
		}
		return sizes, 1, nil
	}
	if len(payload) == 0 {
		return nil, 0, fmt.Errorf("mkv_parse_laces: overflow while reading number of laces: %w", ErrBadData)
	}
	laces := int(payload[0]) + 1
	if laces > maxLaces {
		return nil, 0, fmt.Errorf("mkv_parse_laces: too many laces: %w", ErrBadData)
	}
	sizes := make([]uint32, laces)
	rest := payload[1:]
	switch (flags & 0x06) >> 1 {
	case 1: // Xiph
		var total uint64
		for i := 0; i < laces-1; i++ {
			for {
				if len(rest) == 0 {
					return nil, 0, fmt.Errorf("mkv_parse_laces: overflow while reading xiph lace size: %w", ErrBadData)
				}
				b := rest[0]
				rest = rest[1:]
				sizes[i] += uint32(b)
				if b != 0xFF {
					break
				}
			}
			total += uint64(sizes[i])
		}
		if uint64(len(rest)) < total {
			return nil, 0, fmt.Errorf("mkv_parse_laces: laces total size overflows size left: %w", ErrBadData)
		}
		sizes[laces-1] = uint32(len(rest)) - uint32(total)
	default: // EBML
		c := &ebml.Cursor{Buf: rest, Pos: 0, End: len(rest)}
		num, _, err := c.ReadNum(4, true)
		if err != nil {
			return nil, 0, fmt.Errorf("mkv_parse_laces: initial lace size: %w", err)
		}
		if num > 0xFFFFFFFF {
			return nil, 0, fmt.Errorf("mkv_parse_laces: invalid ebml lace size: %w", ErrBadData)
		}
		sizes[0] = uint32(num)
		total := uint64(sizes[0])
		rest = rest[c.Pos:]
		for i := 1; i < laces-1; i++ {
			c := &ebml.Cursor{Buf: rest, Pos: 0, End: len(rest)}
			num, rc, err := c.ReadNum(4, true)
			if err != nil {
				return nil, 0, fmt.Errorf("mkv_parse_laces: lace size delta: %w", err)
			}
			delta := int64(num) - ((int64(1) << (uint(7*rc) - 1)) - 1)
			if delta > int64(0xFFFFFFFF-uint64(sizes[i-1])) {
				return nil, 0, fmt.Errorf("mkv_parse_laces: invalid ebml lace delta too big: %w", ErrBadData)
			}
			if delta < -int64(sizes[i-1]) {
				return nil, 0, fmt.Errorf("mkv_parse_laces: invalid ebml lace delta too small: %w", ErrBadData)
			}
			sizes[i] = uint32(int64(sizes[i-1]) + delta)
			total += uint64(sizes[i])
			rest = rest[c.Pos:]
		}
		if uint64(len(rest)) < total {
			return nil, 0, fmt.Errorf("mkv_parse_laces: laces total size overflows size left: %w", ErrBadData)
		}
		sizes[laces-1] = uint32(len(rest)) - uint32(total)
	}
	// The count byte plus every size header consumed above. rest now points
	// at the first frame's bytes.
	return sizes, len(payload) - len(rest), nil
}

// fixedLaces handles lace type 2 (mkv_format.c:1557-1571): payload (past the
// count byte) must split evenly; returns -1 when it does not.
func fixedLaces(payload []byte) (int, []uint32) {
	if len(payload) == 0 {
		return -1, nil
	}
	laces := int(payload[0]) + 1
	rest := len(payload) - 1
	if rest%laces != 0 {
		return -1, nil
	}
	sizes := make([]uint32, laces)
	for i := range sizes {
		sizes[i] = uint32(rest / laces)
	}
	return laces, sizes
}

// sortGOPFrames ports mkv_sort_gop_frames (vod/mkv/mkv_format.c:1191-1238):
// bubble-sort the GOP by timecode, leaving the last entry (the next key
// frame) in place. Bubble sort is fine: GOPs are small and nearly sorted
// without B-frames.
//
// The inner loop runs low index to high exactly like the C
// (mkv_format.c:1210-1217 advances frame1 forward, bubbling the maximum
// right so the top of the range settles every pass). A high-to-low loop
// with the same shrinking bound does NOT port it: the top pair is compared
// only on the first pass, so a B-frame reorder tail (decode order ...,
// P_late, B_early) strands an inversion at the top and updateFrameTimestamps
// then wraps a negative delta into a uint32 (defect A5).
//
// Like the C (mkv_format.c:1220-1228), only the sorted fields move: the
// timecode plus the frame linkage (frameIdx/laces). The unsorted
// (decode-order) fields stay at their index, so the pts_delay computation
// (decode TC minus presentation TC) pairs correctly. Swapping whole entries
// instead pins every pts_delay to zero on B-frame files.
func sortGOPFrames(gop []gopEntry) {
	if len(gop) < 2 {
		return
	}
	limit := len(gop) - 2
	for i := 0; i < limit; i++ {
		done := true
		for j := 1; j <= limit-i; j++ {
			a, b := j-1, j
			if gop[a].timecode <= gop[b].timecode {
				continue
			}
			// port of mkv_format.c:1220-1228 (swap frame + timecode only)
			gop[a].timecode, gop[b].timecode = gop[b].timecode, gop[a].timecode
			gop[a].frameIdx, gop[b].frameIdx = gop[b].frameIdx, gop[a].frameIdx
			gop[a].laces, gop[b].laces = gop[b].laces, gop[a].laces
			// clusterTC has no C counterpart (it feeds the D1 tail rule);
			// it describes the block, so it travels with the frame linkage.
			gop[a].clusterTC, gop[b].clusterTC = gop[b].clusterTC, gop[a].clusterTC
			done = false
		}
		if done {
			break
		}
	}
}

// updateFrameTimestamps ports mkv_update_frame_timestamps
// (vod/mkv/mkv_format.c:1278-1327): sort the pending GOP, then for each frame
// pts_delay = unsorted - sorted timecode and duration = next - current
// timecode (spread across the block's laces), tracking the minimum pts_delay
// for the final non-negative fixup. totalFramesDuration accumulates here.
//
// The durations assigned here are GOP-local and provisional: on open-GOP
// files the last sorted frame is stretched to the closing keyframe while the
// next GOP's leading B-frames reclaim part of that interval (defect A5), so
// retimePresentations re-tiles them globally once the walk is done. The
// pts_delay values assigned here are final.
func updateFrameTimestamps(tc *trackParseCtx) {
	if len(tc.gop) > 2 {
		sortGOPFrames(tc.gop)
	}
	last := len(tc.gop) - 1
	if last < 0 {
		return
	}
	if tc.gop[0].frameIdx >= 0 {
		for i := 0; i < last; i++ {
			e := &tc.gop[i]
			delay := int64(e.unsortedTimecode) - int64(e.timecode)
			tc.frames[e.unsortedIdx].PTSDelay = uint32(int32(delay))
			if delay < tc.minPtsDelay {
				tc.minPtsDelay = delay
			}
			duration := tc.gop[i+1].timecode - e.timecode
			spreadLaces(tc.frames, e.frameIdx, e.laces, uint32(duration))
			tc.totalDuration += uint64(duration)
		}
	} else {
		for i := 0; i < last; i++ {
			if delay := int64(tc.gop[i].unsortedTimecode) - int64(tc.gop[i].timecode); delay < tc.minPtsDelay {
				tc.minPtsDelay = delay
			}
		}
	}
	tc.gop = tc.gop[:0]
}

// retimePresentations re-tiles every frame duration onto the global
// presentation order (defect A5). It deliberately deviates from the
// GOP-local duration rule of mkv_update_frame_timestamps
// (vod/mkv/mkv_format.c:1305-1308), which the port otherwise follows:
//
//   - updateFrameTimestamps closes each GOP's last sorted frame at the next
//     keyframe. On open-GOP files the next GOP opens with leading B-frames
//     that present BEFORE that keyframe (measured on real_world_1min.mkv:
//     decode order ..., P(959), B(918), I(1043), B(1001), P(1126), ...).
//     The GOP-local close stretches P(959) to I(1043) (84 ticks), and the
//     next GOP then counts B(1001)'s own [1001,1043) interval a second time.
//     Each such boundary double-counts ~one frame (~42 ticks; 77 boundaries
//     ≈ 3.2 s: 63398 ticks for 60184 ticks of media). The C computes the
//     identical values (its sort is correct; only the rule itself
//     double-counts), but Matroska input is disabled in the shipped build
//     (PLAN.md D2), so no reference output pins it — ffprobe is the ground
//     truth here (1443 video frames, last PTS 60143 + 41 = 60184).
//   - Sorting every block by (timecode, decode index) and differencing
//     tiles the presentation timeline exactly: each interval is counted
//     once, every delta is non-negative, and the total is lastTC +
//     lastDur - firstTC. Wherever no leading B-frame intervenes the
//     successor is the same one the GOP-local rule used, so ordered files
//     (all synthetic corpus fixtures) are bit-identical.
//   - Block durations are still split across laces by spreadLaces (port of
//     mkv_update_laces_duration, mkv_format.c:1241-1275). The final block
//     keeps its D1 trailing duration (next cluster / default / average);
//     only the interior tiling is repaired. pts_delay/min_pts_delay are
//     untouched: decode-vs-presentation delay is inherently per-GOP.
func retimePresentations(tc *trackParseCtx) {
	n := len(tc.frames)
	if n == 0 || len(tc.frameTCs) != n || len(tc.blockFirst) != n {
		return
	}
	var starts []int
	for i := 0; i < n; i++ {
		if tc.blockFirst[i] {
			starts = append(starts, i)
		}
	}
	if len(starts) == 0 {
		return
	}
	// Presentation order; starts are already in decode order, so a stable
	// sort ties equal timecodes (laced blocks aside, one block's laces are
	// consecutive) towards the earlier-decoded block.
	order := append([]int(nil), starts...)
	sort.SliceStable(order, func(a, b int) bool { return tc.frameTCs[order[a]] < tc.frameTCs[order[b]] })
	// Lace span of each block in decode order: distance to the next block
	// head (last block runs to the end of the table).
	span := make(map[int]uint32, len(starts))
	for j, s := range starts {
		end := n
		if j+1 < len(starts) {
			end = starts[j+1]
		}
		span[s] = uint32(end - s)
	}
	var total uint64
	for k, s := range order {
		if k+1 == len(order) {
			// Last block: keep the D1 trailing duration assigned at
			// the GOP close.
			for i := s; i < n; i++ {
				total += uint64(tc.frames[i].Duration)
			}
			continue
		}
		next := tc.frameTCs[order[k+1]]
		dur := next - tc.frameTCs[s] // non-negative: order is sorted
		spreadLaces(tc.frames, s, span[s], uint32(dur))
		total += uint64(dur)
	}
	tc.totalDuration = total
}

// spreadLaces ports mkv_update_laces_duration (vod/mkv/mkv_format.c:1241-1275):
// split a lace group's duration across its laces proportionally.
func spreadLaces(frames []media.Frame, first int, laces uint32, duration uint32) {
	var prev uint32
	for i := uint32(0); i < laces; i++ {
		target := uint32(uint64(duration) * uint64(i+1) / uint64(laces))
		frames[first+int(i)].Duration = target - prev
		prev = target
	}
}

// nextClusterTimecode implements the D1 tail rule (PLAN.md §9 D1): the dummy
// timecode closing the last GOP is the next cluster's timecode when a later
// cluster exists (ok=true). Otherwise the caller falls back to the track
// default duration, then the track average.
//
// The reference instead calls mkv_estimate_next_frame_timecode
// (mkv_format.c:1330-1368), averaging total_frames_duration over past frames;
// that estimate is measurably wrong (a 89100-tick / 0.99s final frame where
// ~3000 ticks / 33ms is correct, making the last fragment ~1s too long and
// the last advertised segment 404). It is deliberately not ported.
func (p *frameParser) nextClusterTimecode(tc *trackParseCtx) (uint64, bool) {
	var lastCluster uint64
	var lastTC uint64
	for i := len(tc.gop) - 1; i >= 0; i-- {
		if tc.gop[i].frameIdx >= 0 {
			if tc.gop[i].timecode > lastTC {
				lastTC = tc.gop[i].timecode
			}
		}
	}
	for i := len(tc.gop) - 1; i >= 0; i-- {
		if tc.gop[i].frameIdx >= 0 {
			lastCluster = tc.gop[i].clusterTC
			break
		}
	}
	for _, ctc := range p.clusterTCs {
		if ctc > lastCluster && ctc > lastTC {
			return ctc, true
		}
	}
	return 0, false
}

// tailTimecode resolves the dummy timecode closing a trailing GOP: next
// cluster, else default duration, else the running average (some audio tracks,
// e.g. AAC, carry no default duration), else the last timecode itself.
func tailTimecode(p *frameParser, tc *trackParseCtx, lastTC, defaultDur uint64) uint64 {
	if dummy, ok := p.nextClusterTimecode(tc); ok {
		return dummy
	}
	if defaultDur > 0 {
		return lastTC + defaultDur
	}
	if tc.frameCount > 0 {
		if avg := tc.totalDuration / uint64(tc.frameCount); avg > 0 {
			return lastTC + avg
		}
	}
	return lastTC
}

// parseBlock ports mkv_parse_frame (vod/mkv/mkv_format.c:1637-1875): one
// block payload becomes one Frame per lace. Key rule: SimpleBlock → flags bit
// 0x80; BlockGroup → ReferenceBlock count == 0 (keyParam>=0). Timestamps are
// cluster.timecode + int16 relative (mkv_format.c:1702). Frame.Offset is the
// absolute file position (p.windowBase + buffer index); the C records the
// buffer index (mkv_format.c:1836) and this port adds the base when the frame
// is recorded, so the table never depends on the retained window.
//
// Task B1a: a subtitle track's blocks take parseSubtitleBlock instead. A
// BlockGroup's BlockDuration is honored for them (subtitle blocks have no
// successor-derived duration); SimpleBlocks pass 0.
func (p *frameParser) parseBlock(buf []byte, bufOff int, clusterTC uint64, keyParam int, blockDuration uint64) error {
	c := &ebml.Cursor{Buf: buf, Pos: 0, End: len(buf)}
	trackNum, _, err := c.ReadNum(8, true)
	if err != nil {
		return fmt.Errorf("mkv_parse_frame: track number: %w", err)
	}
	var tc *trackParseCtx
	for _, t := range p.tracks {
		if trackNum == t.trackNumber {
			tc = t
			break
		}
	}
	if tc == nil {
		if sub := p.subs[trackNum]; sub != nil {
			return p.parseSubtitleBlock(sub, buf, c.Pos, bufOff, clusterTC, blockDuration)
		}
		return nil // unneeded track (mkv_format.c:1665-1670)
	}
	if tc.done {
		return nil
	}
	if len(buf)-c.Pos < 3 {
		return fmt.Errorf("mkv_parse_frame: block too small: %w", ErrBadData)
	}
	relTC := int16(binary.BigEndian.Uint16(buf[c.Pos : c.Pos+2]))
	flags := buf[c.Pos+2]
	laceOff := bufOff + c.Pos + 3
	signed := int64(clusterTC) + int64(relTC)
	if signed < 0 {
		return fmt.Errorf("mkv_parse_frame: negative timecode: %w", ErrBadData)
	}
	frameTC := uint64(signed)

	if len(tc.gop) > maxGOPFrames {
		return fmt.Errorf("mkv_parse_frame: gop size exceeds the limit: %w", ErrBadData)
	}
	tc.gop = append(tc.gop, gopEntry{timecode: frameTC, unsortedTimecode: frameTC, frameIdx: -1, unsortedIdx: -1, clusterTC: clusterTC})
	gopFrame := &tc.gop[len(tc.gop)-1]

	keyFrame := keyParam
	if keyFrame == -1 {
		if flags&0x80 != 0 {
			keyFrame = 1
		} else {
			keyFrame = 0
		}
	}
	if keyFrame == 0 {
		if p.state == frsWaitStartKeyFrame {
			return nil
		}
	} else {
		updateFrameTimestamps(tc)
		// Repush following the reset, as the C does (mkv_format.c:1735).
		tc.gop = append(tc.gop, gopEntry{timecode: frameTC, unsortedTimecode: frameTC, frameIdx: -1, unsortedIdx: -1, clusterTC: clusterTC})
		gopFrame = &tc.gop[len(tc.gop)-1]
		switch p.state {
		case frsWaitStartKeyFrame:
			// Wait for a keyframe on the first track only (video in a
			// muxed stream — mkv_format.c:1746).
			//
			// Deviation from the C: the C returns early (dropping the
			// frame) for ANY non-first-track keyframe while waiting,
			// even when its timecode is inside the window. That loses
			// the leading audio frame of every fixture (the first
			// audio block precedes the first video keyframe in file
			// order), disagreeing with ffprobe by one packet. An
			// in-window keyframe is recorded; only the state
			// transition still waits for the first track.
			if frameTC < p.startTime {
				return nil
			}
			if tc != p.tracks[0] {
				break
			}
			p.state = frsWaitEndKeyFrame
		case frsWaitEndKeyFrame:
			if frameTC < p.endTime || tc != p.tracks[0] {
				break
			}
			p.state = frsDone
			fallthrough
		case frsDone:
			tc.done = true
			for _, t := range p.tracks {
				if !t.done {
					return nil
				}
			}
			return errAllDone
		}
	}

	laceSizes, laceHdr, err := parseLaces(buf[c.Pos+3:], flags)
	if err != nil {
		return err
	}
	if len(laceSizes) > maxLaces {
		return fmt.Errorf("mkv_parse_frame: too many laces: %w", ErrBadData)
	}
	// Frame data starts past the lace header (count byte + size fields),
	// not at it: without this, laced frames point into the header bytes.
	off := laceOff + laceHdr
	for i, size := range laceSizes {
		if tc.frameCount >= p.maxFrames {
			return fmt.Errorf("mkv_parse_frame: frame count exceeds the limit: %w", ErrBadData)
		}
		tc.frames = append(tc.frames, media.Frame{
			Offset:   p.bufBase + uint64(off),
			Size:     size,
			KeyFrame: uint32(keyFrame),
		})
		// port of mkv_format.c:1836-1848 (frame initialisation): record the
		// block timecode per lace for the A5 retime pass. All laces of one
		// block share its timecode; blockFirst marks the block head.
		tc.frameTCs = append(tc.frameTCs, frameTC)
		tc.blockFirst = append(tc.blockFirst, i == 0)
		off += int(size)
		if i == 0 {
			gopFrame.frameIdx = len(tc.frames) - 1
			gopFrame.unsortedIdx = len(tc.frames) - 1
			gopFrame.laces = uint32(len(laceSizes))
			if tc.frameCount == 0 {
				tc.firstTimecode = frameTC
			}
		}
		tc.frameCount++
		tc.keyFrameCount += uint32(keyFrame)
		tc.totalSize += uint64(size)
	}
	return nil
}

// parseSubtitleBlock records one subtitle block (one SubtitleBlock per lace):
// the payload range as an absolute file position plus the block's start and,
// when the container carried one, its BlockDuration. pos is the offset of the
// two timing bytes within buf; bufOff is buf's offset within the loaded frame
// data, and that data lives at p.bufBase in the file (the whole-window and
// streaming parsers use the same arithmetic as parseBlock).
//
// Subtitle blocks never enter the GOP/state-machine bookkeeping: a cue is not
// a keyframe, and durations are explicit rather than successor-derived. The
// block count is capped so a malformed file cannot grow the table without
// bound; SubtitleTruncated then tells the extractor to drop the track instead
// of converting a partial document.
func (p *frameParser) parseSubtitleBlock(tc *trackParseCtx, buf []byte, pos, bufOff int, clusterTC, blockDuration uint64) error {
	if len(buf)-pos < 3 {
		return fmt.Errorf("mkv_parse_frame: block too small: %w", ErrBadData)
	}
	relTC := int16(binary.BigEndian.Uint16(buf[pos : pos+2]))
	flags := buf[pos+2]
	signed := int64(clusterTC) + int64(relTC)
	if signed < 0 {
		return fmt.Errorf("mkv_parse_frame: negative timecode: %w", ErrBadData)
	}
	startMS := uint32(media.RescaleTime(uint64(signed), p.timescale, 1000))
	var durationMS uint32
	if blockDuration > 0 {
		durationMS = uint32(media.RescaleTime(blockDuration, p.timescale, 1000))
	}
	laceSizes, laceHdr, err := parseLaces(buf[pos+3:], flags)
	if err != nil {
		return err
	}
	off := bufOff + pos + 3 + laceHdr
	for _, size := range laceSizes {
		if len(tc.subBlocks) >= maxSubtitleBlocks {
			tc.truncated = true
			return nil
		}
		tc.subBlocks = append(tc.subBlocks, media.SubtitleBlock{
			Offset:     p.bufBase + uint64(off),
			Size:       size,
			StartMS:    startMS,
			DurationMS: durationMS,
		})
		// Task B1c: the payload is inside buf; copy it out while it is here.
		// off is relative to the frame data at p.bufBase, buf starts at
		// bufOff, so the payload starts at off-bufOff in buf.
		if tc.captureSubtitle {
			rel := off - bufOff
			if tc.subDataBytes+uint64(size) > maxSubtitlePayloadBytes {
				tc.truncated = true
				tc.captureSubtitle = false
				tc.subData = nil
			} else if rel >= 0 && rel+int(size) <= len(buf) {
				tc.subData = append(tc.subData, append([]byte(nil), buf[rel:rel+int(size)]...))
				tc.subDataBytes += uint64(size)
			} else {
				tc.captureSubtitle = false
				tc.subData = nil
			}
		}
		off += int(size)
	}
	return nil
}

// parseBlockGroup ports mkv_block_group (vod/mkv/mkv_format.c:1878-1917):
// count ReferenceBlocks (mkv_reference_block counts only, :1920-1930), then
// parse the Block payload with key = (references == 0). BlockDuration is read
// for subtitle tracks (task B1a); audio/video frames ignore it as before.
func (p *frameParser) parseBlockGroup(c *ebml.Cursor, end int, clusterTC uint64) error {
	var block []byte
	var blockOff int
	var references uint32
	var blockDuration uint64
	inner := []*ebml.Spec{
		{ID: IDBlock, Type: ebml.TypeCustom, Truncate: true, Custom: func(c *ebml.Cursor, end int) error {
			block = c.Buf[c.Pos:end]
			blockOff = c.Pos
			return nil
		}},
		{ID: IDReferenceBlock, Type: ebml.TypeCustom, Custom: func(c *ebml.Cursor, end int) error {
			references++
			return nil
		}},
		{ID: IDBlockDuration, Type: ebml.TypeUint, Set: func(v ebml.Value) { blockDuration = v.Uint }},
	}
	sub := &ebml.Cursor{Buf: c.Buf, Pos: c.Pos, End: end}
	if err := sub.ParseMaster(inner); err != nil {
		return err
	}
	if len(block) == 0 {
		return fmt.Errorf("mkv_block_group: block group without block element: %w", ErrBadData)
	}
	key := 0
	if references == 0 {
		key = 1
	}
	return p.parseBlock(block, blockOff, clusterTC, key, blockDuration)
}

// clusterSpecs ports mkv_spec_cluster_fields (vod/mkv/mkv_format.c:177-187):
// Timecode plus the two CUSTOM block forms (both TRUNCATE).
func (p *frameParser) clusterSpecs(cluster *uint64) []*ebml.Spec {
	return []*ebml.Spec{
		{ID: IDClusterTimecode, Type: ebml.TypeUint, Set: func(v ebml.Value) { *cluster = v.Uint }},
		{ID: IDSimpleBlock, Type: ebml.TypeCustom, Truncate: true, Custom: func(c *ebml.Cursor, end int) error {
			// mkv_simple_block (mkv_format.c:1933-1942): key from flags.
			return p.parseBlock(c.Buf[c.Pos:end], c.Pos, *cluster, -1, 0)
		}},
		{ID: IDBlockGroup, Type: ebml.TypeCustom, Truncate: true, Custom: func(c *ebml.Cursor, end int) error {
			return p.parseBlockGroup(c, end, *cluster)
		}},
	}
}

// parseClusters ports mkv_parse_frames (vod/mkv/mkv_format.c:1945-2099): walk
// every Cluster in the window, closing each track's GOP on key frames, then
// close the trailing GOP per track and normalise pts_delay non-negative.
func (p *frameParser) parseClusters(defaultDurs []uint64) error {
	c := &ebml.Cursor{Buf: p.buf, Pos: 0, End: len(p.buf)}
	for c.Pos < c.End {
		id, _, err := c.ReadID()
		if err != nil {
			// A truncated tail element ends the walk only if all tracks
			// are already done; otherwise the window is corrupt. The C
			// propagates the error (mkv_format.c:2025-2031).
			return err
		}
		if id != IDCluster {
			if err := c.ParseElement(nil); err != nil {
				return err
			}
			continue
		}
		size, err := c.ReadSize(true) // MASTER | TRUNCATE (mkv_format.c:185)
		if err != nil {
			return err
		}
		end := c.Pos + int(size)
		if end > c.End {
			return fmt.Errorf("mkv cluster overflows scope: %w", ErrBadData)
		}
		var clusterTC uint64
		sub := &ebml.Cursor{Buf: c.Buf, Pos: c.Pos, End: end}
		err = sub.ParseMaster(p.clusterSpecs(&clusterTC))
		c.Pos = end
		if err != nil {
			if errors.Is(err, errAllDone) {
				break
			}
			return err
		}
		p.clusterTCs = append(p.clusterTCs, clusterTC)
	}

	p.finishTracks(defaultDurs)
	return nil
}

// finishTracks closes the trailing GOP of every track, applies the A5 retime
// and normalises pts_delay. It is the post-walk half of parseClusters, shared
// by the whole-window and streaming parsers so both produce identical tables.
func (p *frameParser) finishTracks(defaultDurs []uint64) {
	for _, tc := range p.tracks {
		if tc.frameCount == 0 {
			continue
		}
		// defaultDurs is indexed by md.tracks position, which subtitle
		// contexts (absent from p.tracks) would otherwise shift.
		var defaultDur uint64
		if tc.mdIndex < len(defaultDurs) {
			defaultDur = defaultDurs[tc.mdIndex]
		}
		if !tc.done && len(tc.gop) > 0 {
			// Close the last GOP. D1: the dummy timecode comes from the
			// next cluster when one exists, else the track default.
			lastTC := tc.gop[len(tc.gop)-1].timecode
			for _, e := range tc.gop {
				if e.frameIdx >= 0 && e.timecode > lastTC {
					lastTC = e.timecode
				}
			}
			dummy := tailTimecode(p, tc, lastTC, defaultDur)
			tc.gop = append(tc.gop, gopEntry{timecode: dummy, unsortedTimecode: dummy, frameIdx: -1, unsortedIdx: -1})
			updateFrameTimestamps(tc)
		}
		// A5: re-tile durations onto the global presentation order (no-op
		// for ordered tracks). Runs before the pts_delay normalisation it
		// does not interact with.
		retimePresentations(tc)
		if tc.minPtsDelay != 0 {
			// Make pts_delay non-negative (mkv_format.c:2061-2083).
			for j := range tc.frames {
				tc.frames[j].PTSDelay = uint32(int32(tc.frames[j].PTSDelay) - int32(tc.minPtsDelay))
			}
		}
	}
}

// ParseAll reads a whole Matroska file in memory: layout, metadata, the
// Cues-selected frame window, and the frame tables. It is the test and tool
// entry point; the Demuxer methods below serve the same pipeline in AGAIN
// stages for the server.
//
// Frame.Offset values are absolute file positions (the window's file offset
// is added at parse time, C1 stage 2), so every frame indexes data, not the
// retained window. md.FrameData still returns the parsed window for
// test-only containment checks (offsets must fall inside
// [readOffset, readOffset+len(window))).
func ParseAll(data []byte, params media.ParseParams) ([]media.Track, *baseMetadata, error) {
	return ParseAllWithSource(data, params, sourceTags{})
}

// ParseAllWithSource adds the sequence label/language override (test only).
func ParseAllWithSource(data []byte, params media.ParseParams, src sourceTags) ([]media.Track, *baseMetadata, error) {
	layout, err := GetFileLayout(data)
	if err != nil {
		return nil, nil, err
	}
	parts, err := metadataParts(data, layout, ^uint64(0))
	if err != nil {
		return nil, nil, err
	}
	md, err := parseMetadata(params, parts, src)
	if err != nil {
		return nil, nil, err
	}
	md.layout = *layout
	if params.Range != nil {
		scale := params.Range.Timescale
		if scale == 0 {
			scale = 1000
		}
		md.startTime = media.RescaleTime(params.Range.Start, scale, md.timescale)
		md.endTime = media.RescaleTime(params.Range.End, scale, md.timescale)
	} else {
		md.startTime, md.endTime = 0, md.duration
	}
	md.maxFrameCount = params.MaxFrameCount
	if md.maxFrameCount == 0 {
		md.maxFrameCount = ^uint32(0)
	}
	req, err := getReadFramesRequest(md, md.startTime, md.endTime)
	if err != nil {
		return nil, nil, err
	}
	if !req.hasFrames {
		return md.tracks, md, nil
	}
	md.startTime, md.endTime = req.startTime, req.endTime
	md.readOffset = req.offset
	if req.offset+req.size > uint64(len(data)) {
		// The window runs past the buffer (a short read in server use);
		// clamp to what is present: the terminating keyframe headers are
		// what matters, and they are at the window head.
		if req.offset >= uint64(len(data)) {
			return nil, nil, fmt.Errorf("mkv frame window beyond buffer: %w", ErrBadData)
		}
		req.size = uint64(len(data)) - req.offset
	}
	if err := parseFrameWindow(data[req.offset:req.offset+req.size], md, req.offset); err != nil {
		return nil, nil, err
	}
	md.frameWindow = data[req.offset : req.offset+req.size]
	out := make([]media.Track, len(md.tracks))
	copy(out, md.tracks)
	return out, md, nil
}

// metadataParts extracts the Info/Tracks/Cues payloads plus the encoded
// layout, in Section* order.
func metadataParts(data []byte, layout *fileLayout, sizeLimit uint64) ([][]byte, error) {
	parts := make([][]byte, SectionCount)
	want := map[int]uint32{SectionInfo: IDInfo, SectionTracks: IDTracks, SectionCues: IDCues}
	for _, sp := range layout.positions {
		payload, _, err := sectionData(data, sp.pos, want[sp.index], sizeLimit)
		if err != nil {
			return nil, err
		}
		parts[sp.index] = payload
		sizeLimit -= uint64(len(payload))
	}
	parts[SectionLayout] = encodeLayout(layout)
	return parts, nil
}

// parseFrameWindow runs the cluster walk over one frame-data window and
// attaches the resulting tables to md.tracks. windowBase is the file offset
// of window[0]; every Frame.Offset is recorded as windowBase + buffer index
// (C1 stage 2: absolute file positions, repinning the C's buffer indexes,
// mkv_format.c:1836, at parse time).
//
// This is the whole-window reference implementation. The server uses
// parseFrameWindowStream (bounded memory); tests compare the two.
func parseFrameWindow(window []byte, md *baseMetadata, windowBase uint64) error {
	p := newFrameParser(md)
	p.buf = window
	p.bufBase = windowBase
	if err := p.parseClusters(md.defaultDurs); err != nil {
		return err
	}
	p.applyTo(md)
	for i := range md.tracks {
		deriveDTS(&md.tracks[i], window, windowBase)
	}
	return nil
}

// newFrameParser builds the parser state for md, one track context per parsed
// track. startTime/endTime/maxFrames come from the metadata (set by the
// ReadFrames planning step or ParseAll).
func newFrameParser(md *baseMetadata) *frameParser {
	p := &frameParser{
		state:     frsWaitStartKeyFrame,
		startTime: md.startTime,
		endTime:   md.endTime,
		maxFrames: md.maxFrameCount,
		timescale: md.timescale,
		subs:      make(map[uint64]*trackParseCtx),
		byIndex:   make([]*trackParseCtx, len(md.tracks)),
	}
	for i := range md.tracks {
		tc := &trackParseCtx{
			trackNumber: uint64(md.tracks[i].MediaInfo.TrackID),
			mdIndex:     i,
		}
		p.byIndex[i] = tc
		// Subtitle tracks are recorded outside the A/V state machine (task
		// B1a): their blocks are cues with explicit timing, not key frames.
		if md.tracks[i].MediaInfo.MediaType == media.MediaTypeSubtitle {
			tc.subtitle = true
			tc.captureSubtitle = subtitleTextCodec(md.tracks[i].MediaInfo.CodecID)
			p.subs[tc.trackNumber] = tc
			continue
		}
		p.tracks = append(p.tracks, tc)
	}
	return p
}

// applyTo copies the parsed per-track tables onto md.tracks and, for a
// file whose Segment carried no Duration, derives the duration from the frames
// (backlog G6).
func (p *frameParser) applyTo(md *baseMetadata) {
	for i := range md.tracks {
		tc := p.byIndex[i]
		if tc == nil {
			continue
		}
		if tc.subtitle {
			md.tracks[i].SubtitleBlocks = tc.subBlocks
			md.tracks[i].SubtitleTruncated = tc.truncated
			// Only hand over a complete, parallel copy; a partial capture
			// leaves SubtitlePayloads nil so the extractor reads instead.
			if len(tc.subData) > 0 && len(tc.subData) == len(tc.subBlocks) {
				md.tracks[i].SubtitlePayloads = tc.subData
			}
			continue
		}
		md.tracks[i].Frames = tc.frames
		md.tracks[i].FrameCount = tc.frameCount
		md.tracks[i].KeyFrameCount = tc.keyFrameCount
		md.tracks[i].TotalFramesSize = tc.totalSize
		md.tracks[i].TotalFramesDuration = tc.totalDuration
		md.tracks[i].FirstFrameTimeOffset = tc.firstTimecode
	}
	if md.durationUnknown {
		md.deriveDuration(p.tracks)
	}
}

// readWindowChunk is the fixed read-ahead of the streaming frame-window
// parser: 8 MiB. The whole cluster region is walked chunk by chunk, so a cold
// parse allocates one chunk (plus the largest single element), never the file
// (gap-verification C9). Tests lower it through parseFrameWindowStreamChunk to
// force element and block boundaries onto a window edge.
const readWindowChunk = 8 << 20

// WindowReader supplies the planned MKV frame window on demand. ReadWindow
// fills dst with the bytes at absolute file offset off and returns how many it
// filled. The frame parser never asks for bytes outside [start, end) of the
// planned window, and a short read inside it is a truncation.
//
// The engine implements it over the source File (internal/httpx), reusing the
// already-read identification head for the window prefix; tests implement it
// over an in-memory file.
type WindowReader interface {
	ReadWindow(dst []byte, off uint64) (int, error)
}

// windowStream is a rolling, reused buffer over the frame window [start,end).
// It keeps the not-yet-consumed tail when the anchor moves forward (a memmove,
// not a re-read), so every file byte crosses the wire at most once while the
// allocation stays at chunk size (or the largest single element).
type windowStream struct {
	r     WindowReader
	start uint64
	end   uint64
	chunk uint64

	buf    []byte
	bufOff uint64
	bufLen int
}

func newWindowStream(r WindowReader, start, size, chunk uint64) *windowStream {
	if chunk == 0 {
		chunk = readWindowChunk
	}
	return &windowStream{r: r, start: start, end: start + size, chunk: chunk}
}

// fill returns the bytes at [off, off+need), loading them (plus at most chunk
// bytes of read-ahead) when the rolling buffer does not cover them. The
// returned slice is valid only until the next fill call.
func (s *windowStream) fill(off, need uint64) ([]byte, uint64, error) {
	if need == 0 {
		return nil, off, nil
	}
	if off < s.start || off+need > s.end {
		return nil, 0, fmt.Errorf("mkv frame window: read [%d,+%d) outside [%d,%d): %w",
			off, need, s.start, s.end, ErrBadData)
	}
	if s.bufLen > 0 && off >= s.bufOff && off+need <= s.bufOff+uint64(s.bufLen) {
		rel := off - s.bufOff
		return s.buf[rel : rel+need], off, nil
	}
	// Move the anchor to off, keeping the unconsumed tail of the current
	// buffer. Forward-only parsing makes this a memmove, never a re-read.
	// The tail is captured before a possible reallocation: growing the
	// buffer must not drop bytes that were already read.
	var tail []byte
	if off >= s.bufOff && off < s.bufOff+uint64(s.bufLen) {
		tail = s.buf[int(off-s.bufOff):s.bufLen]
	}
	s.bufOff = off
	target := s.chunk
	if target < need {
		target = need
	}
	if off+target > s.end {
		target = s.end - off
	}
	if uint64(cap(s.buf)) < target {
		s.buf = make([]byte, target)
	}
	s.buf = s.buf[:target]
	keep := copy(s.buf, tail)
	n, err := s.r.ReadWindow(s.buf[keep:], off+uint64(keep))
	if err != nil {
		return nil, 0, err
	}
	s.bufLen = keep + n
	if uint64(s.bufLen) < need {
		return nil, 0, fmt.Errorf("mkv frame window: short read at offset %d (%d of %d bytes): %w",
			off, s.bufLen, need, ErrBadData)
	}
	return s.buf[:need], off, nil
}

// readID reads the element id at pos, bounded by the enclosing scope like an
// ebml cursor would.
func (s *windowStream) readID(pos, scopeEnd uint64) (uint32, int, error) {
	avail := scopeEnd - pos
	if avail > 4 {
		avail = 4
	}
	buf, _, err := s.fill(pos, avail)
	if err != nil {
		return 0, 0, err
	}
	c := &ebml.Cursor{Buf: buf, Pos: 0, End: len(buf)}
	return c.ReadID()
}

// readSize reads the element size at pos and resolves its payload position.
// truncate mirrors the EBML spec flag: a declared size running past the scope
// is clamped instead of rejected. Unknown sizes consume the rest of the scope.
func (s *windowStream) readSize(pos, scopeEnd uint64, truncate bool) (size, payload uint64, err error) {
	avail := scopeEnd - pos
	if avail > 8 {
		avail = 8
	}
	buf, _, err := s.fill(pos, avail)
	if err != nil {
		return 0, 0, err
	}
	c := &ebml.Cursor{Buf: buf, Pos: 0, End: len(buf)}
	val, numBytes, err := c.ReadNum(8, true)
	if err != nil {
		return 0, 0, err
	}
	payload = pos + uint64(numBytes)
	switch {
	case ebml.IsUnknownSize(val, numBytes):
		size = scopeEnd - payload
	case payload+val > scopeEnd:
		if !truncate {
			return 0, 0, fmt.Errorf("ebml: bad data: ebml_read_size: size greater than the remaining stream bytes: %w", ebml.ErrBadData)
		}
		size = scopeEnd - payload
	default:
		size = val
	}
	return size, payload, nil
}

// parseFrameWindowStream parses the Cues-selected window [offset,
// offset+size) without retaining it: the cluster region is walked through a
// fixed-size rolling window. Output is identical to parseFrameWindow over the
// same range (TestWindowStreamEquivalence).
func parseFrameWindowStream(md *baseMetadata, r WindowReader, offset, size uint64) error {
	return parseFrameWindowStreamChunk(md, r, offset, size, readWindowChunk)
}

// parseFrameWindowStreamChunk is parseFrameWindowStream with an explicit
// window size (tests use tiny values to put boundaries everywhere).
func parseFrameWindowStreamChunk(md *baseMetadata, r WindowReader, offset, size, chunk uint64) error {
	if size == 0 {
		return fmt.Errorf("mkv_read_frames: empty frame data: %w", ErrBadData)
	}
	p := newFrameParser(md)
	p.bufBase = offset
	s := newWindowStream(r, offset, size, chunk)
	if err := p.parseClustersStream(s); err != nil {
		return err
	}
	p.finishTracks(md.defaultDurs)
	p.applyTo(md)
	return nil
}

// parseClustersStream ports parseClusters for a rolling window: walk every
// top-level element, parse Cluster children one at a time (Timecode,
// SimpleBlock, BlockGroup), and skip everything else by size without reading
// it. The parser state machine and the D1/A5 bookkeeping are shared with the
// whole-window path.
func (p *frameParser) parseClustersStream(s *windowStream) error {
	pos := s.start
	for pos < s.end {
		id, idLen, err := s.readID(pos, s.end)
		if err != nil {
			return err
		}
		size, payload, err := s.readSize(pos+uint64(idLen), s.end, id == IDCluster)
		if err != nil {
			return err
		}
		if id != IDCluster {
			// Unknown/non-cluster top-level element: skip its payload
			// (mkv_parse_frames' ParseElement(nil) branch).
			pos = payload + size
			continue
		}
		var clusterTC uint64
		if err := p.parseClusterStream(s, payload, payload+size, &clusterTC); err != nil {
			if errors.Is(err, errAllDone) {
				break
			}
			return err
		}
		p.clusterTCs = append(p.clusterTCs, clusterTC)
		pos = payload + size
	}
	return nil
}

// parseClusterStream walks one Cluster's children with the same spec table as
// clusterSpecs: Timecode is a uint (strict size), SimpleBlock and BlockGroup
// are truncated custom elements, anything else is skipped by size.
func (p *frameParser) parseClusterStream(s *windowStream, pos, end uint64, clusterTC *uint64) error {
	for pos < end {
		id, idLen, err := s.readID(pos, end)
		if err != nil {
			return err
		}
		truncate := id == IDSimpleBlock || id == IDBlockGroup
		size, payload, err := s.readSize(pos+uint64(idLen), end, truncate)
		if err != nil {
			return err
		}
		childEnd := payload + size
		switch id {
		case IDClusterTimecode:
			if size > 8 {
				return fmt.Errorf("ebml: bad data: ebml_parse_element: invalid size for element: %w", ebml.ErrBadData)
			}
			*clusterTC = 0
			if size > 0 {
				buf, _, err := s.fill(payload, size)
				if err != nil {
					return err
				}
				var v uint64
				for _, b := range buf {
					v = v<<8 | uint64(b)
				}
				*clusterTC = v
			}
		case IDSimpleBlock:
			buf, base := []byte(nil), payload
			if size > 0 {
				var err error
				buf, base, err = s.fill(payload, size)
				if err != nil {
					return err
				}
			}
			p.bufBase = base
			if err := p.parseBlock(buf, 0, *clusterTC, -1, 0); err != nil {
				return err
			}
		case IDBlockGroup:
			buf, base := []byte(nil), payload
			if size > 0 {
				var err error
				buf, base, err = s.fill(payload, size)
				if err != nil {
					return err
				}
			}
			p.bufBase = base
			sub := &ebml.Cursor{Buf: buf, Pos: 0, End: len(buf)}
			if err := p.parseBlockGroup(sub, len(buf), *clusterTC); err != nil {
				return err
			}
		}
		pos = childEnd
	}
	return nil
}

// ReadFramesWindow parses the frame window planned by ReadFrames
// ([offset, offset+size)) by streaming it through r with a fixed window. It
// produces the same tables as ReadFrames with the whole window in memory; the
// window itself is never retained (md.frameWindow stays nil).
func (Demuxer) ReadFramesWindow(base media.BaseMetadata, r WindowReader, offset, size uint64) (media.TrackArray, error) {
	md, ok := base.(*baseMetadata)
	if !ok {
		return media.TrackArray{}, fmt.Errorf("mkv_read_frames: bad base metadata: %w", ErrBadData)
	}
	md.readOffset = offset
	if err := parseFrameWindowStream(md, r, offset, size); err != nil {
		return media.TrackArray{}, err
	}
	return trackArrayOf(md), nil
}

// deriveDuration fills a missing Segment Duration from the parsed frames
// (backlog G6): the media end is the largest track end, where a track's end
// is its first recorded timecode plus the total of its (retiled) frame
// durations. Every track then shares that duration, which is the rule the
// normal metadata path applies when Info carries one.
func (m *baseMetadata) deriveDuration(tracks []*trackParseCtx) {
	var maxEnd uint64
	for _, tc := range tracks {
		if tc.frameCount == 0 {
			continue
		}
		end := tc.firstTimecode + tc.totalDuration
		if end > maxEnd {
			maxEnd = end
		}
	}
	if maxEnd == 0 {
		return
	}
	m.duration = maxEnd
	m.durationUnknown = false
	millis := uint32(media.RescaleTime(maxEnd, m.timescale, 1000))
	for i := range m.tracks {
		m.tracks[i].MediaInfo.Duration = maxEnd
		m.tracks[i].MediaInfo.FullDuration = maxEnd
		m.tracks[i].MediaInfo.DurationMillis = millis
	}
}

// Demuxer implements media.Demuxer (vod/media_format.h:335-400, mkv_format
// at mkv_format.c:2242-2251) over the same pipeline as ParseAll.
type Demuxer struct{}

// ID ports FORMAT_ID_MKV.
func (Demuxer) ID() media.FormatID { return media.FormatIDMKV }

// Name ports the "mkv" format name.
func (Demuxer) Name() string { return "mkv" }

// InitMetadataReader ports mkv_metadata_reader_init.
func (Demuxer) InitMetadataReader(buf []byte, maxMetadataSize uint64) (media.MetadataReader, error) {
	return InitMetadataReader(buf, maxMetadataSize)
}

// ParseMetadata ports mkv_metadata_parse.
func (Demuxer) ParseMetadata(p media.ParseParams, parts [][]byte) (media.BaseMetadata, error) {
	return ParseMetadata(p, parts)
}

// ReadFrames ports mkv_read_frames (vod/mkv/mkv_format.c:2188-2240). With
// frameData == nil it plans the Cues-selected window and returns
// media.ErrAgain; with frameData set it parses the window into frame tables.
func (Demuxer) ReadFrames(p media.ParseParams, base media.BaseMetadata, seg media.SegmenterConf, cache media.ReadCacheState, frameData []byte) (media.TrackArray, media.ReadRequest, error) {
	md, ok := base.(*baseMetadata)
	if !ok {
		return media.TrackArray{}, media.ReadRequest{}, fmt.Errorf("mkv_read_frames: bad base metadata: %w", ErrBadData)
	}
	if frameData == nil {
		if md.parseFrames {
			// Window already planned; the caller lost the request.
			return media.TrackArray{}, media.ReadRequest{}, fmt.Errorf("mkv_read_frames: missing frame data: %w", ErrBadData)
		}
		scale := uint32(1000)
		var start, end uint64
		if p.Range != nil {
			scale = p.Range.Timescale
			if scale == 0 {
				scale = 1000
			}
			start, end = p.Range.Start, p.Range.End
		} else {
			end = uint64(md.duration) * uint64(scale) / uint64(md.timescale)
		}
		md.startTime = media.RescaleTime(start, scale, md.timescale)
		md.endTime = media.RescaleTime(end, scale, md.timescale)
		md.maxFrameCount = p.MaxFrameCount
		if md.maxFrameCount == 0 {
			md.maxFrameCount = ^uint32(0)
		}
		md.parseFrames = true
		req, err := getReadFramesRequest(md, md.startTime, md.endTime)
		if err != nil {
			return media.TrackArray{}, media.ReadRequest{}, err
		}
		if !req.hasFrames {
			return trackArrayOf(md), media.ReadRequest{}, nil
		}
		md.startTime, md.endTime = req.startTime, req.endTime
		md.readOffset = req.offset
		if p.MaxFramesSize != 0 && req.size > p.MaxFramesSize {
			return media.TrackArray{}, media.ReadRequest{}, fmt.Errorf("mkv_prepare_read_frames_request: read size exceeds the limit: %w", ErrBadRequest)
		}
		return media.TrackArray{}, media.ReadRequest{Offset: req.offset, Size: req.size}, media.ErrAgain
	}
	window := frameData
	if uint64(len(window)) == 0 {
		return media.TrackArray{}, media.ReadRequest{}, fmt.Errorf("mkv_read_frames: empty frame data: %w", ErrBadData)
	}
	// window covers [md.readOffset, md.readOffset+len(window)): the planned
	// Cues-selected range. Offsets are recorded absolute (C1 stage 2), so
	// the table is servable later by ReadAt without this buffer.
	if err := parseFrameWindow(window, md, md.readOffset); err != nil {
		return media.TrackArray{}, media.ReadRequest{}, err
	}
	md.frameWindow = window
	return trackArrayOf(md), media.ReadRequest{}, nil
}

func trackArrayOf(md *baseMetadata) media.TrackArray {
	var out media.TrackArray
	out.Tracks = md.tracks
	out.TotalTrackCount = uint32(len(md.tracks))
	for _, t := range md.tracks {
		out.TrackCount[t.MediaInfo.MediaType]++
	}
	return out
}

// MemoryReader serves MKV frames from a retained buffer: the frame's bytes
// are buf[f.Offset-base : ...] where base is the buffer's file offset. The
// server no longer uses it (C1 stage 2 serves absolute-offset tables by
// ReadAt instead of retaining the window); it remains for tests that parse
// with ParseAll and serve from the file bytes directly.
type MemoryReader struct {
	buf       []byte
	base      uint64
	off       int
	size      int
	reuseOK   bool
	remaining uint32
}

// NewMemoryReader attaches a reader to the parsed frame-data buffer starting
// at file position 0.
func NewMemoryReader(buf []byte) *MemoryReader { return &MemoryReader{buf: buf, reuseOK: true} }

// NewMemoryReaderAt attaches a reader to a buffer starting at file position
// base: reads resolve f.Offset as buf[f.Offset-base:].
func NewMemoryReaderAt(buf []byte, base uint64) *MemoryReader {
	return &MemoryReader{buf: buf, base: base, reuseOK: true}
}

// StartFrame ports frames_source start_frame: position on buf[f.Offset-base:].
func (r *MemoryReader) StartFrame(f *media.Frame, cacheHint int) {
	r.off = int(f.Offset - r.base)
	r.size = int(f.Size)
	r.remaining = f.Size
}

// Read ports frames_source read: the whole frame is always resident, so a
// single call completes it.
func (r *MemoryReader) Read() ([]byte, bool, error) {
	if r.remaining == 0 {
		return nil, true, nil
	}
	if r.off < 0 || r.off+r.size > len(r.buf) {
		return nil, false, fmt.Errorf("mkv memory read out of range: %w", ErrBadData)
	}
	chunk := r.buf[r.off : r.off+r.size]
	r.remaining = 0
	return chunk, true, nil
}

// DisableBufferReuse ports frames_source disable_buffer_reuse.
func (r *MemoryReader) DisableBufferReuse() { r.reuseOK = false }

// SkipFrames ports frames_source skip_frames: nothing to fetch, just count.
func (r *MemoryReader) SkipFrames(n uint32) {}
