// MPEG-TS program tables: PAT, PMT, section CRC, and PID/SID assignment.
//
// Port of the table half of vod/hls/mpegts_encoder_filter.c
// (reference/nginx-vod-module/vod/hls/mpegts_encoder_filter.c:50-128 for the
// literals, :380-429 mpegts_encoder_init_streams, :513-650
// mpegts_encoder_add_stream, :652-681 mpegts_encoder_finalize_streams).
//
// Layout (all measured byte-identical against :8001 seg-1-v1-a1.ts):
//   - PAT is a fixed 21-byte literal (CRC 0x3690e23d), FF-padded to 188.
//   - PMT is the 34-byte pmt_header_template prefix (4 TS + 9 PSI + 4
//     PCR/program-info + 17 program-descriptor bytes carrying the 'ID3 '
//     registration descriptor), followed by one entry per stream in the order
//     the streams were added, the section CRC, and FF padding.
//   - PIDs start at PCR_PID (0x100) in add order; SIDs start at FIRST_VIDEO_SID
//     (0xE0) / FIRST_AUDIO_SID (0xC0); the ID3 "stream" always takes
//     PRIVATE_STREAM_1_SID (0xBD). Stream types: 0x1b AVC, 0x06 HEVC (+6-byte
//     'HEVC' registration descriptor), 0x0f AAC, 0x03 MP3, 0x81 AC-3/EAC-3,
//     0x82 DTS, 0x15 ID3 (20-byte entry with its own descriptors).
//   - PAT/PMT continuity counters are (segment_index & 0x0F): one packet per
//     segment per table, so counters stay continuous across segments.
package mpegts

import (
	"github.com/kownip/vod/internal/media"
)

// PacketSize ports MPEGTS_PACKET_SIZE (vod/hls/mpegts_encoder_filter.h:11).
const PacketSize = 188

// PCRPID ports PCR_PID: the first track added carries the PCR
// (mpegts_encoder_filter.c:10).
const PCRPID = 0x100

// PMTPID is the program-map PID the PAT points at (program 1 -> 0x0FFF,
// from the pat_packet literal below).
const PMTPID = 0xFFF

// PrivateStream1SID ports PRIVATE_STREAM_1_SID (mpegts_encoder_filter.c:11):
// the ID3 "stream" id.
const PrivateStream1SID = 0xBD

// FirstAudioSID / FirstVideoSID port FIRST_AUDIO_SID / FIRST_VIDEO_SID
// (mpegts_encoder_filter.c:12-13).
const FirstAudioSID = 0xC0
const FirstVideoSID = 0xE0

// Stream types, from the pmt_entry_template_* literals
// (mpegts_encoder_filter.c:74-122).
const (
	StreamTypeAVC  = 0x1b
	StreamTypeHEVC = 0x06
	StreamTypeAAC  = 0x0f
	StreamTypeMP3  = 0x03
	StreamTypeAC3  = 0x81
	StreamTypeDTS  = 0x82
	StreamTypeID3  = 0x15
)

// patPacket ports pat_packet (mpegts_encoder_filter.c:50-60): the fixed
// 21-byte PAT (program 1 -> PMT pid 0x0FFF) with CRC 0x3690e23d.
var patPacket = []byte{
	// TS
	0x47, 0x40, 0x00, 0x10, 0x00,
	// PSI
	0x00, 0xb0, 0x0d, 0x00, 0x01, 0xc1, 0x00, 0x00,
	// PAT
	0x00, 0x01, 0xef, 0xff,
	// CRC
	0x36, 0x90, 0xe2, 0x3d,
}

// pmtHeaderTemplate ports pmt_header_template (mpegts_encoder_filter.c:62-72):
// 4 TS header + 9 PSI + 4 PMT (PCR pid 0x0000... patched? no — e1 00 is the
// reserved+PCR_PID field = 0x100) + 4 program-info + 17 program descriptors
// ('ID3 ' registration descriptor). 34 bytes total.
var pmtHeaderTemplate = []byte{
	// TS
	0x47, 0x4f, 0xff, 0x10,
	// PSI
	0x00, 0x02, 0xb0, 0x00, 0x00, 0x01, 0xc1, 0x00, 0x00,
	// PMT
	0xe1, 0x00, 0xf0, 0x11,
	// Program descriptors
	0x25, 0x0f, 0xff, 0xff, 0x49, 0x44, 0x33, 0x20, 0xff, 0x49,
	0x44, 0x33, 0x20, 0x00, 0x1f, 0x00, 0x01,
}

// Per-stream PMT entry templates (mpegts_encoder_filter.c:74-122). The PID
// bytes (1-2) are patched per stream by pmt_entry_set_elementary_pid
// (vod/hls/bit_fields.h:88).
var (
	pmtEntryHEVC = []byte{
		0x06, 0xe0, 0x00, 0xf0, 0x06,
		0x05, 0x04, 0x48, 0x45, 0x56, 0x43, // registration_descriptor('HEVC')
	}
	pmtEntryAVC = []byte{0x1b, 0xe0, 0x00, 0xf0, 0x00}
	pmtEntryAAC = []byte{0x0f, 0xe0, 0x00, 0xf0, 0x00}
	pmtEntryMP3 = []byte{0x03, 0xe0, 0x00, 0xf0, 0x00}
	pmtEntryDTS = []byte{0x82, 0xe0, 0x00, 0xf0, 0x00}
	pmtEntryAC3 = []byte{0x81, 0xe0, 0x00, 0xf0, 0x00}
	pmtEntryID3 = []byte{
		0x15, 0xe0, 0x00, 0xf0, 0x0f, 0x26, 0x0d, 0xff, 0xff, 0x49,
		0x44, 0x33, 0x20, 0xff, 0x49, 0x44, 0x33, 0x20, 0x00, 0x0f,
	}
)

// crcTable ports the ffmpeg-derived table in mpegts_encoder_filter.c:131-175.
// Section CRC is MPEG-2 CRC-32 (poly 0x04C11DB7, init 0xFFFFFFFF).
var crcTable = [256]uint32{
	0x00000000, 0x04c11db7, 0x09823b6e, 0x0d4326d9, 0x130476dc, 0x17c56b6b,
	0x1a864db2, 0x1e475005, 0x2608edb8, 0x22c9f00f, 0x2f8ad6d6, 0x2b4bcb61,
	0x350c9b64, 0x31cd86d3, 0x3c8ea00a, 0x384fbdbd, 0x4c11db70, 0x48d0c6c7,
	0x4593e01e, 0x4152fda9, 0x5f15adac, 0x5bd4b01b, 0x569796c2, 0x52568b75,
	0x6a1936c8, 0x6ed82b7f, 0x639b0da6, 0x675a1011, 0x791d4014, 0x7ddc5da3,
	0x709f7b7a, 0x745e66cd, 0x9823b6e0, 0x9ce2ab57, 0x91a18d8e, 0x95609039,
	0x8b27c03c, 0x8fe6dd8b, 0x82a5fb52, 0x8664e6e5, 0xbe2b5b58, 0xbaea46ef,
	0xb7a96036, 0xb3687d81, 0xad2f2d84, 0xa9ee3033, 0xa4ad16ea, 0xa06c0b5d,
	0xd4326d90, 0xd0f37027, 0xddb056fe, 0xd9714b49, 0xc7361b4c, 0xc3f706fb,
	0xceb42022, 0xca753d95, 0xf23a8028, 0xf6fb9d9f, 0xfbb8bb46, 0xff79a6f1,
	0xe13ef6f4, 0xe5ffeb43, 0xe8bccd9a, 0xec7dd02d, 0x34867077, 0x30476dc0,
	0x3d044b19, 0x39c556ae, 0x278206ab, 0x23431b1c, 0x2e003dc5, 0x2ac12072,
	0x128e9dcf, 0x164f8078, 0x1b0ca6a1, 0x1fcdbb16, 0x018aeb13, 0x054bf6a4,
	0x0808d07d, 0x0cc9cdca, 0x7897ab07, 0x7c56b6b0, 0x71159069, 0x75d48dde,
	0x6b93dddb, 0x6f52c06c, 0x6211e6b5, 0x66d0fb02, 0x5e9f46bf, 0x5a5e5b08,
	0x571d7dd1, 0x53dc6066, 0x4d9b3063, 0x495a2dd4, 0x44190b0d, 0x40d816ba,
	0xaca5c697, 0xa864db20, 0xa527fdf9, 0xa1e6e04e, 0xbfa1b04b, 0xbb60adfc,
	0xb6238b25, 0xb2e29692, 0x8aad2b2f, 0x8e6c3698, 0x832f1041, 0x87ee0df6,
	0x99a95df3, 0x9d684044, 0x902b669d, 0x94ea7b2a, 0xe0b41de7, 0xe4750050,
	0xe9362689, 0xedf73b3e, 0xf3b06b3b, 0xf771768c, 0xfa325055, 0xfef34de2,
	0xc6bcf05f, 0xc27dede8, 0xcf3ecb31, 0xcbffd686, 0xd5b88683, 0xd1799b34,
	0xdc3abded, 0xd8fba05a, 0x690ce0ee, 0x6dcdfd59, 0x608edb80, 0x644fc637,
	0x7a089632, 0x7ec98b85, 0x738aad5c, 0x774bb0eb, 0x4f040d56, 0x4bc510e1,
	0x46863638, 0x42472b8f, 0x5c007b8a, 0x58c1663d, 0x558240e4, 0x51435d53,
	0x251d3b9e, 0x21dc2629, 0x2c9f00f0, 0x285e1d47, 0x36194d42, 0x32d850f5,
	0x3f9b762c, 0x3b5a6b9b, 0x0315d626, 0x07d4cb91, 0x0a97ed48, 0x0e56f0ff,
	0x1011a0fa, 0x14d0bd4d, 0x19939b94, 0x1d528623, 0xf12f560e, 0xf5ee4bb9,
	0xf8ad6d60, 0xfc6c70d7, 0xe22b20d2, 0xe6ea3d65, 0xeba91bbc, 0xef68060b,
	0xd727bbb6, 0xd3e6a601, 0xdea580d8, 0xda649d6f, 0xc423cd6a, 0xc0e2d0dd,
	0xcda1f604, 0xc960ebb3, 0xbd3e8d7e, 0xb9ff90c9, 0xb4bcb610, 0xb07daba7,
	0xae3afba2, 0xaafbe615, 0xa7b8c0cc, 0xa379dd7b, 0x9b3660c6, 0x9ff77d71,
	0x92b45ba8, 0x9675461f, 0x8832161a, 0x8cf30bad, 0x81b02d74, 0x857130c3,
	0x5d8a9099, 0x594b8d2e, 0x5408abf7, 0x50c9b640, 0x4e8ee645, 0x4a4ffbf2,
	0x470cdd2b, 0x43cdc09c, 0x7b827d21, 0x7f436096, 0x7200464f, 0x76c15bf8,
	0x68860bfd, 0x6c47164a, 0x61043093, 0x65c52d24, 0x119b4be9, 0x155a565e,
	0x18197087, 0x1cd86d30, 0x029f3d35, 0x065e2082, 0x0b1d065b, 0x0fdc1bec,
	0x3793a651, 0x3352bbe6, 0x3e119d3f, 0x3ad08088, 0x2497d08d, 0x2056cd3a,
	0x2d15ebe3, 0x29d4f654, 0xc5a92679, 0xc1683bce, 0xcc2b1d17, 0xc8ea00a0,
	0xd6ad50a5, 0xd26c4d12, 0xdf2f6bcb, 0xdbee767c, 0xe3a1cbc1, 0xe760d676,
	0xea23f0af, 0xeee2ed18, 0xf0a5bd1d, 0xf464a0aa, 0xf9278673, 0xfde69bc4,
	0x89b8fd09, 0x8d79e0be, 0x803ac667, 0x84fbdbd0, 0x9abc8bd5, 0x9e7d9662,
	0x933eb0bb, 0x97ffad0c, 0xafb010b1, 0xab710d06, 0xa6322bdf, 0xa2f33668,
	0xbcb4666d, 0xb8757bda, 0xb5365d03, 0xb1f740b4,
}

// crc32 ports mpegts_crc32 (mpegts_encoder_filter.c:177-189).
func crc32(data []byte) uint32 {
	crc := uint32(0xffffffff)
	for _, b := range data {
		crc = (crc << 8) ^ crcTable[((crc>>24)^uint32(b))&0xff]
	}
	return crc
}

// Stream describes one PMT entry: the packetizer's (pid, sid, media type,
// stream type) for a filtered track. Port of mpegts_stream_info_t
// (vod/hls/mpegts_encoder_filter.h:17-21).
type Stream struct {
	MediaType media.MediaType
	PID       uint32
	SID       uint8
	Type      uint8
}

// entryForCodec ports the clear (non-SAMPLE-AES) half of
// mpegts_encoder_add_stream (mpegts_encoder_filter.c:538-612): video picks
// the HEVC template (0x06 + 'HEVC' registration descriptor) for HEVC and the
// AVC template (0x1b) for everything else; audio picks MP3 (0x03), DTS
// (0x82), AC-3/EAC-3 (0x81, one template for both), else AAC (0x0f).
func entryForCodec(codec media.CodecID, isVideo bool) []byte {
	if isVideo {
		if codec == media.CodecHEVC {
			return pmtEntryHEVC
		}
		return pmtEntryAVC
	}
	switch codec {
	case media.CodecMP3:
		return pmtEntryMP3
	case media.CodecDTS:
		return pmtEntryDTS
	case media.CodecAC3, media.CodecEAC3:
		return pmtEntryAC3
	default:
		return pmtEntryAAC
	}
}

// AssignStreams ports the PID/SID assignment in mpegts_encoder_add_stream
// (mpegts_encoder_filter.c:513-529) plus the ID3 stream from
// hls_muxer_init_id3_stream (vod/hls/hls_muxer.c:150-257): PIDs from PCR_PID
// upward in add order, video SIDs from FIRST_VIDEO_SID, audio SIDs from
// FIRST_AUDIO_SID, and always one trailing ID3 entry (stream_type 0x15, SID
// 0xBD) even when no ID3 payload is configured — measured on every :8001
// segment (pid 0x102, 20-byte entry).
func AssignStreams(tracks []media.Track) []Stream {
	streams := make([]Stream, 0, len(tracks)+1)
	pid := uint32(PCRPID)
	videoSID := uint8(FirstVideoSID)
	audioSID := uint8(FirstAudioSID)
	for i := range tracks {
		s := Stream{MediaType: tracks[i].MediaInfo.MediaType, PID: pid}
		pid++
		if s.MediaType == media.MediaTypeVideo {
			s.SID = videoSID
			videoSID++
			s.Type = entryForCodec(tracks[i].MediaInfo.CodecID, true)[0]
		} else {
			s.SID = audioSID
			audioSID++
			s.Type = entryForCodec(tracks[i].MediaInfo.CodecID, false)[0]
		}
		streams = append(streams, s)
	}
	streams = append(streams, Stream{
		MediaType: media.MediaTypeNone,
		PID:       pid,
		SID:       PrivateStream1SID,
		Type:      StreamTypeID3,
	})
	return streams
}

// setElementaryPID ports pmt_entry_set_elementary_pid
// (vod/hls/bit_fields.h:88): patch the entry's PID bytes, keeping the
// reserved bits.
func setElementaryPID(entry []byte, pid uint32) {
	entry[1] = (entry[1] & 0xe0) | byte((pid>>8)&0x1f)
	entry[2] = byte(pid)
}

// setSectionLength ports pmt_set_section_length (vod/hls/bit_fields.h:54).
func setSectionLength(pkt []byte, v uint32) {
	pkt[2] = (pkt[2] & 0xfc) | byte((v>>8)&0x03)
	pkt[3] = byte(v)
}

// patPMTHeader ports mpegts_encoder_init_streams
// (mpegts_encoder_filter.c:380-429) and mpegts_encoder_finalize_streams
// (:652-681): the 376-byte response header (PAT + PMT packets) for one
// segment. Continuity counters are (segment_index & 0x0F) so they stay
// continuous across segments.
func patPMTHeader(streams []Stream, segmentIndex uint32) []byte {
	out := make([]byte, 0, 2*PacketSize)
	// PAT packet: literal + CC + FF pad.
	pat := make([]byte, PacketSize)
	copy(pat, patPacket)
	pat[3] |= byte(segmentIndex & 0x0F)
	for i := len(patPacket); i < PacketSize; i++ {
		pat[i] = 0xff
	}
	out = append(out, pat...)
	// PMT packet: template + entries + CRC + FF pad.
	pmt := make([]byte, PacketSize)
	copy(pmt, pmtHeaderTemplate)
	pmt[3] |= byte(segmentIndex & 0x0F)
	pos := len(pmtHeaderTemplate)
	for _, s := range streams {
		var entry []byte
		switch s.Type {
		case StreamTypeHEVC:
			entry = pmtEntryHEVC
		case StreamTypeAVC:
			entry = pmtEntryAVC
		case StreamTypeAAC:
			entry = pmtEntryAAC
		case StreamTypeMP3:
			entry = pmtEntryMP3
		case StreamTypeDTS:
			entry = pmtEntryDTS
		case StreamTypeAC3:
			entry = pmtEntryAC3
		case StreamTypeID3:
			entry = pmtEntryID3
		}
		e := make([]byte, len(entry))
		copy(e, entry)
		setElementaryPID(e, s.PID)
		copy(pmt[pos:], e)
		pos += len(e)
	}
	// Port of finalize_streams: section_length covers everything after the
	// length field plus the CRC (PMT_LENGTH_END_OFFSET = 4,
	// mpegts_encoder_filter.c:665-666): v = pos - 8 + 4 = pos - 4, where pos
	// is the packet-relative offset past the last entry. For video+audio+ID3
	// (5+5+20 entry bytes) that is 34 + 30 - 4 = 60 (0x3c, measured).
	setSectionLength(pmt[4:], uint32(pos-4))
	crc := crc32(pmt[4+1 : pos])
	pmt[pos] = byte(crc >> 24)
	pmt[pos+1] = byte(crc >> 16)
	pmt[pos+2] = byte(crc >> 8)
	pmt[pos+3] = byte(crc)
	pos += 4
	for i := pos; i < PacketSize; i++ {
		pmt[i] = 0xff
	}
	return append(out, pmt...)
}
