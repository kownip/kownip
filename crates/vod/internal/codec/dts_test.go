package codec

// Tests for the DTS core frame header parser. Task A3: ffmpeg's Matroska
// muxer writes no CodecPrivate for A_DTS, so the MKV reader derives the audio
// parameters (sample rate, channels, frame size, bit rate) from the first core
// frame. The header layout and both lookup tables are pinned here against
// frames produced by ffmpeg's dca encoder.

import (
	"encoding/binary"
	"testing"
)

// dtsTestHeader builds the first 10 bytes of a DTS core frame header. The
// field order matches ETSI TS 102 114 §5.3.1: SYNC(32), FTYPE(1), SHORT(5),
// CPF(1), NBLKS(7), FSIZE(14), AMODE(6), SFREQ(4), RATE(5).
func dtsTestHeader(sfreq, rate, amode, nblks, frameSize uint32) []byte {
	out := make([]byte, 10)
	binary.BigEndian.PutUint32(out, 0x7ffe8001)
	bits := []struct {
		v uint32
		n int
	}{
		{0, 1},         // frame type: normal
		{31, 5},        // samples deficit
		{0, 1},         // CRC present
		{nblks - 1, 7}, // sample blocks - 1
		{frameSize - 1, 14},
		{amode, 6},
		{sfreq, 4},
		{rate, 5},
	}
	pos := 32 // bits
	for _, f := range bits {
		for i := f.n - 1; i >= 0; i-- {
			if f.v&(1<<uint(i)) != 0 {
				out[pos/8] |= 1 << uint(7-pos%8)
			}
			pos++
		}
	}
	return out
}

func TestParseDTSCoreHeader(t *testing.T) {
	for _, tc := range []struct {
		name     string
		sfreq    uint32
		rate     uint32
		amode    uint32
		wantRate uint32
		wantCh   uint16
		wantBR   uint32
	}{
		{"8k mono", 1, 0, 0, 8000, 1, 32000},
		{"16k", 2, 7, 0, 16000, 1, 224000},
		{"32k", 3, 10, 2, 32000, 2, 384000},
		{"11.025k", 6, 1, 0, 11025, 1, 56000},
		{"22.05k", 7, 5, 2, 22050, 2, 128000},
		{"44.1k", 8, 12, 2, 44100, 2, 512000},
		{"88.2k", 11, 15, 2, 88200, 2, 768000},
		{"176.4k", 12, 15, 2, 176400, 2, 768000},
		{"48k stereo (ffmpeg dca)", 13, 15, 2, 48000, 2, 768000},
		{"96k", 14, 15, 2, 96000, 2, 768000},
		{"192k", 15, 15, 2, 192000, 2, 768000},
		{"48k 5.1 + LFE", 13, 15, 0x10 | 9, 48000, 6, 768000},
	} {
		t.Run(tc.name, func(t *testing.T) {
			frame := dtsTestHeader(tc.sfreq, tc.rate, tc.amode, 16, 1024)
			frame = append(frame, make([]byte, 1024-len(frame))...)
			h, err := ParseDTSCoreHeader(frame)
			if err != nil {
				t.Fatalf("ParseDTSCoreHeader: %v", err)
			}
			if h.SampleRate != tc.wantRate {
				t.Errorf("sample rate = %d, want %d", h.SampleRate, tc.wantRate)
			}
			if h.Channels != tc.wantCh {
				t.Errorf("channels = %d, want %d", h.Channels, tc.wantCh)
			}
			if h.BitRate != tc.wantBR {
				t.Errorf("bit rate = %d, want %d", h.BitRate, tc.wantBR)
			}
			if h.FrameSize != 1024 {
				t.Errorf("frame size = %d, want 1024", h.FrameSize)
			}
			if h.Samples != 512 {
				t.Errorf("samples = %d, want 512 (16 blocks x 32)", h.Samples)
			}
		})
	}
}

// TestParseDTSCoreHeaderOpenRates pins the non-CBR rate indices: open bit
// rate, VBR and lossless have no number to report.
func TestParseDTSCoreHeaderOpenRates(t *testing.T) {
	for _, rate := range []uint32{29, 30, 31} {
		frame := dtsTestHeader(13, rate, 2, 16, 1024)
		h, err := ParseDTSCoreHeader(frame)
		if err != nil {
			t.Fatalf("rate index %d: %v", rate, err)
		}
		if h.BitRate != 0 {
			t.Errorf("rate index %d: bit rate = %d, want 0", rate, h.BitRate)
		}
	}
}

// TestParseDTSCoreHeaderPadding finds the sync word after leading stuffing
// (some muxers prepend garbage inside the block payload).
func TestParseDTSCoreHeaderPadding(t *testing.T) {
	frame := append([]byte{0xde, 0xad, 0xbe, 0xef}, dtsTestHeader(13, 15, 2, 16, 1024)...)
	h, err := ParseDTSCoreHeader(frame)
	if err != nil {
		t.Fatalf("ParseDTSCoreHeader: %v", err)
	}
	if h.SampleRate != 48000 || h.Channels != 2 {
		t.Errorf("got %d Hz %d ch, want 48000/2", h.SampleRate, h.Channels)
	}
}

func TestParseDTSCoreHeaderErrors(t *testing.T) {
	good := dtsTestHeader(13, 15, 2, 16, 1024)
	for _, tc := range []struct {
		name  string
		frame []byte
	}{
		{"empty", nil},
		{"short", good[:9]},
		{"bad sync", append([]byte{0x7f, 0xfe, 0x80, 0x00}, good[4:]...)},
		{"reserved sfreq 0", dtsTestHeader(0, 15, 2, 16, 1024)},
		{"reserved sfreq 4", dtsTestHeader(4, 15, 2, 16, 1024)},
		{"reserved sfreq 5", dtsTestHeader(5, 15, 2, 16, 1024)},
		{"reserved sfreq 9", dtsTestHeader(9, 15, 2, 16, 1024)},
		{"reserved sfreq 10", dtsTestHeader(10, 15, 2, 16, 1024)},
		{"frame size below minimum", dtsTestHeader(13, 15, 2, 1, 95)},
		{"no sync word", make([]byte, 32)},
	} {
		t.Run(tc.name, func(t *testing.T) {
			if _, err := ParseDTSCoreHeader(tc.frame); err == nil {
				t.Fatal("ParseDTSCoreHeader succeeded, want an error")
			}
		})
	}
}
