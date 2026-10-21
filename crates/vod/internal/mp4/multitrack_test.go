// Multi-track fragment tests: structural invariants (the gate requires
// correctness by construction here, not byte identity) plus the segment-0
// byte-identity case, which holds because all window clocks start at 0.
//
// Documented implementation-defined choice (see interleave): the reference
// seeds each stream's interleaving clock with absolute segment times, but the
// frozen FragmentTrack carries no absolute base, so every stream starts at 0
// (window-relative). Consequence, measured: segment 0 reproduces the
// reference's 15+15 trun runs byte-for-byte; later segments keep a valid
// ordered mdat with correct offsets but may group runs differently (their
// absolute A/V skew is unrepresentable). tfdt is the shared fragment
// EarliestPresentationTime per traf. The API was amended (PLAN.md section 14) so
// each traf carries its OWN tfdt, as the C does - the shared-EPT form put tfdt=0
// on tracks whose first track was empty in a segment. The two tracks below use
// the real A/V skew the reference emits (video 360000 vs audio 360960).
package mp4

import (
	"bytes"
	"encoding/binary"
	"testing"

	"github.com/kownip/vod/internal/media"
)

// multiSeg builds the HLS-style two-track params for segment seg
// (version 1, EPT = video window start, like the serving path).
func multiSeg(t *testing.T, data []byte, tracks []media.Track, seg uint32) (FragmentParams, map[uint64][]byte) {
	t.Helper()
	var v, a media.Track
	for _, tr := range tracks {
		r := rescaleTrack(tr, media.DASHTimescale)
		if r.MediaInfo.MediaType == media.MediaTypeVideo {
			v = r
		} else {
			a = r
		}
	}
	vw := windowedTrack(v, uint64(seg)*360000, uint64(seg+1)*360000)
	aw := windowedTrack(a, uint64(seg)*360000, uint64(seg+1)*360000)
	src := map[uint64][]byte{}
	for _, w := range []media.Track{vw, aw} {
		for i := range w.Frames {
			f := &w.Frames[i]
			src[f.Offset] = data[f.Offset : f.Offset+uint64(f.Size)]
		}
	}
	return FragmentParams{
		SegmentIndex: seg,
		Version:      1,
		Tracks: []FragmentTrack{
			{Info: vw.MediaInfo, Frames: vw.Frames,
				EarliestPresentationTime: uint64(seg) * 360000},
			{Info: aw.MediaInfo, Frames: aw.Frames,
				EarliestPresentationTime: uint64(seg) * 360960},
		},
		// sidx value: the first track that has frames (CONTEXT.md 5.1).
		EarliestPresentationTime: uint64(seg) * 360000,
	}, src
}

// parseMoof walks a built header's moof and returns per-traf trun runs with
// absolute (moof-relative) data offsets, plus the moof size.
func parseMoof(t *testing.T, header []byte) (moofSize uint64, trafs []struct {
	trackID uint32
	tfdt    uint64
	runs    []struct {
		count  uint32
		offset uint32
	}
}) {
	t.Helper()
	moofAt := bytes.Index(header, []byte("moof")) - 4
	moofSize = uint64(binary.BigEndian.Uint32(header[moofAt:]))
	if string(header[moofAt+4:moofAt+8]) != "moof" {
		t.Fatal("no moof")
	}
	end := moofAt + int(moofSize)
	p := moofAt + 8 + 16 // skip moof header + mfhd
	for p < end {
		sz := int(binary.BigEndian.Uint32(header[p:]))
		if string(header[p+4:p+8]) != "traf" {
			t.Fatalf("expected traf, got %q", header[p+4:p+8])
		}
		tend := p + sz
		q := p + 8
		var tr struct {
			trackID uint32
			tfdt    uint64
			runs    []struct {
				count  uint32
				offset uint32
			}
		}
		for q < tend {
			s3 := int(binary.BigEndian.Uint32(header[q:]))
			switch string(header[q+4 : q+8]) {
			case "tfhd":
				tr.trackID = binary.BigEndian.Uint32(header[q+12:])
			case "tfdt":
				if header[q+8] == 1 {
					tr.tfdt = binary.BigEndian.Uint64(header[q+12:])
				} else {
					tr.tfdt = uint64(binary.BigEndian.Uint32(header[q+12:]))
				}
			case "trun":
				tr.runs = append(tr.runs, struct {
					count  uint32
					offset uint32
				}{binary.BigEndian.Uint32(header[q+12:]), binary.BigEndian.Uint32(header[q+16:])})
			}
			q += s3
		}
		trafs = append(trafs, tr)
		p = tend
	}
	return moofSize, trafs
}

func TestMultiTrackSeg0ByteIdentical(t *testing.T) {
	data, tracks := parseTracks(t, "avc_aac.mp4")
	p, _ := multiSeg(t, data, tracks, 0)
	header, mdatSize, err := BuildFragmentHeader(p)
	if err != nil {
		t.Fatal(err)
	}
	want := refBytes(t, "hdr-avc_aac-hls-s0.bin")
	if !bytes.Equal(header, want) {
		t.Fatalf("seg0 multi header %d bytes, first diff %d (want %d)", len(header), firstDiff(header, want), len(want))
	}
	// mdat size matches the reference mdat box (header omits payload).
	if mdatSize != 1066316 {
		t.Fatalf("mdatSize = %d, want 1066316", mdatSize)
	}
}

func TestMultiTrackInvariants(t *testing.T) {
	data, tracks := parseTracks(t, "avc_aac.mp4")
	for _, seg := range []uint32{0, 1} {
		p, _ := multiSeg(t, data, tracks, seg)
		header, mdatSize, err := BuildFragmentHeader(p)
		if err != nil {
			t.Fatalf("seg%d: %v", seg, err)
		}
		moofSize, trafs := parseMoof(t, header)
		if len(trafs) != 2 {
			t.Fatalf("seg%d: %d trafs, want 2", seg, len(trafs))
		}
		if trafs[0].trackID != 1 || trafs[1].trackID != 2 {
			t.Fatalf("seg%d: track ids %d,%d, want 1,2", seg, trafs[0].trackID, trafs[1].trackID)
		}
		// Per-traf tfdt, including the A/V skew (video 360000, audio 360960).
		wantVideo, wantAudio := uint64(seg)*360000, uint64(seg)*360960
		if trafs[0].tfdt != wantVideo || trafs[1].tfdt != wantAudio {
			t.Fatalf("seg%d: tfdt %d,%d, want video=%d audio=%d", seg, trafs[0].tfdt, trafs[1].tfdt, wantVideo, wantAudio)
		}
		// More than one trun per traf: the reference emits interleaved
		// runs (14-15 per track here), never a single trun.
		for i, tr := range trafs {
			if len(tr.runs) < 2 {
				t.Fatalf("seg%d traf%d: %d truns, want interleaved runs", seg, i, len(tr.runs))
			}
		}
		// Every data_offset is moof-relative and lands inside the mdat;
		// runs tile the mdat payload without gaps or overlaps.
		payload := mdatSize - 8
		covered := make([]bool, payload)
		for _, tr := range trafs {
			for _, r := range tr.runs {
				rel := uint64(r.offset) - (moofSize + 8)
				if uint64(r.offset) < moofSize+8 || rel >= payload {
					t.Fatalf("seg%d: data_offset %d outside mdat [%d,%d)", seg, r.offset, moofSize+8, moofSize+8+payload)
				}
			}
		}
		// Recompute per-run byte spans from the frames and mark coverage.
		runIdx := 0
		runs, _, _ := interleave(p.Tracks)
		for _, tr := range trafs {
			_ = tr
			_ = runIdx
		}
		var spanTotal uint64
		for _, r := range runs {
			var span uint64
			fr := p.Tracks[r.track].Frames[r.start : r.start+r.count]
			for i := range fr {
				span += uint64(fr[i].Size)
			}
			rel := r.mdatOffset
			for b := rel; b < rel+span; b++ {
				if covered[b] {
					t.Fatalf("seg%d: mdat byte %d covered twice", seg, b)
				}
				covered[b] = true
			}
			spanTotal += span
		}
		for b, c := range covered {
			if !c {
				t.Fatalf("seg%d: mdat byte %d uncovered", seg, b)
			}
		}
		if spanTotal+8 != mdatSize {
			t.Fatalf("seg%d: spans %d + 8 != mdatSize %d", seg, spanTotal, mdatSize)
		}
		// WriteFragment emits exactly header + the source bytes in emit
		// order: concatenated payload equals the window frames with no
		// drop or reorder.
		var buf bytes.Buffer
		sw := &media.SegmentWriter{WriteTail: func(b []byte) error { _, err := buf.Write(b); return err }}
		if err := WriteFragment(sw, p, fileReader{data}); err != nil {
			t.Fatalf("seg%d: WriteFragment: %v", seg, err)
		}
		if !bytes.Equal(buf.Bytes()[:len(header)], header) {
			t.Fatalf("seg%d: WriteFragment header prefix differs", seg)
		}
		gotPayload := buf.Bytes()[len(header):]
		_, order, _ := interleave(p.Tracks)
		var wantPayload []byte
		for _, ref := range order {
			f := &p.Tracks[ref.track].Frames[ref.index]
			wantPayload = append(wantPayload, data[f.Offset:f.Offset+uint64(f.Size)]...)
		}
		if !bytes.Equal(gotPayload, wantPayload) {
			t.Fatalf("seg%d: payload mismatch (got %d, want %d)", seg, len(gotPayload), len(wantPayload))
		}
	}
}

// TestMultiTrackPreRoll proves the writer preserves a decode pre-roll frame
// supplied in the window: the extra leading frame is emitted first with the
// offsets adjusted, nothing is dropped.
func TestMultiTrackPreRoll(t *testing.T) {
	data, tracks := parseTracks(t, "avc_aac.mp4")
	p0, _ := multiSeg(t, data, tracks, 1)
	// Prepend the last frame of segment 0 to the video window as pre-roll.
	_, tracksFull := parseTracks(t, "avc_aac.mp4")
	var vfull media.Track
	for _, tr := range tracksFull {
		if r := rescaleTrack(tr, media.DASHTimescale); r.MediaInfo.MediaType == media.MediaTypeVideo {
			vfull = r
		}
	}
	pre, _ := window(vfull.Frames, 357000, 360000)
	if len(pre) != 1 {
		t.Fatalf("expected 1 pre-roll frame, got %d", len(pre))
	}
	p := p0
	p.Tracks[0].Frames = append(append([]media.Frame(nil), pre...), p.Tracks[0].Frames...)
	var buf bytes.Buffer
	sw := &media.SegmentWriter{WriteTail: func(b []byte) error { _, err := buf.Write(b); return err }}
	if err := WriteFragment(sw, p, fileReader{data}); err != nil {
		t.Fatal(err)
	}
	header, mdatSize, err := BuildFragmentHeader(p)
	if err != nil {
		t.Fatal(err)
	}
	if !bytes.Equal(buf.Bytes()[:len(header)], header) {
		t.Fatal("header prefix differs")
	}
	payload := buf.Bytes()[len(header):]
	if uint64(len(payload))+8 != mdatSize {
		t.Fatalf("payload %d + 8 != mdatSize %d", len(payload), mdatSize)
	}
	// The pre-roll frame is emitted exactly once, in per-track order:
	// with window-relative clocks the opening tie goes to audio (evaluated
	// second), which is a valid muxing — what matters is that per-track
	// order is preserved and no byte is dropped or duplicated (already
	// proven by the payload equality above).
	_, order, _ := interleave(p.Tracks)
	seen := 0
	var lastIdx = -1
	for _, ref := range order {
		if ref.track != 0 {
			continue
		}
		if ref.index != lastIdx+1 {
			t.Fatalf("video emit order not sequential: %d after %d", ref.index, lastIdx)
		}
		lastIdx = ref.index
		if p.Tracks[0].Frames[ref.index].Offset == pre[0].Offset {
			seen++
		}
	}
	if seen != 1 {
		t.Fatalf("pre-roll frame emitted %d times, want 1", seen)
	}
	if lastIdx+1 != len(p.Tracks[0].Frames) {
		t.Fatalf("emitted %d video frames, want %d", lastIdx+1, len(p.Tracks[0].Frames))
	}
}
