// DTS core frame header parsing.
//
// Task A3: ffmpeg's Matroska muxer writes no CodecPrivate for A_DTS, so the
// MKV reader has no AudioSpecificConfig-like blob. Every DTS core frame
// repeats the parameters the MP4 sample entry needs, so the reader derives
// them from the first frame of the track.
//
// Header layout (ETSI TS 102 114 §5.3.1, DTS core frame header):
//
//	SYNC    32  0x7FFE8001
//	FTYPE    1  frame type
//	SHORT    5  samples deficit
//	CPF      1  CRC present
//	NBLKS    7  PCM sample blocks - 1 (32 samples each)
//	FSIZE   14  frame size in bytes - 1
//	AMODE    6  audio channel arrangement
//	SFREQ    4  core sampling frequency code
//	RATE     5  transmission bit rate code
//
// The SFREQ and RATE tables are the ones ffmpeg's dca decoder uses; SFREQ 3,
// 8 and 13 are the values ffmpeg's dca encoder writes for 32, 44.1 and 48 kHz
// (pinned by dts_test.go against real encoder output).
package codec

import (
	"encoding/binary"
	"fmt"
)

// DTSCoreHeader is the subset of a DTS core frame header the transcoding-free
// writers need.
type DTSCoreHeader struct {
	SampleRate uint32 // Hz
	Channels   uint16 // primary channels plus LFE
	FrameSize  uint32 // bytes in this frame
	BitRate    uint32 // nominal bits/s; 0 for open/VBR/lossless
	Samples    uint32 // PCM samples per frame (NBLKS * 32)
}

// dtsSampleRates indexes the SFREQ field (ETSI TS 102 114 Table 5-4). 0 marks
// a reserved code.
var dtsSampleRates = [16]uint32{
	0, 8000, 16000, 32000, 0, 0, 11025, 22050,
	44100, 0, 0, 88200, 176400, 48000, 96000, 192000,
}

// dtsBitRates indexes the RATE field. The last three entries are open bit
// rate, VBR and lossless, which have no nominal number.
var dtsBitRates = [32]uint32{
	32000, 56000, 64000, 96000, 112000, 128000, 192000, 224000,
	256000, 320000, 384000, 448000, 512000, 576000, 640000, 768000,
	896000, 1024000, 1152000, 1280000, 1344000, 1408000, 1411200, 1472000,
	1536000, 1920000, 2048000, 3072000, 3840000, 0, 0, 0,
}

// dtsAModeChannels maps the low nibble of AMODE to the primary channel count
// (libdca dca_channels). AMODE bit 0x10 adds the LFE channel.
var dtsAModeChannels = [16]uint16{1, 2, 2, 2, 2, 3, 3, 4, 4, 5, 6, 6, 6, 7, 8, 8}

// dtsSyncWord is the big-endian core sync word. Matroska carries DTS as
// big-endian core frames; little-endian (WAV) sources are out of scope.
const dtsSyncWord = 0x7FFE8001

// dtsSyncSearch bounds how far into the frame the sync word is searched. A
// core frame starts with it; the slack covers a muxer that prepends stuffing
// inside the block payload.
const dtsSyncSearch = 64

// ParseDTSCoreHeader reads the parameters from one DTS core frame. It fails
// for a frame without a sync word, a truncated header, a reserved sampling
// frequency or an implausibly small frame size.
func ParseDTSCoreHeader(frame []byte) (DTSCoreHeader, error) {
	var h DTSCoreHeader
	start := -1
	limit := len(frame) - 4
	if limit > dtsSyncSearch {
		limit = dtsSyncSearch
	}
	for i := 0; i <= limit; i++ {
		if binary.BigEndian.Uint32(frame[i:]) == dtsSyncWord {
			start = i
			break
		}
	}
	if start < 0 {
		return h, fmt.Errorf("dts: core sync word not found")
	}
	// SYNC(32) + FTYPE(1) + SHORT(5) + CPF(1) + NBLKS(7) + FSIZE(14) +
	// AMODE(6) + SFREQ(4) + RATE(5) = 75 bits.
	head := frame[start:]
	if len(head) < 10 {
		return h, fmt.Errorf("dts: core header truncated (%d bytes)", len(head))
	}
	bits := &dtsBitReader{buf: head, pos: 32}
	bits.skip(1 + 5 + 1) // frame type, samples deficit, CRC present
	blocks := bits.get(7) + 1
	frameSize := bits.get(14) + 1
	amode := bits.get(6)
	sfreq := bits.get(4)
	rate := bits.get(5)
	if bits.err {
		return h, fmt.Errorf("dts: core header truncated")
	}
	if frameSize < 96 {
		return h, fmt.Errorf("dts: frame size %d is below the 96-byte minimum", frameSize)
	}
	sampleRate := dtsSampleRates[sfreq]
	if sampleRate == 0 {
		return h, fmt.Errorf("dts: reserved sampling frequency code %d", sfreq)
	}
	channels := dtsAModeChannels[amode&0xF]
	if amode&0x10 != 0 {
		channels++
	}
	return DTSCoreHeader{
		SampleRate: sampleRate,
		Channels:   channels,
		FrameSize:  frameSize,
		BitRate:    dtsBitRates[rate],
		Samples:    blocks * 32,
	}, nil
}

// dtsBitReader reads MSB-first fields from a header. It is deliberately tiny:
// the header is at most 10 bytes and every read is bounds-checked through
// pos/len before use.
type dtsBitReader struct {
	buf []byte
	pos int
	err bool
}

func (r *dtsBitReader) get(n int) uint32 {
	var v uint32
	for i := 0; i < n; i++ {
		if r.pos >= len(r.buf)*8 {
			r.err = true
			return 0
		}
		v = v<<1 | uint32((r.buf[r.pos/8]>>(7-uint(r.pos%8)))&1)
		r.pos++
	}
	return v
}

func (r *dtsBitReader) skip(n int) {
	if r.pos+n > len(r.buf)*8 {
		r.err = true
		return
	}
	r.pos += n
}
