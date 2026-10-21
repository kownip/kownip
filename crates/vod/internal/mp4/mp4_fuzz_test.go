package mp4

import (
	"errors"
	"testing"

	"github.com/kownip/vod/internal/media"
)

// FuzzMP4 fuzzes the whole-file MP4 parse (identify -> metadata probe loop
// -> ParseMetadata -> ReadFrames) with Go native fuzzing.
//
// Seeds (testdata/fuzz/FuzzMP4/): a ftyp+moov-only slice of tiny_3s.mp4
// (parses fully without media data: offsets are never dereferenced at parse
// time), the ftyp+moov head of avc_aac_faststart.mp4, and a truncation that
// exercises the moov probe loop.
//
// Containment argument (why no OOM / no hang, for any input):
//
//	stts: initial_alloc_size is either <= 128 or a sample_count bounded by
//	  the validator (8 bytes of payload per entry: validateStts), so the
//	  frame-slice preallocation is linear in the input length.
//	stsz/stco/stsc/ctts: no allocation beyond the stts table; every loop is
//	  bounded by validated entry counts.
//	moov probe loop: at most 8 iterations (ParseFile), each serving a
//	  bounded slice.
//
// Assertions: the parse either succeeds or fails with a DOCUMENTED class —
// ErrBadData (VOD_BAD_DATA -> 404), ErrFragmented (moof input, 501-class
// rejection), or media.ErrNotThisFormat (identification miss -> 404). Any
// other error (an unwrapped fmt.Errorf, an index panic) fails the fuzz run.
// On success the frame table itself must respect the limits: no sample over
// MAX_FRAME_SIZE, no track over MAX_TRACK_COUNT.
func FuzzMP4(f *testing.F) {
	f.Fuzz(func(t *testing.T, data []byte) {
		// 64k frame budget, not the 1M default: the worst case is a
		// ~65k-iteration emit loop, which keeps execs/sec healthy. The
		// exact-boundary guard is pinned separately by
		// TestFrameCountLimit; the checked code path is identical.
		tracks, err := ParseFile(data, ParseOptions{
			MaxFrameCount: 1 << 16,
			MaxFramesSize: 1 << 60,
		})
		if err != nil {
			if errors.Is(err, ErrBadData) || errors.Is(err, ErrFragmented) ||
				errors.Is(err, media.ErrNotThisFormat) {
				return
			}
			t.Fatalf("undocumented error class: %v", err)
		}
		if len(tracks.Tracks) > media.MaxTrackCount {
			t.Fatalf("%d tracks exceed MAX_TRACK_COUNT", len(tracks.Tracks))
		}
		for _, tr := range tracks.Tracks {
			for i := range tr.Frames {
				if media.FrameSizeExceeded(tr.Frames[i].Size) {
					t.Fatalf("track %d frame %d size %d exceeds MAX_FRAME_SIZE",
						tr.Index, i, tr.Frames[i].Size)
				}
			}
		}
	})
}
