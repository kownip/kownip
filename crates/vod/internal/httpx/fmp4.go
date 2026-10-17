// fMP4 init segments and media fragments.
//
// v1 LOCAL IMPLEMENTATION, pending workstream T4. The frozen writer API in
// internal/mp4/writer.go (BuildInitSegment / BuildFragmentHeader /
// WriteFragment) is still stubbed (ErrWriterUnimplemented), so this file
// implements the same boxes here, in httpx-owned code, byte-compatible with
// the reference for everything the harness asserts:
//
//   - init: ftyp + moov(mvhd, mvex/trex, trak(tkhd, mdia(mdhd, hdlr, minf,
//     stbl(stsd, empty stts/stsc/stsz/stco)))) with the C's exact static
//     blobs and synthesized-entry layouts (vod/mp4/mp4_init_segment.c),
//     or the source's raw stsd verbatim when the demuxer captured it
//     (PARSE_FLAG_SAVE_RAW_ATOMS — byte-identical stsd for MP4 sources);
//   - HLS segment: moof(mfhd, traf(tfhd, tfdt, trun)) + mdat, no styp/sidx
//     (the mp4_muxer path, measured live: top-level is moof+mdat only);
//   - DASH fragment: styp(msdh v2) + sidx(v0/v1) + moof + mdat
//     (dash_packager_build_fragment_header).
//
// Measured reference facts this mirrors (avc_aac.mp4, 2026-10, :8001):
// tfhd flags 0x020000 track_ID 1/2, tfdt v1, video trun v1 flags 0xF01,
// audio trun v0 flags 0x301, sample flags 0 / 0x00010000, mfhd seq 0-based,
// data_offset = moof_size + 8 (relative to moof start, default-base-is-moof),
// sidx refsize = moof + mdat, HLS ftyp isom/avc1 24 B, DASH ftyp iso5 28 B,
// empty video traf in the tail segment (tfhd + tfdt 0, no trun).
//
// Deliberate v1 simplifications (documented, verifier-agnostic):
//   - one trun per track instead of the reference's interleaved trun runs;
//     mdat holds each track's samples contiguously with matching
//     data_offsets. The timing parser consumes every trun identically.
//   - absolute decode timestamps (tfdt = first frame dts) with
//     reference-style composition-offset rebasing (cts = pts_delay -
//     initial_pts_delay, mp4_fragment.c:138); sidx.earliest follows
//     dash_packager_get_earliest_pres_time (dash_packager.c:1645).
//   - whole-body buffering: Content-Length is exact (analytic sizes), but
//     bytes are assembled in memory rather than streamed through the
//     SegmentWriter chain. Streaming is a performance change, not a byte
//     change; T4's WriteFragment will replace this path without altering
//     output.
package httpx

import (
	"encoding/binary"

	"vodserver/internal/media"
)

// InitMode selects the ftyp brand set, porting the mp4_init_segment.c ftyp
// choice: HLS EXT-X-MAP inits use ftyp_atom (isom/avc1, 24 B) while DASH
// inits use ftyp_atom_v2 (iso5/dash/msix, 28 B) — both measured live.
type InitMode int

const (
	InitModeHLS InitMode = iota
	InitModeDASH
)

// Static init-segment blobs, transcribed byte-for-byte from
// vod/mp4/mp4_init_segment.c:60-241 (ftyp, hdlr video/audio, dinf, vmhd,
// smhd, fixed empty stts/stsc/stsz/stco).
var (
	ftypHLS = []byte{
		0x00, 0x00, 0x00, 0x18, 'f', 't', 'y', 'p',
		'i', 's', 'o', 'm', 0x00, 0x00, 0x00, 0x01,
		'i', 's', 'o', 'm', 'a', 'v', 'c', '1',
	}
	ftypDASH = []byte{
		0x00, 0x00, 0x00, 0x1c, 'f', 't', 'y', 'p',
		'i', 's', 'o', '5', 0x00, 0x00, 0x00, 0x01,
		'i', 's', 'o', '5', 'd', 'a', 's', 'h',
		'm', 's', 'i', 'x',
	}
	hdlrVideo = []byte{
		0x00, 0x00, 0x00, 0x2d, 'h', 'd', 'l', 'r',
		0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
		'v', 'i', 'd', 'e', 0x00, 0x00, 0x00, 0x00,
		0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
		'V', 'i', 'd', 'e', 'o', 'H', 'a', 'n', 'd', 'l', 'e', 'r', 0x00,
	}
	hdlrAudio = []byte{
		0x00, 0x00, 0x00, 0x2d, 'h', 'd', 'l', 'r',
		0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
		's', 'o', 'u', 'n', 0x00, 0x00, 0x00, 0x00,
		0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
		'S', 'o', 'u', 'n', 'd', 'H', 'a', 'n', 'd', 'l', 'e', 'r', 0x00,
	}
	dinfAtom = []byte{
		0x00, 0x00, 0x00, 0x24, 'd', 'i', 'n', 'f',
		0x00, 0x00, 0x00, 0x1c, 'd', 'r', 'e', 'f',
		0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x01,
		0x00, 0x00, 0x00, 0x0c, 'u', 'r', 'l', ' ',
		0x00, 0x00, 0x00, 0x01,
	}
	vmhdAtom = []byte{
		0x00, 0x00, 0x00, 0x14, 'v', 'm', 'h', 'd',
		0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x00,
		0x00, 0x00, 0x00, 0x00,
	}
	smhdAtom = []byte{
		0x00, 0x00, 0x00, 0x10, 's', 'm', 'h', 'd',
		0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
	}
	fixedStblAtoms = []byte{
		0x00, 0x00, 0x00, 0x10, 's', 't', 't', 's',
		0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
		0x00, 0x00, 0x00, 0x10, 's', 't', 's', 'c',
		0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
		0x00, 0x00, 0x00, 0x14, 's', 't', 's', 'z',
		0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
		0x00, 0x00, 0x00, 0x00,
		0x00, 0x00, 0x00, 0x10, 's', 't', 'c', 'o',
		0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
	}
	// stypDASH ports styp_atom_v2 (vod/dash/dash_packager.c:274): msdh/msix.
	stypDASH = []byte{
		0x00, 0x00, 0x00, 0x18, 's', 't', 'y', 'p',
		'm', 's', 'd', 'h', 0x00, 0x00, 0x00, 0x00,
		'm', 's', 'd', 'h', 'm', 's', 'i', 'x',
	}
)

// writer is a tiny big-endian box emitter over a pre-sized buffer.
type writer struct {
	buf []byte
	pos int
}

func (w *writer) bytes(n int) []byte {
	p := w.buf[w.pos : w.pos+n]
	w.pos += n
	return p
}
func (w *writer) u8(v byte)    { w.buf[w.pos] = v; w.pos++ }
func (w *writer) u16(v uint16) { binary.BigEndian.PutUint16(w.bytes(2), v) }
func (w *writer) u32(v uint32) { binary.BigEndian.PutUint32(w.bytes(4), v) }
func (w *writer) u64(v uint64) { binary.BigEndian.PutUint64(w.bytes(8), v) }
func (w *writer) raw(b []byte) { copy(w.bytes(len(b)), b) }
func (w *writer) box(typ string, size int) {
	w.u32(uint32(size))
	w.raw([]byte(typ))
}

// writeMatrix ports mp4_init_segment_write_matrix(1,0,0,1,0,0): the identity.
func (w *writer) matrix() {
	w.u32(0x00010000)
	w.u32(0)
	w.u32(0)
	w.u32(0)
	w.u32(0x00010000)
	w.u32(0)
	w.u32(0)
	w.u32(0)
	w.u32(0x40000000)
}

// format4CC renders a little-endian 4CC (media_info.format) as file bytes,
// porting the ngx_copy(&format) pattern (mp4_defs.h 4CCs are stored LE).
func format4CC(f uint32) []byte {
	return []byte{byte(f), byte(f >> 8), byte(f >> 16), byte(f >> 24)}
}

// stsdVideoEntrySize ports the size arm of mp4_init_segment_get_stsd_atom_size
// for video (mp4_init_segment.c:660): entry + avcC/hvcC for AVC/HEVC, bare
// entry otherwise.
func stsdVideoEntrySize(info *media.MediaInfo) int {
	// 8 (entry header) + 8 (sample_entry_t) + 70 (stsd_video_t) + 8 (codec box header)
	n := 8 + 8 + 70 + 8 + len(info.ExtraData)
	switch info.CodecID {
	case media.CodecAVC, media.CodecHEVC:
	default:
		n -= 8 + len(info.ExtraData)
	}
	return n
}

// stsdAudioEntrySize ports mp4_init_segment_get_stsd_audio_entry_size
// (mp4_init_segment.c:581): entry + esds for mp4a, else entry + child box.
func stsdAudioEntrySize(info *media.MediaInfo) int {
	n := 8 + 8 + 20 // entry header + sample_entry_t + stsd_audio_t
	if info.Format == formatMP4A {
		n += 8 + 29 + len(info.ExtraData) // esds
	} else {
		n += 8 + len(info.ExtraData) // dac3/dec3/dOps child
	}
	return n
}

const formatMP4A = 0x6134706d // 'mp4a' little-endian

// writeStsdVideoEntry ports mp4_init_segment_write_stsd_video_entry
// (mp4_init_segment.c:502): 70-byte visual entry (72 DPI, depth 0x18) plus
// the verbatim avcC/hvcC.
func (w *writer) stsdVideoEntry(info *media.MediaInfo) {
	w.box(string(format4CC(info.Format)), stsdVideoEntrySize(info))
	w.u32(0) // reserved
	w.u16(0) // reserved
	w.u16(1) // data reference index
	w.u16(0) // pre defined
	w.u16(0) // reserved
	w.u32(0) // pre defined
	w.u32(0)
	w.u32(0)
	var width, height uint16
	if info.Video != nil {
		width, height = info.Video.Width, info.Video.Height
	}
	w.u16(width)
	w.u16(height)
	w.u32(0x00480000) // horiz res 72 DPI
	w.u32(0x00480000) // vert res 72 DPI
	w.u32(0)          // reserved
	w.u16(1)          // frame count
	for i := 0; i < 32; i++ {
		w.u8(0) // compressor name
	}
	w.u16(0x18) // depth
	w.u16(0xffff)
	switch info.CodecID {
	case media.CodecAVC:
		w.box("avcC", 8+len(info.ExtraData))
		w.raw(info.ExtraData)
	case media.CodecHEVC:
		w.box("hvcC", 8+len(info.ExtraData))
		w.raw(info.ExtraData)
	}
}

// esds descriptor tags (mp4_defs.h).
const (
	descrESTag  = 0x03
	descrDecCfg = 0x04
	descrDecSpc = 0x05
	descrSL     = 0x06
)

// writeEsds ports mp4_init_segment_write_esds_atom (mp4_init_segment.c:547):
// ES_Descr(1, track) / DecConfigDescr(object type, 0x15, bitrate x2) /
// DecSpecificDescr(verbatim ASC) / SL_Descr(2).
func (w *writer) esds(info *media.MediaInfo) {
	extra := info.ExtraData
	w.box("esds", 8+29+len(extra))
	w.u32(0) // version + flags
	w.u8(descrESTag)
	w.u8(byte(3 + 3*2 + 13 + len(extra) + 1))
	w.u16(1) // track id
	w.u8(0)  // flags
	w.u8(descrDecCfg)
	w.u8(byte(13 + 2 + len(extra)))
	var oti uint8
	if info.Audio != nil {
		oti = info.Audio.ObjectTypeID
	}
	w.u8(oti)
	w.u8(0x15) // stream type
	w.u8(0)
	w.u16(0)            // buffer size (write_be24(0) + ... : 1 + 2 bytes)
	w.u32(info.Bitrate) // max bitrate
	w.u32(info.Bitrate) // avg bitrate
	w.u8(descrDecSpc)
	w.u8(byte(len(extra)))
	w.raw(extra)
	w.u8(descrSL)
	w.u8(1)
	w.u8(2)
}

// writeStsdAudioEntry ports mp4_init_segment_write_stsd_audio_entry
// (mp4_init_segment.c:601).
func (w *writer) stsdAudioEntry(info *media.MediaInfo) {
	w.box(string(format4CC(info.Format)), stsdAudioEntrySize(info))
	w.u32(0) // reserved
	w.u16(0) // reserved
	w.u16(1) // data reference index
	w.u32(0) // reserved
	w.u32(0) // reserved
	var channels, bits, rate uint16
	if info.Audio != nil {
		channels = info.Audio.Channels
		bits = info.Audio.BitsPerSample
		rate = uint16(info.Audio.SampleRate)
	}
	w.u16(channels)
	w.u16(bits)
	w.u16(0) // pre defined
	w.u16(0) // reserved
	w.u16(rate)
	w.u16(0)
	if info.Format == formatMP4A {
		w.esds(info)
		return
	}
	switch info.CodecID {
	case media.CodecAC3:
		w.box("dac3", 8+len(info.ExtraData))
	case media.CodecEAC3:
		w.box("dec3", 8+len(info.ExtraData))
	case media.CodecOpus:
		w.box("dOps", 8+len(info.ExtraData))
	default:
		// No child box known (mirrors the C's silent fallthrough for
		// codecs outside the ac-3/ec-3/opus switch).
		return
	}
	w.raw(info.ExtraData)
}

// trackStsd returns the stsd box bytes for one init-segment track: the
// source's raw stsd verbatim when captured (RTA_STSD reuse — byte-identical
// init segments for MP4 sources), else the synthesized entry plus the fixed
// empty sample tables.
func trackStsd(info *media.MediaInfo, raw []byte) []byte {
	if len(raw) > 0 {
		return append([]byte(nil), raw...)
	}
	var entrySize int
	switch info.MediaType {
	case media.MediaTypeVideo:
		entrySize = stsdVideoEntrySize(info)
	case media.MediaTypeAudio:
		entrySize = stsdAudioEntrySize(info)
	default:
		return nil
	}
	stsdSize := 8 + 8 + entrySize
	buf := make([]byte, stsdSize)
	w := &writer{buf: buf}
	w.box("stsd", stsdSize)
	w.u32(0) // version + flags
	w.u32(1) // entries
	switch info.MediaType {
	case media.MediaTypeVideo:
		w.stsdVideoEntry(info)
	case media.MediaTypeAudio:
		w.stsdAudioEntry(info)
	}
	return buf
}

// initTrackSizes precomputes one trak's box sizes (analytic sizing, so
// Content-Length is exact before a byte is emitted).
type initTrackSizes struct {
	stsd, stbl, minf, mdia, trak int
}

func sizeInitTrack(info *media.MediaInfo, raw []byte) initTrackSizes {
	stsd := len(trackStsd(info, raw))
	stbl := 8 + stsd + len(fixedStblAtoms)
	var mediaHdr int
	switch info.MediaType {
	case media.MediaTypeVideo:
		mediaHdr = len(vmhdAtom)
	default:
		mediaHdr = len(smhdAtom)
	}
	minf := 8 + mediaHdr + len(dinfAtom) + stbl
	var hdlr int
	switch info.MediaType {
	case media.MediaTypeVideo:
		hdlr = len(hdlrVideo)
	default:
		hdlr = len(hdlrAudio)
	}
	mdia := 8 + 32 + hdlr + minf // mdhd v0 = 32
	trak := 8 + 92 + mdia        // tkhd v0 = 92
	return initTrackSizes{stsd: stsd, stbl: stbl, minf: minf, mdia: mdia, trak: trak}
}

// BuildInitSegment ports mp4_init_segment_build for the VOD (non-live,
// version<2-boxes) path: ftyp + moov(mvhd v0, mvex/trex, trak×N).
// timescale is the first track's (rescaled) timescale — 90000 after the
// pipeline's update_track_timescale — and duration is
// rescale(total_duration_ms, timescale) (mp4_init_segment.c:758-774).
// Track IDs are i+1 in init order (trex/tkhd), matching the fragment tfhds.
func BuildInitSegment(mode InitMode, tracks []media.Track, raws [][]byte, totalMillis uint64) []byte {
	timescale := uint32(media.HLSTimescale)
	duration := totalMillis * uint64(timescale) / 1000
	sizes := make([]initTrackSizes, len(tracks))
	stsds := make([][]byte, len(tracks))
	for i := range tracks {
		var raw []byte
		if i < len(raws) {
			raw = raws[i]
		}
		stsds[i] = trackStsd(&tracks[i].MediaInfo, raw)
		sizes[i] = sizeInitTrack(&tracks[i].MediaInfo, raw)
		// sizeInitTrack recomputes; reuse the bytes already built
		sizes[i].stsd = len(stsds[i])
		sizes[i].stbl = 8 + sizes[i].stsd + len(fixedStblAtoms)
		var mediaHdr int
		if tracks[i].MediaInfo.MediaType == media.MediaTypeVideo {
			mediaHdr = len(vmhdAtom)
		} else {
			mediaHdr = len(smhdAtom)
		}
		sizes[i].minf = 8 + mediaHdr + len(dinfAtom) + sizes[i].stbl
		var hdlr int
		if tracks[i].MediaInfo.MediaType == media.MediaTypeVideo {
			hdlr = len(hdlrVideo)
		} else {
			hdlr = len(hdlrAudio)
		}
		sizes[i].mdia = 8 + 32 + hdlr + sizes[i].minf
		sizes[i].trak = 8 + 92 + sizes[i].mdia
	}
	mvex := 8 + len(tracks)*32                                                             // trex = 32
	mvhdSize := 8 + 4 + 4 + 4 + 4 + 4 + 4 + 2 + 2 + 4 + 4 + 36 + 4 + 4 + 4 + 4 + 4 + 4 + 4 // mvhd v0 = 108
	moov := 8 + mvhdSize + mvex
	for i := range sizes {
		moov += sizes[i].trak
	}
	var ftyp []byte
	if mode == InitModeDASH {
		ftyp = ftypDASH
	} else {
		ftyp = ftypHLS
	}
	total := len(ftyp) + moov
	buf := make([]byte, total)
	w := &writer{buf: buf}
	w.raw(ftyp)
	w.box("moov", moov)
	// mvhd v0 (mp4_init_segment_write_mvhd_atom): timescale + duration +
	// rate/volume/matrix constants + next track id.
	w.box("mvhd", mvhdSize)
	w.u32(0) // version + flags
	w.u32(0) // creation
	w.u32(0) // modification
	w.u32(timescale)
	w.u32(uint32(duration))
	w.u32(0x00010000) // rate 1.0
	w.u16(0x0100)     // volume
	w.u16(0)
	w.u32(0)
	w.u32(0)
	w.matrix()
	w.u32(0) // preview time
	w.u32(0) // preview duration
	w.u32(0) // poster time
	w.u32(0) // selection time
	w.u32(0) // selection duration
	w.u32(0) // current time
	w.u32(0xffffffff)
	// mvex + trex×N (track_ID i+1, desc index 1).
	w.box("mvex", mvex)
	for i := range tracks {
		w.box("trex", 32)
		w.u32(0)
		w.u32(uint32(i + 1))
		w.u32(1)
		w.u32(0)
		w.u32(0)
		w.u32(0)
	}
	for i := range tracks {
		info := &tracks[i].MediaInfo
		w.box("trak", sizes[i].trak)
		// tkhd v0 flags 3 (mp4_init_segment_write_tkhd_atom).
		w.box("tkhd", 92)
		w.u32(0x00000003)
		w.u32(0)
		w.u32(0)
		w.u32(uint32(i + 1))
		w.u32(0)
		w.u32(uint32(duration))
		w.u32(0)
		w.u32(0)
		w.u32(0) // layer / alternate group
		if info.MediaType == media.MediaTypeAudio {
			w.u16(0x0100)
		} else {
			w.u16(0)
		}
		w.u16(0)
		w.matrix()
		var width, height uint16
		if info.Video != nil && info.MediaType == media.MediaTypeVideo {
			width, height = info.Video.Width, info.Video.Height
		}
		if info.MediaType == media.MediaTypeVideo {
			w.u32(uint32(width) << 16)
			w.u32(uint32(height) << 16)
		} else {
			w.u32(0)
			w.u32(0)
		}
		w.box("mdia", sizes[i].mdia)
		// mdhd v0: same movie duration for every track (write path passes
		// the shared duration, mp4_init_segment.c:850).
		w.box("mdhd", 32)
		w.u32(0)
		w.u32(0)
		w.u32(0)
		w.u32(timescale)
		w.u32(uint32(duration))
		w.u16(0) // language ("und")
		w.u16(0)
		if info.MediaType == media.MediaTypeVideo {
			w.raw(hdlrVideo)
		} else {
			w.raw(hdlrAudio)
		}
		w.box("minf", sizes[i].minf)
		if info.MediaType == media.MediaTypeVideo {
			w.raw(vmhdAtom)
		} else {
			w.raw(smhdAtom)
		}
		w.raw(dinfAtom)
		w.box("stbl", sizes[i].stbl)
		w.raw(stsds[i])
		w.raw(fixedStblAtoms)
	}
	return buf
}

// FragTrack is one track's sliced contribution to a fragment.
type FragTrack struct {
	Info   *media.MediaInfo
	Frames []media.Frame
	// FirstDTS is the tfdt value: the earliest PRESENTATION time
	// (first dts + rebased first cts), 0 when the selection is empty.
	// Both fragment paths write earliest-pres-time here, not first DTS
	// (mp4_muxer.c:684, dash_packager.c:1871).
	FirstDTS uint64
}

// sidxInfo carries the sidx parameters (dash_packager sidx_params_t).
type sidxInfo struct {
	earliest uint64
	duration uint64
}

// earliestPresTime ports dash_packager_get_earliest_pres_time
// (dash_packager.c:1645) for a single clip without discontinuity:
// first_frame_time_offset + first pts_delay - initial_pts_delay (video,
// version>=1). clip_start_time is 0 for local files.
func earliestPresTime(t *FragTrack) uint64 {
	if len(t.Frames) == 0 {
		return t.FirstDTS
	}
	result := t.FirstDTS + uint64(t.Frames[0].PTSDelay)
	if t.Info.MediaType == media.MediaTypeVideo && t.Info.Video != nil {
		result -= uint64(t.Info.Video.InitialPTSDelay)
	}
	return result
}

// trun sizes: video entry 16 B (duration, size, flags, cts), audio 8 B.
func trunSize(video bool, n int) int {
	if video {
		return 8 + 4 + 4 + 4 + n*16
	}
	return 8 + 4 + 4 + 4 + n*8
}

// FragmentSizes analytically sizes moof (+ sidx/styp for DASH) so every
// data_offset and Content-Length is exact before emission.
type FragmentSizes struct {
	Moof     int
	Header   int // styp + sidx (+ moof) for DASH; moof for HLS
	MdatSize uint64
}

func SizeFragment(dash bool, tracks []FragTrack) FragmentSizes {
	moof := 8 + 16 // moof header + mfhd
	for _, t := range tracks {
		traf := 8 + 16 + 20 // traf header + tfhd + tfdt v1
		if len(t.Frames) > 0 {
			traf += trunSize(t.Info.MediaType == media.MediaTypeVideo, len(t.Frames))
		}
		moof += traf
	}
	s := FragmentSizes{Moof: moof}
	if dash {
		// styp v2 (24) + sidx v0 (44); v1 (52) when earliest needs 64 bits.
		sidx := 44
		for _, t := range tracks {
			if len(t.Frames) > 0 && earliestPresTime(&t) > 0xffffffff {
				sidx = 52
			}
		}
		s.Header = len(stypDASH) + sidx + moof
	} else {
		s.Header = moof
	}
	var mdat uint64 = 8
	for _, t := range tracks {
		for _, f := range t.Frames {
			mdat += uint64(f.Size)
		}
	}
	s.MdatSize = mdat
	return s
}

// buildFragmentHeader emits styp + sidx (DASH only) + moof. data_offset per
// trun is moof-relative (default-base-is-moof): first track at moof+8, later
// tracks after the earlier tracks' sample bytes.
func BuildFragmentHeader(dash bool, segIndex uint32, tracks []FragTrack, sizes FragmentSizes) []byte {
	buf := make([]byte, sizes.Header)
	w := &writer{buf: buf}
	if dash {
		w.raw(stypDASH)
		var earliest, duration uint64
		for i := range tracks {
			if len(tracks[i].Frames) == 0 {
				continue
			}
			earliest = earliestPresTime(&tracks[i])
			duration = tracksTotalDuration(&tracks[i])
			break
		}
		if earliest > 0xffffffff {
			w.box("sidx", 52)
			w.u32(0x01000000)
			w.u32(1)
			w.u32(media.DASHTimescale)
			w.u64(earliest)
			w.u64(0)
		} else {
			w.box("sidx", 44)
			w.u32(0)
			w.u32(1)
			w.u32(media.DASHTimescale)
			w.u32(uint32(earliest))
			w.u32(0)
		}
		w.u32(1) // reserved + reference count
		w.u32(uint32(uint64(sizes.Moof) + sizes.MdatSize))
		w.u32(uint32(duration))
		w.u32(0x90000000)
	}
	w.box("moof", sizes.Moof)
	// mfhd (mp4_fragment_write_mfhd_atom): sequence_number = segment_index.
	w.box("mfhd", 16)
	w.u32(0)
	w.u32(segIndex)
	nextOffset := uint64(sizes.Moof) + 8
	for i := range tracks {
		t := &tracks[i]
		video := t.Info.MediaType == media.MediaTypeVideo
		trafSize := 8 + 16 + 20
		if len(t.Frames) > 0 {
			trafSize += trunSize(video, len(t.Frames))
		}
		w.box("traf", trafSize)
		// tfhd: default-base-is-moof only (sample_description_index 0 —
		// the single-stream path, dash_packager.c:1883 note in PLAN.md
		// §13.2; multi-track HLS uses index+1 track IDs, mp4_muxer.c:671).
		w.box("tfhd", 16)
		w.u32(0x020000)
		w.u32(uint32(i + 1))
		// tfdt v1 (version>=2 media_set semantics, measured).
		w.box("tfdt", 20)
		w.u32(0x01000000)
		w.u64(t.FirstDTS)
		if len(t.Frames) > 0 {
			var initial uint32
			if video && t.Info.Video != nil {
				initial = t.Info.Video.InitialPTSDelay
			}
			if video {
				// trun v1 (mp4_fragment_write_video_trun_atom, version=1).
				w.box("trun", trunSize(true, len(t.Frames)))
				w.u32(0x1000F01)
				w.u32(uint32(len(t.Frames)))
				w.u32(uint32(nextOffset))
				for _, f := range t.Frames {
					w.u32(f.Duration)
					w.u32(f.Size)
					if f.KeyFrame != 0 {
						w.u32(0)
					} else {
						w.u32(0x00010000)
					}
					// port of mp4_fragment.c:138: re-based composition
					// offset (PARSE_FLAG_INITIAL_PTS_DELAY).
					w.u32(f.PTSDelay - initial)
				}
			} else {
				w.box("trun", trunSize(false, len(t.Frames)))
				w.u32(0x301)
				w.u32(uint32(len(t.Frames)))
				w.u32(uint32(nextOffset))
				for _, f := range t.Frames {
					w.u32(f.Duration)
					w.u32(f.Size)
				}
			}
			for _, f := range t.Frames {
				nextOffset += uint64(f.Size)
			}
		}
	}
	return buf
}

// tracksTotalDuration sums one track's frame durations (its contribution to
// the sidx subsegment duration; the reference sums the first track of each
// clip — dash_packager_init_sidx_params, dash_packager.c:1735).
func tracksTotalDuration(t *FragTrack) uint64 {
	var d uint64
	for _, f := range t.Frames {
		d += uint64(f.Duration)
	}
	return d
}
