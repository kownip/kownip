package webm

import (
	"bytes"
	"testing"

	"github.com/kownip/vod/internal/ebml"
)

// VInt size boundaries, porting ebml_num_size (vod/mkv/mkv_builder.c:132):
// size n covers [2^(7(n-1))-1, 2^(7n)-2]. The +1 reserves all-ones.
func TestNumSizeBoundaries(t *testing.T) {
	cases := []struct {
		num  uint64
		want int
	}{
		{0, 1}, {126, 1}, {127, 2}, // 2^7-2 = 126
		{128, 2}, {16382, 2}, {16383, 3}, // 2^14-2
		{16384, 3}, {2097150, 3}, {2097151, 4}, // 2^21-2
		{0xFFFFFFFFFFFFFE, 8}, // 2^56-2, the largest encodable value
		// 2^56-1 is the all-ones marker: numSize returns 9, exactly like
		// the C (no cap in ebml_num_size); callers must never pass it.
		{0xFFFFFFFFFFFFFF, 9},
	}
	for _, c := range cases {
		if got := numSize(c.num); got != c.want {
			t.Errorf("numSize(%d) = %d, want %d", c.num, got, c.want)
		}
	}
	// The reference's own cluster size must take 3 bytes (measured live:
	// fragment-1-v1 size vint is 22 a7 eb).
	if got := numSize(174059); got != 3 {
		t.Errorf("numSize(174059) = %d, want 3", got)
	}
}

// appendNum must reproduce the reference's measured encodings byte for byte.
func TestAppendNumMeasured(t *testing.T) {
	// SimpleBlock payload 12701 -> 71 9d (first bytes of every reference
	// video block: a3 71 9d 81 00 00 80).
	got := appendNum(nil, 12701, 0)
	if !bytes.Equal(got, []byte{0x71, 0x9d}) {
		t.Errorf("appendNum(12701) = %x, want 719d", got)
	}
	// Cluster payload 174059 -> 22 a7 eb (reference fragment header).
	got = appendNum(nil, 174059, 0)
	if !bytes.Equal(got, []byte{0x22, 0xa7, 0xeb}) {
		t.Errorf("appendNum(174059) = %x, want 22a7eb", got)
	}
	// uint payload: 1000000 (TimecodeScale) -> 83 0f 42 40: the 0x83
	// length prefix doubles as the element's data-size VInt (length 1,
	// value 3), exactly as the C's ebml_write_uint does.
	got = appendUint(nil, 1000000)
	if !bytes.Equal(got, []byte{0x83, 0x0f, 0x42, 0x40}) {
		t.Errorf("appendUint(1000000) = %x, want 830f4240", got)
	}
	// Zero takes one payload byte (the C's size-1 loop still emits).
	if got := appendUint(nil, 0); !bytes.Equal(got, []byte{0x81, 0x00}) {
		t.Errorf("appendUint(0) = %x, want 8100", got)
	}
}

// Unknown-size Segment must read back as "to end of scope" through the
// project's own EBML reader (internal/ebml, port of ebml.c): this is the
// encoding deviation D-W1, and the reader is the independent check that it
// is well-formed.
func TestUnknownSegmentSizeRoundTrip(t *testing.T) {
	buf := appendID(nil, idSegment)
	buf = append(buf, unknownSize8...)
	buf = append(buf, 0xEC, 0x80) // a zero-length Void, then EOF
	c := &ebml.Cursor{Buf: buf, Pos: 0, End: len(buf)}
	id, _, err := c.ReadID()
	if err != nil || id != idSegment {
		t.Fatalf("ReadID = %x, %v; want Segment", id, err)
	}
	size, err := c.ReadSize(false)
	if err != nil {
		t.Fatalf("ReadSize: %v", err)
	}
	if size != uint64(len(buf)-len(unknownSize8)-4) {
		t.Errorf("unknown size consumed %d bytes, want rest of scope", size)
	}
	if !ebml.IsUnknownSize(0xFFFFFFFFFFFFFF, 8) {
		t.Error("IsUnknownSize(8-byte all-ones) = false")
	}
	// A known 8-byte size must NOT report unknown (the C's encoding).
	if ebml.IsUnknownSize(130, 8) {
		t.Error("IsUnknownSize(130, 8) = true")
	}
}

// TrackUID pins the little-endian md5 construction against a live
// reference value: :8001 serves init-v1-x3.webm for vp9_opus.mp4 with
// TrackUID 15845598497813521265 (parsed 2026-10-20). The nginx r->uri is
// the path, so the md5 input is the path below.
func TestTrackUIDMatchesReference(t *testing.T) {
	const uri = "/local/dash/content/vp9_opus.mp4/init-v1-x3.webm"
	const want = uint64(15845598497813521265)
	if got := TrackUIDFromURI(uri); got != want {
		t.Errorf("TrackUIDFromURI(%q) = %d, want %d", uri, got, want)
	}
	// Deterministic per URI, distinct per string.
	if TrackUIDFromURI(uri) != TrackUIDFromURI(uri) {
		t.Error("TrackUID not deterministic")
	}
	if TrackUIDFromURI(uri+"/x") == want {
		t.Error("TrackUID ignores URI content")
	}
}

// The rebuilt OpusHead must equal the corpus file's own CodecPrivate for
// the fixture values (channels 1, rate 48000, delay 6500000ns = 312
// samples pre-skip): magic + 01 + 01 + 0x0138 LE + 48000 LE + gain + map.
func TestOpusPrivateRebuild(t *testing.T) {
	info := opusTestMediaInfo()
	got := opusPrivate(info)
	want := []byte{
		'O', 'p', 'u', 's', 'H', 'e', 'a', 'd',
		0x01, 0x01, 0x38, 0x01, 0x80, 0xbb, 0x00, 0x00, 0x00, 0x00, 0x00,
	}
	if !bytes.Equal(got, want) {
		t.Errorf("opusPrivate = %x, want %x", got, want)
	}
	// A valid served OpusHead passes through verbatim.
	info.ExtraData = append([]byte(nil), want...)
	if got := opusPrivate(info); !bytes.Equal(got, want) {
		t.Errorf("opusPrivate verbatim = %x, want %x", got, want)
	}
}
