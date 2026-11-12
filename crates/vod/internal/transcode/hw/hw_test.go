package hw

import (
	"context"
	"errors"
	"path/filepath"
	"sort"
	"strings"
	"testing"

	"github.com/kownip/vod/internal/transcode/ffargs"
)

func fake(stderr string, err error) Runner {
	return func(ctx context.Context, argv []string) (string, error) { return stderr, err }
}

func okGrid(context.Context, string, uint64, int) error { return nil }

// HG2: a working backend is usable with measurements.
func TestProbeUsable(t *testing.T) {
	st := Probe(context.Background(), Config{FFmpeg: "ffmpeg", Run: fake("", nil), Grid: okGrid}, ffargs.Profile{Backend: ffargs.BackendVideoToolbox})
	if !st.Usable || st.Reason != "" || st.Experimental || st.Name != "videotoolbox" || len(st.Codecs) != 1 {
		t.Fatalf("%+v", st)
	}
}

// HG2: each failure fixture maps to its reason.
func TestProbeReasons(t *testing.T) {
	cases := []struct{ stderr, want string }{
		{"Cannot open /dev/dri/renderD128: No such file or directory", ReasonDeviceMissing},
		{"open /dev/dri/renderD128: Permission denied", ReasonPermissionDenied},
		{"OpenEncodeSessionEx failed: out of memory (10)", ReasonSessionLimit},
		{"Error initializing output stream: libva: va_getDriverName() failed", ReasonDriverError},
		{"something odd", ReasonUnknown},
	}
	for _, c := range cases {
		st := Probe(context.Background(), Config{FFmpeg: "ffmpeg", Run: fake(c.stderr, errors.New("exit 1")), Grid: okGrid}, ffargs.Profile{Backend: ffargs.BackendVAAPI})
		if st.Usable || st.Reason != c.want || !st.Experimental || st.Detail == "" {
			t.Errorf("%q: %+v, want reason %s", c.stderr, st, c.want)
		}
	}
}

// HG2: segments that miss the grid are grid_failed, never usable.
func TestProbeGridFailed(t *testing.T) {
	bad := func(context.Context, string, uint64, int) error { return errors.New("segment 1 starts at 14.040 s") }
	st := Probe(context.Background(), Config{FFmpeg: "ffmpeg", Run: fake("", nil), Grid: bad}, ffargs.Profile{Backend: ffargs.BackendVideoToolbox})
	if st.Usable || st.Reason != ReasonGridFailed || !strings.Contains(st.Detail, "14.040") {
		t.Fatalf("%+v", st)
	}
}

func TestProbeTimeout(t *testing.T) {
	ctx, cancel := context.WithCancel(context.Background())
	cancel()
	run := func(ctx context.Context, argv []string) (string, error) { return "", ctx.Err() }
	st := Probe(ctx, Config{FFmpeg: "ffmpeg", Run: run, Grid: okGrid}, ffargs.Profile{Backend: ffargs.BackendVideoToolbox})
	if st.Usable || st.Reason != ReasonTimeout {
		t.Fatalf("%+v", st)
	}
}

func TestProbeUsesRealEncoderFlags(t *testing.T) {
	var got []string
	run := func(ctx context.Context, argv []string) (string, error) { got = argv; return "", nil }
	Probe(context.Background(), Config{FFmpeg: "ffmpeg", Run: run, Grid: okGrid}, ffargs.Profile{Backend: ffargs.BackendVideoToolbox})
	j := strings.Join(got, " ")
	for _, w := range []string{"-c:v h264_videotoolbox", "-force_key_frames expr:gte(t,n_forced*4.000)", "-output_ts_offset 10.000", "-t 12.000"} {
		if !strings.Contains(j, w) {
			t.Errorf("argv lacks %q: %s", w, j)
		}
	}
}

func TestCheckPackets(t *testing.T) {
	good := "10.000000,K__\n10.040000,___\n10.080000,___\n"
	if err := CheckPackets(good, 0, 4000); err != nil {
		t.Error(err)
	}
	for name, c := range map[string]struct {
		csv string
		k   int
	}{
		"late":      {"10.050000,K__\n", 0},
		"no key":    {"10.000000,___\n", 0},
		"two keys":  {"10.000000,K__\n10.040000,K__\n", 0},
		"wrong seg": {good, 1},
		"empty":     {"", 0},
	} {
		if err := CheckPackets(c.csv, c.k, 4000); err == nil {
			t.Errorf("%s: no error", name)
		}
	}
}

func vt(speed float64) Status {
	return Status{Name: "videotoolbox", Usable: true, Speed: speed, Profile: ffargs.Profile{Backend: ffargs.BackendVideoToolbox}}
}

func TestSmart(t *testing.T) {
	slow := vt(1.5)
	exp := vt(7.9)
	exp.Experimental = true
	bad := Status{Name: "videotoolbox", Reason: ReasonDriverError, Profile: ffargs.Profile{Backend: ffargs.BackendVideoToolbox}}
	for name, c := range map[string]struct {
		goos string
		in   []Status
		want bool
	}{
		"works":        {"darwin", []Status{vt(7.9)}, true},
		"too slow":     {"darwin", []Status{slow}, false},
		"experimental": {"darwin", []Status{exp}, false},
		"failed":       {"darwin", []Status{bad}, false},
		"not probed":   {"darwin", nil, false},
		"windows none": {"windows", []Status{vt(7.9)}, false},
	} {
		if _, ok := Smart(c.goos, c.in); ok != c.want {
			t.Errorf("%s: ok=%v want %v", name, ok, c.want)
		}
	}
	// Linux order: qsv before vaapi, both only when not experimental and fast.
	qsv := Status{Name: "qsv", Usable: true, Speed: 5, Profile: ffargs.Profile{Backend: ffargs.BackendQSV}}
	va := Status{Name: "vaapi", Usable: true, Speed: 9, Profile: ffargs.Profile{Backend: ffargs.BackendVAAPI}}
	if got, ok := Smart("linux", []Status{va, qsv}); !ok || got.Name != "qsv" {
		t.Errorf("linux order: %+v", got)
	}
	if got, ok := Smart("linux", []Status{va}); !ok || got.Name != "vaapi" {
		t.Errorf("linux vaapi only: %+v", got)
	}
}

type fakeFS map[string]string

func (f fakeFS) Glob(p string) []string {
	var out []string
	for k := range f {
		if m, _ := filepath.Match(p, k); m {
			out = append(out, k)
		}
	}
	sort.Strings(out)
	return out
}
func (f fakeFS) ReadFile(n string) (string, bool) { v, ok := f[n]; return v, ok }

// §7.1: enumeration by OS without running ffmpeg.
func TestCandidates(t *testing.T) {
	names := func(ps []ffargs.Profile) string {
		var out []string
		for _, p := range ps {
			n := string(p.Backend)
			if p.AMD {
				n += "-amd"
			}
			if p.Windows {
				n += "-win"
			}
			out = append(out, n)
		}
		return strings.Join(out, ",")
	}
	intel := fakeFS{"/dev/dri/renderD128": "", "/sys/class/drm/card0/device/vendor": "0x8086"}
	amd := fakeFS{"/dev/dri/renderD128": "", "/sys/class/drm/card0/device/vendor": "0x1002"}
	nv := fakeFS{"/sys/class/drm/card0/device/vendor": "0x10de", "/dev/nvidia0": ""}
	rk := fakeFS{"/dev/mpp_service": ""}
	pi := fakeFS{"/dev/video10": ""}
	for name, c := range map[string]struct {
		goos string
		fs   FS
		want string
	}{
		"mac":      {"darwin", fakeFS{}, "videotoolbox"},
		"intel":    {"linux", intel, "qsv,vaapi"},
		"amd":      {"linux", amd, "vaapi-amd"},
		"nvidia":   {"linux", nv, "nvenc"},
		"rockchip": {"linux", rk, "rkmpp"},
		"pi":       {"linux", pi, "v4l2m2m"},
		"bare":     {"linux", fakeFS{}, ""},
		"windows":  {"windows", fakeFS{}, "qsv-win,nvenc,amf"},
		"other os": {"plan9", fakeFS{}, ""},
	} {
		if got := names(Candidates(c.goos, c.fs, "")); got != c.want {
			t.Errorf("%s: %q want %q", name, got, c.want)
		}
	}
	if p := Candidates("linux", intel, "/dev/dri/renderD129")[0]; p.Device != "/dev/dri/renderD129" {
		t.Errorf("device override: %+v", p)
	}
	if Experimental(ffargs.BackendVideoToolbox, "darwin") || !Experimental(ffargs.BackendNVENC, "linux") ||
		!Experimental(ffargs.BackendQSV, "windows") || Experimental(ffargs.BackendQSV, "linux") {
		t.Error("tiers wrong")
	}
}
