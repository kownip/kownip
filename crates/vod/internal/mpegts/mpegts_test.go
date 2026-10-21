// Unit tests for the MPEG-TS muxer: every vector below was measured from the
// live reference (:8001, avc_aac.mp4 seg-1-v1-a1.ts unless noted) and the
// test fails on any byte drift. These pin the port sites, not the algorithm:
// PAT/PMT literals + CRC, PTS/DTS/PCR encodings, the ADTS header, and the
// Annex-B transform shape.
package mpegts

import (
	"bytes"
	"testing"

	"github.com/kownip/vod/internal/codec"
	"github.com/kownip/vod/internal/media"
)

// TestPATPacket pins pat_packet (mpegts_encoder_filter.c:50) + CC OR-ing
// (init_streams, :417): seg index 0.
func TestPATPacket(t *testing.T) {
	streams := []Stream{
		{MediaType: media.MediaTypeVideo, PID: 0x100, SID: 0xE0, Type: StreamTypeAVC},
		{MediaType: media.MediaTypeAudio, PID: 0x101, SID: 0xC0, Type: StreamTypeAAC},
		{MediaType: media.MediaTypeNone, PID: 0x102, SID: 0xBD, Type: StreamTypeID3},
	}
	hdr := patPMTHeader(streams, 0)
	pat := hdr[:PacketSize]
	want := []byte{
		0x47, 0x40, 0x00, 0x10, 0x00,
		0x00, 0xb0, 0x0d, 0x00, 0x01, 0xc1, 0x00, 0x00,
		0x00, 0x01, 0xef, 0xff,
		0x36, 0x90, 0xe2, 0x3d,
	}
	if !bytes.Equal(pat[:len(want)], want) {
		t.Fatalf("PAT head = %x, want %x", pat[:len(want)], want)
	}
	for i, b := range pat[len(want):] {
		if b != 0xff {
			t.Fatalf("PAT pad byte %d = %#02x, want 0xff", len(want)+i, b)
		}
	}
	// Segment continuity: CC = segment_index & 0x0F.
	hdr3 := patPMTHeader(streams, 3)
	if hdr3[3]&0x0f != 3 || hdr3[PacketSize+3]&0x0f != 3 {
		t.Fatalf("PAT/PMT CC = %#02x/%#02x, want 3/3", hdr3[3]&0x0f, hdr3[PacketSize+3]&0x0f)
	}
}

// TestPMTPacket pins the full PMT packet for AVC+AAC+ID3: the 34-byte prefix,
// the three entries with patched PIDs, section length 0x3c and CRC 22bb5b1a.
func TestPMTPacket(t *testing.T) {
	streams := []Stream{
		{MediaType: media.MediaTypeVideo, PID: 0x100, SID: 0xE0, Type: StreamTypeAVC},
		{MediaType: media.MediaTypeAudio, PID: 0x101, SID: 0xC0, Type: StreamTypeAAC},
		{MediaType: media.MediaTypeNone, PID: 0x102, SID: 0xBD, Type: StreamTypeID3},
	}
	hdr := patPMTHeader(streams, 0)
	pmt := hdr[PacketSize:]
	want := []byte{
		0x47, 0x4f, 0xff, 0x10,
		0x00, 0x02, 0xb0, 0x3c, 0x00, 0x01, 0xc1, 0x00, 0x00,
		0xe1, 0x00, 0xf0, 0x11,
		0x25, 0x0f, 0xff, 0xff, 0x49, 0x44, 0x33, 0x20, 0xff, 0x49,
		0x44, 0x33, 0x20, 0x00, 0x1f, 0x00, 0x01,
		0x1b, 0xe1, 0x00, 0xf0, 0x00,
		0x0f, 0xe1, 0x01, 0xf0, 0x00,
		0x15, 0xe1, 0x02, 0xf0, 0x0f, 0x26, 0x0d, 0xff, 0xff, 0x49,
		0x44, 0x33, 0x20, 0xff, 0x49, 0x44, 0x33, 0x20, 0x00, 0x0f,
		0x22, 0xbb, 0x5b, 0x1a,
	}
	if !bytes.Equal(pmt[:len(want)], want) {
		t.Fatalf("PMT = %x, want %x", pmt[:len(want)], want)
	}
	for i, b := range pmt[len(want):] {
		if b != 0xff {
			t.Fatalf("PMT pad byte %d = %#02x, want 0xff", len(want)+i, b)
		}
	}
}

// TestTimestampEncodings pins writePTS/writePCR: audio PTS(9090) (flags
// 0x80, fb 2) = 21000147 05, video PTS(9090) (flags 0xC0, fb 3) starts 0x31,
// DTS(9090) (fb 1) = 11000147 05, PCR(4590) = 000008f77e00.
func TestTimestampEncodings(t *testing.T) {
	if got := writePTS(nil, 2, 9090); !bytes.Equal(got, []byte{0x21, 0x00, 0x01, 0x47, 0x05}) {
		t.Fatalf("PTS(9090) = %x", got)
	}
	if got := writePTS(nil, 1, 9090); !bytes.Equal(got, []byte{0x11, 0x00, 0x01, 0x47, 0x05}) {
		t.Fatalf("DTS(9090) = %x", got)
	}
	if got := writePCR(nil, 4590); !bytes.Equal(got, []byte{0x00, 0x00, 0x08, 0xf7, 0x7e, 0x00}) {
		t.Fatalf("PCR(4590) = %x", got)
	}
}

// TestADTSHeader pins BuildADTSHeader for the first AAC frame of
// avc_aac.mp4 (ASC object 2/sr-idx 3/chan 2, total length 295):
// fff14c8024fffc.
func TestADTSHeader(t *testing.T) {
	cfg := &codec.MP4AConfig{ObjectType: 2, SampleRateIndex: 3, ChannelConfig: 2}
	got := codec.BuildADTSHeader(nil, cfg, 295)
	want := []byte{0xff, 0xf1, 0x4c, 0x80, 0x24, 0xff, 0xfc}
	if !bytes.Equal(got, want) {
		t.Fatalf("ADTS = %x, want %x", got, want)
	}
}

// TestAnnexBSingleNAL pins the transform shape on a synthetic frame: AUD,
// 4-byte marker on the first (only) NAL, no pad for a single NAL.
func TestAnnexBSingleNAL(t *testing.T) {
	// Minimal avcC: 4-byte length, one 4-byte SPS, one 2-byte PPS.
	avcc := []byte{0x01, 0x42, 0xc0, 0x1e, 0xff, 0xe1, 0x00, 0x04, 0x67, 0x42, 0xc0, 0x1e, 0x01, 0x00, 0x02, 0x68, 0xce}
	a, err := newAnnexB(&media.MediaInfo{CodecID: media.CodecAVC, ExtraData: avcc})
	if err != nil {
		t.Fatal(err)
	}
	frame := []byte{0x00, 0x00, 0x00, 0x03, 0x65, 0x11, 0x22}
	got, err := a.transform(frame, false)
	if err != nil {
		t.Fatal(err)
	}
	want := []byte{
		0x00, 0x00, 0x00, 0x01, 0x09, 0xf0, // AUD
		0x00, 0x00, 0x00, 0x01, 0x65, 0x11, 0x22, // NAL
	}
	if !bytes.Equal(got, want) {
		t.Fatalf("annexb = %x, want %x", got, want)
	}
	// Key frame inlines the flattened setup after the AUD.
	got, err = a.transform(frame, true)
	if err != nil {
		t.Fatal(err)
	}
	want = []byte{
		0x00, 0x00, 0x00, 0x01, 0x09, 0xf0,
		0x00, 0x00, 0x00, 0x01, 0x67, 0x42, 0xc0, 0x1e,
		0x00, 0x00, 0x00, 0x01, 0x68, 0xce,
		0x00, 0x00, 0x00, 0x01, 0x65, 0x11, 0x22,
	}
	if !bytes.Equal(got, want) {
		t.Fatalf("annexb key = %x, want %x", got, want)
	}
}

// TestAssignStreams pins PID/SID/stream-type assignment: video 0x100/0xE0,
// audio 0x101/0xC0, trailing ID3 0x102/0xBD (measured PMT).
func TestAssignStreams(t *testing.T) {
	tracks := []media.Track{
		{MediaInfo: media.MediaInfo{MediaType: media.MediaTypeVideo, CodecID: media.CodecAVC}},
		{MediaInfo: media.MediaInfo{MediaType: media.MediaTypeAudio, CodecID: media.CodecAAC}},
	}
	got := AssignStreams(tracks)
	want := []Stream{
		{MediaType: media.MediaTypeVideo, PID: 0x100, SID: 0xE0, Type: 0x1b},
		{MediaType: media.MediaTypeAudio, PID: 0x101, SID: 0xC0, Type: 0x0f},
		{MediaType: media.MediaTypeNone, PID: 0x102, SID: 0xBD, Type: 0x15},
	}
	if len(got) != len(want) {
		t.Fatalf("streams = %v", got)
	}
	for i := range want {
		if got[i] != want[i] {
			t.Fatalf("stream %d = %+v, want %+v", i, got[i], want[i])
		}
	}
}
