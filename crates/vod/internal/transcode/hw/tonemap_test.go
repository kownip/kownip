package hw

import (
	"context"
	"errors"
	"fmt"
	"os"
	"strings"
	"testing"

	"github.com/kownip/vod/internal/transcode/ffargs"
)

// lumaRunner is a fake ffmpeg for the tone-map probe: it writes the statistics
// file named in the argv, with the luma it was told to produce for the control
// (no chain filter in the argv) and for the chain.
func lumaRunner(control, chain float64, fail string) Runner {
	return func(_ context.Context, argv []string) (string, error) {
		joined := strings.Join(argv, " ")
		if fail != "" && strings.Contains(joined, fail) {
			return "No such filter: '" + fail + "'", errors.New("exit status 1")
		}
		var file string
		for _, a := range argv {
			if i := strings.Index(a, "file="); i >= 0 {
				file = a[i+len("file="):]
			}
		}
		v := chain
		if strings.Contains(joined, "-vf format=yuv420p,signalstats") {
			v = control
		}
		return "", os.WriteFile(file, []byte(fmt.Sprintf("frame:0 pts:0\nlavfi.signalstats.YAVG=%.3f\nframe:1 pts:1\nlavfi.signalstats.YAVG=%.3f\n", v, v)), 0o600)
	}
}

func TestProbeToneMap(t *testing.T) {
	c := Config{FFmpeg: "ffmpeg"}
	c.Run = lumaRunner(126.6, 150.2, "")
	if st := ProbeToneMap(context.Background(), c, ffargs.ToneMapZscale, ffargs.Profile{}); !st.Usable || st.Luma != 150.2 || st.Naive != 126.6 {
		t.Errorf("a real conversion: %+v", st)
	}
	// The scale_vt case measured on this Mac: the chain runs, the pixels are
	// unchanged, only the tags move.
	c.Run = lumaRunner(126.6, 126.6, "")
	if st := ProbeToneMap(context.Background(), c, ffargs.ToneMapVT, ffargs.Profile{Backend: ffargs.BackendVideoToolbox}); st.Usable || st.Reason != ReasonToneMapFailed {
		t.Errorf("a relabel must fail: %+v", st)
	}
	c.Run = lumaRunner(126.6, 16, "")
	if st := ProbeToneMap(context.Background(), c, ffargs.ToneMapVAAPI, ffargs.Profile{Backend: ffargs.BackendVAAPI}); st.Usable {
		t.Errorf("a chain that returns black frames must fail: %+v", st)
	}
	c.Run = lumaRunner(126.6, 250, "")
	if st := ProbeToneMap(context.Background(), c, ffargs.ToneMapPlacebo, ffargs.Profile{}); st.Usable {
		t.Errorf("out of range luma: %+v", st)
	}
	c.Run = lumaRunner(126.6, 150, "tonemap_vaapi")
	if st := ProbeToneMap(context.Background(), c, ffargs.ToneMapVAAPI, ffargs.Profile{Backend: ffargs.BackendVAAPI}); st.Usable || st.Reason == "" || st.Detail == "" {
		t.Errorf("a missing filter: %+v", st)
	}
}

func TestMeanYAVG(t *testing.T) {
	if v, ok := meanYAVG("lavfi.signalstats.YAVG=100\nlavfi.signalstats.YAVG=120\n"); !ok || v != 110 {
		t.Errorf("%v %v", v, ok)
	}
	if _, ok := meanYAVG("nothing"); ok {
		t.Error("no statistics must not parse")
	}
}
