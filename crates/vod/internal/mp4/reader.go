package mp4

import (
	"bytes"
	"compress/zlib"
	"fmt"
	"io"

	"github.com/kownip/vod/internal/media"
)

// Metadata part indexes, port of the MP4_METADATA_PART_* enum
// (vod/mp4/mp4_format.h:8-12).
const (
	metaPartFtyp = iota
	metaPartMoov
	metaPartCount
)

// maxMoovSizeDefault caps the moov box, mirroring the max_moov_size config
// checked in mp4_metadata_reader_read (vod/mp4/mp4_format.c:202-208,
// "moov size %uD exceeds the max"). The reference's MOOV_TOO_BIG mutant
// declares ~500MB; real moovs are KBs.
const maxMoovSizeDefault = 64 << 20

// identify ports mp4_reader_identify_callback + mp4_metadata_reader_init
// (vod/mp4/mp4_format.c:23-77): the first buffer must contain an ftyp, moov
// or mdat box, else VOD_NOT_FOUND (media.ErrNotThisFormat) so the caller can
// try the next demuxer.
// port of mp4_reader_identify_callback/mp4_metadata_reader_init (vod/mp4/mp4_format.c:23)
func identify(buf []byte) bool {
	found := false
	_ = walkAtoms(buf, false, func(a atomInfo) error {
		switch a.name {
		case "ftyp", "moov", "mdat":
			found = true
			return errStopWalk
		}
		return nil
	})
	return found
}

// InitMetadataReader ports mp4_metadata_reader_init
// (vod/mp4/mp4_format.c:40-77): format identification, then arm the
// moov-finder state (MAX_MOOV_START_READS = 4 probes past mdat).
func (Demuxer) InitMetadataReader(buf []byte, maxMetadataSize uint64) (media.MetadataReader, error) {
	if !identify(buf) {
		return nil, media.ErrNotThisFormat
	}
	maxMoov := maxMetadataSize
	if maxMoov == 0 {
		maxMoov = maxMoovSizeDefault
	}
	return &metadataReader{maxMoovSize: maxMoov, moovStartReads: media.MaxMoovStartReads}, nil
}

const (
	mrStateHeader = iota // locating moov, may need follow-up reads
	mrStateData          // moov located, reading its body
)

// metadataReader ports mp4_read_metadata_state_t + mp4_metadata_reader_read
// (vod/mp4/mp4_format.c:14-21,80-247).
type metadataReader struct {
	maxMoovSize    uint64
	moovStartReads int
	state          int
	ftyp           []byte // captured ftyp payload (brand check for the mp42 quirk)
	moovSize       uint64
	sawMoof        bool // top-level moof seen: fragmented input, reject
}

func scanSawMoof(buf []byte) bool {
	saw := false
	_ = walkAtoms(buf, false, func(a atomInfo) error {
		if a.name == "moof" {
			saw = true
			return errStopWalk
		}
		return nil
	})
	return saw
}

// atomWithin reports whether [off, off+size) fits inside buf WITHOUT overflow.
// A 64-bit atom size can be arbitrarily large: the fuzz corpus produced
// 0x8b00000000000000 for a 16-byte file, and `off+int64(size)` then wraps
// negative, so a naive `off+size <= len(buf)` guard passes and the subsequent
// slice panics with a negative bound (measured: reader.go ftyp capture,
// "slice bounds out of range [:-8417174720030429136]"). Comparing size against
// len(buf) FIRST keeps the subtraction safe.
func atomWithin(buf []byte, off, size int64) bool {
	return size >= 0 && off >= 0 && size <= int64(len(buf)) && off <= int64(len(buf))-size
}

// ReadMetadata ports mp4_metadata_reader_read (vod/mp4/mp4_format.c:80-247).
// port of mp4_metadata_reader_read (vod/mp4/mp4_format.c:80)
// It returns the [ftyp, moov] parts on success, or (req, media.ErrAgain) when
// the caller must perform another read first. moov discovery: a direct hit
// for faststart files, else up to MAX_MOOV_START_READS follow-up reads past
// mdat using its DECLARED size (findAtom's scanEnd runs past the buffer on
// overflow, exactly like context->ptr in the C).
func (r *metadataReader) ReadMetadata(offset uint64, buf []byte) (parts [][]byte, req media.ReadRequest, err error) {
	if scanSawMoof(buf) {
		r.sawMoof = true
	}
	if r.state == mrStateData {
		// port of mp4_format.c:94-108: the whole moov must be present now.
		if uint64(len(buf)) < r.moovSize {
			return nil, media.ReadRequest{}, fmt.Errorf("%w: buffer size %d is smaller than moov size %d", ErrBadData, len(buf), r.moovSize)
		}
		return r.finish(buf, 0, r.moovSize)
	}

	if len(r.ftyp) == 0 {
		// port of mp4_format.c:110-146: capture ftyp when fully present.
		// A missing/incomplete ftyp is only a debug log in the C
		// ("ftyp atom not found") — parsing continues.
		// size is uint64 here; a value above MaxInt64 converts negative, and
		// atomWithin rejects negative, so the conversion cannot hide an overflow.
		if off, size, _ := findAtom(buf, "ftyp"); size > 0 && atomWithin(buf, off, int64(size)) {
			r.ftyp = append([]byte(nil), buf[off:off+int64(size)]...)
		}
	}

	// port of mp4_format.c:148-160 (mp4_parser_get_moov_atom_info,
	// mp4_parser.c:3010-3028). findAtom never reports walk errors, like the
	// C's "not checking the result ... since we always stop the enumeration".
	moovOff, moovSize, scanEnd := findAtom(buf, "moov")
	if scanEnd < 0 {
		return nil, media.ReadRequest{}, fmt.Errorf("%w: failed to parse any atoms", ErrBadData)
	}
	if moovSize <= 0 {
		// port of mp4_format.c:162-188: moov not found in this buffer.
		if scanEnd < int64(len(buf)) {
			return nil, media.ReadRequest{}, fmt.Errorf("%w: moov start offset %d is smaller than the buffer size %d", ErrBadData, scanEnd, len(buf))
		}
		if r.moovStartReads <= 0 {
			return nil, media.ReadRequest{}, fmt.Errorf("%w: exhausted all moov read attempts", ErrBadData)
		}
		r.moovStartReads--
		return nil, media.ReadRequest{Offset: offset + uint64(scanEnd)}, media.ErrAgain
	}
	r.moovSize = moovSize

	// port of mp4_format.c:193-199: moov fully present already (faststart).
	if atomWithin(buf, moovOff, int64(moovSize)) {
		return r.finish(buf, moovOff, moovSize)
	}

	// port of mp4_format.c:201-215.
	if moovSize > r.maxMoovSize {
		return nil, media.ReadRequest{}, fmt.Errorf("%w: moov size %d exceeds the max %d", ErrBadData, moovSize, r.maxMoovSize)
	}
	r.state = mrStateData
	return nil, media.ReadRequest{Offset: offset + uint64(moovOff), Size: moovSize}, media.ErrAgain
}

// finish ports the done: label (vod/mp4/mp4_format.c:217-246): slice the moov
// payload, inflate a cmov if needed, reject fragmented input, and hand over
// the parts.
// port of mp4_metadata_reader_read done-label (vod/mp4/mp4_format.c:217)
func (r *metadataReader) finish(buf []byte, moovOff int64, moovSize uint64) ([][]byte, media.ReadRequest, error) {
	moov := buf[moovOff : moovOff+int64(moovSize)]
	uncomp, innerOff, innerSize, err := uncompressMoov(moov, r.maxMoovSize)
	if err != nil {
		return nil, media.ReadRequest{}, err
	}
	if uncomp != nil {
		moov = uncomp[innerOff : innerOff+int64(innerSize)]
	}
	if r.sawMoof {
		return nil, media.ReadRequest{}, ErrFragmented
	}
	return [][]byte{r.ftyp, moov}, media.ReadRequest{}, nil
}

// uncompressMoov ports mp4_parser_uncompress_moov
// (vod/mp4/mp4_parser.c:3444-3566): moov -> cmov -> {dcom, cmvd}; dcom must
// be zlib, cmvd carries the uncompressed size; inflate and re-find moov in
// the result. A non-compressed moov returns (nil, 0, 0, nil).
func uncompressMoov(moov []byte, maxMoovSize uint64) (uncomp []byte, innerOff int64, innerSize uint64, err error) {
	var cmovPayload []byte
	_ = walkAtoms(moov, true, func(a atomInfo) error {
		if a.name == "cmov" {
			cmovPayload = a.payload
			return errStopWalk
		}
		return nil
	})
	if cmovPayload == nil {
		return nil, 0, 0, nil
	}
	var dcom, cmvd []byte
	if err := walkAtoms(cmovPayload, true, func(a atomInfo) error {
		switch a.name {
		case "dcom":
			dcom = a.payload
		case "cmvd":
			cmvd = a.payload
		}
		return nil
	}); err != nil {
		return nil, 0, 0, err
	}
	if dcom == nil || cmvd == nil {
		// port of mp4_parser.c:3478-3482: corrupt cmov fails later in trak
		// parsing; here it is a non-compressed passthrough.
		return nil, 0, 0, nil
	}
	if len(dcom) < 4 {
		return nil, 0, 0, fmt.Errorf("%w: uncompress_moov: dcom atom size %d too small", ErrBadData, len(dcom))
	}
	if string(dcom[:4]) != "zlib" {
		return nil, 0, 0, fmt.Errorf("%w: uncompress_moov: dcom type %q is not zlib", ErrBadData, dcom[:4])
	}
	if len(cmvd) < 4 {
		return nil, 0, 0, fmt.Errorf("%w: uncompress_moov: cmvd atom size %d too small", ErrBadData, len(cmvd))
	}
	allocSize := uint64(be32(cmvd[:4]))
	if allocSize > maxMoovSize {
		return nil, 0, 0, fmt.Errorf("%w: uncompress_moov: moov size %d exceeds the max %d", ErrBadData, allocSize, maxMoovSize)
	}
	zr, err := zlib.NewReader(bytes.NewReader(cmvd[4:]))
	if err != nil {
		return nil, 0, 0, fmt.Errorf("%w: uncompress_moov: zlib open failed: %v", ErrBadData, err)
	}
	plain := make([]byte, allocSize)
	if _, err := io.ReadFull(zr, plain); err != nil {
		return nil, 0, 0, fmt.Errorf("%w: uncompress_moov: uncompress failed: %v", ErrBadData, err)
	}
	zr.Close()
	off, size, _ := findAtom(plain, "moov")
	if size <= 0 {
		return nil, 0, 0, fmt.Errorf("%w: uncompress_moov: failed to find moov atom", ErrBadData)
	}
	return plain, off, size, nil
}
