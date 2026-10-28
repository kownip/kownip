package subtitles

// Container PGS blocks -> a standard .sup stream (task B4b).
//
// A Matroska S_HDMV/PGS track stores one display set per block: the block
// payload is the display set's segments concatenated as type(1) + size(2) +
// payload, with no "PG" magic, no PTS and no DTS (the Matroska block carries
// the timestamp). A .sup file prefixes every segment with
//
//	"PG" + PTS (u32 BE, 90 kHz) + DTS (u32 BE) + type (u8) + size (u16 BE)
//
// which is what mkvextract writes and what libpgs-js, ffmpeg/mpv (pgssub) and
// ExoPlayer parse. All segments of one block share the block's PTS; DTS is 0,
// as mkvextract writes it.
//
// Like the converters in convert.go this is pure: no I/O and no panics. A
// segment whose size field runs past its block is dropped together with the
// rest of that block (a truncated display set would make a decoder misparse
// every following record).

import (
	"encoding/binary"
	"math"
)

// pgsClock is the PGS timestamp clock (90 kHz), the same tick base as MPEG-TS;
// pgsTicksPerMS converts block milliseconds (ms * 90) to that clock.
const (
	pgsClock      = 90000
	pgsTicksPerMS = pgsClock / 1000
)

// BuildPGSFile returns the .sup body for the track's blocks, in block order.
// Each block is one display set; StartMs is the block timestamp. A negative
// start clamps to 0 and one past the u32 tick range to math.MaxUint32.
func BuildPGSFile(blocks []Block) []byte {
	var out []byte
	for _, b := range blocks {
		pts := pgsPTS(b.StartMs)
		data := b.Data
		for len(data) >= 3 {
			typ := data[0]
			size := int(binary.BigEndian.Uint16(data[1:3]))
			if 3+size > len(data) {
				break // truncated segment: drop it with the block's remainder
			}
			out = append(out, 'P', 'G')
			out = binary.BigEndian.AppendUint32(out, pts)
			out = binary.BigEndian.AppendUint32(out, 0) // DTS
			out = append(out, typ)
			out = binary.BigEndian.AppendUint16(out, uint16(size))
			out = append(out, data[3:3+size]...)
			data = data[3+size:]
		}
	}
	return out
}

// pgsPTS converts a block start in milliseconds to 90 kHz ticks, clamped to the
// u32 range the .sup header has room for.
func pgsPTS(ms int64) uint32 {
	if ms <= 0 {
		return 0
	}
	if ms > math.MaxUint32/pgsTicksPerMS {
		return math.MaxUint32
	}
	return uint32(ms * pgsTicksPerMS)
}
