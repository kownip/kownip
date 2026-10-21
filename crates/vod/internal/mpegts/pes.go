// MPEG-TS packet and PES header writing: the stateless half of the
// packetizer.
//
// Port of mpegts_write_pcr / mpegts_write_pts / mpegts_write_packet_header /
// mpegts_write_pes_header / mpegts_get_pes_header_size / mpegts_add_stuffing
// (reference/nginx-vod-module/vod/hls/mpegts_encoder_filter.c:191-338).
package mpegts

import (
	"github.com/kownip/vod/internal/media"
)

// Timing bases, ports of INITIAL_DTS / INITIAL_PCR
// (vod/hls/mpegts_encoder_filter.h:13-14). Every PES PTS/DTS is offset by
// 9090 ticks (101 ms); the PCR runs 4590 ticks earlier.
const (
	InitialDTS = 9090
	InitialPCR = 4590
)

// tsHeaderSize ports SIZEOF_MPEGTS_HEADER (mpegts_encoder_filter.c:15).
const tsHeaderSize = 4

// usableSize ports MPEGTS_PACKET_USABLE_SIZE: payload bytes per packet.
const usableSize = PacketSize - tsHeaderSize

// writePCR ports mpegts_write_pcr (mpegts_encoder_filter.c:192-203): 33-bit
// base, 6 reserved bits, 9-bit extension, plus a pad byte.
func writePCR(p []byte, pcr uint64) []byte {
	return append(p,
		byte(pcr>>25),
		byte(pcr>>17),
		byte(pcr>>9),
		byte(pcr>>1),
		byte(pcr<<7|0x7e),
		0)
}

// writePTS ports mpegts_write_pts (mpegts_encoder_filter.c:205-222): the
// 5-byte PTS/DTS field with marker bits. fb selects the 4-bit prefix
// (flags >> 6 for PTS, 1 for DTS).
func writePTS(p []byte, fb uint, v uint64) []byte {
	var b0 uint64 = uint64(fb<<4) | (((v >> 30) & 0x07) << 1) | 1
	var b12 uint64 = (((v >> 15) & 0x7fff) << 1) | 1
	var b34 uint64 = ((v & 0x7fff) << 1) | 1
	return append(p, byte(b0), byte(b12>>8), byte(b12), byte(b34>>8), byte(b34))
}

// pesHeaderSize ports mpegts_get_pes_header_size
// (mpegts_encoder_filter.c:235-253): 6 (start+length) + 3 (flags) + 5 (PTS)
// [+ 5 DTS for video] [+ 8 adaptation+PCR on the PCR pid].
func pesHeaderSize(s *Stream) int {
	n := 6 + 3 + 5
	if s.PID == PCRPID {
		n += 2 + 6
	}
	if s.MediaType == media.MediaTypeVideo {
		n += 5
	}
	return n
}
