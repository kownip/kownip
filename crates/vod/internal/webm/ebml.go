package webm

import (
	"crypto/md5"
	"encoding/binary"
	"math"
)

// EBML writer primitives.
//
// Port of the write side of vod/mkv/mkv_builder.c:11-213: the id macros
// (write_id8/16/24/32), ebml_num_size, ebml_write_num, ebml_write_uint,
// ebml_write_float, ebml_write_string and the master size backpatch pair
// (ebml_master_skip_size / ebml_master_update_size, which always uses the
// 8-byte size form via ebml_write_num_8).

// Element IDs used by the writer (vod/mkv/mkv_defs.h:12-76).
const (
	idEBMLHeader    = 0x1A45DFA3
	idSegment       = 0x18538067
	idInfo          = 0x1549A966
	idTimecodeScale = 0x2AD7B1
	idDuration      = 0x4489
	idMuxingApp     = 0x4D80
	idWritingApp    = 0x5741
	idTracks        = 0x1654AE6B
	idTrackEntry    = 0xAE
	idTrackNumber   = 0xD7
	idTrackUID      = 0x73C5
	idTrackType     = 0x83
	idTrackVideo    = 0xE0
	idPixelWidth    = 0xB0
	idPixelHeight   = 0xBA
	idTrackAudio    = 0xE1
	idSamplingFreq  = 0xB5
	idChannels      = 0x9F
	idBitDepth      = 0x6264
	idTrackCodecID  = 0x86
	idCodecPrivate  = 0x63A2
	idCodecDelay    = 0x56AA
	idCluster       = 0x1F43B675
	idClusterTC     = 0xE7
	idSimpleBlock   = 0xA3
)

// Track types (vod/mkv/mkv_defs.h:82-83).
const (
	trackTypeVideo = 0x1
	trackTypeAudio = 0x2
)

// TimecodeScale the writer emits, in nanoseconds: millisecond timecodes
// (MKV_TIMESCALE 1000, mkv_builder.c:21; Info carries NANOS_PER_SEC /
// MKV_TIMESCALE, mkv_builder.c:225).
const timecodeScaleNS = 1000000

// MuxingApp/WritingApp strings (mkv_writing_app, mkv_builder.c:130).
const writingApp = "nginx-vod-module"

// webmHeader is the static EBML header, copied verbatim (webm_header,
// vod/mkv/mkv_builder.c:122-128): EbmlVersion 1, EbmlReadVersion 1,
// EbmlMaxIdLength 4, EbmlMaxSizeLength 8, DocType "webm", DocTypeVersion 4,
// DocTypeReadVersion 2. (The comment above it in the C claims version 2,
// but the bytes say 4 — the bytes are what players parse.)
var webmHeader = []byte{
	0x1a, 0x45, 0xdf, 0xa3, 0x9f, 0x42, 0x86, 0x81,
	0x01, 0x42, 0xf7, 0x81, 0x01, 0x42, 0xf2, 0x81,
	0x04, 0x42, 0xf3, 0x81, 0x08, 0x42, 0x82, 0x84,
	0x77, 0x65, 0x62, 0x6d, 0x42, 0x87, 0x81, 0x04,
	0x42, 0x85, 0x81, 0x02,
}

// numSize ports ebml_num_size (vod/mkv/mkv_builder.c:132): the minimal VInt
// length for a data size. The +1 reserves the all-ones unknown-size marker.
func numSize(num uint64) int { // port of ebml_num_size (vod/mkv/mkv_builder.c:132)
	result := 0
	num++
	for {
		num >>= 7
		result++
		if num == 0 {
			break
		}
	}
	return result
}

// uintPayloadSize ports ebml_uint_size (vod/mkv/mkv_builder.c:147): the
// minimal big-endian byte count for a uint payload (0 takes 1 byte).
func uintPayloadSize(val uint64) int { // port of ebml_uint_size (vod/mkv/mkv_builder.c:147)
	size := 1
	for v := val >> 8; v != 0; v >>= 8 {
		size++
	}
	return size
}

// appendID writes an element ID in its natural width, porting the
// write_id8/16/24/32 macros (vod/mkv/mkv_builder.c:28-49). Every call site
// in the C uses the width matching the ID's magnitude, which is exactly
// what the magnitude switch below reproduces.
func appendID(buf []byte, id uint32) []byte {
	switch {
	case id <= 0xFF:
		return append(buf, byte(id))
	case id <= 0xFFFF:
		return append(buf, byte(id>>8), byte(id))
	case id <= 0xFFFFFF:
		return append(buf, byte(id>>16), byte(id>>8), byte(id))
	default:
		return append(buf, byte(id>>24), byte(id>>16), byte(id>>8), byte(id))
	}
}

// appendNum ports ebml_write_num (vod/mkv/mkv_builder.c:156): a data-size
// VInt with the length-marker bit set; size 0 selects the minimal length.
func appendNum(buf []byte, num uint64, size int) []byte { // port of ebml_write_num (vod/mkv/mkv_builder.c:156)
	if size == 0 {
		size = numSize(num)
	}
	num |= 1 << (uint(size) * 7)
	for shift := (size - 1) * 8; shift >= 0; shift -= 8 {
		buf = append(buf, byte(num>>uint(shift)))
	}
	return buf
}

// appendNum8 ports ebml_write_num_8 (vod/mkv/mkv_builder.c:55): the fixed
// 8-byte size form the C uses for every master element size
// (ebml_master_update_size, mkv_builder.c:72).
func appendNum8(buf []byte, num uint64) []byte { // port of ebml_write_num_8 (vod/mkv/mkv_builder.c:55)
	buf = append(buf, 0x01,
		byte(num>>48), byte(num>>40), byte(num>>32), byte(num>>24),
		byte(num>>16), byte(num>>8), byte(num))
	return buf
}

// unknownSize8 is the 8-byte unknown-size marker: the all-ones value the
// reader treats as "to end of enclosing scope" (is_unknown_size). Used for
// the init Segment only (deviation D-W1, see webm.go).
var unknownSize8 = []byte{0x01, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF}

// appendUint ports ebml_write_uint (vod/mkv/mkv_builder.c:175): a 1-byte
// length prefix (0x80 | payload length) plus the minimal big-endian value.
func appendUint(buf []byte, val uint64) []byte { // port of ebml_write_uint (vod/mkv/mkv_builder.c:175)
	buf = append(buf, 0x80|byte(uintPayloadSize(val)))
	for shift := (uintPayloadSize(val) - 1) * 8; shift >= 0; shift -= 8 {
		buf = append(buf, byte(val>>uint(shift)))
	}
	return buf
}

// appendFloat ports ebml_write_float (vod/mkv/mkv_builder.c:190): a 1-byte
// length prefix of 8 plus the big-endian IEEE754 double (the C byte-swaps
// host order, which is little-endian everywhere this runs).
func appendFloat(buf []byte, val float64) []byte { // port of ebml_write_float (vod/mkv/mkv_builder.c:190)
	buf = append(buf, 0x80|8)
	var tmp [8]byte
	binary.BigEndian.PutUint64(tmp[:], math.Float64bits(val))
	buf = append(buf, tmp[:]...)
	return buf
}

// appendString ports ebml_write_string (vod/mkv/mkv_builder.c:207):
// minimal data-size VInt plus the raw bytes.
func appendString(buf []byte, s []byte) []byte { // port of ebml_write_string (vod/mkv/mkv_builder.c:207)
	buf = appendNum(buf, uint64(len(s)), 0)
	buf = append(buf, s...)
	return buf
}

// uintElement emits a complete uint element (ID + minimal size + uint).
func uintElement(buf []byte, id uint32, val uint64) []byte {
	buf = appendID(buf, id)
	return appendUint(buf, val)
}

// master8 emits a master element with the C's fixed 8-byte size form:
// ID, 8-byte size backpatched after the payload is built (port of the
// ebml_master_skip_size / ebml_master_update_size pair,
// vod/mkv/mkv_builder.c:66-76).
func master8(buf []byte, id uint32, build func([]byte) []byte) []byte {
	buf = appendID(buf, id)
	sizeAt := len(buf)
	buf = append(buf, 0, 0, 0, 0, 0, 0, 0, 0)
	payloadAt := len(buf)
	buf = build(buf)
	size := uint64(len(buf) - payloadAt)
	buf[sizeAt] = 0x01
	buf[sizeAt+1] = byte(size >> 48)
	buf[sizeAt+2] = byte(size >> 40)
	buf[sizeAt+3] = byte(size >> 32)
	buf[sizeAt+4] = byte(size >> 24)
	buf[sizeAt+5] = byte(size >> 16)
	buf[sizeAt+6] = byte(size >> 8)
	buf[sizeAt+7] = byte(size)
	return buf
}

// TrackUIDFromURI ports the uid derivation in
// ngx_http_vod_dash_webm_handle_init_segment
// (reference/nginx-vod-module/ngx_http_vod_dash.c:305-313): md5 over the
// request URI, first 8 bytes memcpy'd into a uint64. The memcpy runs on
// little-endian nginx hosts, so the first digest byte is the least
// significant — binary.LittleEndian, not a prefix number.
func TrackUIDFromURI(uri string) uint64 { // port of ngx_http_vod_dash.c:305-313
	sum := md5.Sum([]byte(uri))
	return binary.LittleEndian.Uint64(sum[:8])
}
