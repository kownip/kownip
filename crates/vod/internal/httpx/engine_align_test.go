package httpx

import (
	"testing"

	"github.com/kownip/vod/internal/media"
	"github.com/kownip/vod/internal/source"
)

// Synthetic video track: 24 fps (3750 ticks at 90 kHz), key frame every
// kfEvery frames, n frames total.
func alignTestVideoTrack(n, kfEvery int) media.Track {
	frames := make([]media.Frame, n)
	var total uint64
	for i := range frames {
		frames[i] = media.Frame{Duration: 3750}
		if i%kfEvery == 0 {
			frames[i].KeyFrame = 1
		}
		total += 3750
	}
	return media.Track{
		MediaInfo: media.MediaInfo{
			MediaType: media.MediaTypeVideo,
			Timescale: 90000,
		},
		Frames:              frames,
		TotalFramesDuration: total,
	}
}

func alignTestEngine(t *testing.T) *Engine {
	t.Helper()
	e, err := NewEngine(source.DirSource{Root: t.TempDir()}, 4000)
	if err != nil {
		t.Fatal(err)
	}
	return e
}

func TestKeyFrameGridNilWithoutVideo(t *testing.T) {
	if d, _ := keyFrameGrid(nil); d != nil {
		t.Errorf("nil asset: got %v", d)
	}
	audio := media.Track{MediaInfo: media.MediaInfo{MediaType: media.MediaTypeAudio, Timescale: 48000}}
	if d, _ := keyFrameGrid(&Asset{Tracks: []media.Track{audio}}); d != nil {
		t.Errorf("audio-only: got %v", d)
	}
	// A single key frame cannot bound any interval.
	one := alignTestVideoTrack(96, 96)
	if d, _ := keyFrameGrid(&Asset{Tracks: []media.Track{one}}); d != nil {
		t.Errorf("single key frame: got %v", d)
	}
}

func TestAlignedGridOnNominalKeyframes(t *testing.T) {
	// Key frames every 96 frames = 4000 ms: the aligned grid must equal the
	// nominal one, so corpus fixtures (1 s GOPs on 4 s boundaries) are
	// byte-identical either way.
	v := alignTestVideoTrack(288, 96)
	asset := &Asset{Tracks: []media.Track{v}}
	d, off := keyFrameGrid(asset)
	if off != 0 {
		t.Errorf("first offset = %d, want 0", off)
	}
	if len(d) != 3 || d[0] != 4000 || d[1] != 4000 || d[2] != 4000 {
		t.Errorf("durations = %v, want [4000 4000 4000]", d)
	}

	e := alignTestEngine(t)
	got, err := e.ManifestDurationsForTracksAligned(asset, []media.Track{v})
	if err != nil {
		t.Fatal(err)
	}
	want, err := e.ManifestDurationsForTracks([]media.Track{v})
	if err != nil {
		t.Fatal(err)
	}
	gs, ge := got.Expand()
	ws, we := want.Expand()
	if len(gs) != len(ws) {
		t.Fatalf("aligned %d segments, nominal %d", len(gs), len(ws))
	}
	for i := range gs {
		if gs[i] != ws[i] || ge[i] != we[i] {
			t.Errorf("seg %d: aligned [%d,%d) != nominal [%d,%d)", i, gs[i], ge[i], ws[i], we[i])
		}
	}
	for i := uint32(0); i < 3; i++ {
		a, b, ok := e.SegmentRangeAligned(asset, 12000, i)
		c, d2, ok2 := e.SegmentRange(12000, i)
		if !ok || !ok2 || a != c || b != d2 {
			t.Errorf("seg %d: aligned (%d,%d,%v) != nominal (%d,%d,%v)", i, a, b, ok, c, d2, ok2)
		}
	}
}

func TestAlignedGridSnapsToKeyframes(t *testing.T) {
	// Key frames every 72 frames = 3000 ms over 12 s of media: the 4000 ms
	// nominal boundaries snap forward to 6000 and 9000.
	v := alignTestVideoTrack(288, 72)
	asset := &Asset{Tracks: []media.Track{v}}
	d, off := keyFrameGrid(asset)
	if off != 0 {
		t.Errorf("first offset = %d, want 0", off)
	}
	if len(d) != 4 || d[0] != 3000 || d[1] != 3000 || d[2] != 3000 || d[3] != 3000 {
		t.Fatalf("durations = %v, want 4x3000", d)
	}

	e := alignTestEngine(t)
	got, err := e.ManifestDurationsForTracksAligned(asset, []media.Track{v})
	if err != nil {
		t.Fatal(err)
	}
	starts, ends := got.Expand()
	wantStarts := []uint64{0, 6000, 9000}
	wantEnds := []uint64{6000, 9000, 12000}
	if len(starts) != len(wantStarts) {
		t.Fatalf("segments = %v-%v, want %v-%v", starts, ends, wantStarts, wantEnds)
	}
	for i := range wantStarts {
		if starts[i] != wantStarts[i] || ends[i] != wantEnds[i] {
			t.Errorf("seg %d = [%d,%d), want [%d,%d)", i, starts[i], ends[i], wantStarts[i], wantEnds[i])
		}
	}

	// Segment windows agree with the manifest, and every window starts on
	// a key frame.
	keyTimes := map[uint64]bool{0: true, 3000: true, 6000: true, 9000: true}
	for i := uint32(0); i < 3; i++ {
		a, b, ok := e.SegmentRangeAligned(asset, 12000, i)
		if !ok {
			t.Fatalf("seg %d: no range", i)
		}
		if a != wantStarts[i] || b != wantEnds[i] {
			t.Errorf("seg %d range = [%d,%d), want [%d,%d)", i, a, b, wantStarts[i], wantEnds[i])
		}
		if !keyTimes[a] {
			t.Errorf("seg %d starts at %d, not a key frame", i, a)
		}
	}
	if _, _, ok := e.SegmentRangeAligned(asset, 12000, 3); ok {
		t.Errorf("seg 3 past the end must 404")
	}
}

func TestAlignedSeqNilWithoutKeyframes(t *testing.T) {
	audio := media.Track{MediaInfo: media.MediaInfo{MediaType: media.MediaTypeAudio, Timescale: 48000}}
	seq := alignedSeq(&Asset{Tracks: []media.Track{audio}})
	if seq.KeyFrameDurations != nil || seq.FirstKeyFrameOffset != 0 {
		t.Errorf("audio-only seq = %+v, want zero", seq)
	}
}
