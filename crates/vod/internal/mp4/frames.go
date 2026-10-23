package mp4

import (
	"fmt"
	"sort"

	"github.com/kownip/vod/internal/media"
)

// This file ports the frame-table walk: the trak_atom_parsers order
// (vod/mp4/mp4_parser.c:3030-3044) and mp4_parser_parse_frames
// (mp4_parser.c:3190-3442), with the validators and binary search from
// vod/mp4/mp4_parser_base.c.
//
// Parser order (order is important, mp4_parser.c:3031):
//
//	stts full (FRAMES_DURATION) -> durations, range window
//	stts duration-only (DURATION_LIMITS) -> min_frame_duration
//	ctts full (FRAMES_PTS_DELAY) -> per-sample pts_delay
//	ctts initial-only (INITIAL_PTS_DELAY) -> first-frame delay
//	stsc (FRAMES_OFFSET) -> sample ordinal -> chunk ordinal
//	stsz full (FRAMES_SIZE) -> per-sample sizes
//	stsz estimate-only (TOTAL_SIZE_ESTIMATE)
//	stco/co64 (FRAMES_OFFSET) -> chunk ordinal -> file offset
//	stss (FRAMES_IS_KEY) -> key marks
//	saiz/senc (FRAMES_OFFSET) -> CENC aux info (rejected: no decrypt path)
//
// Frame.KeyFrame doubles as scratch for the chunk index during stsc parsing
// (mp4_parser.c:1560-1562 "using the key_frame field to hold the chunk index
// in order to avoid allocating extra room for it (it's temporary)"); the stss
// pass overwrites it. In Go the field keeps its C meaning (0/1) after the
// walk — the scratch use is internal to parseStsc/parseStco.

// framesCtx ports frames_parse_context_t (vod/mp4/mp4_parser.c:97-129),
// port of frames_parse_context_t (vod/mp4/mp4_parser.c:97)
// minus encryption (no decrypt path) and auxiliary-info offsets.
type framesCtx struct {
	// per-call input
	maxFrameCount uint32
	maxFramesSize uint64
	clipFromMs    uint32 // working copy, rewritten by key alignment
	clipToMs      uint32 // from ParseParams.ClipTo
	mvhdTimescale uint32
	rng           media.Range // working copy, rewritten by key alignment
	clipFrom      uint64      // clipFromMs rescaled to rng timescale (fixed at init)

	// per-track input (reset between tracks)
	info        *media.MediaInfo
	stssPos     []byte // raw stss entries, align-only
	stssEntries uint32 // align-only

	// per-track output
	stssStartIndex        uint32
	dtsShift              uint32
	firstFrame            uint32
	lastFrame             uint32
	clipTo                uint32
	firstTimeOffset       uint64
	clipFromFrameOffset   int32
	frames                []media.Frame
	totalSize             uint64
	totalDuration         uint64
	keyFrameCount         uint32
	firstChunkFrameIndex  uint32
	chunkEqualsSample     bool
	firstFrameChunkOffset uint64
}

// Validation helpers: ports of mp4_parser_validate_*
// (vod/mp4/mp4_parser_base.c:139-407). All return entry counts; the
// "too small / too big / too small to hold" shape is what the mutation table
// asserts on (as a status class).

func validateStts(payload []byte) (uint32, error) {
	if len(payload) < 8 {
		return 0, fmt.Errorf("%w: validate_stts_data: atom size %d too small", ErrBadData, len(payload))
	}
	entries := be32(payload[4:8])
	if uint64(entries) >= uint64(intMax-8)/8 {
		return 0, fmt.Errorf("%w: validate_stts_data: number of entries %d too big", ErrBadData, entries)
	}
	if uint64(len(payload)) < 8+uint64(entries)*8 {
		return 0, fmt.Errorf("%w: validate_stts_data: atom size %d too small to hold %d entries", ErrBadData, len(payload), entries)
	}
	return entries, nil
}

// port of mp4_parser_validate_stss_atom (vod/mp4/mp4_parser_base.c:172)
func validateStss(payload []byte) (uint32, error) {
	if len(payload) < 8 {
		return 0, fmt.Errorf("%w: validate_stss_atom: atom size %d too small", ErrBadData, len(payload))
	}
	entries := be32(payload[4:8])
	if uint64(entries) >= uint64(intMax-8)/4 {
		return 0, fmt.Errorf("%w: validate_stss_atom: number of entries %d too big", ErrBadData, entries)
	}
	if uint64(len(payload)) < 8+uint64(entries)*4 {
		return 0, fmt.Errorf("%w: validate_stss_atom: atom size %d too small to hold %d entries", ErrBadData, len(payload), entries)
	}
	return entries, nil
}

// port of mp4_parser_validate_ctts_atom (vod/mp4/mp4_parser_base.c:205)
func validateCtts(payload []byte) (uint32, error) {
	if len(payload) < 8 {
		return 0, fmt.Errorf("%w: validate_ctts_atom: atom size %d too small", ErrBadData, len(payload))
	}
	entries := be32(payload[4:8])
	if entries == 0 {
		return 0, fmt.Errorf("%w: validate_ctts_atom: zero entries", ErrBadData)
	}
	if uint64(entries) >= uint64(intMax-8)/8 {
		return 0, fmt.Errorf("%w: validate_ctts_atom: number of entries %d too big", ErrBadData, entries)
	}
	if uint64(len(payload)) < 8+uint64(entries)*8 {
		return 0, fmt.Errorf("%w: validate_ctts_atom: atom size %d too small to hold %d entries", ErrBadData, len(payload), entries)
	}
	return entries, nil
}

// port of mp4_parser_validate_stsc_atom (vod/mp4/mp4_parser_base.c:245)
func validateStsc(payload []byte) (uint32, error) {
	if len(payload) < 8 {
		return 0, fmt.Errorf("%w: validate_stsc_atom: atom size %d too small", ErrBadData, len(payload))
	}
	entries := be32(payload[4:8])
	if entries == 0 {
		return 0, fmt.Errorf("%w: validate_stsc_atom: zero entries", ErrBadData)
	}
	if uint64(entries) >= uint64(intMax-8)/12 {
		return 0, fmt.Errorf("%w: validate_stsc_atom: number of entries %d too big", ErrBadData, entries)
	}
	if uint64(len(payload)) < 8+uint64(entries)*12 {
		return 0, fmt.Errorf("%w: validate_stsc_atom: atom size %d too small to hold %d entries", ErrBadData, len(payload), entries)
	}
	return entries, nil
}

// stszField describes the validated stsz/stz2 layout.
type stszField struct {
	uniform uint32
	bits    uint32 // 32/16/8 (stz2 may add others; 4 is unimplemented)
	entries uint32
}

// port of mp4_parser_validate_stsz_atom (vod/mp4/mp4_parser_base.c:285)
func validateStsz(name string, payload []byte, lastFrame uint32) (stszField, error) {
	var f stszField
	if len(payload) < 12 {
		return f, fmt.Errorf("%w: validate_stsz_atom: atom size %d too small", ErrBadData, len(payload))
	}
	if name == "stz2" {
		f.bits = uint32(payload[11])
		if f.bits == 0 {
			return f, fmt.Errorf("%w: validate_stsz_atom: field size is zero", ErrBadData)
		}
	} else {
		f.uniform = be32(payload[4:8])
		if f.uniform != 0 {
			if f.uniform > media.MaxFrameSize {
				return f, fmt.Errorf("%w: validate_stsz_atom: uniform size %d is too big", ErrBadData, f.uniform)
			}
			f.entries = be32(payload[8:12])
			return f, nil
		}
		f.bits = 32
	}
	f.entries = be32(payload[8:12])
	if f.entries < lastFrame {
		return f, fmt.Errorf("%w: validate_stsz_atom: number of entries %d smaller than last frame %d", ErrBadData, f.entries, lastFrame)
	}
	if uint64(f.entries) >= uint64(intMax)/uint64(f.bits) {
		return f, fmt.Errorf("%w: validate_stsz_atom: number of entries %d too big for size %d bits", ErrBadData, f.entries, f.bits)
	}
	if uint64(len(payload)) < 12+uint64(f.entries)*uint64(f.bits)/8 {
		return f, fmt.Errorf("%w: validate_stsz_atom: atom size %d too small to hold %d entries of %d bits", ErrBadData, len(payload), f.entries, f.bits)
	}
	return f, nil
}

// port of mp4_parser_validate_stco_data (vod/mp4/mp4_parser_base.c:359)
func validateStco(name string, payload []byte, lastChunk uint32) (entries uint32, entrySize int, err error) {
	if len(payload) < 8 {
		return 0, 0, fmt.Errorf("%w: validate_stco_data: atom size %d too small", ErrBadData, len(payload))
	}
	entries = be32(payload[4:8])
	if entries < lastChunk {
		return 0, 0, fmt.Errorf("%w: validate_stco_data: number of entries %d smaller than last chunk %d", ErrBadData, entries, lastChunk)
	}
	if name == "co64" {
		entrySize = 8
	} else {
		entrySize = 4
	}
	if uint64(entries) >= uint64(intMax-8)/uint64(entrySize) {
		return 0, 0, fmt.Errorf("%w: validate_stco_data: number of entries %d too big", ErrBadData, entries)
	}
	if uint64(len(payload)) < 8+uint64(entries)*uint64(entrySize) {
		return 0, 0, fmt.Errorf("%w: validate_stco_data: atom size %d too small to hold %d entries", ErrBadData, len(payload), entries)
	}
	return entries, entrySize, nil
}

// findStssEntry ports mp4_parser_find_stss_entry
// (vod/mp4/mp4_parser_base.c:484-518): binary search for the entry covering
// frameIndex (0-based here, converted to 1-based like the C). Returns the
// position where it was found or should be inserted.
// port of mp4_parser_find_stss_entry (vod/mp4/mp4_parser_base.c:484)
func findStssEntry(frameIndex uint32, first []byte, entries uint32) uint32 {
	target := frameIndex + 1 // convert to 1-based
	left := int64(0)
	right := int64(entries) - 1
	for left <= right {
		mid := (left + right) / 2
		v := be32(first[mid*4 : mid*4+4])
		if v < target {
			left = mid + 1
		} else if v > target {
			right = mid - 1
		} else {
			return uint32(mid)
		}
	}
	return uint32(left)
}

// sttsEntry returns the (count, duration) run at index i.
func sttsEntry(payload []byte, i uint32) (count, duration uint32) {
	off := 8 + i*8
	return be32(payload[off : off+4]), be32(payload[off+4 : off+8])
}

// parseStts ports mp4_parser_parse_stts_atom (vod/mp4/mp4_parser.c:670-1163):
// port of mp4_parser_parse_stts_atom (vod/mp4/mp4_parser.c:670)
// the run-length (count, duration) walk emitting per-sample durations for the
// requested [start, end) window. A single entry cursor (cur,
// sampleCount/sampleDuration remainder, accum/nextAccum, frameIndex) is
// threaded through the clip_from skip, the range-start skip and the emit
// loop, exactly like the C's cur_entry. Key-frame alignment (stssEntries !=
// 0, armed only for the first video track when the segmenter aligns) jumps
// the window to key frames and rewrites clipFromMs + rng so audio lands on
// the same instant (mp4_parser.c:816-820,1119-1134).
func parseStts(a atomInfo, c *framesCtx) error {
	timescale := c.info.Timescale
	entries, err := validateStts(a.payload)
	if err != nil {
		return err
	}

	// Initial duration from the edit list (mp4_parser.c:707-717):
	// empty_duration - start_time in mvhd timescale, rescaled. Negative
	// media start offsets are unsupported (TODO in the C) and clamp to 0.
	var accum uint64
	if empty := media.RescaleTimeNeg(c.info.EmptyDuration, c.mvhdTimescale, timescale); empty > c.info.StartTime {
		accum = uint64(empty - c.info.StartTime)
	}

	if entries == 0 {
		// Empty sample tables in an init segment are normal (the fMP4
		// design), not a parse failure.
		if c.stssEntries != 0 {
			c.rng.Start, c.rng.End = 0, 0
		}
		return nil
	}
	cur := uint32(0)
	sampleCount, sampleDuration := sttsEntry(a.payload, 0)
	nextAccum := accum + uint64(sampleDuration)*uint64(sampleCount)
	frameIndex := uint32(0)
	var clipFromAccum uint64
	var clipFrom uint64

	if c.clipFromMs > 0 {
		clipFrom = uint64(c.clipFromMs) * uint64(timescale) / 1000
		for {
			if clipFrom+uint64(sampleDuration) <= nextAccum {
				break
			}
			frameIndex += sampleCount
			accum = nextAccum
			cur++
			if cur >= entries {
				if c.stssEntries != 0 {
					c.rng.Start, c.rng.End = 0, 0
				}
				return nil
			}
			sampleCount, sampleDuration = sttsEntry(a.payload, cur)
			nextAccum = accum + uint64(sampleDuration)*uint64(sampleCount)
		}
		if clipFrom > accum {
			skip := uint32(divCeil(clipFrom-accum, uint64(sampleDuration)))
			sampleCount -= skip
			frameIndex += skip
			accum += uint64(skip) * uint64(sampleDuration)
		}
		if c.stssEntries != 0 {
			idx := findStssEntry(frameIndex, c.stssPos, c.stssEntries)
			if idx >= c.stssEntries {
				c.rng.Start, c.rng.End = 0, 0
				return nil
			}
			keyFrame := be32(c.stssPos[idx*4:idx*4+4]) - 1
			for keyFrame >= frameIndex+sampleCount {
				frameIndex += sampleCount
				accum = nextAccum
				cur++
				if cur >= entries {
					return fmt.Errorf("%w: stts atom ended before the first key frame", ErrBadData)
				}
				sampleCount, sampleDuration = sttsEntry(a.payload, cur)
				nextAccum = accum + uint64(sampleDuration)*uint64(sampleCount)
			}
			skip := keyFrame - frameIndex
			sampleCount -= skip
			frameIndex = keyFrame
			accum += uint64(skip) * uint64(sampleDuration)
			// Rewrite clip_from so subsequent tracks start at the key frame.
			c.clipFromMs = uint32(accum * 1000 / uint64(timescale))
			clipFrom = uint64(c.clipFromMs) * uint64(timescale) / 1000
		}
		clipFromAccum = accum
		c.clipFromFrameOffset = int32(clipFromAccum - clipFrom)
	}

	// Skip to the sample containing the range start.
	startTime := (c.rng.Start + c.clipFrom) * uint64(timescale) / uint64(c.rng.Timescale)
	for {
		if startTime+uint64(sampleDuration) <= nextAccum {
			break
		}
		frameIndex += sampleCount
		accum = nextAccum
		cur++
		if cur >= entries {
			if c.stssEntries != 0 {
				if c.info.Duration > clipFromAccum {
					c.firstTimeOffset = c.info.Duration - clipFromAccum
				}
				c.rng.Start, c.rng.End = 0, 0
			}
			return nil
		}
		sampleCount, sampleDuration = sttsEntry(a.payload, cur)
		nextAccum = accum + uint64(sampleDuration)*uint64(sampleCount)
	}
	if startTime > accum {
		skip := uint32(divCeil(startTime-accum, uint64(sampleDuration)))
		sampleCount -= skip
		frameIndex += skip
		accum += uint64(skip) * uint64(sampleDuration)
	}
	if c.stssEntries != 0 {
		c.stssStartIndex = findStssEntry(frameIndex, c.stssPos, c.stssEntries)
		if c.stssStartIndex >= c.stssEntries {
			if c.info.Duration > clipFromAccum {
				c.firstTimeOffset = c.info.Duration - clipFromAccum
			}
			c.rng.Start, c.rng.End = 0, 0
			return nil
		}
		keyFrame := be32(c.stssPos[c.stssStartIndex*4:c.stssStartIndex*4+4]) - 1
		for keyFrame >= frameIndex+sampleCount {
			frameIndex += sampleCount
			accum = nextAccum
			cur++
			if cur >= entries {
				return fmt.Errorf("%w: stts atom ended before the first key frame", ErrBadData)
			}
			sampleCount, sampleDuration = sttsEntry(a.payload, cur)
			nextAccum = accum + uint64(sampleDuration)*uint64(sampleCount)
		}
		skip := keyFrame - frameIndex
		sampleCount -= skip
		frameIndex = keyFrame
		accum += uint64(skip) * uint64(sampleDuration)
	}

	firstFrame := frameIndex
	c.firstTimeOffset = accum

	initialAlloc := uint32(128)
	endTime := ^uint64(0)
	if c.rng.End != ^uint64(0) {
		endTime = (c.rng.End + c.clipFrom) * uint64(timescale) / uint64(c.rng.Timescale)
		if entries == 1 {
			if sampleDuration == 0 {
				return fmt.Errorf("%w: stts sample duration is zero (1)", ErrBadData)
			}
			initialAlloc = uint32((endTime-startTime)/uint64(sampleDuration)) + 1
			if initialAlloc > sampleCount {
				initialAlloc = sampleCount
			}
		}
	} else if entries == 1 {
		initialAlloc = sampleCount
	}
	if initialAlloc > c.maxFrameCount {
		return fmt.Errorf("%w: stts initial alloc size %d exceeds the max frame count %d", ErrBadData, initialAlloc, c.maxFrameCount)
	}

	frames := make([]media.Frame, 0, initialAlloc)
	push := func(n uint32, duration uint32) error {
		if n > c.maxFrameCount-uint32(len(frames)) {
			return fmt.Errorf("%w: stts frame count exceeds the limit %d", ErrBadData, c.maxFrameCount)
		}
		for i := uint32(0); i < n; i++ {
			frames = append(frames, media.Frame{Duration: duration})
		}
		return nil
	}

	if accum < endTime {
		for {
			var curCount uint32
			if sampleDuration != 0 && endTime != ^uint64(0) &&
				endTime < accum+uint64(^uint32(0))*uint64(sampleDuration) {
				curCount = uint32(divCeil(endTime-accum, uint64(sampleDuration)))
				if curCount > sampleCount {
					curCount = sampleCount
				}
			} else {
				curCount = sampleCount
			}
			if err := push(curCount, sampleDuration); err != nil {
				return err
			}
			sampleCount -= curCount
			frameIndex += curCount
			accum += uint64(curCount) * uint64(sampleDuration)
			if accum >= endTime {
				break
			}
			cur++
			if cur >= entries {
				break
			}
			sampleCount, sampleDuration = sttsEntry(a.payload, cur)
		}
	}

	var clipTo uint64 = ^uint64(0)
	if c.clipToMs != media.UnboundedClipTo {
		clipTo = uint64(c.clipToMs) * uint64(timescale) / uint64(c.rng.Timescale)
	}

	// With alignment, extend the window to the next key frame and rewrite the
	// range so following tracks align to this one (mp4_parser.c:1044-1135).
	if c.stssEntries != 0 {
		if len(frames) == 0 {
			c.firstTimeOffset -= clipFromAccum
			c.rng.Start, c.rng.End = 0, 0
			return nil
		}
		keyIdx := findStssEntry(frameIndex, c.stssPos, c.stssEntries)
		keyFrame := ^uint32(0)
		if keyIdx < c.stssEntries {
			keyFrame = be32(c.stssPos[keyIdx*4:keyIdx*4+4]) - 1
		}
		for frameIndex < keyFrame {
			n := sampleCount
			if keyFrame-frameIndex < n {
				n = keyFrame - frameIndex
			}
			if sampleDuration != 0 && clipTo != ^uint64(0) &&
				clipTo < accum+uint64(^uint32(0))*uint64(sampleDuration) {
				if cc := uint32(divCeil(clipTo-accum, uint64(sampleDuration))); cc < n {
					n = cc
				}
			}
			if err := push(n, sampleDuration); err != nil {
				return err
			}
			if n > sampleCount {
				sampleCount = 0
			} else {
				sampleCount -= n
			}
			frameIndex += n
			accum += uint64(n) * uint64(sampleDuration)
			if frameIndex >= keyFrame || accum >= clipTo {
				break
			}
			cur++
			if cur >= entries {
				break
			}
			sampleCount, sampleDuration = sttsEntry(a.payload, cur)
		}
		c.rng.Timescale = timescale
		c.rng.Start = c.firstTimeOffset - clipFromAccum
		if keyFrame != ^uint32(0) {
			c.rng.End = accum - clipFromAccum
		} else {
			c.rng.End = ^uint64(0)
		}
		if clipTo-clipFrom < c.rng.End {
			c.rng.End = clipTo - clipFrom
		}
		c.clipFrom = clipFromAccum
	}

	c.firstFrame = firstFrame
	c.lastFrame = firstFrame + uint32(len(frames))
	if c.lastFrame < c.firstFrame {
		return fmt.Errorf("%w: stts last frame %d smaller than first frame %d", ErrBadData, c.lastFrame, c.firstFrame)
	}
	c.totalDuration = accum - c.firstTimeOffset
	c.firstTimeOffset -= clipFromAccum
	c.frames = frames

	if clipTo != ^uint64(0) &&
		(cur >= entries || (accum-clipFromAccum) > clipTo-clipFrom) {
		c.clipTo = c.clipToMs - c.clipFromMs
	} else {
		c.clipTo = media.UnboundedClipTo
	}
	return nil
}

// parseSttsDurationOnly ports mp4_parser_parse_stts_atom_frame_duration_only
// (vod/mp4/mp4_parser.c:622-667): min_frame_duration from at most the first
// 20 entries (MAX_FRAMERATE_TEST_SAMPLES).
// port of mp4_parser_parse_stts_atom_frame_duration_only (vod/mp4/mp4_parser.c:622)
func parseSttsDurationOnly(a atomInfo, c *framesCtx) error {
	entries, err := validateStts(a.payload)
	if err != nil {
		return err
	}
	if entries > 20 {
		entries = 20
	}
	for i := uint32(0); i < entries; i++ {
		_, dur := sttsEntry(a.payload, i)
		if dur == 0 {
			continue
		}
		if c.info.MinFrameDuration == 0 || dur < c.info.MinFrameDuration {
			c.info.MinFrameDuration = dur
		}
	}
	if c.info.MinFrameDuration == 0 {
		return fmt.Errorf("%w: stts min frame duration is zero", ErrBadData)
	}
	return nil
}

// sttsTotalDuration ports mp4_parser_parse_stts_atom_total_duration_only
// (vod/mp4/mp4_parser.c:579-619), used by the mp42 quirk.
// port of mp4_parser_parse_stts_atom_total_duration_only (vod/mp4/mp4_parser.c:579)
func sttsTotalDuration(a atomInfo, mp *metaParse) error {
	entries, err := validateStts(a.payload)
	if err != nil {
		return err
	}
	var duration uint64
	for i := uint32(0); i < entries; i++ {
		count, dur := sttsEntry(a.payload, i)
		duration += uint64(dur) * uint64(count)
	}
	timescale := mp.info.Timescale
	if duration > uint64(media.MaxDurationSec)*uint64(timescale) {
		return fmt.Errorf("%w: stts media duration %d too big", ErrBadData, duration)
	}
	mp.info.FullDuration = duration
	mp.info.DurationMillis = uint32(media.RescaleTime(duration, timescale, 1000))
	return nil
}

// parseCtts ports mp4_parser_parse_ctts_atom (vod/mp4/mp4_parser.c:1216-1324):
// port of mp4_parser_parse_ctts_atom (vod/mp4/mp4_parser.c:1216)
// signed composition offsets land straight in pts_delay (wrapping for
// negatives) while dts_shift tracks max(-offset); parse_frames adds the shift
// to every frame afterwards (non-negative normalisation). initial_pts_delay
// = dts_shift + first offset — the value DASH subtracts for trun v1
// composition offsets. Only video consults ctts downstream, but the full
// walk itself has no media-type gate (unlike the initial-only variant).
func parseCtts(a atomInfo, c *framesCtx) error {
	if !a.present() || len(a.payload) == 0 {
		return nil // optional atom
	}
	entries, err := validateCtts(a.payload)
	if err != nil {
		return err
	}
	off := func(i uint32) int32 { return int32(be32(a.payload[8+i*8+4 : 8+i*8+8])) }
	count := func(i uint32) uint32 { return be32(a.payload[8+i*8 : 8+i*8+4]) }

	cur := uint32(0)
	sampleDuration := off(0)
	var dtsShift uint32
	if sampleDuration < 0 {
		dtsShift = uint32(-sampleDuration)
	}
	sampleCount := count(0)
	frameIndex := uint32(0)
	for c.firstFrame >= frameIndex+sampleCount {
		frameIndex += sampleCount
		cur++
		if cur >= entries {
			return nil
		}
		sampleDuration = off(cur)
		if sampleDuration < 0 && uint32(-sampleDuration) > dtsShift {
			dtsShift = uint32(-sampleDuration)
		}
		sampleCount = count(cur)
	}
	sampleCount -= c.firstFrame - frameIndex

	frames := c.frames
	pos := 0
	for {
		limit := pos + int(sampleCount)
		if limit > len(frames) {
			limit = len(frames)
		}
		for ; pos < limit; pos++ {
			frames[pos].PTSDelay = uint32(sampleDuration)
		}
		if pos >= len(frames) {
			break
		}
		cur++
		if cur >= entries {
			break
		}
		sampleDuration = off(cur)
		if sampleDuration < 0 && uint32(-sampleDuration) > dtsShift {
			dtsShift = uint32(-sampleDuration)
		}
		sampleCount = count(cur)
	}
	c.dtsShift = dtsShift
	if c.info.MediaType == media.MediaTypeVideo {
		if c.info.Video == nil {
			c.info.Video = &media.VideoInfo{}
		}
		// ctts_entry_t is {count, duration} and "duration" holds the COMPOSITION
		// OFFSET (vod/mp4/mp4_defs.h; the C reads first_entry->duration at
		// mp4_parser.c:1211,1321). The atom header (version+flags + entry count) is
		// 8 bytes of payload, so the first entry's count sits at payload[8:12] and
		// its offset at payload[12:16]. Reading [8:12] silently yields the count
		// (1 in practice), which made initial_pts_delay 1 instead of 1024 and put
		// every fMP4 fragment's composition offsets out by one frame.
		c.info.Video.InitialPTSDelay = dtsShift + be32(a.payload[12:16])
	}
	return nil
}

// parseCttsInitial ports mp4_parser_parse_ctts_atom_initial_pts_delay
// (vod/mp4/mp4_parser.c:1166-1213): dts_shift estimated from at most the
// first 100 entries (MAX_PTS_DELAY_TEST_SAMPLES). Video only.
// port of mp4_parser_parse_ctts_atom_initial_pts_delay (vod/mp4/mp4_parser.c:1166)
func parseCttsInitial(a atomInfo, c *framesCtx) error {
	if !a.present() || len(a.payload) == 0 {
		return nil // optional atom
	}
	if c.info.MediaType != media.MediaTypeVideo {
		return nil
	}
	entries, err := validateCtts(a.payload)
	if err != nil {
		return err
	}
	if entries > 100 {
		entries = 100
	}
	var dtsShift uint32
	for i := uint32(0); i < entries; i++ {
		if d := int32(be32(a.payload[8+i*8+4 : 8+i*8+8])); d < 0 && uint32(-d) > dtsShift {
			dtsShift = uint32(-d)
		}
	}
	if c.info.Video == nil {
		c.info.Video = &media.VideoInfo{}
	}
	// ctts_entry_t is {count, duration} and "duration" holds the COMPOSITION
	// OFFSET (vod/mp4/mp4_defs.h; the C reads first_entry->duration at
	// mp4_parser.c:1211,1321). The atom header (version+flags + entry count) is
	// 8 bytes of payload, so the first entry's count sits at payload[8:12] and
	// its offset at payload[12:16]. Reading [8:12] silently yields the count
	// (1 in practice), which made initial_pts_delay 1 instead of 1024 and put
	// every fMP4 fragment's composition offsets out by one frame.
	c.info.Video.InitialPTSDelay = dtsShift + be32(a.payload[12:16])
	return nil
}

// chunkEqualsSampleEntry is the single stsc entry meaning chunk == sample
// (vod/mp4/mp4_parser.c:1422-1425).
var chunkEqualsSampleEntry = []byte{0, 0, 0, 1, 0, 0, 0, 1}

// parseStsc ports mp4_parser_parse_stsc_atom
// (vod/mp4/mp4_parser.c:1428-1612): sample ordinal -> chunk ordinal, stashing
// the 0-based chunk index in Frame.KeyFrame as scratch (the stss pass
// overwrites it). Strictly-ascending chunk validation throughout.
// port of mp4_parser_parse_stsc_atom (vod/mp4/mp4_parser.c:1428)
func parseStsc(a atomInfo, c *framesCtx) error {
	entries, err := validateStsc(a.payload)
	if err != nil {
		return err
	}
	if entries == 1 && len(a.payload) >= 16 &&
		string(a.payload[8:16]) == string(chunkEqualsSampleEntry) {
		c.chunkEqualsSample = true
		c.firstChunkFrameIndex = 0
		return nil
	}
	get := func(i uint32) (firstChunk, samplesPerChunk uint32) {
		off := 8 + i*12
		return be32(a.payload[off : off+4]), be32(a.payload[off+4 : off+8])
	}
	nextChunk, _ := get(0)
	if nextChunk != 1 {
		return fmt.Errorf("%w: stsc first chunk index is not 1", ErrBadData)
	}
	frameIndex := uint32(0)
	cur := uint32(0)
	if frameIndex < c.firstFrame {
		for ; cur+1 < entries; cur++ {
			curChunk := nextChunk
			nextChunk, _ = get(cur + 1)
			if nextChunk <= curChunk {
				return fmt.Errorf("%w: stsc chunk index %d is smaller than the previous index %d (1)", ErrBadData, nextChunk, curChunk)
			}
			_, samplesPerChunk := get(cur)
			if samplesPerChunk == 0 {
				return fmt.Errorf("%w: stsc invalid samples per chunk %d", ErrBadData, samplesPerChunk)
			}
			curEntrySamples := uint64(nextChunk-curChunk) * uint64(samplesPerChunk)
			if curEntrySamples > uint64(^uint32(0))-uint64(frameIndex) {
				return fmt.Errorf("%w: stsc number of samples per entry %d is too big", ErrBadData, curEntrySamples)
			}
			if frameIndex+uint32(curEntrySamples) > c.firstFrame {
				nextChunk = curChunk
				break
			}
			frameIndex += uint32(curEntrySamples)
		}
	}
	_, samplesPerChunk := get(cur)
	if samplesPerChunk == 0 {
		return fmt.Errorf("%w: stsc samples per chunk is zero", ErrBadData)
	}
	curChunk := nextChunk
	if cur+1 < entries {
		nextChunk, _ = get(cur + 1)
		if nextChunk <= curChunk {
			return fmt.Errorf("%w: stsc chunk index %d is smaller than the previous index %d (2)", ErrBadData, nextChunk, curChunk)
		}
	} else {
		nextChunk = ^uint32(0)
	}
	skipChunks := (c.firstFrame - frameIndex) / samplesPerChunk
	if skipChunks >= nextChunk-curChunk {
		return fmt.Errorf("%w: stsc failed to find first frame chunk", ErrBadData)
	}
	curChunk += skipChunks
	frameIndex += skipChunks * samplesPerChunk

	c.firstChunkFrameIndex = frameIndex
	curSample := samplesPerChunk - (c.firstFrame - frameIndex)

	pos := 0
	frames := c.frames
	for {
		chunkZero := curChunk - 1
		for ; curSample > 0; curSample-- {
			if pos >= len(frames) {
				return nil
			}
			frames[pos].KeyFrame = chunkZero
			pos++
		}
		curChunk++
		if curChunk < nextChunk {
			curSample = samplesPerChunk
			continue
		}
		cur++
		if cur >= entries {
			break
		}
		_, samplesPerChunk = get(cur)
		if samplesPerChunk == 0 {
			return fmt.Errorf("%w: stsc samples per chunk is zero", ErrBadData)
		}
		curChunk = nextChunk
		if cur+1 < entries {
			nextChunk, _ = get(cur + 1)
			if nextChunk <= curChunk {
				return fmt.Errorf("%w: stsc chunk index %d is smaller than the previous index %d (2)", ErrBadData, nextChunk, curChunk)
			}
		} else {
			nextChunk = ^uint32(0)
		}
		curSample = samplesPerChunk
	}
	return fmt.Errorf("%w: stsc failed to get the chunk indexes for all frames", ErrBadData)
}

// parseStsz ports mp4_parser_parse_stsz_atom (vod/mp4/mp4_parser.c:1809-1900):
// port of mp4_parser_parse_stsz_atom (vod/mp4/mp4_parser.c:1809)
// per-sample sizes plus first_frame_chunk_offset (sizes of the samples
// preceding the first requested sample inside its chunk). Uniform-size is the
// fast path (first_frame_index_in_chunk * uniform). Field sizes 32/16/8;
// stz2 field size 4 is unimplemented in the reference (mp4_parser.c:1890-1891
// "TODO: implement this") and mirrored here.
func parseStsz(name string, a atomInfo, c *framesCtx) error {
	f, err := validateStsz(name, a.payload, c.lastFrame)
	if err != nil {
		return err
	}
	firstInChunk := c.firstFrame - c.firstChunkFrameIndex
	if f.uniform != 0 {
		c.firstFrameChunkOffset = uint64(firstInChunk) * uint64(f.uniform)
		for i := range c.frames {
			c.frames[i].Size = f.uniform
		}
		c.totalSize += uint64(f.uniform) * uint64(len(c.frames))
		if c.totalSize > c.maxFramesSize {
			return fmt.Errorf("%w: stsz total frames size %d exceeds the limit %d", ErrBadData, c.totalSize, c.maxFramesSize)
		}
		return nil
	}
	switch f.bits {
	case 32:
		base := 12 + c.firstChunkFrameIndex*4
		for i := uint32(0); i < firstInChunk; i++ {
			c.firstFrameChunkOffset += uint64(be32(a.payload[base : base+4]))
			base += 4
		}
		for i := range c.frames {
			size := be32(a.payload[base : base+4])
			base += 4
			if size > media.MaxFrameSize {
				return fmt.Errorf("%w: stsz frame size %d too big", ErrBadData, size)
			}
			c.totalSize += uint64(size)
			c.frames[i].Size = size
		}
	case 16:
		base := 12 + c.firstChunkFrameIndex*2
		for i := uint32(0); i < firstInChunk; i++ {
			c.firstFrameChunkOffset += uint64(be16(a.payload[base : base+2]))
			base += 2
		}
		for i := range c.frames {
			size := uint32(be16(a.payload[base : base+2]))
			base += 2
			c.totalSize += uint64(size)
			c.frames[i].Size = size
		}
	case 8:
		base := 12 + c.firstChunkFrameIndex
		for i := uint32(0); i < firstInChunk; i++ {
			c.firstFrameChunkOffset += uint64(a.payload[base])
			base++
		}
		for i := range c.frames {
			size := uint32(a.payload[base])
			base++
			c.totalSize += uint64(size)
			c.frames[i].Size = size
		}
	case 4:
		// TODO: implement this (mp4_parser.c:1891) — mirrored.
		fallthrough
	default:
		return fmt.Errorf("%w: stsz unsupported field size %d", ErrBadData, f.bits)
	}
	if c.totalSize > c.maxFramesSize {
		return fmt.Errorf("%w: stsz total frames size %d exceeds the limit %d", ErrBadData, c.totalSize, c.maxFramesSize)
	}
	return nil
}

// stszTotalEstimate ports mp4_parser_parse_stsz_atom_total_size_estimate_only
// (vod/mp4/mp4_parser.c:1740-1806): total size from at most the first 100000
// samples (MAX_TOTAL_SIZE_TEST_SAMPLES).
func stszTotalEstimate(name string, a atomInfo, c *framesCtx) error {
	f, err := validateStsz(name, a.payload, c.lastFrame)
	if err != nil {
		return err
	}
	if f.uniform != 0 {
		c.totalSize = uint64(f.entries) * uint64(f.uniform)
		return nil
	}
	testEntries := f.entries
	if testEntries > 100000 {
		testEntries = 100000
	}
	switch f.bits {
	case 32:
		for i := uint32(0); i < testEntries; i++ {
			c.totalSize += uint64(be32(a.payload[12+i*4 : 12+i*4+4]))
		}
	case 16:
		for i := uint32(0); i < testEntries; i++ {
			c.totalSize += uint64(be16(a.payload[12+i*2 : 12+i*2+2]))
		}
	case 8:
		for i := uint32(0); i < testEntries; i++ {
			c.totalSize += uint64(a.payload[12+i])
		}
	case 4:
		fallthrough
	default:
		return fmt.Errorf("%w: stsz estimate unsupported field size %d", ErrBadData, f.bits)
	}
	if testEntries != f.entries {
		c.totalSize = c.totalSize * uint64(f.entries) / uint64(testEntries)
	}
	return nil
}

// parseStco ports mp4_parser_parse_stco_atom (vod/mp4/mp4_parser.c:1327-1420):
// port of mp4_parser_parse_stco_atom (vod/mp4/mp4_parser.c:1327)
// chunk ordinal -> file offset; offset = chunk_offset +
// first_frame_chunk_offset, advancing by frame sizes within a chunk. Chunk
// indexes must grow by exactly 1 (the stsc encoding guarantees it). Result:
// real 64-bit file offsets — unlike MKV, MP4 frame offsets are file positions
// served through the read cache.
func parseStco(name string, a atomInfo, c *framesCtx) error {
	entries, entrySize, err := validateStco(name, a.payload, 0)
	if err != nil {
		return err
	}
	if len(c.frames) == 0 {
		return nil
	}
	chunkOff := func(i uint32) uint64 {
		off := 8 + i*uint32(entrySize)
		if entrySize == 8 {
			return be64(a.payload[off : off+8])
		}
		return uint64(be32(a.payload[off : off+4]))
	}
	if c.chunkEqualsSample {
		if entries < c.lastFrame {
			return fmt.Errorf("%w: stco number of entries %d smaller than last frame %d", ErrBadData, entries, c.lastFrame)
		}
		for i := range c.frames {
			c.frames[i].Offset = chunkOff(c.firstFrame + uint32(i))
		}
		return nil
	}
	// The C reads last_frame[-1].key_frame (scratch chunk of the last frame).
	lastChunk := c.frames[len(c.frames)-1].KeyFrame
	if lastChunk >= entries {
		return fmt.Errorf("%w: stco number of entries %d smaller than last chunk %d", ErrBadData, entries, lastChunk)
	}
	curChunk := c.frames[0].KeyFrame
	fileOff := chunkOff(curChunk) + c.firstFrameChunkOffset
	for i := range c.frames {
		if c.frames[i].KeyFrame != curChunk {
			// Chunk indexes always grow by 1 (mp4_parser.c:1394).
			curChunk = c.frames[i].KeyFrame
			fileOff = chunkOff(curChunk)
		}
		c.frames[i].Offset = fileOff
		fileOff += uint64(c.frames[i].Size)
	}
	return nil
}

// parseStss ports mp4_parser_parse_stss_atom (vod/mp4/mp4_parser.c:1903-1962):
// port of mp4_parser_parse_stss_atom (vod/mp4/mp4_parser.c:1903)
// 1-based sync indexes, validated strictly ascending; binary search jumps to
// the entry covering the window start; only samples in [first, last) marked.
//
// DEVIATION D5 from the reference: a missing stss box makes EVERY sample a
// key frame here. The C clears all flags and returns early on size == 0
// (mp4_parser.c:1914-1922), leaving every frame non-key — measured on the
// live reference serving avc_aac_allkey.mp4 (all video trun flags
// 0x01010000). ISO 14496-12 says absent stss means all-sync, ffprobe agrees
// (golden key_frames == packet_count for stss-less tracks), and the golden
// comparison demands it. Pinned by TestAbsentStssAllKey.
func parseStss(a atomInfo, c *framesCtx) error {
	if !a.present() || len(a.payload) == 0 {
		for i := range c.frames {
			c.frames[i].KeyFrame = 1
		}
		c.keyFrameCount = uint32(len(c.frames))
		return nil
	}
	entries, err := validateStss(a.payload)
	if err != nil {
		return err
	}
	for i := range c.frames {
		c.frames[i].KeyFrame = 0
	}
	startIndex := c.stssStartIndex
	if startIndex == 0 && c.firstFrame > 0 {
		startIndex = findStssEntry(c.firstFrame, a.payload[8:], entries)
	}
	for i := startIndex; i < entries; i++ {
		frameIndex := be32(a.payload[8+i*4:8+i*4+4]) - 1 // 1-based
		if frameIndex < c.firstFrame {
			return fmt.Errorf("%w: stss frame indexes are not strictly ascending", ErrBadData)
		}
		if frameIndex >= c.lastFrame {
			break
		}
		f := &c.frames[frameIndex-c.firstFrame]
		if f.KeyFrame == 0 { // count once if listed twice
			f.KeyFrame = 1
			c.keyFrameCount++
		}
	}
	return nil
}

// parseSaizSenc covers mp4_parser_parse_saiz_atom / mp4_parser_parse_senc_atom
// (vod/mp4/mp4_parser.c:2520-2649): CENC auxiliary info. There is no saio
// reader and no decrypt path (mp4_parser.c:172-173; openssl-gated in the C),
// so any present CENC info is a clear rejection rather than silent
// mis-muxing. Absent boxes are the common case and pass through.
// port of mp4_parser_parse_saiz_atom / mp4_parser_parse_senc_atom (vod/mp4/mp4_parser.c:2520,2613)
func parseSaizSenc(saiz, senc atomInfo) error {
	if (!saiz.present() || len(saiz.payload) == 0) && (!senc.present() || len(senc.payload) == 0) {
		return nil
	}
	return fmt.Errorf("%w: encrypted input (saiz/senc) is not supported", ErrBadData)
}

// alignTracks ports the video-first sort (vod/mp4/mp4_parser.c:3176-3187,
// used at 3232-3236): by media type, then track index. The first video
// track's key walk rewrites the range for audio.
// port of mp4_parser_compare_tracks sort (vod/mp4/mp4_parser.c:3176)
func alignTracks(tracks []trackMeta) {
	sort.SliceStable(tracks, func(i, j int) bool {
		a, b := tracks[i].info.MediaType, tracks[j].info.MediaType
		if a != b {
			return a < b
		}
		return tracks[i].trackIndex < tracks[j].trackIndex
	})
}

// subtitleBlocksFromFrames turns a subtitle track's sample table into the
// per-block table the extractor consumes (task B1c). A 3GPP text sample's
// start is its presentation time (DTS + the ctts offset) and its duration is
// the stts sample duration; offsets and sizes are the real file positions
// resolved by the regular frame walk. The table is capped like Matroska's
// (maxSubtitleBlocks); a track over the cap reports truncated so the
// extractor drops it instead of building a partial document.
func subtitleBlocksFromFrames(frames []media.Frame, firstOffset uint64, timescale uint32) (blocks []media.SubtitleBlock, truncated bool) {
	if len(frames) == 0 {
		return nil, false
	}
	if len(frames) > maxSubtitleBlocks {
		frames = frames[:maxSubtitleBlocks]
		truncated = true
	}
	blocks = make([]media.SubtitleBlock, 0, len(frames))
	dts := firstOffset
	for i := range frames {
		f := &frames[i]
		pts := dts + uint64(f.PTSDelay)
		blocks = append(blocks, media.SubtitleBlock{
			Offset:     f.Offset,
			Size:       f.Size,
			StartMS:    uint32(media.RescaleTime(pts, timescale, 1000)),
			DurationMS: uint32(media.RescaleTime(uint64(f.Duration), timescale, 1000)),
		})
		dts += uint64(f.Duration)
	}
	return blocks, truncated
}

// segConf is the minimal media.SegmenterConf for direct reads.
type segConf struct{ align bool }

func (s segConf) AlignToKeyFrames() bool { return s.align }
func (s segConf) ParseType() uint32      { return 0 }

// nullCache is the minimal media.ReadCacheState for direct reads (frame
// bytes are served via ReaderAt at mux time; the table walk needs no cache).
type nullCache struct{}

func (nullCache) Reset() {}

// ReadFrames ports mp4_parser_parse_frames (vod/mp4/mp4_parser.c:3190-3442),
// port of mp4_parser_parse_frames (vod/mp4/mp4_parser.c:3190)
// minus the frames_source/encryption/clipper machinery (mux-time concerns):
// run the 11-parser flag table in order per track, estimate a missing
// bitrate, apply the dts_shift fixup, and emit media.Tracks. frameData is
// accepted and ignored: MP4 offsets are real file positions, resolved here
// purely from the tables.
func (Demuxer) ReadFrames(p media.ParseParams, base media.BaseMetadata, seg media.SegmenterConf, cache media.ReadCacheState, frameData []byte) (media.TrackArray, media.ReadRequest, error) {
	var result media.TrackArray
	bm, ok := base.(*baseMetadata)
	if !ok {
		return result, media.ReadRequest{}, fmt.Errorf("%w: mp4 ReadFrames got non-mp4 metadata", ErrBadData)
	}
	_ = cache
	_ = frameData

	parseType := p.ParseType
	if parseType&media.ParseFlagFramesSize != 0 {
		parseType &^= media.ParseFlagTotalSizeEstimate
	}

	if seg != nil && seg.AlignToKeyFrames() {
		alignTracks(bm.tracks)
	}

	rng := media.Range{Timescale: 1000, End: ^uint64(0)}
	rangeTs := uint32(1000)
	if p.Range != nil {
		rng = *p.Range
		rangeTs = rng.Timescale
	}
	fc := framesCtx{
		maxFrameCount: p.MaxFrameCount,
		maxFramesSize: p.MaxFramesSize,
		clipFromMs:    p.ClipFrom,
		clipToMs:      p.ClipTo,
		mvhdTimescale: bm.mvhdTimescale,
		rng:           rng,
		clipFrom:      uint64(p.ClipFrom) * uint64(rangeTs) / 1000,
	}
	if fc.maxFrameCount == 0 {
		fc.maxFrameCount = maxFrameCountDefault
	}
	if fc.maxFramesSize == 0 {
		fc.maxFramesSize = 1 << 60
	}

	for ti := range bm.tracks {
		tm := &bm.tracks[ti]
		fc.info = &tm.info
		// Reset the per-track output section (mp4_parser.c:3259-3261).
		fc.stssPos, fc.stssEntries = nil, 0
		fc.stssStartIndex, fc.dtsShift = 0, 0
		fc.firstFrame, fc.lastFrame = 0, 0
		fc.clipTo = media.UnboundedClipTo
		fc.firstTimeOffset, fc.clipFromFrameOffset = 0, 0
		fc.frames = nil
		fc.totalSize, fc.totalDuration, fc.keyFrameCount = 0, 0, 0
		fc.firstChunkFrameIndex, fc.firstFrameChunkOffset = 0, 0
		fc.chunkEqualsSample = false

		if ti == 0 && tm.info.MediaType == media.MediaTypeVideo &&
			tm.trak.stss.present() && seg != nil && seg.AlignToKeyFrames() {
			entries, err := validateStss(tm.trak.stss.payload)
			if err != nil {
				return result, media.ReadRequest{}, err
			}
			fc.stssEntries = entries
			fc.stssPos = tm.trak.stss.payload[8:]
		}

		type step struct {
			flag uint32
			run  func() error
		}
		steps := []step{
			{media.ParseFlagFramesDuration, func() error { return parseStts(tm.trak.stts, &fc) }},
			{media.ParseFlagDurationLimits, func() error { return parseSttsDurationOnly(tm.trak.stts, &fc) }},
			{media.ParseFlagFramesPTSDelay, func() error { return parseCtts(tm.trak.ctts, &fc) }},
			{media.ParseFlagInitialPTSDelay, func() error { return parseCttsInitial(tm.trak.ctts, &fc) }},
			{media.ParseFlagFramesOffset, func() error { return parseStsc(tm.trak.stsc, &fc) }},
			{media.ParseFlagFramesSize, func() error { return parseStsz(tm.trak.stsz.name, tm.trak.stsz, &fc) }},
			{media.ParseFlagTotalSizeEstimate, func() error { return stszTotalEstimate(tm.trak.stsz.name, tm.trak.stsz, &fc) }},
			{media.ParseFlagFramesOffset, func() error { return parseStco(tm.trak.stco.name, tm.trak.stco, &fc) }},
			{media.ParseFlagFramesIsKey, func() error { return parseStss(tm.trak.stss, &fc) }},
			{media.ParseFlagFramesOffset, func() error { return parseSaizSenc(tm.trak.saiz, tm.trak.senc) }},
		}
		for _, s := range steps {
			if parseType&s.flag == 0 {
				continue
			}
			if err := s.run(); err != nil {
				return result, media.ReadRequest{}, err
			}
		}

		// Bitrate from frame size when the file gave none
		// (mp4_parser.c:3292-3312; key-frame bitrate needs the SPS walk,
		// owned by T-CODEC, and is skipped with the flag honoured). Subtitle
		// tracks match Matroska, where no frame table is kept and the
		// estimate is 0 (task B1c).
		if tm.info.MediaType != media.MediaTypeSubtitle &&
			tm.info.FullDuration > 0 && tm.info.Bitrate == 0 {
			tm.info.Bitrate = uint32(fc.totalSize * uint64(tm.info.Timescale) * 8 / tm.info.FullDuration)
		}

		// dts_shift fixup (mp4_parser.c:3426-3432).
		for i := range fc.frames {
			fc.frames[i].PTSDelay += fc.dtsShift
		}

		out := media.Track{
			MediaInfo:            tm.info,
			Index:                tm.trackIndex,
			ContainerIndex:       tm.containerIndex,
			Frames:               fc.frames,
			FrameCount:           uint32(len(fc.frames)),
			KeyFrameCount:        fc.keyFrameCount,
			TotalFramesSize:      fc.totalSize,
			TotalFramesDuration:  fc.totalDuration,
			FirstFrameIndex:      fc.firstFrame,
			FirstFrameTimeOffset: fc.firstTimeOffset,
			ClipFromFrameOffset:  fc.clipFromFrameOffset,
			ClipTo:               fc.clipTo,
			RawStsd:              rawStsd(tm, parseType),
		}
		if tm.info.MediaType == media.MediaTypeSubtitle {
			// Task B1c: the sample table is a cue table, not a GOP table.
			// Only mov_text is converted to WebVTT in this build; the other
			// text codecs stay listable by Probe but carry no blocks, so the
			// extractor never offers them.
			if tm.info.CodecID == media.CodecMovText {
				out.SubtitleBlocks, out.SubtitleTruncated =
					subtitleBlocksFromFrames(fc.frames, fc.firstTimeOffset, tm.info.Timescale)
			}
			out.Frames = nil
			out.FrameCount = 0
			out.KeyFrameCount = 0
			out.TotalFramesSize = 0
			out.TotalFramesDuration = 0
		}
		result.Tracks = append(result.Tracks, out)
		result.TrackCount[tm.info.MediaType]++
	}
	result.TotalTrackCount = uint32(len(result.Tracks))
	return result, media.ReadRequest{}, nil
}

// rawStsd ports mp4_parser_copy_raw_atoms (vod/mp4/mp4_parser.c:3105-3142)
// port of mp4_parser_copy_raw_atoms (vod/mp4/mp4_parser.c:3105)
// for RTA_STSD: the whole stsd box from ptr-header_size, reused verbatim by
// the init segment. The sinf strip (mp4_parser_strip_stsd_encryption,
// mp4_parser.c:3145-3173) is the writer's concern and deferred with the
// encryption path.
func rawStsd(tm *trackMeta, parseType uint32) []byte {
	if parseType&media.ParseFlagSaveRawAtoms == 0 || !tm.trak.stsd.present() {
		return nil
	}
	a := tm.trak.stsd
	raw := a.walkBuf[a.start : a.start+a.hdrSize+int(a.size)]
	if tm.info.MediaType == media.MediaTypeAudio && !isoAudioSampleEntry(raw) {
		// QuickTime sound sample entries (version 1/2, or an esds hidden in
		// a wave box) are rejected by Chrome's MSE MP4 parser, which reads
		// the ISO version-0 body and treats the QuickTime extension as a
		// child box. MediaInfo already carries everything the ISO entry
		// needs (parseStsd unwraps wave), so synthesise instead of copying.
		return nil
	}
	return append([]byte(nil), raw...)
}

// isoAudioSampleEntry reports whether the first entry of an stsd box (header
// included) is the ISO/IEC 14496-12 version-0 audio layout. Only QuickTime
// markers make it false: a version 1/2 extension, or a codec box hidden in a
// wave box (which Chromium does not unwrap, so the AudioSpecificConfig is
// never found). Non-AAC ISO entries (dac3/dec3/dOps/dfLa) have no esds and
// must stay on the raw path: writeAudioEntry would emit an empty codec box
// for them.
//
// Offsets: stsd header 8, version/flags 4, entry count 4, entry size 4,
// fourcc 4, then 6 reserved + 2 data_reference_index. The sound sample entry
// version follows the 8-byte sample_entry header.
func isoAudioSampleEntry(stsd []byte) bool {
	entryStart := 16 // stsd header + version/flags + entry count
	const minEntry = 8 + 8 + 20
	if len(stsd) < entryStart+minEntry {
		return false
	}
	size := int(be32(stsd[entryStart:]))
	if size < minEntry || size > len(stsd)-entryStart {
		return false
	}
	entry := stsd[entryStart : entryStart+size]
	if be16(entry[16:18]) != 0 {
		return false // QuickTime sound sample entry version 1/2 extension
	}
	for off := 36; off+8 <= len(entry); {
		size := int(be32(entry[off:]))
		if size < 8 || off+size > len(entry) {
			break
		}
		if string(entry[off+4:off+8]) == "wave" {
			return false
		}
		off += size
	}
	return true
}

// ParseOptions tunes ParseFile. Zero values select reference-like defaults.
type ParseOptions struct {
	MaxMoovSize      uint64 // 0 -> 64MB
	ParseType        uint32 // 0 -> fragment-request flags (below)
	CodecsMask       uint64 // 0 -> all codecs
	MaxFrameCount    uint32 // 0 -> 1000000
	MaxFramesSize    uint64 // 0 -> unbounded
	AlignToKeyFrames bool
	InitialBufSize   int // first metadata read size; 0 -> 64KB
	FollowBufSize    int // follow-up read size; 0 -> 256KB
}

// DefaultParseType mirrors a fragment request's parse flags: full frame
// tables plus edit-list handling, initial pts-delay and raw stsd capture
// (CONTEXT.md section 2.3: fragment requests carry PARSE_FLAG_EDIT_LIST and
// PARSE_FLAG_INITIAL_PTS_DELAY).
const DefaultParseType = media.ParseFlagFramesAll |
	media.ParseFlagInitialPTSDelay |
	media.ParseFlagEditList |
	media.ParseFlagExtraData |
	media.ParseFlagSaveRawAtoms

// ParseFile reads a whole MP4 file from memory through the Demuxer interface
// (identify -> metadata probe loop -> ParseMetadata -> ReadFrames) and
// returns the frame tables. It is the test seam and the offline-parse path;
// the serving path feeds the same methods incrementally.
func ParseFile(data []byte, opts ParseOptions) (media.TrackArray, error) {
	var empty media.TrackArray
	if scanSawMoof(data) {
		return empty, ErrFragmented
	}
	if opts.MaxMoovSize == 0 {
		opts.MaxMoovSize = maxMoovSizeDefault
	}
	if opts.ParseType == 0 {
		opts.ParseType = DefaultParseType
	}
	if opts.CodecsMask == 0 {
		opts.CodecsMask = ^uint64(0)
	}
	if opts.MaxFrameCount == 0 {
		opts.MaxFrameCount = maxFrameCountDefault
	}
	if opts.MaxFramesSize == 0 {
		opts.MaxFramesSize = 1 << 60
	}
	if opts.InitialBufSize == 0 {
		opts.InitialBufSize = 64 << 10
	}
	if opts.FollowBufSize == 0 {
		opts.FollowBufSize = 256 << 10
	}

	d := Demuxer{}
	mr, err := d.InitMetadataReader(firstBytes(data, opts.InitialBufSize), opts.MaxMoovSize)
	if err != nil {
		return empty, err
	}
	var parts [][]byte
	offset := uint64(0)
	buf := firstBytes(data, opts.InitialBufSize)
	for i := 0; i < 8; i++ {
		var req media.ReadRequest
		parts, req, err = mr.ReadMetadata(offset, buf)
		if err == nil {
			break
		}
		if err != media.ErrAgain {
			return empty, err
		}
		offset = req.Offset
		size := int(req.Size)
		if size < opts.FollowBufSize {
			size = opts.FollowBufSize
		}
		if offset >= uint64(len(data)) {
			buf = nil // probe past EOF: let the reader count down (moov attempts)
			continue
		}
		end := offset + uint64(size)
		if end > uint64(len(data)) {
			end = uint64(len(data))
		}
		buf = data[offset:end]
	}
	if err != nil {
		return empty, err
	}

	params := media.ParseParams{
		ClipTo:        media.UnboundedClipTo,
		MaxFrameCount: opts.MaxFrameCount,
		MaxFramesSize: opts.MaxFramesSize,
		ParseType:     opts.ParseType,
		CodecsMask:    opts.CodecsMask,
	}
	base, err := d.ParseMetadata(params, parts)
	if err != nil {
		return empty, err
	}
	tracks, _, err := d.ReadFrames(params, base, segConf{align: opts.AlignToKeyFrames}, nullCache{}, nil)
	if err != nil {
		return empty, err
	}
	return tracks, nil
}

func firstBytes(data []byte, n int) []byte {
	if len(data) < n {
		return data
	}
	return data[:n]
}
