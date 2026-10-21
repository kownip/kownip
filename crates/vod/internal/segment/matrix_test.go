package segment

// The reference's own config matrix, transcribed from
// reference/nginx-vod-module/test/segmenter_test.py (confMatrix and
// jsonMatrix) plus test/segmenter_test_backend.php (media-set builder,
// including the pseudo-random keyFrameDurations generator ported below).
//
// The full reference matrix is 14,448 URL cells (432 conf combinations ×
// the filtered json/live combinations: 12,288 live + 432 vod + 1,728
// playlist, counted with a py3 port of getTestUrls). Most of those axes do
// not enter the segmenter at all:
//
//   - protocol (hls/hds/mss/dash-stl/dash-st/dash-sl) selects a manifest
//     writer, never a segmenter input → sampled once per direction.
//   - csmi (consistentSequenceMediaInfo) selects tracks, never timeline
//     arithmetic → sampled once.
//   - durations mode accurate on any multi-clip set falls back to estimate
//     inside the C (vod/segmenter.c:1823) → pinned via ErrFallbackEstimate.
//
// What IS covered, cell by cell, with segment counts and per-segment
// start/end offsets asserted (never just "no error"):
//   - estimate: 3 timelines (vod 1-clip, playlist continuous 3-clip,
//     playlist discontinuous 3-clip) × 3 duration configs (9000, 3000,
//     bootstrap 1000/3000/5000 over 10000) × align on/off × kf on/off ×
//     3 count policies = 108 cells.
//   - accurate: single-clip synthetic frame tables × 3 duration configs ×
//     align on/off × 3 policies × 2 key patterns = 36 cells.
//   - live: 32 timings (disc no/yes/gap × window 0/30s × sbt no/yes ×
//     pet past/future × ici yes/no, minus the sbt+multiclip combos the
//     reference matrix itself excludes as "gap too small") × 2 segment
//     durations × align on/off × kf on/off = 256 cells.
//   - error paths the reference matrix excludes by construction:
//     bootstrap+live and non-short-policy+live (both BAD_MAPPING).

import (
	"testing"

	"github.com/kownip/vod/internal/media"
)

// phpRandom ports the Random class in
// reference/nginx-vod-module/test/segmenter_test_backend.php:3-20.
// PHP integers are 64-bit; every operation here stays positive and small,
// so Go % matches PHP % exactly.
type phpRandom struct {
	seed int
}

func newPHPRandom(s int) *phpRandom {
	r := &phpRandom{}
	if s < 0 {
		s = -s
	}
	r.seed = s%9999999 + 1
	r.num(0, 1)
	return r
}

func (r *phpRandom) num(min, max int) int {
	r.seed = (r.seed * 125) % 2796203
	return r.seed%(max-min+1) + min
}

// kfClip ports one entry of getSourceClips()
// (segmenter_test_backend.php:44-78): firstKeyFrameOffset plus the
// keyFrameDurations array, whose running sum stays within the clip.
type kfClip struct {
	firstKeyFrameOffset int
	durations           []uint32
}

func genKFClip(limit uint32) kfClip {
	r := newPHPRandom(0)
	curPos := r.num(0, 1000)
	clip := kfClip{firstKeyFrameOffset: curPos}
	for {
		d := r.num(500, 4000)
		curPos += d
		if curPos > int(limit) {
			break
		}
		clip.durations = append(clip.durations, uint32(d))
	}
	return clip
}

func TestPHPRandomGenerator(t *testing.T) {
	// Pinned output of the ported generator: the constructor consumes
	// num(0,1) first, so the first observed draw is the second PRNG step.
	r := newPHPRandom(0)
	if got := r.num(0, 1000); got != 610 {
		t.Errorf("first num(0,1000) = %d, want 610", got)
	}
	// Full first clip for the 34469 ms fixture.
	clip := genKFClip(34469)
	if clip.firstKeyFrameOffset != 610 {
		t.Errorf("firstKeyFrameOffset = %d, want 610", clip.firstKeyFrameOffset)
	}
	if len(clip.durations) == 0 {
		t.Fatal("no key frame durations generated")
	}
	// The running sum must stay within the clip, and every duration in range.
	sum := clip.firstKeyFrameOffset
	for _, d := range clip.durations {
		if d < 500 || d > 4000 {
			t.Errorf("kf duration %d out of [500,4000]", d)
		}
		sum += int(d)
	}
	if sum > 34469 {
		t.Errorf("kf span %d exceeds clip 34469", sum)
	}
	t.Logf("clip0: offset=%d count=%d span=%d first=%v",
		clip.firstKeyFrameOffset, len(clip.durations), sum, clip.durations[:4])
}

// backendDurations ports segmenter_test_backend.php:87-91.
var backendDurations = []uint32{34469, 46738, 24936}

const backendGap = 23456

// buildSequenceKF ports media_set_parse_sequence_key_frame_offsets
// (vod/media_set_parser.c:1791+): the sequence-level key_frame_durations is
// the per-clip arrays concatenated with bridge durations between the last
// key frame of one clip and the first key frame of the next, each clip's
// array truncated so its running sum stays within the clip.
func buildSequenceKF(times []uint64, durations []uint32, clips []*kfClip) SequenceInfo {
	var out []uint32
	var firstOffset int64
	var lastKF uint64
	haveFirst := false
	for i, kc := range clips {
		if kc == nil {
			continue
		}
		fkTime := times[i] + uint64(kc.firstKeyFrameOffset)
		limit := int64(times[i]) + int64(durations[i]) - int64(fkTime)
		kept := kc.durations
		var sum int64
		for j, d := range kc.durations {
			if sum+int64(d) > limit {
				kept = kc.durations[:j]
				break
			}
			sum += int64(d)
		}
		if !haveFirst {
			if len(kept) == 0 && (len(kc.durations) == 0 || int64(kc.durations[0]) > limit) {
				continue
			}
			firstOffset = int64(fkTime) - int64(times[0])
			out = append(out, kept...)
			lastKF = fkTime + uint64(sum)
			haveFirst = true
			continue
		}
		if fkTime > lastKF {
			out = append(out, uint32(fkTime-lastKF))
		}
		if len(kept) == 0 && (len(kc.durations) == 0 || int64(kc.durations[0]) > limit) {
			lastKF = fkTime
			continue
		}
		out = append(out, kept...)
		lastKF = fkTime + uint64(sum)
	}
	if !haveFirst {
		return SequenceInfo{}
	}
	return SequenceInfo{
		FirstKeyFrameOffset: firstOffset,
		KeyFrameDurations:   out,
		LastKeyFrameTime:    lastKF,
	}
}

func kfClipsFor(durations []uint32, wantKF bool) []*kfClip {
	if !wantKF {
		out := make([]*kfClip, len(durations))
		return out
	}
	out := make([]*kfClip, len(durations))
	for i, d := range durations {
		kc := genKFClip(d)
		out[i] = &kc
	}
	return out
}

// vodTiming is the backend's 'vod' case: one clip of the first fixture.
func vodTiming(wantKF bool) (media.ClipTiming, SequenceInfo) {
	durations := []uint32{backendDurations[0]}
	times := []uint64{0}
	seq := buildSequenceKF(times, durations, kfClipsFor(durations, wantKF))
	return makeTiming(durations, times, media.SegmentBaseTimeRelative), seq
}

// playlistTiming is the backend's 'playlist' case: all three fixtures.
func playlistTiming(wantKF bool) (media.ClipTiming, SequenceInfo) {
	durations := append([]uint32(nil), backendDurations...)
	times := []uint64{0, uint64(durations[0]), uint64(durations[0] + durations[1])}
	seq := buildSequenceKF(times, durations, kfClipsFor(durations, wantKF))
	return makeTiming(durations, times, media.SegmentBaseTimeRelative), seq
}

func makeTiming(durations []uint32, times []uint64, base uint64) media.ClipTiming {
	var total uint64
	for _, d := range durations {
		total += uint64(d)
	}
	return media.ClipTiming{
		Durations:       append([]uint32(nil), durations...),
		Times:           append([]uint64(nil), times...),
		OriginalTimes:   append([]uint64(nil), times...),
		SegmentBaseTime: base,
		TotalDuration:   total,
		FirstTime:       times[0],
	}
}

// matrixConf builds the segmenter conf for one confMatrix cell. The
// protocol label is accepted and ignored: no protocol directive in the
// reference matrix touches the segmenter (they select manifest writers).
func matrixConf(segDur uint64, bootstrap bool, align bool, policy CountPolicy, mode DurationsMode) *Conf {
	c := DefaultConf()
	c.SegmentDuration = segDur
	if bootstrap {
		c.SegmentDuration = 10000 // 'bs' cells carry no vod_segment_duration: default 10 s
		c.BootstrapDurations = []uint32{1000, 3000, 5000}
	}
	c.Align = align
	c.CountPolicy = policy
	c.DurationsMode = mode
	if err := InitConfig(c); err != nil {
		panic(err)
	}
	return c
}

// assertTiling asserts the per-segment start/end offsets of one durations
// result: count matches, runs expand to exactly count segments, the spans
// are continuous from timeline start to timeline end, and the durations sum
// to the total. allowEmpty permits zero-duration interior items, which the
// reference emits when key-frame alignment collapses a nominal segment
// (vod/segmenter.c:1522, and the README's "empty segments" warning); the
// reference strips them only at the very end of a clip.
func assertTiling(t *testing.T, cell string, res *SegmentDurations, total uint64, wantCount uint32, allowEmpty bool) (starts, ends []uint64) {
	t.Helper()
	if res.SegmentCount != wantCount {
		t.Errorf("%s: segment count = %d, want %d", cell, res.SegmentCount, wantCount)
	}
	starts, ends = res.Expand()
	if uint32(len(starts)) != res.SegmentCount {
		t.Errorf("%s: expanded %d segments, want count %d", cell, len(starts), res.SegmentCount)
	}
	if len(res.Items) == 0 {
		if total != 0 {
			t.Errorf("%s: empty items for total %d", cell, total)
		}
		return starts, ends
	}
	// Run-level tiling: consecutive items are continuous within a clip;
	// a forward jump starts a new clip run (gap timelines) and must be
	// flagged discontinuity, exactly how the estimate emits per-clip runs.
	if res.Items[0].Time != res.StartTime {
		t.Errorf("%s: first item at %d, want start %d", cell, res.Items[0].Time, res.StartTime)
	}
	var sum uint64
	prevEnd := res.Items[0].Time
	for ri, it := range res.Items {
		runDur := it.Duration * uint64(it.RepeatCount)
		if it.Time != prevEnd {
			if it.Time < prevEnd {
				t.Errorf("%s: item %d starts at %d before prev end %d", cell, ri, it.Time, prevEnd)
			} else if ri > 0 && !it.Discontinuity {
				t.Errorf("%s: item %d jumps to %d without discontinuity flag", cell, ri, it.Time)
			}
		}
		if it.Duration == 0 && !allowEmpty {
			t.Errorf("%s: item %d has zero duration", cell, ri)
		}
		sum += runDur
		prevEnd = it.Time + runDur
	}
	if prevEnd != res.EndTime {
		t.Errorf("%s: last end = %d, want %d", cell, prevEnd, res.EndTime)
	}
	if sum != total {
		t.Errorf("%s: durations sum = %d, want total %d", cell, sum, total)
	}
	// Flat continuity holds for gapless timelines; gap timelines are
	// covered per-run above and per-clip by the range cross-checks.
	if len(starts) == 0 {
		return starts, ends
	}
	for i := range starts {
		if ends[i] < starts[i] {
			t.Errorf("%s: seg %d inverted [%d,%d]", cell, i, starts[i], ends[i])
		}
		if ends[i] == starts[i] && !allowEmpty {
			t.Errorf("%s: seg %d empty [%d,%d]", cell, i, starts[i], ends[i])
		}
	}
	return starts, ends
}

func equalU64(a, b []uint64) bool {
	if len(a) != len(b) {
		return false
	}
	for i := range a {
		if a[i] != b[i] {
			return false
		}
	}
	return true
}

// pinnedDurations are hand-simulated from vod/segmenter.c for the
// no-align vod cell: nominal grid boundaries with the last segment
// absorbing the remainder (short/rounded) or the floor remainder (long).
var pinnedVOD = []struct {
	durKey string // sd10 | sd3 | bs
	policy CountPolicy
	durs   []uint64
}{
	{"sd10", CountLastShort, []uint64{9000, 9000, 9000, 7469}},
	{"sd10", CountLastLong, []uint64{9000, 9000, 16469}},
	{"sd10", CountLastRounded, []uint64{9000, 9000, 9000, 7469}},
	{"sd3", CountLastShort, []uint64{3000, 3000, 3000, 3000, 3000, 3000, 3000, 3000, 3000, 3000, 3000, 1469}},
	{"sd3", CountLastLong, []uint64{3000, 3000, 3000, 3000, 3000, 3000, 3000, 3000, 3000, 3000, 4469}},
	{"sd3", CountLastRounded, []uint64{3000, 3000, 3000, 3000, 3000, 3000, 3000, 3000, 3000, 3000, 4469}},
	{"bs", CountLastShort, []uint64{1000, 3000, 5000, 10000, 10000, 5469}},
	{"bs", CountLastLong, []uint64{1000, 3000, 5000, 10000, 15469}},
	{"bs", CountLastRounded, []uint64{1000, 3000, 5000, 10000, 10000, 5469}},
}

func durKeyOf(segDur uint64, bootstrap bool) string {
	if bootstrap {
		return "bs"
	}
	if segDur == 3000 {
		return "sd3"
	}
	return "sd10"
}

// TestMatrixEstimate is the estimate-mode gate: the full cross-product of
// the arithmetic axes (3 timelines × 3 duration configs × align × kf ×
// 3 policies = 108 cells). Every cell asserts the segment count and the
// per-segment start/end offsets.
func TestMatrixEstimate(t *testing.T) {
	timelines := []struct {
		name  string
		disc  bool
		build func(kf bool) (media.ClipTiming, SequenceInfo)
	}{
		{"vod", false, vodTiming},
		{"playlist-cont", false, playlistTiming},
		{"playlist-disc", true, playlistTiming},
	}
	policies := []CountPolicy{CountLastShort, CountLastLong, CountLastRounded}
	policyNames := []string{"short", "long", "rounded"}

	cells := 0
	for _, tl := range timelines {
		for _, dk := range []struct {
			key       string
			segDur    uint64
			bootstrap bool
		}{{"sd10", 9000, false}, {"sd3", 3000, false}, {"bs", 0, true}} {
			for _, align := range []bool{false, true} {
				for _, kf := range []bool{false, true} {
					for pi, policy := range policies {
						cell := tl.name + "/" + dk.key +
							"/align=" + boolName(align) + "/kf=" + boolName(kf) +
							"/" + policyNames[pi]
						timing, seq := tl.build(kf)
						if !align {
							seq.KeyFrameDurations = nil
							seq.FirstKeyFrameOffset = 0
						}
						conf := matrixConf(dk.segDur, dk.bootstrap, align, policy, DurationsEstimate)
						res, err := EstimateForSet(conf, timing, tl.disc, 0, seq, 0)
						if err != nil {
							t.Errorf("%s: err = %v", cell, err)
							continue
						}
						cells++
						wantCount := conf.SegmentCount(timing.TotalDuration)
						if tl.disc {
							wantCount = discTotalCount(conf, timing)
						}
						if align && res.SegmentCount > wantCount {
							t.Errorf("%s: aligned count %d exceeds policy count %d", cell, res.SegmentCount, wantCount)
						}
						effectiveWant := wantCount
						if align && res.SegmentCount < wantCount {
							// Key-frame alignment can only drop the
							// zero-duration tail the reference strips
							// (vod/segmenter.c:1522); prove every missing
							// nominal segment collapses onto the timeline
							// end instead of silently accepting a shortfall.
							for k := res.SegmentCount; k < wantCount; k++ {
								ns, _ := conf.StartEndOffsets(k)
								ctx := &AlignContext{
									Offset:    int64(timing.FirstTime) + seq.FirstKeyFrameOffset,
									Durations: seq.KeyFrameDurations,
								}
								if tl.disc {
									break // per-clip tails checked via ranges below
								}
								if got := AlignToKeyFrames(ctx, int64(ns), int64(timing.TotalDuration)); got != int64(timing.TotalDuration) {
									t.Errorf("%s: missing seg %d snaps to %d, not timeline end %d",
										cell, k, got, timing.TotalDuration)
								}
							}
							effectiveWant = res.SegmentCount
						}
						starts, ends := assertTiling(t, cell, res, timing.TotalDuration, effectiveWant, align)

						// Pinned exact durations for the vod cells.
						if tl.name == "vod" && !align {
							for _, pin := range pinnedVOD {
								if pin.durKey == dk.key && pin.policy == policy {
									var got []uint64
									for i := range starts {
										got = append(got, ends[i]-starts[i])
									}
									if !equalU64(got, pin.durs) {
										t.Errorf("%s: durations = %v, want %v", cell, got, pin.durs)
									}
								}
							}
						}

						// Unaligned cells sit exactly on the nominal grid
						// (no-discontinuity timelines; the discontinuity
						// path restarts numbering per clip and is pinned
						// by the range cross-check below instead).
						if !align && !tl.disc {
							for i := range starts {
								ns, _ := conf.StartEndOffsets(uint32(i))
								if i == len(starts)-1 {
									if ends[i] != timing.TotalDuration {
										t.Errorf("%s: last end = %d, want %d", cell, ends[i], timing.TotalDuration)
									}
								}
								if starts[i] != ns {
									t.Errorf("%s: seg %d start = %d, want nominal %d", cell, i, starts[i], ns)
								}
							}
						} else if align && kf {
							// Aligned boundaries snap forward onto key-frame
							// times and never add segments. Clip starts
							// begin a new numbering run and are exempt.
							clipStarts := map[uint64]bool{}
							for _, ct := range timing.Times {
								clipStarts[ct] = true
							}
							kfSet := kfTimeSet(timing.FirstTime, seq)
							for i := 1; i < len(starts); i++ {
								if starts[i] == ends[i] {
									continue // collapsed by alignment, see above
								}
								if !kfSet[starts[i]] && !clipStarts[starts[i]] {
									t.Errorf("%s: seg %d start %d not a key-frame time", cell, i, starts[i])
								}
							}
						}

						// Cross-check the range path against the durations
						// path for every segment index.
						checkRangesAgainstDurations(t, cell, conf, timing, seq, tl.disc, starts, ends, align)
					}
				}
			}
		}
	}
	t.Logf("estimate cells covered: %d", cells)
	if cells != 108 {
		t.Errorf("covered %d estimate cells, want 108", cells)
	}
}

// discTotalCount is the concatenated per-clip count for the relative-base
// discontinuity path with initial index 0.
func discTotalCount(conf *Conf, timing media.ClipTiming) uint32 {
	var total uint32
	segIdx := uint32(0)
	for _, d := range timing.Durations {
		limit := conf.SegmentCount(conf.StartOffset(segIdx) + uint64(d))
		if limit <= segIdx {
			limit = segIdx + 1
		}
		total += limit - segIdx
		segIdx = limit
	}
	return total
}

// kfTimeSet returns the set of key-frame times implied by the sequence
// array: first_time + first_key_frame_offset + prefix sums.
func kfTimeSet(firstTime uint64, seq SequenceInfo) map[uint64]bool {
	set := map[uint64]bool{}
	acc := int64(firstTime) + seq.FirstKeyFrameOffset
	set[uint64(acc)] = true
	for _, d := range seq.KeyFrameDurations {
		acc += int64(d)
		set[uint64(acc)] = true
	}
	return set
}

// checkRangesAgainstDurations runs the range variant for every segment
// index and requires its span to equal the expanded durations span.
func checkRangesAgainstDurations(t *testing.T, cell string, conf *Conf, timing media.ClipTiming, seq SequenceInfo, disc bool, starts, ends []uint64, align bool) {
	t.Helper()
	if disc {
		// Per-clip tiling: collect each clip's segment spans.
		perClip := map[uint32][][2]uint64{}
		for i := range starts {
			p := &ClipRangesParams{
				Conf: conf, Timing: timing,
				SegmentIndex: uint32(i), AllowLastSegment: true,
				FirstKeyFrameOffset: seq.FirstKeyFrameOffset,
				KeyFrameDurations:   seq.KeyFrameDurations,
			}
			r, err := StartEndRangesDiscontinuity(p)
			if err != nil {
				t.Errorf("%s: disc range seg %d: %v", cell, i, err)
				continue
			}
			if r.ClipCount != 1 {
				t.Errorf("%s: disc range seg %d clip count %d", cell, i, r.ClipCount)
				continue
			}
			ci := r.MinClipIndex
			perClip[ci] = append(perClip[ci], [2]uint64{r.Ranges[0].Start, r.Ranges[0].End})
		}
		for ci, d := range timing.Durations {
			spans := perClip[uint32(ci)]
			if len(spans) == 0 {
				t.Errorf("%s: clip %d has no segments", cell, ci)
				continue
			}
			if !align && spans[0][0] != 0 {
				t.Errorf("%s: clip %d first span starts at %d", cell, ci, spans[0][0])
			}
			if spans[len(spans)-1][1] != uint64(d) {
				t.Errorf("%s: clip %d last span ends at %d, want %d", cell, ci, spans[len(spans)-1][1], d)
			}
			for k := 1; k < len(spans); k++ {
				if spans[k][0] != spans[k-1][1] {
					t.Errorf("%s: clip %d spans %d/%d discontinuous", cell, ci, k-1, k)
				}
			}
		}
		return
	}
	for i := range starts {
		p := &ClipRangesParams{
			Conf: conf, Timing: timing,
			SegmentIndex: uint32(i), AllowLastSegment: true,
			LastSegmentEnd:      timing.TotalDuration,
			FirstKeyFrameOffset: seq.FirstKeyFrameOffset,
			KeyFrameDurations:   seq.KeyFrameDurations,
		}
		r, err := StartEndRangesNoDiscontinuity(p)
		if err != nil {
			t.Errorf("%s: range seg %d: %v", cell, i, err)
			continue
		}
		// Rebase every clip range onto the absolute timeline and
		// require the union to equal the durations span exactly.
		var rs, re uint64
		first := true
		for k, rng := range r.Ranges {
			clipIdx := r.MinClipIndex + uint32(k)
			as := timing.Times[clipIdx] + rng.Start - timing.FirstTime
			ae := timing.Times[clipIdx] + rng.End - timing.FirstTime
			if first {
				rs = as
				first = false
			} else if as != re {
				t.Errorf("%s: range seg %d: clip %d starts at %d, prev ends at %d",
					cell, i, clipIdx, as, re)
			}
			re = ae
		}
		if rs != starts[i] || re != ends[i] {
			// The reference does NOT snap the estimate's first item
			// start (it stays at the timeline start with a snapped
			// duration, vod/segmenter.c:1340-1348) but DOES snap the
			// range start (vod/segmenter.c:583). This is the
			// manifest/fragment disagreement documented in CONTEXT.md
			// §9 M1 step 3, pinned by
			// TestEstimateAlignManifestMismatch — not a port bug.
			if !(align && i == 0 && re == ends[i] && rs == snappedRangeStart(timing, seq, 0, timing.TotalDuration)) {
				t.Errorf("%s: range seg %d = [%d,%d), durations = [%d,%d)",
					cell, i, rs, re, starts[i], ends[i])
			}
		}
	}
}

// snappedRangeStart replicates the range path's unconditional snap of a
// nominal start (vod/segmenter.c:583): with key frames present, segment 0's
// fragment range starts at the first key-frame time at or past the nominal
// boundary, while the estimate manifest item still starts at the timeline
// start. Inputs are on the segment axis; the result is absolute.
func snappedRangeStart(timing media.ClipTiming, seq SequenceInfo, nominalStart, lastSegEnd uint64) uint64 {
	var base uint64
	if timing.SegmentBaseTime != media.SegmentBaseTimeRelative {
		base = timing.SegmentBaseTime
	}
	ctx := &AlignContext{
		Offset:    int64(timing.FirstTime-base) + seq.FirstKeyFrameOffset,
		Durations: seq.KeyFrameDurations,
	}
	return base + uint64(AlignToKeyFrames(ctx, int64(nominalStart), int64(lastSegEnd)))
}

func boolName(b bool) string {
	if b {
		return "on"
	}
	return "off"
}
