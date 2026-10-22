// Package mp4 is the MP4 (ISO BMFF) demuxer: box walker, moov discovery and
// the chunk-table frame walk. Port of vod/mp4/mp4_format.c (258 lines, the
// reader), vod/mp4/mp4_parser.c (3566 lines) and vod/mp4/mp4_parser_base.c
// (703 lines, validation/iterators); box names and atom structs are in
// vod/mp4/mp4_defs.h. Regular (chunk-table) MP4 only: there is NO
// fragmented-MP4 input path anywhere in the reference parser, so a file whose
// samples live in moofs is detected and rejected (see ErrFragmented).
package mp4

import (
	"encoding/binary"
	"errors"
	"fmt"

	"github.com/kownip/vod/internal/media"
)

// FormatID and DemuxerName identify this demuxer (FORMAT_ID_MP4,
// vod/media_format.h:156-162 and the "mp4" name in mp4_format,
// vod/mp4/mp4_format.c:249-258).
const (
	// DemuxerName mirrors vod_string("mp4") in mp4_format.
	DemuxerName = "mp4"
)

// atomInfo ports atom_info_t (vod/mp4/mp4_parser_base.h:10-15): one box
// port of atom_info_t (vod/mp4/mp4_parser_base.h:10)
// header plus its payload. ptr-header_size is the box start, used for
// verbatim raw-atom copies (mp4_parser.c:29-33 set_raw_atom).
type atomInfo struct {
	name string // 4CC as raw bytes, e.g. "moov"
	// payload is the box contents after the header, clamped to the walked
	// buffer. size is the DECLARED payload size, which may run past the
	// buffer in best-effort mode (giant mdat); see overflow.
	payload  []byte
	size     uint64
	start    int // box start offset within walkBuf
	hdrSize  int // 8 or 16
	overflow bool
	// walkBuf is the whole buffer the walk runs over, so raw copies can slice
	// [start:start+hdrSize+size] like set_raw_atom does.
	walkBuf []byte
}

func (a atomInfo) present() bool { return a.payload != nil }

// errStopWalk quits a box walk cleanly. The C overloads VOD_BAD_DATA for this
// (mp4_parser_find_atom_callback returns VOD_BAD_DATA "just to quit the loop,
// not really an error", mp4_parser.c:249); Go uses an explicit sentinel so a
// real validation failure can never be mistaken for a match.
var errStopWalk = errors.New("mp4: stop walk")

func be32(b []byte) uint32 { return binary.BigEndian.Uint32(b) }
func be16(b []byte) uint16 { return binary.BigEndian.Uint16(b) }
func be64(b []byte) uint64 { return binary.BigEndian.Uint64(b) }

// le32 ports parse_le32 (vod/read_stream.h:8). Box sizes are BE32 but box
// types / 4CCs are LE32 (mp4_parser.c:2470 reads stsd format with parse_le32).
func le32(b []byte) uint32 { return binary.LittleEndian.Uint32(b) }

func divCeil(x, y uint64) uint64 { return (x + y - 1) / y } // port of vod_div_ceil (vod/common.h:16)

// walkAtoms ports mp4_parser_parse_atoms
// (vod/mp4/mp4_parser_base.c:5-97): 8-byte header (size BE32, type raw),
// size 1 -> 16-byte 64-bit header, size 0 -> extends to end of buffer.
// validateFull selects the two modes: true errors on truncated boxes (used
// inside moov, where everything must be present), false makes a best-effort
// pass (used at file head where boxes hug giant mdats).
//
// Deviation (structural, not behavioural): where the C returns VOD_BAD_DATA
// after invoking the callback on an overflowing box in best-effort mode, this
// returns nil — all three best-effort callers (identify, ftyp capture, moov
// location) ignore the return code and only use the advanced position, so the
// observable behaviour is identical.
// port of mp4_parser_parse_atoms (vod/mp4/mp4_parser_base.c:5)
func walkAtoms(buf []byte, validateFull bool, fn func(a atomInfo) error) error {
	pos := 0
	for pos+8 <= len(buf) {
		size := uint64(be32(buf[pos : pos+4]))
		name := string(buf[pos+4 : pos+8])
		hdr := 8
		if size == 1 {
			// port of mp4_parser_base.c:28-45: size 1 => 64-bit size follows.
			if pos+16 > len(buf) {
				if !validateFull {
					return nil
				}
				return fmt.Errorf("%w: atom size is 1 but there is not enough room for the 64 bit size", ErrBadData)
			}
			size = be64(buf[pos+8 : pos+16])
			hdr = 16
		}
		if size == 0 {
			// port of mp4_parser_base.c:49-53: size 0 => extends to EOF.
			size = uint64(len(buf) - pos)
		}
		if size < uint64(hdr) {
			// port of mp4_parser_base.c:56-64: BAD_DATA in both modes.
			return fmt.Errorf("%w: atom size %d is less than the atom header size %d", ErrBadData, size, hdr)
		}
		payloadSize := size - uint64(hdr)
		remain := uint64(len(buf) - (pos + hdr))
		end := pos + hdr + int(minU64(payloadSize, remain))
		overflow := remain < payloadSize
		a := atomInfo{
			name:     name,
			payload:  buf[pos+hdr : end],
			size:     payloadSize,
			start:    pos,
			hdrSize:  hdr,
			overflow: overflow,
			walkBuf:  buf,
		}
		if err := fn(a); err != nil {
			return err
		}
		if overflow {
			if validateFull {
				return fmt.Errorf("%w: atom size %d overflows the input stream size %d", ErrBadData, payloadSize, len(buf)-(pos+hdr))
			}
			return nil
		}
		pos += hdr + int(payloadSize)
	}
	return nil
}

func minU64(a, b uint64) uint64 {
	if a < b {
		return a
	}
	return b
}

// findAtom ports mp4_parser_find_atom_callback + its users
// (mp4_parser.c:236-250, mp4_parser_get_ftyp_atom_into:2991,
// mp4_parser_get_moov_atom_info:3011): first top-level box with the given
// name. It returns the box payload offset (relative to buf), the declared
// payload size, and whether a size>0 box was found. Like the C, the walk
// result code is irrelevant — only the advanced position matters, which is
// how the declared mdat size lets the reader jump past unread media data.
// scanEnd is the position the walk advanced to (possibly past the buffer on
// overflow), mirroring context->ptr in the C.
// port of mp4_parser_find_atom_callback/mp4_parser_get_moov_atom_info (vod/mp4/mp4_parser.c:237)
func findAtom(buf []byte, name string) (payloadOff int64, payloadSize uint64, scanEnd int64) {
	scanEnd = -1 // NULL in the C: no atoms parsed (mp4_parser.c:2997,3017)
	var found bool
	_ = walkAtoms(buf, false, func(a atomInfo) error {
		if a.name != name {
			scanEnd = int64(a.start) + int64(a.hdrSize) + int64(a.size)
			return nil
		}
		payloadOff = int64(a.start) + int64(a.hdrSize)
		payloadSize = a.size
		scanEnd = payloadOff + int64(a.size)
		found = true
		return errStopWalk
	})
	if !found {
		payloadSize = 0
	}
	return payloadOff, payloadSize, scanEnd
}

// childAtoms collects the direct children of a container box payload.
// Boxes are walked with full validation, mirroring the TRUE passed for walks
// inside moov (e.g. mp4_parser.c:2719, mp4_parser_save_relevant_atoms_callback
// in mp4_parser_base.c:119-125).
// port of the moov-interior walks with validate_full_atom=TRUE (e.g. vod/mp4/mp4_parser.c:2719)
func childAtoms(payload []byte) ([]atomInfo, error) {
	var out []atomInfo
	err := walkAtoms(payload, true, func(a atomInfo) error {
		out = append(out, a)
		return nil
	})
	if err != nil {
		return nil, err
	}
	return out, nil
}

// trakAtoms ports the relevant_atoms_trak tree (vod/mp4/mp4_parser.c:162-207):
//
//	trak: tkhd, [edts: elst], [udta: name], mdia: hdlr, mdhd, [minf: dinf,
//	       stbl: stco|co64, stsc, stsz|stz2, stts, ctts, stss, stsd, saiz, senc]
//
// Everything else in the trak is skipped by parse. Absent optional atoms stay
// zero-valued (size 0, payload nil), like the C's vod_memzero'd struct.
type trakAtoms struct {
	stco, stsc, stsz, stts, ctts, stss, stsd, saiz, senc atomInfo
	hdlr, mdhd, dinf, elst, tkhd, udtaName               atomInfo
}

func collectTrakAtoms(trakPayload []byte) (trakAtoms, error) {
	var t trakAtoms
	children, err := childAtoms(trakPayload)
	if err != nil {
		return t, err
	}
	var mdia, edts, udta []atomInfo
	for _, c := range children {
		switch c.name {
		case "tkhd":
			t.tkhd = c
		case "mdia":
			mdia = append(mdia, c)
		case "edts":
			edts = append(edts, c)
		case "udta":
			udta = append(udta, c)
		case "senc":
			// senc directly under trak, kept for backward compatibility
			// (mp4_parser.c:173 comment).
			t.senc = c
		}
	}
	for _, u := range udta {
		sub, err := childAtoms(u.payload)
		if err != nil {
			return t, err
		}
		for _, c := range sub {
			if c.name == "name" {
				// Task B1c: trak/udta/name is the text track's title (what
				// ffmpeg writes for -metadata:s:s:N title=...). Recorded here
				// because the metadata walk is the only place that sees it.
				t.udtaName = c
			}
		}
	}
	for _, m := range mdia {
		sub, err := childAtoms(m.payload)
		if err != nil {
			return t, err
		}
		var minf []atomInfo
		for _, c := range sub {
			switch c.name {
			case "hdlr":
				t.hdlr = c
			case "mdhd":
				t.mdhd = c
			case "minf":
				minf = append(minf, c)
			}
		}
		for _, mi := range minf {
			sub2, err := childAtoms(mi.payload)
			if err != nil {
				return t, err
			}
			var stbl []atomInfo
			for _, c := range sub2 {
				switch c.name {
				case "stbl":
					stbl = append(stbl, c)
				case "dinf":
					t.dinf = c
				}
			}
			for _, st := range stbl {
				leaves, err := childAtoms(st.payload)
				if err != nil {
					return t, err
				}
				for _, c := range leaves {
					switch c.name {
					case "stco", "co64":
						t.stco = c
					case "stsc":
						t.stsc = c
					case "stsz", "stz2":
						t.stsz = c
					case "stts":
						t.stts = c
					case "ctts":
						t.ctts = c
					case "stss":
						t.stss = c
					case "stsd":
						t.stsd = c
					case "saiz":
						t.saiz = c
					case "senc":
						t.senc = c
					}
				}
			}
		}
	}
	for _, e := range edts {
		sub, err := childAtoms(e.payload)
		if err != nil {
			return t, err
		}
		for _, c := range sub {
			if c.name == "elst" {
				t.elst = c
			}
		}
	}
	return t, nil
}

// Errors. VOD_BAD_DATA surfaces as HTTP 404 in the reference
// (VOD_BAD_DATA -> 404 mapping, ngx_http_vod_module error handling); keep one
// sentinel so the mapping stays total.
var (
	// ErrBadData ports VOD_BAD_DATA: malformed input, HTTP 404 class.
	ErrBadData = errors.New("mp4: bad data")
	// ErrBadRequest ports VOD_BAD_REQUEST: a request the reference refuses
	// before parsing (HTTP 400). Its one use today is the track-count guard
	// (mp4_parser.c:2953), which returns VOD_BAD_REQUEST even though the file is
	// also malformed - measured from the C, not inferred.
	ErrBadRequest = errors.New("mp4: bad request")
	// ErrFragmented ports the "no moof reader" fact (CONTEXT.md section 2.3):
	// fragmented-MP4 input is detected and rejected, HTTP 404 class.
	ErrFragmented = errors.New("mp4: fragmented MP4 (moof) input is not supported")
)

// maxFrameCountDefault bounds every frame-table allocation loop, mirroring
// media_parse_params_t.max_frame_count. The reference's own STTS test trips
// at ~1M ("initial alloc size 1000001 exceeds the max frame count").
const maxFrameCountDefault = 1000000

// Demuxer implements media.Demuxer for MP4, mirroring media_format_t mp4_format
// (vod/mp4/mp4_format.c:249-258). The clipper entry points in that vtable
// (mp4_clipper_parse_moov / mp4_clipper_build_header) belong to the
// byte-range-download path, which is out of scope (docs/port-map.md section
// 1c): only identify, moov location, basic metadata and frame parsing are
// ported.
type Demuxer struct{}

// ID ports FORMAT_ID_MP4 (vod/media_format.h:156-162).
// port of FORMAT_ID_MP4 (vod/media_format.h:156)
func (Demuxer) ID() media.FormatID { return media.FormatIDMP4 }

// Name ports vod_string("mp4") in mp4_format.
func (Demuxer) Name() string { return DemuxerName }

var _ media.Demuxer = Demuxer{}
