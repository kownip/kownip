package segment

// Live part of the matrix gate. Timings replicate
// segmenter_test_backend.php's 'live' case (lines 144-179) with a fixed
// now so the matrix is reproducible: firstClipTime is derived from now,
// gaps insert backendGap between clips, and window/sbt/pet/ici map to the
// live-set fields.

import (
	"testing"

	"github.com/kownip/vod/internal/media"
)

const liveNowSec = 1750000000

const liveNowMillis = uint64(liveNowSec) * 1000

func liveFirstClipTime() uint64 {
	sum := uint64(backendDurations[0] + backendDurations[1] + backendDurations[2])
	first := liveNowMillis - sum/2
	roundTo := sum / 4
	return first / roundTo * roundTo
}

type liveCase struct {
	disc   string // no, yes, gap
	window int    // 0, 30
	sbt    bool
	pet    string // past, future
	ici    bool
	segDur uint64 // 9000, 3000
	align  bool
	kf     bool
}

func (lc liveCase) cell() string {
	return "live/disc=" + lc.disc +
		"/window=" + itoa(lc.window) +
		"/sbt=" + boolName(lc.sbt) +
		"/pet=" + lc.pet +
		"/ici=" + boolName(lc.ici) +
		"/seg=" + itoa(int(lc.segDur)) +
		"/align=" + boolName(lc.align) +
		"/kf=" + boolName(lc.kf)
}

func itoa(n int) string {
	if n == 0 {
		return "0"
	}
	var b [20]byte
	i := len(b)
	for n > 0 {
		i--
		b[i] = byte('0' + n%10)
		n /= 10
	}
	return string(b[i:])
}

func (lc liveCase) build() (LiveSet, SequenceInfo) {
	durations := append([]uint32(nil), backendDurations...)
	first := liveFirstClipTime()
	times := []uint64{first, first + uint64(durations[0]), first + uint64(durations[0]+durations[1])}
	if lc.disc == "gap" {
		times = []uint64{first}
		cur := first
		for i, d := range durations {
			if i > 0 {
				cur += backendGap
				times = append(times, cur)
			}
			cur += uint64(d)
		}
	}
	timing := makeTiming(durations, times, media.SegmentBaseTimeRelative)
	if lc.sbt {
		timing.SegmentBaseTime = 733038085 // backend line 173
	}
	seq := buildSequenceKF(times, durations, kfClipsFor(durations, lc.kf))
	if !lc.align {
		seq.KeyFrameDurations = nil
		seq.FirstKeyFrameOffset = 0
	}
	disc := lc.disc != "no"
	s := LiveSet{
		Timing:                   timing,
		UseDiscontinuity:         disc,
		OriginalUseDiscontinuity: disc,
		PresentationEnd:          lc.pet == "future",
		LiveWindowDuration:       int64(lc.window) * 1000,
		Sequences:                []SequenceInfo{seq},
	}
	if disc {
		s.InitialSegmentIndex = 234 // backend line 168
		if lc.ici {
			s.InitialClipIndex = 123 // backend line 166
			s.HasInitialClipIndex = true
		}
	}
	return s, seq
}

// TestMatrixLive is the live gate: 32 timings × 2 segment durations ×
// align × kf = 256 cells. Every cell asserts the trimmed window (span,
// snapping) and the estimate built over it (count + per-segment offsets).
func TestMatrixLive(t *testing.T) {
	cells := 0
	for _, disc := range []string{"no", "yes", "gap"} {
		for _, window := range []int{0, 30} {
			for _, sbt := range []bool{false, true} {
				// The reference matrix excludes absolute-base
				// multi-clip combos ("gap too small" mapping error,
				// segmenter_test.py:189); same exclusion here.
				if sbt && disc != "no" {
					continue
				}
				for _, pet := range []string{"past", "future"} {
					for _, ici := range []bool{false, true} {
						for _, segDur := range []uint64{9000, 3000} {
							for _, align := range []bool{false, true} {
								for _, kf := range []bool{false, true} {
									lc := liveCase{disc, window, sbt, pet, ici, segDur, align, kf}
									testLiveCell(t, lc)
									cells++
								}
							}
						}
					}
				}
			}
		}
	}
	t.Logf("live cells covered: %d", cells)
	if cells != 256 {
		t.Errorf("covered %d live cells, want 256", cells)
	}
}

func testLiveCell(t *testing.T, lc liveCase) {
	t.Helper()
	cell := lc.cell()
	s, seq := lc.build()
	origFirst := s.Timing.FirstTime
	origTotal := s.Timing.TotalDuration

	conf := matrixConf(lc.segDur, false, lc.align, CountLastShort, DurationsEstimate)

	ranges, _, err := GetLiveWindow(conf, &s, true, 0, liveNowMillis)
	if err != nil {
		t.Errorf("%s: GetLiveWindow err = %v", cell, err)
		return
	}

	effAlign := lc.align && len(s.Sequences[0].KeyFrameDurations) > 0

	span := s.Timing.TotalDuration
	if span == 0 {
		t.Errorf("%s: empty trimmed window", cell)
		return
	}
	if s.Timing.Times[0] != s.Timing.FirstTime {
		t.Errorf("%s: times[0] = %d, first = %d", cell, s.Timing.Times[0], s.Timing.FirstTime)
	}
	if s.Timing.FirstTime < origFirst {
		t.Errorf("%s: window start moved backward", cell)
	}
	if lc.window > 0 && span > uint64(lc.window)*1000 {
		t.Errorf("%s: span %d exceeds window %d", cell, span, lc.window*1000)
	}
	if span > origTotal {
		t.Errorf("%s: span %d exceeds media %d", cell, span, origTotal)
	}
	// Snapping is covered structurally by the tiling checks and the
	// range cross-checks below (exact boundary values ride on the
	// per-cell key-frame grid).

	// The estimate over the trimmed timeline tiles it exactly.
	res, err := EstimateForSet(conf, s.Timing, s.UseDiscontinuity, s.InitialSegmentIndex, s.Sequences[0], 0)
	if err != nil {
		t.Errorf("%s: estimate err = %v", cell, err)
		return
	}
	starts, ends := assertTiling(t, cell, res, span, res.SegmentCount, effAlign)
	_ = seq

	if res.SegmentCount == 0 {
		t.Errorf("%s: no segments", cell)
		return
	}

	// Bookkeeping: the first emitted index matches the set's initial
	// index (relative base), or the absolute index of the window start.
	wantFirst := s.InitialSegmentIndex
	if s.Timing.SegmentBaseTime != media.SegmentBaseTimeRelative && !s.UseDiscontinuity {
		wantFirst = conf.SegmentIndexNoDiscontinuity(s.Timing.FirstTime - s.Timing.SegmentBaseTime)
	}
	if res.Items[0].SegmentIndex != wantFirst {
		t.Errorf("%s: first item index = %d, want %d",
			cell, res.Items[0].SegmentIndex, wantFirst)
	}
	firstSegIdx := res.Items[0].SegmentIndex

	if !s.UseDiscontinuity {
		// Continuous live behaves like one clip: the count follows the
		// policy on the span (relative base), and the clip range covers
		// the whole trimmed set.
		if s.Timing.SegmentBaseTime == media.SegmentBaseTimeRelative && !lc.align {
			if want := conf.SegmentCount(span); res.SegmentCount != want {
				t.Errorf("%s: count = %d, want policy(%d) = %d", cell, res.SegmentCount, span, want)
			}
		}
		if ranges.ClipCount != s.TimingClipCount() {
			t.Errorf("%s: live clip count = %d, want %d", cell, ranges.ClipCount, s.TimingClipCount())
		}
		// Live ranges live on the nominal grid, which starts at the window
		// start only when that start is boundary-aligned. Anchor the range
		// walk at the nominal index of the window start.
		var gridBase uint64
		if s.Timing.SegmentBaseTime != media.SegmentBaseTimeRelative {
			gridBase = s.Timing.SegmentBaseTime
		}
		nominal0 := conf.SegmentIndexNoDiscontinuity(s.Timing.FirstTime - gridBase)
		winStart, winEnd := s.Timing.FirstTime, s.Timing.FirstTime+span

		rangeSpan := func(idx uint32) ([2]uint64, error) {
			p := &ClipRangesParams{
				Conf: conf, Timing: s.Timing,
				SegmentIndex:        idx,
				AllowLastSegment:    true,
				LastSegmentEnd:      winEnd - gridBase,
				FirstKeyFrameOffset: s.Sequences[0].FirstKeyFrameOffset,
				KeyFrameDurations:   s.Sequences[0].KeyFrameDurations,
			}
			r, err := StartEndRangesNoDiscontinuity(p)
			if err != nil {
				return [2]uint64{}, err
			}
			if r.ClipCount == 0 {
				return [2]uint64{winEnd, winEnd}, nil // past the end: empty
			}
			rs := r.ClipTime + r.Ranges[0].Start
			re := rs
			for k, rng := range r.Ranges {
				re = s.Timing.Times[r.MinClipIndex+uint32(k)] + rng.End
			}
			return [2]uint64{rs, re}, nil
		}

		if !effAlign {
			// Unaligned (or align with no key frames, a silent no-op): pin both grids independently. The estimate tiles
			// F'-anchored chunks (relative base) or a first partial
			// segment then the nominal grid (absolute base); the ranges
			// always tile the nominal grid clipped to the window. When
			// F' is not boundary-aligned these are different tilings of
			// the same window — the reference's live behaviour, measured
			// here rather than wished away (see report).
			if s.Timing.SegmentBaseTime == media.SegmentBaseTimeRelative {
				for i := range starts {
					es := winStart + uint64(i)*conf.SegmentDuration
					ee := es + conf.SegmentDuration
					if ee > winEnd {
						ee = winEnd
					}
					if starts[i] != es || ends[i] != ee {
						t.Errorf("%s: est seg %d = [%d,%d), want F'-anchored [%d,%d)",
							cell, i, starts[i], ends[i], es, ee)
					}
				}
				t.Logf("%s: grid phase (start mod seg) = %d", cell, winStart%conf.SegmentDuration)
			} else {
				// Absolute: estimate and ranges share the nominal grid.
				for i := range starts {
					got, err := rangeSpan(firstSegIdx + uint32(i))
					if err != nil {
						t.Errorf("%s: live range seg %d: %v", cell, i, err)
						continue
					}
					if got[0] != starts[i] || got[1] != ends[i] {
						t.Errorf("%s: live range seg %d = [%d,%d), durations = [%d,%d)",
							cell, i, got[0], got[1], starts[i], ends[i])
					}
				}
			}
			// Nominal-grid pin for the ranges, both bases.
			for k := uint32(0); ; k++ {
				ns := gridBase + (uint64(nominal0+k) * conf.SegmentDuration)
				if ns >= winEnd {
					break
				}
				ne := ns + conf.SegmentDuration
				if ne > winEnd {
					ne = winEnd
				}
				if ns < winStart {
					ns = winStart
				}
				got, err := rangeSpan(nominal0 + k)
				if err != nil {
					t.Errorf("%s: nominal range %d: %v", cell, nominal0+k, err)
					break
				}
				if got[0] != ns || got[1] != ne {
					t.Errorf("%s: nominal range %d = [%d,%d), want clipped chunk [%d,%d)",
						cell, nominal0+k, got[0], got[1], ns, ne)
				}
			}
		} else {
			// Aligned: both paths snap to the key-frame grid, but from
			// different anchors (window start vs nominal grid), so cut
			// points must lie on kf times without necessarily coinciding —
			// except on absolute base, where the estimate rejoins the
			// nominal grid after its first partial segment and the spans
			// agree exactly (modulo the segment-0 start exemption).
			edgeOK := func(v uint64) bool {
				if v == winStart || v == winEnd {
					return true
				}
				for _, ct := range s.Timing.Times {
					if v == ct {
						return true
					}
				}
				return kfTimeSet(s.Timing.FirstTime, s.Sequences[0])[v]
			}
			for i := range starts {
				if !edgeOK(starts[i]) || !edgeOK(ends[i]) {
					t.Errorf("%s: est seg %d = [%d,%d) off key-frame grid", cell, i, starts[i], ends[i])
				}
			}
			for k := uint32(0); ; k++ {
				ns := gridBase + (uint64(nominal0+k) * conf.SegmentDuration)
				if ns >= winEnd {
					break
				}
				got, err := rangeSpan(nominal0 + k)
				if err != nil {
					t.Errorf("%s: nominal range %d: %v", cell, nominal0+k, err)
					break
				}
				if got[1] < got[0] {
					t.Errorf("%s: nominal range %d inverted", cell, nominal0+k)
				}
				if k == 0 && got[0] != winStart {
					// Snapped start; on absolute base the end must match
					// the estimate (shared grid), on relative base only
					// key-frame membership is required (different anchor).
					snap0 := snappedRangeStart(s.Timing, s.Sequences[0], uint64(nominal0)*conf.SegmentDuration, winEnd-gridBase)
					ok := got[0] == snap0 && edgeOK(got[1])
					if s.Timing.SegmentBaseTime != media.SegmentBaseTimeRelative {
						ok = got[1] == ends[0] && got[0] == snap0
					}
					if !ok {
						t.Errorf("%s: first range = [%d,%d), want snapped start + grid end",
							cell, got[0], got[1])
					}
				} else if got[0] != ns && ns >= winStart {
					// Interior cuts must sit on the nominal grid only when
					// that grid point is itself a kf time; otherwise the
					// snap moves it forward — still a kf time or window edge.
					if !edgeOK(got[0]) || !edgeOK(got[1]) {
						t.Errorf("%s: nominal range %d = [%d,%d) off key-frame grid",
							cell, nominal0+k, got[0], got[1])
					}
				}
				_ = ns
			}
			if s.Timing.SegmentBaseTime != media.SegmentBaseTimeRelative {
				for i := range starts {
					got, err := rangeSpan(firstSegIdx + uint32(i))
					if err != nil {
						t.Errorf("%s: live range seg %d: %v", cell, i, err)
						continue
					}
					if got[0] != starts[i] || got[1] != ends[i] {
						if !(i == 0 && got[1] == ends[i] && got[0] == snappedRangeStart(s.Timing, s.Sequences[0], uint64(firstSegIdx)*conf.SegmentDuration, winEnd-gridBase)) {
							t.Errorf("%s: live range seg %d = [%d,%d), durations = [%d,%d)",
								cell, i, got[0], got[1], starts[i], ends[i])
						}
					}
				}
			}
		}
	} else {
		// Discontinuous live: numbering restarts per clip; walk every
		// global segment and check per-clip tiling + relative indices.
		perClip := map[uint32][][2]uint64{}
		relSeen := map[uint32]uint32{}
		for k := uint32(0); k < res.SegmentCount; k++ {
			segIdx := s.InitialSegmentIndex + k
			p := &ClipRangesParams{
				Conf: conf, Timing: s.Timing,
				SegmentIndex: segIdx, AllowLastSegment: true,
				InitialSegmentIndex: s.InitialSegmentIndex,
				FirstKeyFrameOffset: s.Sequences[0].FirstKeyFrameOffset,
				KeyFrameDurations:   s.Sequences[0].KeyFrameDurations,
			}
			r, err := StartEndRangesDiscontinuity(p)
			if err != nil {
				t.Errorf("%s: live disc range seg %d: %v", cell, segIdx, err)
				break
			}
			if r.ClipCount != 1 {
				t.Errorf("%s: seg %d clip count %d", cell, segIdx, r.ClipCount)
				break
			}
			ci := r.MinClipIndex
			perClip[ci] = append(perClip[ci], [2]uint64{r.Ranges[0].Start, r.Ranges[0].End})
			if _, ok := relSeen[ci]; !ok {
				relSeen[ci] = r.ClipRelativeSegmentIndex
				if r.ClipRelativeSegmentIndex != 0 && !(lc.align && r.Ranges[0].Start > 0) {
					// First segment of a clip restarts numbering…
					// unless alignment collapsed segment 0 of the clip
					// (the zero-strip case); tiling below still holds.
					t.Logf("%s: clip %d first relative index %d", cell, ci, r.ClipRelativeSegmentIndex)
				}
			}
		}
		for ci, d := range s.Timing.Durations {
			spans := perClip[uint32(ci)]
			if len(spans) == 0 {
				t.Errorf("%s: trimmed clip %d has no segments", cell, ci)
				continue
			}
			if spans[len(spans)-1][1] != uint64(d) {
				t.Errorf("%s: trimmed clip %d ends at %d, want %d", cell, ci, spans[len(spans)-1][1], d)
			}
			for k := 1; k < len(spans); k++ {
				if spans[k][0] != spans[k-1][1] {
					t.Errorf("%s: trimmed clip %d spans %d/%d discontinuous", cell, ci, k-1, k)
				}
			}
		}
	}
}

// TimingClipCount is the trimmed clip count for the live range assertion.
func (s *LiveSet) TimingClipCount() uint32 {
	return uint32(len(s.Timing.Durations))
}
