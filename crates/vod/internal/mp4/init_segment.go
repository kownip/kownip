// Init-segment builder: ftyp + moov with empty sample tables.
//
// Port of vod/mp4/mp4_init_segment.c (mp4_init_segment_build and its static
// helpers). The stsd comes from the source's raw stsd when the parse carried
// PARSE_FLAG_SAVE_RAW_ATOMS (copied verbatim), otherwise it is synthesised
// from media_info + extra_data by buildStsd.
//
// Byte rules that must survive (CONTEXT.md 5.2):
//   - mvhd.timescale is the FIRST track's media timescale, and every trak's
//     mdhd carries that same timescale (not its own).
//   - duration = millis * (timescale/1000) with the division first
//     (mp4_rescale_millis); the 64-bit mvhd/tkhd/mdhd variants kick in
//     together when duration overflows uint32.
//   - the three InitSegmentModes share one builder in the reference
//     (ngx_http_vod_hls.c:742 and ngx_http_vod_dash.c:153 call
//     mp4_init_segment_build directly), so Mode selects track scope, which is
//     the caller's job, not bytes.
package mp4

import (
	"encoding/binary"
	"fmt"

	"github.com/kownip/vod/internal/media"
)

// ftyp blobs, port of ftyp_atom / ftyp_atom_v2
// (vod/mp4/mp4_init_segment.c:60,69).
var (
	ftypV1 = []byte{ // port of ftyp_atom (vod/mp4/mp4_init_segment.c:60)
		0x00, 0x00, 0x00, 0x18, 'f', 't', 'y', 'p',
		'i', 's', 'o', 'm', 0x00, 0x00, 0x00, 0x01,
		'i', 's', 'o', 'm', 'a', 'v', 'c', '1',
	}
	ftypV2 = []byte{ // port of ftyp_atom_v2 (vod/mp4/mp4_init_segment.c:69)
		0x00, 0x00, 0x00, 0x1c, 'f', 't', 'y', 'p',
		'i', 's', 'o', '5', 0x00, 0x00, 0x00, 0x01,
		'i', 's', 'o', '5', 'd', 'a', 's', 'h',
		'm', 's', 'i', 'x',
	}
)

// hdlr blobs, port of hdlr_video_atom / hdlr_audio_atom
// (vod/mp4/mp4_init_segment.c:78,93). Language is always "und" (0): the
// source language is NOT preserved.
var (
	hdlrVideo = []byte{ // port of hdlr_video_atom (vod/mp4/mp4_init_segment.c:78)
		0x00, 0x00, 0x00, 0x2d, 'h', 'd', 'l', 'r',
		0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
		'v', 'i', 'd', 'e', 0x00, 0x00, 0x00, 0x00,
		0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
		'V', 'i', 'd', 'e', 'o', 'H', 'a', 'n', 'd', 'l', 'e', 'r', 0x00,
	}
	hdlrAudio = []byte{ // port of hdlr_audio_atom (vod/mp4/mp4_init_segment.c:93)
		0x00, 0x00, 0x00, 0x2d, 'h', 'd', 'l', 'r',
		0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
		's', 'o', 'u', 'n', 0x00, 0x00, 0x00, 0x00,
		0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
		'S', 'o', 'u', 'n', 'd', 'H', 'a', 'n', 'd', 'l', 'e', 'r', 0x00,
	}
)

// dinf/vmhd/smhd blobs, port of dinf_atom / vmhd_atom / smhd_atom
// (vod/mp4/mp4_init_segment.c:121,133,141).
var (
	dinfAtom = []byte{ // port of dinf_atom (vod/mp4/mp4_init_segment.c:121)
		0x00, 0x00, 0x00, 0x24, 'd', 'i', 'n', 'f',
		0x00, 0x00, 0x00, 0x1c, 'd', 'r', 'e', 'f',
		0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x01,
		0x00, 0x00, 0x00, 0x0c, 'u', 'r', 'l', ' ',
		0x00, 0x00, 0x00, 0x01,
	}
	vmhdAtom = []byte{ // port of vmhd_atom (vod/mp4/mp4_init_segment.c:133)
		0x00, 0x00, 0x00, 0x14, 'v', 'm', 'h', 'd',
		0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x00,
		0x00, 0x00, 0x00, 0x00,
	}
	smhdAtom = []byte{ // port of smhd_atom (vod/mp4/mp4_init_segment.c:141)
		0x00, 0x00, 0x00, 0x10, 's', 'm', 'h', 'd',
		0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
	}
)

// fixedStbl ports fixed_stbl_atoms (vod/mp4/mp4_init_segment.c:221): the
// empty sample tables (stts/stsc/stsz/stco with entry_count 0). No sample
// lives in the init segment; trex defaults are zero and everything comes
// from trun.
var fixedStbl = []byte{ // port of fixed_stbl_atoms (vod/mp4/mp4_init_segment.c:221)
	0x00, 0x00, 0x00, 0x10, 's', 't', 't', 's',
	0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
	0x00, 0x00, 0x00, 0x10, 's', 't', 's', 'c',
	0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
	0x00, 0x00, 0x00, 0x14, 's', 't', 's', 'z',
	0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
	0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x10,
	's', 't', 'c', 'o', 0x00, 0x00, 0x00, 0x00,
	0x00, 0x00, 0x00, 0x00,
}

// Atom sizes. The 64-bit mvhd/mdhd totals below follow the C structs
// (mvhd64_atom_t = 112 payload bytes, mdhd64_atom_t = 36 payload bytes, both
// + 8 header = 120/44); CONTEXT.md 5.2 quotes 116/40, which does not match
// the structs and is unreachable in practice (durations here are ~1M ticks).
const (
	mvhdSize   = 8 + 100 // port of ATOM_HEADER_SIZE + sizeof(mvhd_atom_t)
	mvhd64Size = 8 + 112 // port of ATOM_HEADER_SIZE + sizeof(mvhd64_atom_t)
	tkhdSize   = 8 + 84  // port of ATOM_HEADER_SIZE + sizeof(tkhd_atom_t)
	tkhd64Size = 8 + 96  // port of ATOM_HEADER_SIZE + sizeof(tkhd64_atom_t) (mp4_defs.h:167: 96 payload bytes)
	mdhdSize   = 8 + 24  // port of ATOM_HEADER_SIZE + sizeof(mdhd_atom_t)
	mdhd64Size = 8 + 36  // port of ATOM_HEADER_SIZE + sizeof(mdhd64_atom_t)
	trexSize   = 8 + 24  // port of ATOM_HEADER_SIZE + sizeof(trex_atom_t)
)

// boxWriter is a minimal big-endian box assembler (the Go spelling of the
// write_be32/write_atom_header macros, vod/mp4/mp4_write_stream.h:10).
type boxWriter struct {
	buf []byte
}

func (w *boxWriter) u32(v uint32) {
	var b [4]byte
	binary.BigEndian.PutUint32(b[:], v)
	w.buf = append(w.buf, b[:]...)
}

func (w *boxWriter) u16(v uint16) {
	var b [2]byte
	binary.BigEndian.PutUint16(b[:], v)
	w.buf = append(w.buf, b[:]...)
}

func (w *boxWriter) u64(v uint64) {
	var b [8]byte
	binary.BigEndian.PutUint64(b[:], v)
	w.buf = append(w.buf, b[:]...)
}

func (w *boxWriter) bytes(b []byte) { w.buf = append(w.buf, b...) }
func (w *boxWriter) zero(n int)     { w.buf = append(w.buf, make([]byte, n)...) }

// header patches a box header at the given offset once the size is known.
// Most boxes below use precomputed sizes instead (analytic sizing, like the
// C), but header keeps multi-box assembly readable.
func putHeader(buf []byte, at int, size uint32, name string) {
	binary.BigEndian.PutUint32(buf[at:at+4], size)
	copy(buf[at+4:at+8], name)
}

// writeMatrix ports mp4_init_segment_write_matrix
// (vod/mp4/mp4_init_segment.c:315): identity with w in 2.30 format.
func (w *boxWriter) matrix() { // port of mp4_init_segment_write_matrix (vod/mp4/mp4_init_segment.c:315)
	w.u32(0x00010000)
	w.u32(0)
	w.u32(0)
	w.u32(0)
	w.u32(0x00010000)
	w.u32(0)
	w.u32(0)
	w.u32(0)
	w.u32(1 << 30)
}

// writeTrex ports mp4_init_segment_write_trex_atom
// (vod/mp4/mp4_init_segment.c:300): track_id = i+1,
// default_sample_description_index = 1, everything else 0.
func (w *boxWriter) trex(trackID uint32) { // port of mp4_init_segment_write_trex_atom (vod/mp4/mp4_init_segment.c:300)
	w.u32(trexSize)
	w.bytes([]byte{'t', 'r', 'e', 'x'})
	w.u32(0)
	w.u32(trackID)
	w.u32(1)
	w.u32(0)
	w.u32(0)
	w.u32(0)
}

// writeMvhd ports mp4_init_segment_write_mvhd_atom / _mvhd64_atom
// (vod/mp4/mp4_init_segment.c:349,365). timescale is the first track's media
// timescale, not 90000.
func (w *boxWriter) mvhd(timescale uint32, duration uint64, is64 bool) {
	if is64 { // port of mp4_init_segment_write_mvhd64_atom (vod/mp4/mp4_init_segment.c:365)
		w.u32(mvhd64Size)
		w.bytes([]byte{'m', 'v', 'h', 'd'})
		w.u32(0x01000000)
		w.u64(0)
		w.u64(0)
		w.u32(timescale)
		w.u64(duration)
	} else { // port of mp4_init_segment_write_mvhd_atom (vod/mp4/mp4_init_segment.c:349)
		w.u32(mvhdSize)
		w.bytes([]byte{'m', 'v', 'h', 'd'})
		w.u32(0)
		w.u32(0)
		w.u32(0)
		w.u32(timescale)
		w.u32(uint32(duration))
	}
	w.mvhdConstants()
}

// mvhdConstants ports mp4_init_segment_write_mvhd_constants
// (vod/mp4/mp4_init_segment.c:331).
func (w *boxWriter) mvhdConstants() { // port of mp4_init_segment_write_mvhd_constants (vod/mp4/mp4_init_segment.c:331)
	w.u32(0x00010000)
	w.u16(0x0100)
	w.u16(0)
	w.u32(0)
	w.u32(0)
	w.matrix()
	w.u32(0)
	w.u32(0)
	w.u32(0)
	w.u32(0)
	w.u32(0)
	w.u32(0)
	w.u32(0xffffffff)
}

// writeTkhd ports mp4_init_segment_write_tkhd_atom / _tkhd64_atom plus the
// shared trailer (vod/mp4/mp4_init_segment.c:381,407,428). Flags are 0x3,
// volume is 0x0100 for audio, width/height only for video.
func (w *boxWriter) tkhd(trackID uint32, duration uint64, is64 bool, mt media.MediaType, width, height uint16) {
	if is64 { // port of mp4_init_segment_write_tkhd64_atom (vod/mp4/mp4_init_segment.c:428)
		w.u32(tkhd64Size)
		w.bytes([]byte{'t', 'k', 'h', 'd'})
		w.u32(0x01000003)
		w.u64(0)
		w.u64(0)
		w.u32(trackID)
		w.u32(0)
		w.u64(duration)
	} else { // port of mp4_init_segment_write_tkhd_atom (vod/mp4/mp4_init_segment.c:407)
		w.u32(tkhdSize)
		w.bytes([]byte{'t', 'k', 'h', 'd'})
		w.u32(0x00000003)
		w.u32(0)
		w.u32(0)
		w.u32(trackID)
		w.u32(0)
		w.u32(uint32(duration))
	}
	// port of mp4_init_segment_write_tkhd_trailer (vod/mp4/mp4_init_segment.c:381)
	w.u32(0)
	w.u32(0)
	w.u32(0)
	if mt == media.MediaTypeAudio {
		w.u16(0x0100)
	} else {
		w.u16(0)
	}
	w.u16(0)
	w.matrix()
	if mt == media.MediaTypeVideo {
		w.u32(uint32(width) << 16)
		w.u32(uint32(height) << 16)
	} else {
		w.u32(0)
		w.u32(0)
	}
}

// writeMdhd ports mp4_init_segment_write_mdhd_atom / _mdhd64_atom
// (vod/mp4/mp4_init_segment.c:449,465). Language is always 0 ("und").
func (w *boxWriter) mdhd(timescale uint32, duration uint64, is64 bool) {
	if is64 { // port of mp4_init_segment_write_mdhd64_atom (vod/mp4/mp4_init_segment.c:465)
		w.u32(mdhd64Size)
		w.bytes([]byte{'m', 'd', 'h', 'd'})
		w.u32(0x01000000)
		w.u64(0)
		w.u64(0)
		w.u32(timescale)
		w.u64(duration)
	} else { // port of mp4_init_segment_write_mdhd_atom (vod/mp4/mp4_init_segment.c:449)
		w.u32(mdhdSize)
		w.bytes([]byte{'m', 'd', 'h', 'd'})
		w.u32(0)
		w.u32(0)
		w.u32(0)
		w.u32(timescale)
		w.u32(uint32(duration))
	}
	w.u16(0)
	w.u16(0)
}

// stsdSize ports mp4_init_segment_get_track_sizes' stsd half plus
// mp4_init_segment_get_stsd_atom_size (vod/mp4/mp4_init_segment.c:242,654):
// raw size when present, else the synthesised size.
func stsdSize(t *media.Track) (uint64, error) {
	if len(t.RawStsd) > 0 {
		return uint64(len(t.RawStsd)), nil
	}
	return synthStsdSize(&t.MediaInfo)
}

// trackSizes ports mp4_init_segment_get_track_sizes
// (vod/mp4/mp4_init_segment.c:242). The 64-bit choice is driven by the
// FIRST track's timescale for every track.
func trackSizes(timescale uint32, duration uint64, t *media.Track) (stbl, minf, mdia, trak uint64, stsd uint64, err error) {
	is64 := duration > 0xffffffff
	stsd, err = stsdSize(t)
	if err != nil {
		return 0, 0, 0, 0, 0, err
	}
	var tkhd, mdhd uint64
	if is64 {
		tkhd, mdhd = tkhd64Size, mdhd64Size
	} else {
		tkhd, mdhd = tkhdSize, mdhdSize
	}
	var mediaHdr, hdlr uint64
	switch t.MediaInfo.MediaType {
	case media.MediaTypeVideo:
		mediaHdr, hdlr = uint64(len(vmhdAtom)), uint64(len(hdlrVideo))
	case media.MediaTypeAudio:
		mediaHdr, hdlr = uint64(len(smhdAtom)), uint64(len(hdlrAudio))
	default:
		return 0, 0, 0, 0, 0, fmt.Errorf("mp4: init segment does not support media type %d", t.MediaInfo.MediaType)
	}
	stbl = 8 + stsd + uint64(len(fixedStbl))
	minf = 8 + uint64(len(dinfAtom)) + stbl + mediaHdr
	mdia = 8 + mdhd + hdlr + minf
	trak = 8 + tkhd + mdia
	return stbl, minf, mdia, trak, stsd, nil
}

// BuildInitSegment builds the ftyp+moov init segment.
// Port of mp4_init_segment_build (vod/mp4/mp4_init_segment.c:941) with the
// size pass (mp4_init_segment_calc_size, :693) and the write pass
// (mp4_init_segment_write, :753) fused: sizes are analytic, so one pass
// suffices in Go.
func BuildInitSegment(p InitSegmentParams) ([]byte, error) {
	if len(p.Tracks) == 0 {
		return nil, fmt.Errorf("mp4: init segment needs at least one track")
	}
	timescale := p.Tracks[0].MediaInfo.Timescale
	if timescale == 0 {
		return nil, fmt.Errorf("mp4: first track timescale is zero")
	}
	// port of mp4_rescale_millis(media_set->timing.total_duration, timescale)
	// (vod/mp4/mp4_init_segment.c:10,775): the division comes first.
	duration := p.DurationMillis * uint64(timescale/1000)
	is64 := duration > 0xffffffff

	var ftyp []byte
	if p.Version >= 2 {
		ftyp = ftypV2
	} else {
		ftyp = ftypV1
	}

	type sizes struct{ stbl, minf, mdia, trak uint64 }
	trackSz := make([]sizes, len(p.Tracks))
	stsdBlobs := make([][]byte, len(p.Tracks))
	var moovSize uint64 = 8 // moov header
	if is64 {
		moovSize += mvhd64Size
	} else {
		moovSize += mvhdSize
	}
	moovSize += 8 + uint64(len(p.Tracks))*trexSize // mvex
	for i := range p.Tracks {
		t := &p.Tracks[i]
		stbl, minf, mdia, trak, _, err := trackSizes(timescale, duration, t)
		if err != nil {
			return nil, err
		}
		trackSz[i] = sizes{stbl, minf, mdia, trak}
		blob, err := stsdBlob(t)
		if err != nil {
			return nil, err
		}
		stsdBlobs[i] = blob
		moovSize += trak
	}

	w := &boxWriter{buf: make([]byte, 0, uint64(len(ftyp))+moovSize)}
	w.bytes(ftyp)
	moovAt := len(w.buf)
	w.u32(0) // moov size, patched below
	w.bytes([]byte{'m', 'o', 'o', 'v'})
	w.mvhd(timescale, duration, is64)
	mvexAt := len(w.buf)
	w.u32(0) // mvex size, patched below
	w.bytes([]byte{'m', 'v', 'e', 'x'})
	for i := range p.Tracks {
		w.trex(uint32(i + 1))
	}
	putHeader(w.buf, mvexAt, uint32(len(w.buf)-mvexAt), "mvex")
	for i := range p.Tracks {
		t := &p.Tracks[i]
		sz := trackSz[i]
		trakAt := len(w.buf)
		w.u32(0)
		w.bytes([]byte{'t', 'r', 'a', 'k'})
		var width, height uint16
		if t.MediaInfo.Video != nil {
			width, height = t.MediaInfo.Video.Width, t.MediaInfo.Video.Height
		}
		w.tkhd(uint32(i+1), duration, is64, t.MediaInfo.MediaType, width, height)
		mdiaAt := len(w.buf)
		w.u32(0)
		w.bytes([]byte{'m', 'd', 'i', 'a'})
		w.mdhd(timescale, duration, is64)
		switch t.MediaInfo.MediaType {
		case media.MediaTypeVideo:
			w.bytes(hdlrVideo)
		case media.MediaTypeAudio:
			w.bytes(hdlrAudio)
		}
		minfAt := len(w.buf)
		w.u32(0)
		w.bytes([]byte{'m', 'i', 'n', 'f'})
		if t.MediaInfo.MediaType == media.MediaTypeVideo {
			w.bytes(vmhdAtom)
		} else {
			w.bytes(smhdAtom)
		}
		w.bytes(dinfAtom)
		stblAt := len(w.buf)
		w.u32(0)
		w.bytes([]byte{'s', 't', 'b', 'l'})
		w.bytes(stsdBlobs[i])
		w.bytes(fixedStbl)
		putHeader(w.buf, stblAt, uint32(len(w.buf)-stblAt), "stbl")
		putHeader(w.buf, minfAt, uint32(len(w.buf)-minfAt), "minf")
		putHeader(w.buf, mdiaAt, uint32(len(w.buf)-mdiaAt), "mdia")
		putHeader(w.buf, trakAt, uint32(len(w.buf)-trakAt), "trak")
		_ = sz
	}
	putHeader(w.buf, moovAt, uint32(len(w.buf)-moovAt), "moov")
	return w.buf, nil
}

// stsdBlob returns the track's stsd box: verbatim raw bytes when the parse
// carried PARSE_FLAG_SAVE_RAW_ATOMS, else synthesised (built on demand like
// mp4_init_segment_build_stsd_atom, vod/mp4/mp4_init_segment.c:909).
func stsdBlob(t *media.Track) ([]byte, error) {
	if len(t.RawStsd) > 0 {
		// port of mp4_copy_atom(p, cur_track->raw_atoms[RTA_STSD])
		// (vod/mp4/mp4_init_segment.c:895).
		return t.RawStsd, nil
	}
	return synthStsd(&t.MediaInfo)
}
