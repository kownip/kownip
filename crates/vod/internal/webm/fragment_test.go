package webm

import (
	"bytes"
	"encoding/binary"
	"testing"

	"github.com/kownip/vod/internal/media"
)

// synthFrames builds n synthetic frames with distinct sizes so block order
// and payload routing can be checked exactly.
func synthFrames(n int, dur uint32) []media.Frame {
	frames := make([]media.Frame, n)
	var off uint64
	for i := range frames {
		frames[i] = media.Frame{
			Offset:   off,
			Size:     uint32(100 + i),
			KeyFrame: uint32(boolToInt(i == 0)),
			Duration: dur,
			PTSDelay: 0,
		}
		off += uint64(frames[i].Size)
	}
	return frames
}

func boolToInt(b bool) int {
	if b {
		return 1
	}
	return 0
}

// blobSource serves the synthetic payloads: frame i's bytes are all 0x40+i,
// so a misrouted payload is visible.
func blobSource(frames []media.Frame) func(f *media.Frame) ([]byte, error) {
	base := make([]byte, 0, 4096)
	for i := range frames {
		for j := uint32(0); j < frames[i].Size; j++ {
			base = append(base, byte(0x40+i))
		}
	}
	return func(f *media.Frame) ([]byte, error) {
		return base[f.Offset : f.Offset+uint64(f.Size)], nil
	}
}

// The concatenated blocks must carry exactly the requested frames in
// order: re-walk the Cluster, split each SimpleBlock into header+payload,
// and compare payloads and timecodes against the table.
func TestFragmentFrameCoverage(t *testing.T) {
	frames := synthFrames(5, 3000)
	track := vp9TestTrack()
	body, err := AssembleFragment(FragmentParams{
		Track: track, Frames: frames, FirstDTS: 360000, Timescale: 90000,
		Read: blobSource(frames),
	})
	if err != nil {
		t.Fatalf("AssembleFragment: %v", err)
	}
	// Cluster ID + minimal size + Timecode element, then the blocks.
	pos := 0
	if !bytes.Equal(body[pos:pos+4], []byte{0x1f, 0x43, 0xb6, 0x75}) {
		t.Fatalf("no Cluster ID: %x", body[:8])
	}
	pos += 4
	sizeLen := vintLen(body[pos])
	pos += sizeLen
	if !bytes.Equal(body[pos:pos+1], []byte{0xe7}) {
		t.Fatalf("no Cluster Timecode: %x", body[pos:pos+4])
	}
	pos++
	if body[pos] != 0x82 || !bytes.Equal(body[pos+1:pos+3], []byte{0x0f, 0xa0}) {
		t.Fatalf("cluster timecode != 4000: %x", body[pos:pos+3])
	}
	pos += 3

	var relDTS uint64
	// Rescale rounding (round-half-up, rescale_time): 3000-tick frames land
	// on 0,33,67,100,133 ms — the same values the C's macro produces, and
	// the source of the 2970/3060-tick readout on the verifier side.
	wantTCs := []int16{0, 33, 67, 100, 133}
	for i := range frames {
		if !bytes.Equal(body[pos:pos+1], []byte{0xa3}) {
			t.Fatalf("frame %d: no SimpleBlock ID: %x", i, body[pos:pos+4])
		}
		pos++
		n := vintLen(body[pos])
		// Declared block size must equal 4 header bytes + payload.
		var declared uint64
		marker := byte(0xFF >> n)
		declared = uint64(body[pos] & marker)
		for k := 1; k < n; k++ {
			declared = declared<<8 | uint64(body[pos+k])
		}
		pos += n
		if declared != uint64(4+frames[i].Size) {
			t.Errorf("frame %d: block size %d, want %d", i, declared, 4+frames[i].Size)
		}
		if body[pos] != 0x81 {
			t.Errorf("frame %d: track byte %x, want 81", i, body[pos])
		}
		tc := int16(binary.BigEndian.Uint16(body[pos+1 : pos+3]))
		if tc != wantTCs[i] {
			t.Errorf("frame %d: timecode %d, want %d", i, tc, wantTCs[i])
		}
		wantFlag := byte(0x00)
		if i == 0 {
			wantFlag = 0x80
		}
		if body[pos+3] != wantFlag {
			t.Errorf("frame %d: flags %x, want %x", i, body[pos+3], wantFlag)
		}
		pos += 4
		payload := body[pos : pos+int(frames[i].Size)]
		for _, b := range payload {
			if b != byte(0x40+i) {
				t.Fatalf("frame %d: payload byte %x, want %x (misrouted)", i, b, 0x40+i)
			}
		}
		pos += int(frames[i].Size)
		relDTS += uint64(frames[i].Duration)
	}
	if pos != len(body) {
		t.Errorf("%d trailing bytes after last block (len %d)", len(body)-pos, len(body))
	}
}

// Audio blocks always carry the key bit (the C's state->key_frame init for
// audio, mkv_builder.c:528), even for non-key table entries.
func TestFragmentAudioAlwaysKey(t *testing.T) {
	frames := synthFrames(3, 1800)
	for i := range frames {
		frames[i].KeyFrame = 0
	}
	track := media.Track{MediaInfo: *opusTestMediaInfo()}
	body, err := AssembleFragment(FragmentParams{
		Track: track, Frames: frames, FirstDTS: 0, Timescale: 90000,
		Read: blobSource(frames),
	})
	if err != nil {
		t.Fatalf("AssembleFragment: %v", err)
	}
	// Skip Cluster header (ID + size) + Timecode (e7 81 00).
	pos := 4 + vintLen(body[4]) + 3
	for i := range frames {
		pos++                     // A3
		pos += vintLen(body[pos]) // size
		pos++                     // track
		pos += 2                  // timecode
		if body[pos] != 0x80 {
			t.Errorf("audio frame %d: flags %x, want 80", i, body[pos])
		}
		pos++ // flags
		pos += int(frames[i].Size)
	}
}

// The first video block of a segment-1 fragment must reproduce the
// reference's measured bytes: a3 71 9d 81 00 00 80 for a 12697-byte
// key frame at relative timecode 0.
func TestFirstBlockMatchesReference(t *testing.T) {
	h := simpleBlockHeader(12697, 0, true)
	if !bytes.Equal(h, []byte{0xa3, 0x71, 0x9d, 0x81, 0x00, 0x00, 0x80}) {
		t.Errorf("block header = %x, want a3719d8100008 0", h)
	}
}

// An empty selection emits a timecode-only Cluster (the C's
// frame_headers_size == 0 case), never an error.
func TestFragmentEmptySelection(t *testing.T) {
	body, err := AssembleFragment(FragmentParams{
		Track: vp9TestTrack(), Frames: nil, FirstDTS: 1080000, Timescale: 90000,
		Read: blobSource(nil),
	})
	if err != nil {
		t.Fatalf("AssembleFragment: %v", err)
	}
	// e7 82 2e e0 = Timecode 12000.
	want := []byte{0x1f, 0x43, 0xb6, 0x75, 0x84, 0xe7, 0x82, 0x2e, 0xe0}
	if !bytes.Equal(body, want) {
		t.Errorf("empty cluster = %x, want %x", body, want)
	}
}

// Cluster timecode follows the C: rescale(firstDTS + first delay) to ms.
func TestClusterTimecodeFormula(t *testing.T) {
	if got := clusterTimecode(360000, 0, 90000); got != 4000 {
		t.Errorf("clusterTimecode(360000,0) = %d, want 4000", got)
	}
	if got := clusterTimecode(0, 0, 90000); got != 0 {
		t.Errorf("clusterTimecode(0,0) = %d, want 0", got)
	}
	// 1080000 ticks = 12000 ms (tail segment base).
	if got := clusterTimecode(1080000, 0, 90000); got != 12000 {
		t.Errorf("clusterTimecode(1080000,0) = %d, want 12000", got)
	}
}

func vintLen(first byte) int {
	n := 0
	mask := byte(0x80)
	for first&mask == 0 {
		n++
		mask >>= 1
	}
	return n + 1
}
