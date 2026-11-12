package vod_test

// Boundary continuity of HLS+fMP4 transcode segments (B6c). TG7 compares where
// a segment starts; these tests compare where one segment ends with where the
// next starts, which is what a player sees as a hole (stutter, a dropped
// frame) or an overlap (a repeated frame, an audio click):
//
//   - within one run, every boundary must be exact;
//   - across two runs (segment K from a run started at 0, segment K+1 from a
//     run started cold at K+1) a video boundary may not drop or repeat a frame
//     and an audio boundary may not drop or repeat more than one AAC frame;
//   - the samples of a joined stream keep the cadence of the source: no sample
//     closer than half a period to its neighbour and none further than the
//     tolerance of a boundary.

import (
	"bytes"
	"fmt"
	"math"
	"os"
	"os/exec"
	"path/filepath"
	"sort"
	"testing"

	"github.com/kownip/vod"
)

const (
	// fmAACFrame is one AAC-LC frame at 48 kHz (1024 samples) in seconds.
	fmAACFrame = 1024.0 / 48000.0
	// fmExactTol is the tolerance of a boundary that must be exact: a rounding
	// error of the timescale, far below a frame.
	fmExactTol = 0.0005
	// fmAudioSpliceTol is TG7's audio bound, applied to the hole or overlap
	// where two runs meet. Measured 29 to 43 ms (1.4 to 2.0 AAC frames), always
	// a hole: a run that starts cold at the grid begins its audio at the first
	// AAC frame it can, while the previous run cut on a later frame. The same
	// figure is in the MPEG-TS path (plan §3.3); it is a documented limit, not
	// something this gate can prove away.
	fmAudioSpliceTol = 0.050
	// fmHWAudioSpliceTol and fmHWAudioMinCadence are the same bound under a
	// hardware encoder (VOD_HW). Measured on VideoToolbox: the seam is an
	// overlap rather than a hole, 24 to 53 ms (1.1 to 2.5 AAC frames), so two
	// audio packets can sit closer than half a frame. Video is still exact. This
	// is a measured deviation from B8 HG3's 50 ms, not a proof that it is gone
	// (docs/plans/b8-hardware-acceleration.md §3.1 M5).
	fmHWAudioSpliceTol  = 0.060
	fmHWAudioMinCadence = 0.0
)

// fmAudioBounds returns the audio seam tolerance and the smallest allowed
// packet spacing, in AAC frames, for the encoder under test.
func fmAudioBounds() (tol, minCadence float64) {
	if os.Getenv("VOD_HW") != "" {
		return fmHWAudioSpliceTol, fmHWAudioMinCadence
	}
	return fmAudioSpliceTol, 0.5
}

// fmSpan is the presentation interval one track covers in one segment.
type fmSpan struct {
	Start, End float64
	Samples    int
}

// fmSpans derives, per handler, [min PTS, max(PTS+duration)] of the segment.
// B-frames are why this is a min/max and not the first/last sample.
func fmSpans(t *testing.T, init, seg []byte) map[string]fmSpan {
	t.Helper()
	tracks := fmInitTracks(t, init)
	out := map[string]fmSpan{}
	for _, traf := range fmMoofTrafs(t, seg) {
		info, ok := tracks[traf.trackID]
		if !ok {
			t.Fatalf("segment has a traf for track_ID %d, which the init does not describe", traf.trackID)
		}
		ts := float64(info.Timescale)
		sp, seen := out[info.Handler]
		if !seen {
			sp = fmSpan{Start: math.Inf(1), End: math.Inf(-1)}
		}
		dts := int64(traf.tfdt)
		for _, s := range traf.samples {
			pts := float64(dts+int64(s.cts)) / ts
			if pts < sp.Start {
				sp.Start = pts
			}
			if end := pts + float64(s.duration)/ts; end > sp.End {
				sp.End = end
			}
			sp.Samples++
			dts += int64(s.duration)
		}
		out[info.Handler] = sp
	}
	for _, h := range []string{"vide", "soun"} {
		if _, ok := out[h]; !ok {
			t.Fatalf("segment has no %q track (handlers %v)", h, fmHandlers(fmTimings(t, init, seg)))
		}
	}
	return out
}

// fmBoundary is next.Start - prev.End per handler: positive is a hole,
// negative an overlap.
func fmBoundary(prev, next map[string]fmSpan) (video, audio float64) {
	return next["vide"].Start - prev["vide"].End, next["soun"].Start - prev["soun"].End
}

// fmSamplePTS is the sorted presentation times of one track's samples in the
// given segments, from the boxes (tfdt + cts). ffprobe is deliberately not
// used for this: its mov demuxer adds a per-file shift for negative cts
// offsets, taken from the fragments it has read so far, so the packet times of
// a join depend on which segment came first (measured: one frame of
// difference between a joined file starting at segment 0 and one starting at
// segment 4), while a player appending fragments reads each one on its own.
func fmSamplePTS(t *testing.T, init []byte, handler string, segs ...[]byte) []float64 {
	t.Helper()
	tracks := fmInitTracks(t, init)
	var pts []float64
	for _, seg := range segs {
		for _, traf := range fmMoofTrafs(t, seg) {
			info := tracks[traf.trackID]
			if info.Handler != handler {
				continue
			}
			dts := int64(traf.tfdt)
			for _, s := range traf.samples {
				pts = append(pts, float64(dts+int64(s.cts))/float64(info.Timescale))
				dts += int64(s.duration)
			}
		}
	}
	sort.Float64s(pts)
	return pts
}

// fmCadence checks that consecutive packets of the joined stream are spaced by
// the nominal period: within [lo, hi] periods. A dropped frame shows as a
// delta of two periods, a repeated one as a delta near zero.
func fmCadence(t *testing.T, label string, pts []float64, period, lo, hi float64) (minD, maxD float64) {
	t.Helper()
	if len(pts) < 2 {
		t.Fatalf("%s: %d packets, want at least 2", label, len(pts))
	}
	minD, maxD = math.Inf(1), 0
	for i := 1; i < len(pts); i++ {
		d := pts[i] - pts[i-1]
		minD, maxD = math.Min(minD, d), math.Max(maxD, d)
		if d < lo*period || d > hi*period {
			t.Errorf("%s: packets %d and %d are %.4f s apart (%.2f periods of %.4f s), want %.2f to %.2f periods",
				label, i-1, i, d, d/period, period, lo, hi)
		}
	}
	return minD, maxD
}

// fmContinuityCase describes one source of the continuity gate.
type fmContinuityCase struct {
	root     string // "" = the corpus
	id       string
	maxH     int
	segMS    uint64 // 0 = the engine default
	chain    int    // segments fetched in the one-run chain
	crossAt  []int  // K: segment K from a run at 0, K+1 from a cold run
	frame    float64
	frames   func(k int) int // video frames expected in segments k and k+1; <0 = not checked
	boundary float64         // allowed video hole/overlap across runs, in seconds
}

func fmRunContinuity(t *testing.T, c fmContinuityCase) {
	ffmpeg := tcFFmpeg(t)
	ffprobe := tcFFprobe(t)
	token := tcToken(c.maxH, false)
	newRig := func() *tcRig {
		return fmNewRigOpts(t, vod.StorageMemory, c.segMS, func(o *vod.Options) {
			if c.root != "" {
				o.Root = c.root
			}
		})
	}

	grid := newRig()
	pl := fmFetchPlaylist(t, grid, c.id, token)
	grid.Close(t)
	if len(pl.segments) < c.chain || len(pl.segments) < c.crossAt[len(c.crossAt)-1]+2 {
		t.Fatalf("grid N = %d is too short for chain %d and cross points %v", len(pl.segments), c.chain, c.crossAt)
	}

	// One run, every boundary: the encoder is continuous, so nothing may be
	// lost or repeated between neighbours.
	t.Run("same run", func(t *testing.T) {
		rig := newRig()
		defer rig.Close(t)
		// Segment 0 first: it is what keeps the run alive. A run started only
		// for the init stops once the init is pinned, and the segments after
		// it would come from a second run.
		first := rig.mustFetch(t, fmSegPath(t, pl, c.id, 0))
		init := rig.mustFetch(t, fmInitPath(t, pl, c.id))
		var prev map[string]fmSpan
		var worstV, worstA float64
		for k := 0; k < c.chain; k++ {
			body := first
			if k > 0 {
				body = rig.mustFetch(t, fmSegPath(t, pl, c.id, k))
			}
			cur := fmSpans(t, init, body)
			if prev != nil {
				v, a := fmBoundary(prev, cur)
				worstV, worstA = maxAbs(worstV, v), maxAbs(worstA, a)
				if math.Abs(v) > fmExactTol {
					t.Errorf("video boundary %d|%d: %+.6f s (positive = hole), want exact", k-1, k, v)
				}
				if math.Abs(a) > fmExactTol {
					t.Errorf("audio boundary %d|%d: %+.6f s (positive = hole), want exact", k-1, k, a)
				}
			}
			prev = cur
		}
		t.Logf("%s same run, %d segments: worst video boundary %.6f s, worst audio boundary %.6f s",
			c.id, c.chain, worstV, worstA)
	})

	for _, k := range c.crossAt {
		k := k
		t.Run(fmt.Sprintf("across runs K=%d", k), func(t *testing.T) {
			// Run A is one process from segment 0 to K, run B one cold process
			// at K+1; each is asked for a segment before the init so that no
			// init-only run is involved.
			runA := newRig()
			var segA []byte
			for j := 0; j <= k; j++ {
				segA = runA.mustFetch(t, fmSegPath(t, pl, c.id, j))
			}
			initA := runA.mustFetch(t, fmInitPath(t, pl, c.id))
			runA.Close(t)

			runB := newRig()
			segB := runB.mustFetch(t, fmSegPath(t, pl, c.id, k+1))
			initB := runB.mustFetch(t, fmInitPath(t, pl, c.id))
			runB.Close(t)
			if !bytes.Equal(initA, initB) {
				t.Fatalf("the init of run A (%d bytes) and run B (%d bytes) differ", len(initA), len(initB))
			}

			spA, spB := fmSpans(t, initA, segA), fmSpans(t, initB, segB)
			v, a := fmBoundary(spA, spB)
			t.Logf("%s K=%d|%d across runs: video boundary %+.6f s (%.2f frames), audio boundary %+.6f s (%.2f AAC frames)",
				c.id, k, k+1, v, v/c.frame, a, a/fmAACFrame)
			// Half a frame is the line between "the same frame boundary, rounded
			// differently" and "a frame was dropped or shown twice".
			if math.Abs(v) > c.boundary {
				t.Errorf("video boundary across runs is %+.6f s, want within %.6f s (no dropped or repeated frame)", v, c.boundary)
			}
			audioTol, audioMin := fmAudioBounds()
			if math.Abs(a) > audioTol {
				t.Errorf("audio boundary across runs is %+.6f s, want within %.3f s", a, audioTol)
			}

			joined := fmConcat(t, "across-runs.mp4", initA, segA, segB)
			fmDecodeFineClock(t, ffmpeg, joined)
			vpts := fmSamplePTS(t, initA, "vide", segA, segB)
			minD, maxD := fmCadence(t, "video cadence", vpts, c.frame, 0.5, 1.5)
			t.Logf("video sample spacing %.4f to %.4f s over %d samples", minD, maxD, len(vpts))
			apts := fmSamplePTS(t, initA, "soun", segA, segB)
			minD, maxD = fmCadence(t, "audio cadence", apts, fmAACFrame, audioMin, (fmAACFrame+audioTol)/fmAACFrame)
			t.Logf("audio sample spacing %.4f to %.4f s over %d samples", minD, maxD, len(apts))
			if c.frames != nil {
				if want := c.frames(k); want >= 0 {
					if got := fmFrameCount(t, ffprobe, joined); got != want {
						t.Errorf("joined segments %d and %d decode to %d video frames, want %d", k, k+1, got, want)
					}
				}
			}
		})
	}
}

// fmDecodeFineClock is fmDecodeClean with a fine encoder time base. The null
// sink otherwise rounds frame times to the frame rate, and a join whose
// timeline is half a frame off (see fmAudioSpliceTol and the video bound
// below) puts two frames in one slot and reports "non monotonically
// increasing dts" (measured, 23.976 fps). That is the sink's rounding, not a
// decode error; the boundary and cadence checks carry the timing, this one the
// bitstream.
func fmDecodeFineClock(t *testing.T, ffmpeg, path string) {
	t.Helper()
	cmd := exec.Command(ffmpeg, "-hide_banner", "-loglevel", "error", "-i", path,
		"-fps_mode", "passthrough", "-enc_time_base:v", "1:90000", "-f", "null", "-")
	var stderr bytes.Buffer
	cmd.Stderr = &stderr
	if err := cmd.Run(); err != nil {
		t.Fatalf("ffmpeg decode of %s: %v: %s", filepath.Base(path), err, stderr.String())
	}
	if s := stderr.String(); s != "" {
		t.Errorf("ffmpeg wrote %d bytes to stderr decoding %s, want none:\n%s", len(s), filepath.Base(path), s)
	}
}

func maxAbs(a, b float64) float64 { return math.Max(math.Abs(a), math.Abs(b)) }

// TestTranscodeTG7FMP4BoundaryContinuity runs the gate on the 30 fps fixture
// at the 1 s grid: all 12 segments of one run, and splices at three points.
func TestTranscodeTG7FMP4BoundaryContinuity(t *testing.T) {
	fmRunContinuity(t, fmContinuityCase{
		id: tcAVFixture, maxH: tcAVMaxHeight, segMS: tcAVGridMS,
		chain: 12, crossAt: []int{0, 4, 9},
		frame: 1.0 / 30, boundary: 0.5 / 30,
		frames: func(int) int { return 60 }, // 2 s at 30 fps
	})
}

// TestTranscodeTG7FMP4RealWorldBoundaryContinuity is the same gate on the
// 23.976 fps, 1080p source at the 4 s grid, whose boundary is not on a frame
// boundary. Slow (several 1080p encodes).
func TestTranscodeTG7FMP4RealWorldBoundaryContinuity(t *testing.T) {
	tcFFmpeg(t)
	realDir := filepath.Join(tcCorpus(t), "..", "real")
	fmRequireReal(t, realDir)
	fmRunContinuity(t, fmContinuityCase{
		root: realDir, id: fmRealFixture, maxH: fmRealMaxHeight,
		chain: 6, crossAt: []int{1, 4},
		frame: fmRealFramePeriod, boundary: fmRealFramePeriod / 2,
		frames: func(int) int { return -1 }, // the count depends on where the 4 s cut falls
	})
}

// fmRequireReal skips when the real-world fixture is missing, and fails when
// VOD_TRANSCODE_LONG=1 (make check-transcode) demands it.
func fmRequireReal(t *testing.T, realDir string) {
	t.Helper()
	src := filepath.Join(realDir, fmRealFixture)
	if _, err := os.Stat(src); err != nil {
		if os.Getenv("VOD_TRANSCODE_LONG") == "1" {
			t.Fatalf("real-world fixture missing: %v (check-transcode requires it)", err)
		}
		t.Skipf("real-world fixture missing: %v (set VOD_TRANSCODE_LONG=1 to require it)", err)
	}
}
