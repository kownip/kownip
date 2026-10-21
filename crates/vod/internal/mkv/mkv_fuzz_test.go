package mkv

import (
	"errors"
	"testing"

	"github.com/kownip/vod/internal/ebml"
	"github.com/kownip/vod/internal/media"
)

// FuzzMKV fuzzes the whole-file Matroska parse (layout -> metadata parts ->
// ParseMetadata -> Cues-selected window -> cluster walk) with Go native
// fuzzing.
//
// Seeds (testdata/fuzz/FuzzMKV/): an 8KB head of avc_aac.mkv (EBML header,
// Segment, SeekHead, section starts) and a 64KB head (first clusters).
//
// Containment argument (why no OOM / no hang, for any input):
//
//	layout/sections: section payloads are slices of the input (sectionData
//	  rejects unknown sizes and caps at the reader's size limit); the only
//	  copies are section-sized.
//	cues: one small struct per CueTrackPositions row, linear in input.
//	clusters: the walk advances the cursor past every element
//	  (ParseElement always consumes id+size+payload); the GOP array is
//	  capped at 600 entries (maxGOPFrames) and laces at 256 per block.
//	frame tables: one Frame per lace, each consuming >= 0 payload bytes but
//	  bounded in count by the input length (a zero-size lace still advances
//	  the lace loop, which is bounded by the lace count).
//
// Assertions: success or a DOCUMENTED class — mkv.ErrBadData /
// ebml.ErrBadData (VOD_BAD_DATA -> 404) or mkv.ErrBadRequest
// (VOD_BAD_REQUEST -> 400). Anything else fails the run. On success every
// frame must index inside the file: Offset is an absolute file position
// since C1 stage 2 (the C's buffer index, mkv_format.c:1836, is rebased at
// parse time), so Offset+Size past the input end is a memory-safety bug,
// not a loose end. The retained window covers [readOffset, ...) and every
// frame must additionally fall inside it.
func FuzzMKV(f *testing.F) {
	f.Fuzz(func(t *testing.T, data []byte) {
		p := fullParams()
		p.MaxFrameCount = media.DefaultMaxFrameCount
		tracks, md, err := ParseAll(data, p)
		if err != nil {
			if errors.Is(err, ErrBadData) || errors.Is(err, ErrBadRequest) ||
				errors.Is(err, ebml.ErrBadData) {
				return
			}
			t.Fatalf("undocumented error class: %v", err)
		}
		win := md.FrameData()
		for _, tr := range tracks {
			for i := range tr.Frames {
				fr := &tr.Frames[i]
				if media.FrameSizeExceeded(fr.Size) {
					t.Fatalf("track %d frame %d size %d exceeds MAX_FRAME_SIZE",
						tr.Index, i, fr.Size)
				}
				if fr.Offset+uint64(fr.Size) > uint64(len(data)) {
					t.Fatalf("track %d frame %d [%d,+%d) escapes input of %d",
						tr.Index, i, fr.Offset, fr.Size, len(data))
				}
				if fr.Offset < md.readOffset || fr.Offset+uint64(fr.Size) > md.readOffset+uint64(len(win)) {
					t.Fatalf("track %d frame %d [%d,+%d) escapes window [%d,+%d)",
						tr.Index, i, fr.Offset, fr.Size, md.readOffset, len(win))
				}
			}
		}
	})
}
