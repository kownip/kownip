package hw

import (
	"context"
	"fmt"
	"os"
	"path/filepath"
	"strconv"
	"strings"
	"time"

	"github.com/kownip/vod/internal/transcode/ffargs"
)

// ToneMapStatus is the result of test-running one HDR to SDR chain (plan §10).
type ToneMapStatus struct {
	Chain  ffargs.ToneMap
	Usable bool
	Reason string
	Detail string
	Luma   float64 // mean luma of the chain's output on the PQ sample
	Naive  float64 // mean luma with no conversion, the control
}

// ToneMapMinDelta is how far the chain's mean luma must sit from the control. A
// chain that only relabels the stream (it happens: scale_vt accepts colour
// options and leaves the pixels alone) lands on the control and fails.
const ToneMapMinDelta = 5.0

// ToneMapMinLuma is the darkest mean luma a chain may produce on the sample. The
// sample's control sits near 126, so a working chain lands far above black.
const ToneMapMinLuma = 40.0

// ProbeToneMap runs the control and then the chain, both on the generated PQ
// sample, and accepts the chain when it runs and its output is a real
// conversion: mean luma at least ToneMapMinDelta from the control and inside the
// legal range. enc is the backend profile whose device the chain needs ({} for
// a software or device-independent chain).
func ProbeToneMap(ctx context.Context, c Config, tm ffargs.ToneMap, enc ffargs.Profile) ToneMapStatus {
	st := ToneMapStatus{Chain: tm}
	timeout := c.Timeout
	if timeout == 0 {
		timeout = 60 * time.Second
	}
	run := c.Run
	if run == nil {
		run = execRunner
	}
	dir, err := os.MkdirTemp(c.TempDir, "vod-tmprobe-")
	if err != nil {
		st.Reason, st.Detail = ReasonUnknown, err.Error()
		return st
	}
	defer os.RemoveAll(dir)
	ctx, cancel := context.WithTimeout(ctx, timeout)
	defer cancel()

	// The sample carries HDR10 static metadata when libx265 can write it; without
	// it the probe falls back to bare lavfi frames.
	sample := filepath.Join(dir, "sample.mkv")
	if _, err := run(ctx, ffargs.ToneMapSampleArgs(c.FFmpeg, sample)); err != nil {
		sample = ""
	}

	measure := func(chain ffargs.ToneMap, name string) (float64, string, error) {
		file := filepath.Join(dir, name)
		stderr, err := run(ctx, ffargs.ToneMapProbeArgs(c.FFmpeg, chain, enc, sample, file))
		if err != nil {
			if ctx.Err() != nil {
				return 0, ReasonTimeout, err
			}
			return 0, Classify(stderr), fmt.Errorf("%s", tail(stderr))
		}
		b, err := os.ReadFile(file)
		if err != nil {
			return 0, ReasonUnknown, err
		}
		v, ok := meanYAVG(string(b))
		if !ok {
			return 0, ReasonUnknown, fmt.Errorf("no luma statistics in %s", name)
		}
		return v, "", nil
	}
	naive, reason, err := measure(ffargs.ToneMapNone, "control.txt")
	if err != nil {
		st.Reason, st.Detail = reason, "control run: "+err.Error()
		return st
	}
	st.Naive = naive
	luma, reason, err := measure(tm, "chain.txt")
	if err != nil {
		st.Reason, st.Detail = reason, err.Error()
		return st
	}
	st.Luma = luma
	switch {
	case luma < ToneMapMinLuma || luma > 235:
		// Black is 16: tonemap_vaapi on an Alder Lake iGPU runs without error and
		// returns black frames (found on real hardware), so near-black fails too.
		st.Reason, st.Detail = ReasonToneMapFailed, fmt.Sprintf("mean luma %.1f is black or outside the legal range", luma)
	case abs(luma-naive) < ToneMapMinDelta:
		st.Reason, st.Detail = ReasonToneMapFailed,
			fmt.Sprintf("mean luma %.1f equals the unconverted %.1f: the chain only relabels the stream", luma, naive)
	default:
		st.Usable = true
	}
	return st
}

func abs(f float64) float64 {
	if f < 0 {
		return -f
	}
	return f
}

// meanYAVG averages the lavfi.signalstats.YAVG values of a metadata=print file.
func meanYAVG(s string) (float64, bool) {
	var sum float64
	var n int
	for _, line := range strings.Split(s, "\n") {
		_, v, ok := strings.Cut(strings.TrimSpace(line), "lavfi.signalstats.YAVG=")
		if !ok {
			continue
		}
		f, err := strconv.ParseFloat(v, 64)
		if err != nil {
			continue
		}
		sum += f
		n++
	}
	if n == 0 {
		return 0, false
	}
	return sum / float64(n), true
}
