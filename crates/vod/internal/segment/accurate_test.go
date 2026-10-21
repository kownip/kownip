package segment

// Accurate-mode gate: single-clip synthetic frame tables (the only case
// where the C does not fall back to estimate, vod/segmenter.c:1823) across
// 3 duration configs × align on/off × 3 policies × 2 key patterns = 36
// cells, plus the estimate/accurate cross-checks and the documented
// manifest/fragment disagreement.

import (
	"testing"

	"github.com/kownip/vod/internal/media"
)

const accurateTotalMillis = 34500

// synthFrames builds n frames of frameDur ticks; every keyEvery-th frame
// (from 0) is a key frame. keyEvery <= 1 marks every frame.
func synthFrames(n int, frameDur uint32, keyEvery int) []media.Frame {
	frames := make([]media.Frame, n)
	for i := range frames {
		frames[i] = media.Frame{Duration: frameDur, Size: 1000}
		if keyEvery <= 1 || i%keyEvery == 0 {
			frames[i].KeyFrame = 1
		}
	}
	return frames
}

// synthVideo is 34.5 s of 2 fps video at timescale 1000 (500-tick frames);
// pattern B keys every 6th frame (3 s GOP grid).
func synthVideo(pattern string) AccurateTrack {
	keyEvery := 1
	if pattern == "gop" {
		keyEvery = 6
	}
	return AccurateTrack{
		MediaType:      media.MediaTypeVideo,
		Timescale:      1000,
		DurationMillis: accurateTotalMillis,
		Duration:       accurateTotalMillis,
		Frames:         synthFrames(69, 500, keyEvery),
	}
}

// TestMatrixAccurate covers the full single-clip accurate cross-product.
func TestMatrixAccurate(t *testing.T) {
	policies := []CountPolicy{CountLastShort, CountLastLong, CountLastRounded}
	policyNames := []string{"short", "long", "rounded"}
	cells := 0
	for _, dk := range []struct {
		key       string
		segDur    uint64
		bootstrap bool
	}{{"sd10", 9000, false}, {"sd3", 3000, false}, {"bs", 0, true}} {
		for _, align := range []bool{false, true} {
			for pi, policy := range policies {
				for _, pattern := range []string{"allkey", "gop"} {
					cell := "acc/" + dk.key + "/align=" + boolName(align) +
						"/" + policyNames[pi] + "/" + pattern
					conf := matrixConf(dk.segDur, dk.bootstrap, align, policy, DurationsAccurate)
					track := synthVideo(pattern)
					res, err := AccurateSegmentDurations(conf, [][]AccurateTrack{{track}}, media.MediaTypeNone, false, false)
					if err != nil {
						t.Errorf("%s: err = %v", cell, err)
						continue
					}
					cells++
					if !align {
						// Exact policy count (no alignment ⇒ no zero tail).
						if want := conf.SegmentCount(accurateTotalMillis); res.SegmentCount != want {
							t.Errorf("%s: count = %d, want %d", cell, res.SegmentCount, want)
						}
						starts, ends := assertTiling(t, cell, res, accurateTotalMillis, res.SegmentCount, false)
						// Unaligned accurate must equal unaligned estimate
						// on the same timeline (both walk nominal
						// boundaries; timescale 1000 rescales exactly).
						ec := matrixConf(dk.segDur, dk.bootstrap, false, policy, DurationsEstimate)
						want, err := EstimateForSet(ec, media.ClipTiming{}, false, 0, SequenceInfo{}, accurateTotalMillis)
						if err != nil {
							t.Errorf("%s: estimate err = %v", cell, err)
							continue
						}
						ws, we := want.Expand()
						if !equalU64(starts, ws) || !equalU64(ends, we) {
							t.Errorf("%s: accurate %v != estimate %v", cell, starts, ws)
						}
					} else {
						if want := conf.SegmentCount(accurateTotalMillis); res.SegmentCount > want {
							t.Errorf("%s: aligned count %d exceeds %d", cell, res.SegmentCount, want)
						}
						starts, ends := assertTiling(t, cell, res, accurateTotalMillis, res.SegmentCount, true)
						// Every emitted boundary sits on a key frame.
						keys := map[uint64]bool{0: true}
						for i, f := range track.Frames {
							if f.KeyFrame != 0 {
								keys[uint64(i)*500] = true
							}
						}
						for i := 1; i < len(starts); i++ {
							if !keys[starts[i]] && starts[i] != accurateTotalMillis {
								t.Errorf("%s: seg %d start %d not a key frame", cell, i, starts[i])
							}
						}
						// All-key pattern: alignment is the identity.
						if pattern == "allkey" {
							uc := matrixConf(dk.segDur, dk.bootstrap, false, policy, DurationsAccurate)
							un, err := AccurateSegmentDurations(uc, [][]AccurateTrack{{track}}, media.MediaTypeNone, false, false)
							if err != nil {
								t.Errorf("%s: unaligned err = %v", cell, err)
								continue
							}
							us, ue := un.Expand()
							if !equalU64(starts, us) || !equalU64(ends, ue) {
								t.Errorf("%s: aligned all-key != unaligned", cell)
							}
						}
					}
				}
			}
		}
	}
	t.Logf("accurate cells covered: %d", cells)
	if cells != 36 {
		t.Errorf("covered %d accurate cells, want 36", cells)
	}
}

func TestAccurateFallbacks(t *testing.T) {
	conf := matrixConf(9000, false, false, CountLastShort, DurationsAccurate)
	track := synthVideo("gop")

	// A set that still carries a clip timeline falls back to estimate
	// (vod/segmenter.c:1823-1833).
	if _, err := AccurateSegmentDurations(conf, [][]AccurateTrack{{track}}, media.MediaTypeNone, true, false); err != ErrFallbackEstimate {
		t.Errorf("timing present: err = %v, want ErrFallbackEstimate", err)
	}
	// Audio that needs filtering falls back to estimate.
	audio := AccurateTrack{MediaType: media.MediaTypeAudio, Timescale: 1000, DurationMillis: 34500, Duration: 34500}
	if _, err := AccurateSegmentDurations(conf, [][]AccurateTrack{{audio}}, media.MediaTypeNone, false, true); err != ErrFallbackEstimate {
		t.Errorf("audio filtering: err = %v, want ErrFallbackEstimate", err)
	}
	// A subtitle main track falls back to estimate.
	sub := AccurateTrack{MediaType: media.MediaTypeSubtitle, Timescale: 1000, DurationMillis: 34500, Duration: 34500}
	if _, err := AccurateSegmentDurations(conf, [][]AccurateTrack{{sub}}, media.MediaTypeNone, false, false); err != ErrFallbackEstimate {
		t.Errorf("subtitle main: err = %v, want ErrFallbackEstimate", err)
	}
	// No tracks at all is an error, not a fallback.
	if _, err := AccurateSegmentDurations(conf, nil, media.MediaTypeNone, false, false); err == nil {
		t.Error("no tracks accepted, want error")
	}
}

func TestBoundaryIterator(t *testing.T) {
	conf := matrixConf(0, true, false, CountLastShort, DurationsEstimate)
	it := newBoundaryIterator(conf, 6)
	var got []uint64
	for {
		b := it.next()
		if b == 0xFFFFFFFF {
			break
		}
		got = append(got, b)
	}
	// Bootstrap ends, then nominal boundaries past the bootstrap total.
	want := []uint64{1000, 4000, 9000, 19000, 29000}
	if !equalU64(got, want) {
		t.Errorf("boundaries = %v, want %v", got, want)
	}
	it = newBoundaryIterator(conf, 6)
	it.skip(3)
	if got := it.next(); got != 19000 {
		t.Errorf("after skip(3): next = %d, want 19000", got)
	}
}

// TestEstimateAlignManifestMismatch pins the reference's documented
// inconsistency (README vod_align_segments_to_key_frames; CONTEXT.md §9 M1
// step 3): with align_to_key_frames on and estimated durations, the
// manifest reports GOP-array-snapped durations that disagree with the
// frame-built fragments whenever the key_frame_durations array does not
// match the actual frame keys. Here the GOP array claims a 5 s grid while
// the frames key on a 9 s grid: the manifest advertises 10 s segments
// while the fragments are 9 s. This test asserts the disagreement; the
// accurate mode exists precisely for this case.
func TestEstimateAlignManifestMismatch(t *testing.T) {
	conf := matrixConf(9000, false, true, CountLastShort, DurationsEstimate)

	// GOP array on a 5 s grid over a 27 s timeline.
	seq := SequenceInfo{KeyFrameDurations: []uint32{5000, 5000, 5000, 5000, 5000, 2000}}
	timing := media.ClipTiming{
		Durations: []uint32{27000}, Times: []uint64{0}, OriginalTimes: []uint64{0},
		SegmentBaseTime: media.SegmentBaseTimeRelative, TotalDuration: 27000, FirstTime: 0,
	}
	est, err := EstimateForSet(conf, timing, false, 0, seq, 0)
	if err != nil {
		t.Fatalf("estimate err = %v", err)
	}
	es, ee := est.Expand()
	if len(es) != 3 || ee[0]-es[0] != 10000 {
		t.Fatalf("estimate spans = %v/%v, want first duration 10000", es, ee)
	}

	// Frames keying on the 9 s grid.
	frames := make([]media.Frame, 27)
	for i := range frames {
		frames[i] = media.Frame{Duration: 1000, Size: 100}
		if i%9 == 0 {
			frames[i].KeyFrame = 1
		}
	}
	track := AccurateTrack{
		MediaType: media.MediaTypeVideo, Timescale: 1000,
		DurationMillis: 27000, Duration: 27000, Frames: frames,
	}
	acc, err := AccurateSegmentDurations(conf, [][]AccurateTrack{{track}}, media.MediaTypeNone, false, false)
	if err != nil {
		t.Fatalf("accurate err = %v", err)
	}
	as, ae := acc.Expand()
	if len(as) != 3 || ae[0]-as[0] != 9000 {
		t.Fatalf("accurate spans = %v/%v, want first duration 9000", as, ae)
	}

	// The manifest (estimate) and the fragments (accurate) disagree — and
	// the unaligned pair agrees, proving alignment is the trigger.
	if ee[0]-es[0] == ae[0]-as[0] {
		t.Error("expected manifest/fragment disagreement, durations agree")
	}
	t.Logf("manifest first segment %d ms vs fragment %d ms", ee[0]-es[0], ae[0]-as[0])

	uc := matrixConf(9000, false, false, CountLastShort, DurationsEstimate)
	estU, _ := EstimateForSet(uc, timing, false, 0, SequenceInfo{}, 27000)
	accU, _ := AccurateSegmentDurations(uc, [][]AccurateTrack{{track}}, media.MediaTypeNone, false, false)
	us, ue := estU.Expand()
	xs, xe := accU.Expand()
	if !equalU64(us, xs) || !equalU64(ue, xe) {
		t.Error("unaligned estimate/accurate disagree, want agreement")
	}
}

// TestSampledAxes documents the reference-matrix axes that do not enter
// the segmenter: the 6 protocol labels select manifest writers, and csmi
// selects tracks. One cell run under every label must produce identical
// segment counts and spans.
func TestSampledAxes(t *testing.T) {
	protocols := []string{"hls", "hds", "mss", "dash-stl", "dash-st", "dash-sl"}
	timing, seq := vodTiming(true)
	var refStarts, refEnds []uint64
	var refCount uint32
	for _, p := range protocols {
		conf := matrixConf(9000, false, true, CountLastShort, DurationsEstimate)
		_ = p // the label selects no segmenter input
		res, err := EstimateForSet(conf, timing, false, 0, seq, 0)
		if err != nil {
			t.Fatalf("%s: %v", p, err)
		}
		s, e := res.Expand()
		if refStarts == nil {
			refStarts, refEnds, refCount = s, e, res.SegmentCount
			continue
		}
		if res.SegmentCount != refCount || !equalU64(s, refStarts) || !equalU64(e, refEnds) {
			t.Errorf("protocol %s output differs", p)
		}
	}
	for _, csmi := range []bool{false, true} {
		_ = csmi // track selection, not timeline arithmetic
		conf := matrixConf(9000, false, true, CountLastShort, DurationsEstimate)
		res, err := EstimateForSet(conf, timing, false, 0, seq, 0)
		if err != nil {
			t.Fatal(err)
		}
		s, e := res.Expand()
		if res.SegmentCount != refCount || !equalU64(s, refStarts) || !equalU64(e, refEnds) {
			t.Errorf("csmi=%v output differs", csmi)
		}
	}
}

// TestLiveConfigErrors covers the combinations the reference matrix
// excludes by construction: bootstrap segments and non-short policies are
// rejected for live (vod/segmenter.c:912-925).
func TestLiveConfigErrors(t *testing.T) {
	timing, seq := vodTiming(false)
	_ = seq
	bs := matrixConf(0, true, false, CountLastShort, DurationsEstimate)
	if _, _, _, err := LiveWindowStartEnd(bs, &timing, 30000, false, false, nil, liveNowMillis); err != ErrBadMapping {
		t.Errorf("bootstrap+live: err = %v, want ErrBadMapping", err)
	}
	long := matrixConf(9000, false, false, CountLastLong, DurationsEstimate)
	if _, _, _, err := LiveWindowStartEnd(long, &timing, 30000, false, false, nil, liveNowMillis); err != ErrBadMapping {
		t.Errorf("last_long+live: err = %v, want ErrBadMapping", err)
	}
}
