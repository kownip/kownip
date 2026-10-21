// Size-only TS simulation for the HLS iframe playlist: the same filter
// chain as the real muxer (muxer.go), run over frame SIZES so no sample
// bytes are needed.
//
// Port of hls_muxer_simulate_get_iframes
// (reference/nginx-vod-module/vod/hls/hls_muxer.c:894-1125) with the
// simulated_* half of each filter:
//   - mp4_to_annexb_simulated_start_frame (mp4_to_annexb_filter.c:318-330):
//     video gains the AUD plus, on key frames, the flattened setup;
//   - adts_encoder_simulated_start_frame (adts_encoder_filter.c:70-78):
//     AAC gains the 7-byte ADTS header per frame;
//   - buffer_filter_{simulated_start_frame,write,flush_frame,force_flush}
//     (buffer_filter.c:322-429): audio groups behind the 2930-byte buffer
//     with the 350 ms delayed-flush rule;
//   - mpegts_encoder_{simulated_start_segment,start_frame,write,flush_frame}
//     (mpegts_encoder_filter.c:1165-1301): PES headers, 188-byte packets,
//     same-PID null padding to 16-align the continuity counter.
//
// What is deliberately NOT tracked: header_size / flushed_frame_bytes.
// With align_frames = 1 every flush stuffs unconditionally
// (mpegts_encoder_filter.c:1277-1289), so the flushed< header comparison
// can never fire; sizes are unaffected.
//
// The reference location defaults apply (interleave off, align on), so a
// packet never carries two groups' bytes and streams write straight to the
// segment in DTS-merge order — exactly the order BuildSegment emits.
package mpegts

import (
	"errors"

	"github.com/kownip/vod/internal/codec"
	"github.com/kownip/vod/internal/media"
)

// ErrSimulationUnsupported ports the !simulation_supported branch of
// hls_muxer_simulate_get_iframes (hls_muxer.c:950-956): the sizes cannot be
// bounded in advance (non-4-byte NAL length, unknown video codec), so no
// iframe playlist. The caller maps it to 400 (VOD_BAD_REQUEST).
var ErrSimulationUnsupported = errors.New("mpegts: iframe simulation not supported for this file")

// audioSimBufferSize ports DEFAULT_PES_PAYLOAD_SIZE
// (vod/hls/hls_muxer.c:14): (16-1)*184+170.
const audioSimBufferSize = (16-1)*184 + 170

// audioSimFlushDelay ports HLS_DELAY / 2 (mpegts_encoder_filter.h:12):
// the audio-buffer force-flush horizon, 350 ms in 90 kHz ticks.
const audioSimFlushDelay = uint64(63000 / 2)

// SimTrack is one request-timescale (90 kHz) track for the simulation:
// frame sizes only, no sample bytes (the iframe request parses
// PARSE_FLAG_FRAMES_ALL_EXCEPT_OFFSETS, so offsets do not even exist).
type SimTrack struct {
	MediaType media.MediaType
	CodecID   media.CodecID
	// ExtraData is the video codec setup (raw avcC/hvcC): it sizes the
	// key-frame setup the Annex-B filter inlines. Unused for audio.
	ExtraData []byte
	Frames    []media.Frame
	// Base ports first_frame_time_offset: the stream's opening DTS in
	// 90 kHz ticks (hls_muxer_init_track, hls_muxer.c:89).
	Base uint64
	// ClipFrom ports clip_from_frame_offset, subtracted in the segment
	// limit (hls_muxer_simulation_set_segment_limit, hls_muxer.c:867).
	ClipFrom int64
}

// SimSegment is one run-length durations item for the simulation:
// Repeat identical-duration segments starting at Index.
type SimSegment struct {
	Index    uint32
	Repeat   uint32
	Duration uint64 // in segTimescale units (ms for the estimate path)
}

// IframePoint is one recorded keyframe: the 0-based segment holding it,
// its EXTINF duration in ms, and its byte span inside that segment.
type IframePoint struct {
	SegmentIndex uint32
	DurationMs   uint32
	Offset       uint64
	Size         uint64
}

// simTSState ports the simulation half of mpegts_encoder_state_t
// (mpegts_encoder_filter.h:23-61): the continuity counter, the pending
// packet remainder, and the current/previous frame spans. Positions are
// segment-relative, starting past PAT+PMT (simulated_start_segment sets
// cur_offset = 2 * MPEGTS_PACKET_SIZE).
type simTSState struct {
	cc      uint32
	temp    uint32 // temp_packet_size: pending bytes of the open packet
	cur     int64  // cur_frame_start_pos, -1 when no packet emitted yet
	curEnd  int64  // cur_frame_end_pos
	last    int64  // last_frame_start_pos
	lastEnd int64  // last_frame_end_pos
}

// simStream is one muxer stream: the video filter sizes (AUD + setup) or
// the audio buffer, feeding the TS packetizer above. Port of the per-stream
// filter chain composed in hls_muxer_init_base (hls_muxer.c:312-417):
// video is annexb -> mpegts, AAC audio is adts -> buffer -> mpegts, other
// audio is buffer -> mpegts.
type simStream struct {
	track    *SimTrack
	ts       simTSState
	pesHdr   int  // mpegts_get_pes_header_size for this stream
	audSize  int  // video only: AUD packet size
	extraLen int  // video only: flattened setup size, inlined on keys
	hasBuf   bool // audio only (interleave off always buffers audio)
	buf      audioSimBuffer
	// merge state, port of hls_muxer_stream_state_t fields
	// (vod/hls/hls_muxer.h): frame cursor, next DTS, segment limit,
	// per-segment first-frame flag and the previous frame's key/PTS.
	pos     int
	next    uint64
	curDTS  uint64 // DTS of the frame being written (buffer group stamp)
	limit   uint64
	isFirst bool
	prevKey bool
	prevPTS uint64
}

// audioSimBuffer ports the simulation half of buffer_filter_t
// (buffer_filter.c:23-45): the group state (INITIAL/STARTED/FLUSHED/
// DIRECT), the buffered byte count, the complete frontier, and the first
// DTS of the open group (for the delayed-flush rule).
type audioSimBuffer struct {
	state     int
	curDTS    uint64
	lastDTS   uint64
	used      uint32
	lastFlush uint32
}

const (
	bufInitial = iota // STATE_INITIAL
	bufStarted        // STATE_FRAME_STARTED
	bufFlushed        // STATE_FRAME_FLUSHED
	bufDirect         // STATE_DIRECT
)

// simSegBase ports mpegts_encoder_simulated_start_segment
// (mpegts_encoder_filter.c:1165-1170): PAT + PMT.
const simSegBase = int64(2 * PacketSize)

// --- TS packetizer simulation (mpegts_encoder_filter.c:1172-1301) ---

// simStuff ports mpegts_encoder_simulated_stuff_cur_packet (:1172-1195).
func (s *simulator) simStuff(st *simStream) {
	if st.ts.cur < 0 {
		st.ts.cur = s.offset
	}
	if st.ts.temp > 0 {
		s.offset += PacketSize
		s.lastWriter = st
		st.ts.cc++
		st.ts.temp = 0
	}
	if st.ts.lastEnd < 0 {
		st.ts.lastEnd = s.offset
	}
	st.ts.curEnd = s.offset
}

// simStartFrame ports mpegts_encoder_simulated_start_frame (:1197-1238)
// for interleave_frames = 0: inherit the previous frame's span, close a
// foreign pending packet, and account the PES header.
func (s *simulator) simStartFrame(st *simTSState, owner *simStream, pesHdr int) {
	ts := st
	ts.last, ts.lastEnd = ts.cur, ts.curEnd
	ts.cur, ts.curEnd = -1, -1
	if lw := s.lastWriter; lw != nil && lw != owner && lw.ts.temp > 0 {
		s.simStuff(lw)
	}
	ts.temp += uint32(pesHdr)
	if ts.temp >= usableSize {
		ts.cur = s.offset
		s.offset += PacketSize
		s.lastWriter = owner
		ts.cc++
		ts.temp -= usableSize
		if ts.temp == 0 {
			ts.lastEnd = s.offset
		}
	}
}

// simWrite ports mpegts_encoder_simulated_write (:1240-1275).
func (s *simulator) simWrite(st *simTSState, owner *simStream, size uint32) {
	size += st.temp
	count := size / usableSize
	st.temp = size - count*usableSize
	if count <= 0 {
		return
	}
	if st.cur < 0 {
		st.cur = s.offset
	}
	if st.lastEnd < 0 {
		st.lastEnd = s.offset + PacketSize
	}
	s.offset += int64(count) * PacketSize
	s.lastWriter = owner
	st.cc += count
}

// simFlushFrame ports mpegts_encoder_simulated_flush_frame (:1277-1301)
// with align_frames = 1: always stuff, then null-pad to 16-align the CC
// on a stream's last frame (never for the ID3 stream, which has none).
func (s *simulator) simFlushFrame(st *simStream, last bool) {
	s.simStuff(st)
	if last {
		if st.ts.cc&0x0F != 0 && st.track.MediaType != media.MediaTypeNone {
			s.offset += int64(0x10-(st.ts.cc&0x0F)) * PacketSize
			s.lastWriter = st
		}
		st.ts.cc = 0 // initial_cc (segment_index & 0x0F is ID3-only; ours is 0)
	}
}

// --- audio buffer simulation (buffer_filter.c:322-429) ---

// bufForceFlush ports buffer_filter_simulated_force_flush (:322-349).
func (s *simulator) bufForceFlush(st *simStream, last bool) {
	b := &st.buf
	if b.lastFlush <= 0 {
		return
	}
	s.simStartFrame(&st.ts, st, st.pesHdr)
	s.simWrite(&st.ts, st, b.lastFlush)
	s.simFlushFrame(st, last)
	b.used -= b.lastFlush
	b.lastFlush = 0
	if b.state == bufStarted {
		b.curDTS = b.lastDTS
	} else if b.state == bufFlushed {
		b.state = bufInitial
	}
}

// bufStartFrame ports buffer_filter_simulated_start_frame (:351-368).
func (s *simulator) bufStartFrame(st *simStream, dts uint64) {
	b := &st.buf
	if b.state == bufInitial {
		b.curDTS = dts
	}
	b.lastDTS = dts
	b.state = bufStarted
}

// bufWrite ports buffer_filter_simulated_write (:370-403).
func (s *simulator) bufWrite(st *simStream, size uint32) {
	b := &st.buf
	if b.state == bufDirect {
		s.simWrite(&st.ts, st, size)
		return
	}
	if b.used+size > audioSimBufferSize {
		s.bufForceFlush(st, false)
	}
	if b.used+size <= audioSimBufferSize {
		b.used += size
		return
	}
	b.state = bufDirect
	s.simStartFrame(&st.ts, st, st.pesHdr)
	s.simWrite(&st.ts, st, b.used+size)
	b.used = 0
}

// bufFlushFrame ports buffer_filter_simulated_flush_frame (:405-431).
func (s *simulator) bufFlushFrame(st *simStream, last bool) {
	b := &st.buf
	switch b.state {
	case bufStarted:
		b.lastFlush = b.used
		b.state = bufFlushed
		if last {
			s.bufForceFlush(st, true)
		}
	case bufDirect:
		s.simFlushFrame(st, last)
		b.state = bufInitial
	}
}

// bufDTS ports buffer_filter_get_dts (:307-319): false while INITIAL.
func bufDTS(st *simStream) (uint64, bool) {
	if st.buf.state == bufInitial {
		return 0, false
	}
	return st.buf.curDTS, true
}

// simulator is the segment-level simulation state: the byte offset within
// the current segment (write_buffer_queue_t.cur_offset) and the last
// stream to emit a packet (last_writer_context).
type simulator struct {
	offset     int64
	lastWriter *simStream
}

// writeSimFrame ports hls_muxer_simulation_write_frame (hls_muxer.c:851-865)
// for the clear path: the Annex-B / ADTS size prologue, then the raw frame
// size straight through the chain (the real filters' streaming state
// machine only reshapes bytes; with a 4-byte NAL length the reshaped size
// is bounded by the input size, and the simulation counts input + prologue).
func (s *simulator) writeSimFrame(st *simStream, key bool, rawSize uint32, last bool) {
	if st.track.MediaType == media.MediaTypeVideo {
		// Port of mp4_to_annexb_simulated_start_frame
		// (mp4_to_annexb_filter.c:318-330).
		s.simStartFrame(&st.ts, st, st.pesHdr)
		prologue := uint32(st.audSize + st.extraLen*(boolToInt(key)))
		s.simWrite(&st.ts, st, prologue)
		s.simWrite(&st.ts, st, rawSize)
		s.simFlushFrame(st, last)
		return
	}
	// Audio: adts prologue for AAC (adts_encoder_simulated_start_frame,
	// adts_encoder_filter.c:70-78), then everything through the buffer.
	s.bufStartFrame(st, st.curDTS)
	if st.track.CodecID == media.CodecAAC {
		s.bufWrite(st, codec.SizeofADTSFrameHeader)
	}
	s.bufWrite(st, rawSize)
	s.bufFlushFrame(st, last)
}

func boolToInt(b bool) int {
	if b {
		return 1
	}
	return 0
}

// SimulateIframes runs the whole-file simulation and records one point per
// video keyframe. Port of hls_muxer_simulate_get_iframes
// (vod/hls/hls_muxer.c:894-1125).
//
// tracks are the served tracks in order (the first owns the PCR, as in
// AssignStreams); segs is the estimate-path durations grid over the same
// tracks; segTimescale is its timescale (1000); videoDurationMs is the tail
// ruler (max video duration in ms — media_set.timing.durations is NULL for
// a single file, so init_base keeps the MDP_MAX video duration,
// hls_muxer.c:340-362,406-410).
func SimulateIframes(tracks []SimTrack, segs []SimSegment, segTimescale uint32, videoDurationMs uint32) ([]IframePoint, error) {
	if len(segs) == 0 {
		return nil, nil
	}
	streams := make([]*simStream, len(tracks))
	for i := range tracks {
		st := &simStream{track: &tracks[i], next: tracks[i].Base, isFirst: true}
		// PID order ports mpegts_encoder_add_stream (:513-529): PIDs from
		// PCR_PID upward in add order, so stream 0 owns the PCR.
		sidStream := Stream{MediaType: tracks[i].MediaType, PID: uint32(PCRPID + i)}
		if tracks[i].MediaType == media.MediaTypeVideo {
			sidStream.SID = FirstVideoSID
		} else {
			sidStream.SID = FirstAudioSID
		}
		st.pesHdr = pesHeaderSize(&sidStream)
		if st.track.MediaType == media.MediaTypeVideo {
			aud, extra, err := videoPrologue(&tracks[i])
			if err != nil {
				return nil, err
			}
			st.audSize, st.extraLen = aud, extra
		} else {
			st.hasBuf = true
		}
		streams[i] = st
	}

	sim := &simulator{}
	var out []IframePoint
	var frameStart uint64
	var frameSize uint64
	var frameStartTime uint32
	var firstFrameTime uint32
	var frameSegIdx uint32

	setLimit := func(segEnd uint64) {
		// Port of hls_muxer_simulation_set_segment_limit (hls_muxer.c:867):
		// truncating multiply-divide, minus the clip offset.
		for _, st := range streams {
			st.limit = segEnd*uint64(media.HLSTimescale)/uint64(segTimescale) - uint64(int64(st.track.ClipFrom))
			st.isFirst = true
		}
	}
	setUnlimited := func() {
		for _, st := range streams {
			st.limit = ^uint64(0) // ULLONG_MAX
			st.isFirst = true
		}
	}
	startSegment := func() {
		// Port of mpegts_encoder_simulated_start_segment (:1165).
		sim.offset = simSegBase
		sim.lastWriter = nil
	}

	cur := 0
	repeat := int64(segs[0].Repeat) - 1
	segEnd := segs[0].Duration
	segIndex := segs[0].Index
	if repeat <= 0 && len(segs) <= 1 {
		setUnlimited()
	} else {
		setLimit(segEnd)
	}
	startSegment()

	for {
		// Port of hls_muxer_choose_stream (hls_muxer.c:565-626) for a
		// single clip: the smallest DTS under its segment limit; ties
		// keep the earliest stream (strict <). No next frame parts, no
		// reinit — exhaustion is VOD_NOT_FOUND.
		sel := -1
		for i, st := range streams {
			if st.pos >= len(st.track.Frames) {
				continue
			}
			if st.next >= st.limit {
				continue
			}
			if sel < 0 || st.next < streams[sel].next {
				sel = i
			}
		}
		if sel < 0 {
			if repeat <= 0 {
				cur++
				if cur >= len(segs) {
					break
				}
				repeat = int64(segs[cur].Repeat)
			}
			repeat--
			segEnd += segs[cur].Duration
			if repeat <= 0 && cur+1 >= len(segs) {
				setUnlimited()
			} else {
				setLimit(segEnd)
			}
			startSegment()
			segIndex++
			continue
		}

		st := streams[sel]
		frame := &st.track.Frames[st.pos]
		st.pos++
		frameOffset := st.next
		frameDTS := st.next
		st.next += uint64(frame.Duration)
		st.curDTS = frameDTS

		// Port of hls_muxer_simulation_flush_delayed_streams
		// (hls_muxer.c:823-849): any OTHER audio buffer older than
		// HLS_DELAY/2 behind this frame is forced out first.
		for _, other := range streams {
			if other == st || !other.hasBuf {
				continue
			}
			if bufDTS, ok := bufDTS(other); ok && frameDTS > bufDTS+audioSimFlushDelay {
				sim.bufForceFlush(other, false)
			}
		}

		last := st.pos >= len(st.track.Frames) || st.next >= st.limit
		sim.writeSimFrame(st, frame.KeyFrame != 0, frame.Size, last)

		if st.track.MediaType != media.MediaTypeVideo {
			continue
		}

		// Only video keyframes are recorded. The pending span is emitted
		// when the NEXT frame arrives (its PTS bounds the EXTINF), using
		// the stored last-frame span; a keyframe that is also its
		// segment's last frame is banked immediately from the current
		// span (hls_muxer.c:1062-1112).
		if !st.isFirst && st.prevKey {
			curTime := uint32(media.RescaleTime(st.prevPTS, media.HLSTimescale, 1000))
			if frameSize != 0 {
				if curTime > frameStartTime {
					out = append(out, IframePoint{
						SegmentIndex: frameSegIdx,
						DurationMs:   curTime - frameStartTime,
						Offset:       frameStart,
						Size:         frameSize,
					})
				}
			} else {
				firstFrameTime = curTime
			}
			frameStart = uint64(st.ts.last)
			frameSize = uint64(st.ts.lastEnd - st.ts.last)
			frameStartTime = curTime
			frameSegIdx = segIndex
		}
		if last && frame.KeyFrame != 0 {
			curTime := uint32(media.RescaleTime(frameOffset+uint64(frame.PTSDelay), media.HLSTimescale, 1000))
			if frameSize != 0 {
				if curTime > frameStartTime {
					out = append(out, IframePoint{
						SegmentIndex: frameSegIdx,
						DurationMs:   curTime - frameStartTime,
						Offset:       frameStart,
						Size:         frameSize,
					})
				}
			} else {
				firstFrameTime = curTime
			}
			frameStart = uint64(st.ts.cur)
			frameSize = uint64(st.ts.curEnd - st.ts.cur)
			frameStartTime = curTime
			frameSegIdx = segIndex
		}
		st.prevKey = frame.KeyFrame != 0
		st.prevPTS = frameOffset + uint64(frame.PTSDelay)
		st.isFirst = false
	}

	// The trailing keyframe runs to the end of the video (hls_muxer.c:1117).
	endTime := firstFrameTime + videoDurationMs
	if frameSize != 0 && endTime > frameStartTime {
		out = append(out, IframePoint{
			SegmentIndex: frameSegIdx,
			DurationMs:   endTime - frameStartTime,
			Offset:       frameStart,
			Size:         frameSize,
		})
	}
	return out, nil
}

// videoPrologue sizes the Annex-B prologue: the AUD packet plus the
// flattened setup on key frames. Port of mp4_to_annexb_set_media_info +
// mp4_to_annexb_simulation_supported (mp4_to_annexb_filter.c:62-129): only
// AVC/HEVC with a 4-byte NAL length have a bounded size; anything else
// cannot be simulated.
func videoPrologue(t *SimTrack) (aud, extra int, err error) {
	switch t.CodecID {
	case media.CodecAVC:
		cfg, perr := codec.ParseAVCC(t.ExtraData)
		if perr != nil {
			return 0, 0, ErrSimulationUnsupported
		}
		if cfg.NALPacketSizeLength != 4 {
			return 0, 0, ErrSimulationUnsupported
		}
		return len(avcAUD), len(codec.NALUnitsToAnnexB(cfg)), nil
	case media.CodecHEVC:
		cfg, perr := codec.ParseHVCC(t.ExtraData)
		if perr != nil {
			return 0, 0, ErrSimulationUnsupported
		}
		if cfg.NALPacketSizeLength != 4 {
			return 0, 0, ErrSimulationUnsupported
		}
		return len(hevcAUD), len(codec.HVCCNALUnits(cfg)), nil
	default:
		return 0, 0, ErrSimulationUnsupported
	}
}
