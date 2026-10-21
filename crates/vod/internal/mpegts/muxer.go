// MPEG-TS segment muxer for HLS: PES packetization and the frame-merging
// loop that turns a segment window of frames into 188-byte packets.
//
// Port of the steady-state half of vod/hls/mpegts_encoder_filter.c
// (mpegts_encoder_start_frame / write / flush_frame / stuff_cur_packet /
// append_null_packet, :712-1131) driven like vod/hls/hls_muxer.c
// (hls_muxer_choose_stream / start_frame / process, :565-820), under the
// reference location defaults: interleave_frames = 0, align_frames = 1,
// align_pts = 0 (ngx_http_vod_hls.c:1154-1156).
//
// What those defaults imply (all measured against :8001 bytes):
//   - every PES group is closed at its end (align_frames = 1 forces
//     stuff_packet), so a packet never carries two groups' bytes and the
//     interleave/temp-packet paths are dead: streams write straight to the
//     output in processing order;
//   - video emits one PES per input frame (Annex-B transformed);
//   - audio buffers through buffer_filter (align 1, 2930 bytes): a group is
//     emitted when the buffer would overflow, when video runs 350 ms
//     (HLS_DELAY / 2) past the group's first DTS, or at the stream's last
//     frame;
//   - the first stream owns the PCR (pid 0x100); its first packet of every
//     group carries PCR = dts + 4590;
//   - PES timestamps are absolute (no rebasing): PTS/DTS fields carry the
//     frame times + 9090 (INITIAL_DTS); video writes PTS + DTS, audio PTS.
//   - each media PID is null-padded (same-PID stuffing packets, not 0x1FFF)
//     until its continuity counter is 16-aligned, so the next segment starts
//     at CC 0. The ID3 stream emits nothing.
//
// Go holds whole frames, so start_frame/write/flush collapse into emitting
// one byte slice per group; there is no simulation pass (Content-Length is
// len(body), and the iframe playlist that needs the simulation is out of
// scope).
package mpegts

import (
	"github.com/kownip/vod/internal/codec"
	"github.com/kownip/vod/internal/media"
)

// hlsDelayHalf ports HLS_DELAY / 2 (vod/hls/mpegts_encoder_filter.h:12):
// the audio-buffer force-flush horizon, 350 ms in 90 kHz ticks.
const hlsDelayHalf = uint64(63000 / 2)

// audioBufferSize ports DEFAULT_PES_PAYLOAD_SIZE
// (vod/hls/hls_muxer.c:14): (16-1)*184+170.
const audioBufferSize = (16-1)*184 + 170

// InTrack is one segment-windowed track for the muxer: rescaled (90 kHz)
// frames, the DTS base (FirstFrameTimeOffset after ServeTracks), and a
// reader for the raw sample bytes.
type InTrack struct {
	Info   media.MediaInfo
	Frames []media.Frame
	Base   uint64
	Read   func(f *media.Frame) ([]byte, error)
}

// outStream is the per-stream packetizer state. Port of the fields of
// mpegts_encoder_state_t used with interleave_frames = 0
// (vod/hls/mpegts_encoder_filter.h:23-61): the continuity counter and, for
// audio, the buffer_filter group state (vod/hls/buffer_filter.c:23-45,
// align_frames = 1).
type outStream struct {
	stream *Stream
	cc     uint8
	// audio group accumulation (buffer_filter, align_frames = 1)
	buf      []byte // buffered bytes [start_pos, cur_pos)
	flushed  int    // last_flush_pos: complete-frame frontier
	curDTS   uint64 // cur_frame.dts: first DTS of the open group
	curPTS   uint64
	hasGroup bool // buffer_filter state != INITIAL
	// per-frame media transform state
	annex *annexB
	adts  *codec.MP4AConfig
}

// addStuffing ports mpegts_add_stuffing (mpegts_encoder_filter.c:312-338):
// fill the packet tail to 188 bytes with an adaptation field.
func addStuffing(pkt []byte) []byte {
	stuff := PacketSize - len(pkt)
	if stuff <= 0 {
		return pkt
	}
	if pkt[3]&0x20 != 0 {
		// Has adaptation: extend it. base = &packet[5] + packet[4].
		base := 5 + int(pkt[4])
		out := make([]byte, 0, PacketSize)
		out = append(out, pkt[:base]...)
		for i := 0; i < stuff; i++ {
			out = append(out, 0xff)
		}
		out = append(out, pkt[base:]...)
		out[4] += byte(stuff)
		return out
	}
	// No adaptation: insert one. packet[4] = stuff - 1, then a zero flags
	// byte and FF fill (only when stuff >= 2; a lone byte is just the
	// length 0).
	out := make([]byte, 0, PacketSize)
	out = append(out, pkt[:4]...)
	out = append(out, byte(stuff-1))
	if stuff >= 2 {
		out = append(out, 0)
		for i := 0; i < stuff-2; i++ {
			out = append(out, 0xff)
		}
	}
	out = append(out, pkt[4:]...)
	out[3] |= 0x20
	return out
}

// emitGroup ports one mpegts start_frame/write…/flush_frame cycle with
// align_frames = 1: a PES header packet (+PCR on the PCR pid), whole
// continuation packets, a stuffed tail, and — when last — same-PID null
// padding to 16-align the continuity counter
// (mpegts_encoder_filter.c:1038-1131).
func (o *outStream) emitGroup(out []byte, dts, pts uint64, payload []byte, last bool) []byte {
	isVideo := o.stream.MediaType == media.MediaTypeVideo
	// PES length, back-patched in the C at flush time; computed up front
	// here (identical bytes). pes_size = 3 + 5 [+ 5] + written, 0 on
	// overflow (mpegts_encoder_flush_frame, :1076-1098).
	pesLen := 3 + 5 + len(payload)
	if isVideo {
		pesLen += 5
	}
	if pesLen > 0xffff {
		pesLen = 0
	}
	// First packet. Port of mpegts_write_packet_header (:224-233) +
	// mpegts_write_pes_header (:255-310) with data_aligned = TRUE (with
	// align_frames = 1 every group starts a fresh packet: cur_pos is always
	// at cur_packet_end after the previous stuff).
	pkt := []byte{0x47, byte(o.stream.PID>>8) | 0x40, byte(o.stream.PID), 0x10 | (o.cc & 0x0f)}
	o.cc++
	if o.stream.PID == PCRPID {
		pkt[3] |= 0x20
		pkt = append(pkt, 1+6, 0x10)
		pkt = writePCR(pkt, dts+InitialPCR)
	}
	pkt = append(pkt, 0x00, 0x00, 0x01, o.stream.SID)
	// *pes_size_ptr = p; p += 2 — the length lands here.
	pkt = append(pkt, byte(pesLen>>8), byte(pesLen))
	pkt = append(pkt, 0x84) // data_alignment_indicator set
	flags := byte(0x80)     // PTS
	hdrLen := 5
	if isVideo {
		flags |= 0x40 // DTS
		hdrLen += 5
	}
	pkt = append(pkt, flags, byte(hdrLen))
	pkt = writePTS(pkt, uint(flags>>6), pts+InitialDTS)
	if isVideo {
		pkt = writePTS(pkt, 1, dts+InitialDTS)
	}
	// Payload in whole packets (port of the full-packet loop in
	// mpegts_encoder_write, :1001-1018). Continuation packets carry no
	// payload-start flag and no adaptation field.
	p := payload
	for len(p) > 0 {
		room := PacketSize - len(pkt)
		if room == 0 {
			out = append(out, pkt...)
			pkt = []byte{0x47, byte(o.stream.PID >> 8), byte(o.stream.PID), 0x10 | (o.cc & 0x0f)}
			o.cc++
			room = usableSize
		}
		n := len(p)
		if n > room {
			n = room
		}
		pkt = append(pkt, p[:n]...)
		p = p[n:]
	}
	// Stuff the tail (stuff_packet is always true with align_frames = 1).
	pkt = addStuffing(pkt)
	out = append(out, pkt...)
	if last {
		// Port of the null-padding loop in mpegts_encoder_flush_frame
		// (:1114-1128): same-PID stuffing packets until 16-aligned. The
		// ID3 stream is excluded (it never reaches flush with frames).
		for o.cc&0x0F != 0 {
			np := []byte{0x47, byte(o.stream.PID >> 8), byte(o.stream.PID), 0x10 | (o.cc & 0x0f)}
			o.cc++
			np[3] |= 0x20
			np = append(np, byte(usableSize-1), 0)
			for len(np) < PacketSize {
				np = append(np, 0xff)
			}
			out = append(out, np...)
		}
	}
	return out
}

// flushAudioGroup ports buffer_filter_force_flush with align_frames = 1
// (vod/hls/buffer_filter.c:80-181): emit the complete buffered frames as one
// PES with the FIRST frame's timestamps, keep any partial tail buffered.
func (o *outStream) flushAudioGroup(out []byte, last bool) []byte {
	if o.flushed == 0 {
		return out
	}
	out = o.emitGroup(out, o.curDTS, o.curPTS, o.buf[:o.flushed], last)
	// Move back any remaining data (the incomplete tail past last_flush_pos).
	rest := append([]byte(nil), o.buf[o.flushed:]...)
	o.buf = rest
	o.flushed = 0
	if len(rest) == 0 {
		o.hasGroup = false
	}
	// Else: mid-frame flush (overflow) — the open frame continues the group
	// (cur_frame = last_frame, still started).
	return out
}

// audioFrame ports the audio chain per input frame: ADTS framing for AAC
// (adts_encoder_start_frame) feeding buffer_filter_write/flush_frame with
// align_frames = 1 (vod/hls/buffer_filter.c:183-304).
func (o *outStream) audioFrame(out []byte, f *media.Frame, dts, pts uint64, raw []byte, last bool) ([]byte, error) {
	// Size the whole frame (header + raw) BEFORE buffering anything: the C
	// records the frame (buffer_start_frame) then writes header + payload
	// through buffer_write, and an overflow fires force_flush while the new
	// frame has no partial bytes in the buffer yet — so the flushed group
	// closes cleanly and the new frame opens the next one. Buffering the
	// header first would fake a partial tail and pin stale timestamps.
	need := len(raw)
	if o.adts != nil {
		need += codec.SizeofADTSFrameHeader
	}
	if len(o.buf)+need > audioBufferSize {
		out = o.flushAudioGroup(out, false)
		if len(o.buf)+need > audioBufferSize {
			// Still no room after flushing: STATE_DIRECT — the frame goes
			// out as its own PES (buffer_filter_write, :221-246), stamped
			// with the CURRENT frame's times (cur_frame = last_frame after
			// the flush, :170-178).
			var payload []byte
			if o.adts != nil {
				payload = codec.BuildADTSHeader(nil, o.adts, uint32(len(raw)+codec.SizeofADTSFrameHeader))
			}
			payload = append(payload, o.buf...)
			payload = append(payload, raw...)
			o.buf = nil
			o.flushed = 0
			o.hasGroup = false
			out = o.emitGroup(out, dts, pts, payload, last)
			return out, nil
		}
	}
	if !o.hasGroup {
		o.curDTS, o.curPTS = dts, pts
		o.hasGroup = true
	}
	if o.adts != nil {
		// The length field covers header + raw (adts_encoder_start_frame
		// sets it from frame->size after growing it by the header).
		h := codec.BuildADTSHeader(nil, o.adts, uint32(len(raw)+codec.SizeofADTSFrameHeader))
		o.buf = append(o.buf, h...)
	}
	o.buf = append(o.buf, raw...)
	// buffer_filter_flush_frame: mark the complete frontier; emit on last.
	o.flushed = len(o.buf)
	if last {
		out = o.flushAudioGroup(out, true)
	}
	return out, nil
}

// BuildSegment muxes one segment window into a full TS segment (PAT/PMT +
// media packets). Port of hls_muxer_init_segment + hls_muxer_process for the
// clear, single-clip case (vod/hls/hls_muxer.c:457-532, 740-820).
func BuildSegment(tracks []InTrack, segmentIndex uint32) ([]byte, error) {
	mtracks := make([]media.Track, len(tracks))
	for i := range tracks {
		mtracks[i].MediaInfo = tracks[i].Info
	}
	streams := AssignStreams(mtracks)
	out := patPMTHeader(streams, segmentIndex)
	enc := make([]*outStream, len(tracks))
	for i := range tracks {
		enc[i] = &outStream{stream: &streams[i]}
		if tracks[i].Info.MediaType == media.MediaTypeVideo {
			ab, err := newAnnexB(&tracks[i].Info)
			if err != nil {
				return nil, err
			}
			enc[i].annex = ab
		} else if tracks[i].Info.CodecID == media.CodecAAC {
			cfg, err := codec.ParseMP4AConfig(tracks[i].Info.ExtraData)
			if err != nil {
				return nil, err
			}
			enc[i].adts = cfg
		}
	}
	// Merge loop: port of hls_muxer_choose_stream (hls_muxer.c:565-626) with
	// segment_limit = ULLONG_MAX (single clip): always the smallest DTS;
	// ties go to the first stream (strict < keeps the earliest).
	idx := make([]int, len(tracks))
	next := make([]uint64, len(tracks))
	for i := range tracks {
		next[i] = tracks[i].Base
	}
	for {
		sel := -1
		for i := range tracks {
			if idx[i] >= len(tracks[i].Frames) {
				continue
			}
			if sel < 0 || next[i] < next[sel] {
				sel = i
			}
		}
		if sel < 0 {
			break
		}
		f := &tracks[sel].Frames[idx[sel]]
		dts := next[sel]
		pts := dts + uint64(f.PTSDelay)
		next[sel] += uint64(f.Duration)
		idx[sel]++
		last := idx[sel] >= len(tracks[sel].Frames)
		// Delayed-audio flush: port of the buffer_dts check in
		// hls_muxer_start_frame (hls_muxer.c:660-682). When the chosen frame
		// is video and another stream's buffered group started more than
		// HLS_DELAY/2 earlier, force it out first.
		if tracks[sel].Info.MediaType == media.MediaTypeVideo {
			for j := range tracks {
				if j == sel || tracks[j].Info.MediaType == media.MediaTypeVideo {
					continue
				}
				if enc[j].hasGroup && enc[j].flushed > 0 && dts > enc[j].curDTS+hlsDelayHalf {
					out = enc[j].flushAudioGroup(out, false)
				}
			}
		}
		raw, err := tracks[sel].Read(f)
		if err != nil {
			return nil, err
		}
		if tracks[sel].Info.MediaType == media.MediaTypeVideo {
			es, err := enc[sel].annex.transform(raw, f.KeyFrame != 0)
			if err != nil {
				return nil, err
			}
			out = enc[sel].emitGroup(out, dts, pts, es, last)
		} else {
			var err error
			out, err = enc[sel].audioFrame(out, f, dts, pts, raw, last)
			if err != nil {
				return nil, err
			}
		}
	}
	return out, nil
}
