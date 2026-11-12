package vod

import (
	"context"
	"errors"
	"fmt"
	"io"
	"log/slog"
	"os"
	"runtime"
	"strings"
	"testing"

	"github.com/kownip/vod/internal/transcode/ffargs"
	"github.com/kownip/vod/internal/transcode/hw"
)

func quiet() *slog.Logger { return slog.New(slog.NewTextHandler(io.Discard, nil)) }

func vtInfo() ffargs.Info {
	return ffargs.Info{Encoders: map[string]bool{"h264_videotoolbox": true}}
}

func okRun(context.Context, []string) (string, error)   { return "", nil }
func okGrid(context.Context, string, uint64, int) error { return nil }

func TestValidateHWAccel(t *testing.T) {
	for _, v := range []string{"", "none", "smart", "videotoolbox"} {
		if err := validateTranscode(TranscodeOptions{HWAccel: v}); err != nil {
			t.Errorf("%q: %v", v, err)
		}
	}
	if validateTranscode(TranscodeOptions{HWAccel: "cuda9000"}) == nil {
		t.Error("unknown backend accepted")
	}
	if validateTranscode(TranscodeOptions{HWDecode: "maybe"}) == nil {
		t.Error("bad HWDecode accepted")
	}
}

func TestHWStateOffIsSoftware(t *testing.T) {
	var h *hwState
	if h.active() != ffargs.BackendSoftware || h.report() != nil || h.policyBase().Mode != "" {
		t.Error("nil state must be software")
	}
	h.close()
}

// With hardware off the probe still runs so the admin can see what the host can
// do, but nothing it finds is used: streams stay software, and no HEVC, AV1 or
// HDR is offered on its account.
func TestHWStateOffProbesButNeverEncodes(t *testing.T) {
	for _, mode := range []string{"", HWAccelNone} {
		h := &hwState{mode: mode, off: true, logger: quiet()}
		h.run(context.Background(), hw.Config{FFmpeg: "ffmpeg", Run: okRun, Grid: okGrid}, vtInfo(), "darwin", emptyFS{})
		found := false
		for _, s := range h.report() {
			found = found || (s.Name == string(ffargs.BackendVideoToolbox) && s.Usable)
		}
		if !found {
			t.Errorf("mode %q: report %+v has no usable videotoolbox", mode, h.report())
		}
		if h.active() != ffargs.BackendSoftware {
			t.Errorf("mode %q: active = %q, want software", mode, h.active())
		}
		if h.codecs() != nil || h.toneMapAny() {
			t.Errorf("mode %q: offers codecs %v or HDR", mode, h.codecs())
		}
	}
}

func runState(mode, goos string, info ffargs.Info, run hw.Runner) *hwState {
	h := &hwState{mode: mode, logger: quiet()}
	h.run(context.Background(), hw.Config{FFmpeg: "ffmpeg", Run: run, Grid: okGrid}, info, goos, emptyFS{})
	return h
}

func TestHWStateSmartPicksVideoToolbox(t *testing.T) {
	h := runState(HWAccelSmart, "darwin", vtInfo(), okRun)
	if h.active() != ffargs.BackendVideoToolbox {
		t.Fatalf("active %q", h.active())
	}
	rep := h.report()
	if len(rep) != 2 || rep[0].Name != "videotoolbox" || !rep[0].Usable || rep[1].Name != "software" {
		t.Fatalf("%+v", rep)
	}
}

func TestHWStateFallsBackToSoftware(t *testing.T) {
	fail := func(context.Context, []string) (string, error) { return "libva: driver error", errors.New("exit 1") }
	h := runState("videotoolbox", "darwin", vtInfo(), fail)
	if h.active() != ffargs.BackendSoftware {
		t.Error("failed backend became active")
	}
	if rep := h.report(); rep[0].Usable || rep[0].Reason != hw.ReasonDriverError {
		t.Errorf("%+v", rep)
	}
	// An encoder missing from ffmpeg is reported, not run.
	h = runState("videotoolbox", "darwin", ffargs.Info{}, okRun)
	if rep := h.report(); rep[0].Reason != hw.ReasonEncoderMissing || h.active() != ffargs.BackendSoftware {
		t.Errorf("%+v", rep)
	}
}

func TestHWStatePolicyInput(t *testing.T) {
	h := runState(HWAccelSmart, "darwin", vtInfo(), okRun)
	h.prefer, h.max = "speed", 2
	in := h.policyBase()
	if in.Mode != "smart" || in.Prefer != "speed" || in.MaxSessions != 2 || in.SoftwareSpd <= 0 || len(in.Report) != 2 {
		t.Errorf("%+v", in)
	}
}

func TestValidateHWOptions(t *testing.T) {
	if validateTranscode(TranscodeOptions{HWPrefer: "turbo"}) == nil || validateTranscode(TranscodeOptions{HWMaxSessions: -1}) == nil {
		t.Error("bad option accepted")
	}
	if err := validateTranscode(TranscodeOptions{HWPrefer: "speed", HWMaxSessions: 3}); err != nil {
		t.Error(err)
	}
}

// New returns before the probe ends: a probe that cannot run leaves the engine
// in software, and close cancels it (plan §7.3, HG2).
func TestHWStateBackgroundProbe(t *testing.T) {
	if runtime.GOOS != "darwin" {
		t.Skip("candidates are darwin only")
	}
	h := newHWState(HWAccelSmart, "", "", 0, "/nonexistent/ffmpeg", vtInfo(), quiet())
	if h == nil {
		t.Fatal("no state")
	}
	h.close() // must not hang
	if h.active() != ffargs.BackendSoftware {
		t.Error("nonexistent ffmpeg became active")
	}
}

type emptyFS struct{}

func (emptyFS) Glob(string) []string           { return nil }
func (emptyFS) ReadFile(string) (string, bool) { return "", false }

func hevcInfo() ffargs.Info {
	return ffargs.Info{Encoders: map[string]bool{"h264_videotoolbox": true, "hevc_videotoolbox": true}}
}

// P7: a backend lists the codecs whose probe passed, and the engine offers
// exactly those.
func TestHWStateCodecs(t *testing.T) {
	h := runState(HWAccelSmart, "darwin", hevcInfo(), okRun)
	if got := h.codecs(); len(got) != 1 || got[0] != "hevc" {
		t.Fatalf("codecs = %v", got)
	}
	if rep := h.report(); len(rep[0].Codecs) != 2 || rep[0].Codecs[1] != "hevc" {
		t.Errorf("report codecs = %v", rep[0].Codecs)
	}
	// The hevc probe failing leaves the backend usable for h264 only.
	failHEVC := func(_ context.Context, argv []string) (string, error) {
		for _, a := range argv {
			if a == "hevc_videotoolbox" {
				return "Error: not supported", errors.New("exit 1")
			}
		}
		return "", nil
	}
	h = runState(HWAccelSmart, "darwin", hevcInfo(), failHEVC)
	if h.codecs() != nil || !h.report()[0].Usable {
		t.Errorf("codecs %v, report %+v", h.codecs(), h.report())
	}
	// Software alone offers nothing beyond h264.
	if (&hwState{}).codecs() != nil || (*hwState)(nil).codecs() != nil {
		t.Error("empty state offers codecs")
	}
}

// P6: the probe keeps a chain only when it passed, and a failing device chain
// leaves the backend on a software chain.
func TestProbeToneMaps(t *testing.T) {
	info := ffargs.Info{Filters: map[string]bool{"zscale": true, "tonemap": true, "tonemap_videotoolbox": true}}
	sts := []hw.Status{{Name: "videotoolbox", Usable: true, Profile: ffargs.Profile{Backend: ffargs.BackendVideoToolbox}}}
	h := &hwState{logger: slog.New(slog.NewTextHandler(io.Discard, nil))}
	run := func(vtLuma float64) map[string]ffargs.ToneMap {
		c := hw.Config{FFmpeg: "ffmpeg", Run: func(_ context.Context, argv []string) (string, error) {
			joined := strings.Join(argv, " ")
			var file string
			for _, a := range argv {
				if i := strings.Index(a, "file="); i >= 0 {
					file = a[i+5:]
				}
			}
			v := 150.0
			if strings.Contains(joined, "-vf format=yuv420p,signalstats") {
				v = 126.6
			} else if strings.Contains(joined, "tonemap_videotoolbox") {
				v = vtLuma
			}
			return "", os.WriteFile(file, []byte(fmt.Sprintf("lavfi.signalstats.YAVG=%v\n", v)), 0o644)
		}}
		m, _ := h.probeToneMaps(context.Background(), c, info, sts)
		return m
	}
	if m := run(150); m["videotoolbox"] != ffargs.ToneMapVT || m["software"] != ffargs.ToneMapZscale {
		t.Errorf("both pass: %v", m)
	}
	if m := run(126.6); m["videotoolbox"] != ffargs.ToneMapZscale {
		t.Errorf("a relabelling VT chain must fall back to zscale: %v", m)
	}
	h.tm = map[string]ffargs.ToneMap{}
	if h.toneMapAny() {
		t.Error("no chain passed")
	}
}

// Settings change while the engine runs: with the probe already done, switching
// the backend, the preference or the session cap needs no new probe and applies
// to the next stream.
func TestHWStateConfigureLive(t *testing.T) {
	h := &hwState{mode: HWAccelNone, off: true, logger: quiet()}
	h.run(context.Background(), hw.Config{FFmpeg: "ffmpeg", Run: okRun, Grid: okGrid}, hevcInfo(), "darwin", emptyFS{})
	if h.active() != ffargs.BackendSoftware {
		t.Fatalf("off: active = %q", h.active())
	}
	h.configure(HWSettings{Accel: string(ffargs.BackendVideoToolbox), Prefer: "efficiency", MaxSessions: 3, Decode: "on"})
	if h.active() != ffargs.BackendVideoToolbox {
		t.Errorf("on: active = %q, want videotoolbox", h.active())
	}
	if h.codecs() == nil {
		t.Error("on: no extra codecs offered")
	}
	h.configure(HWSettings{Accel: string(ffargs.BackendVideoToolbox), Prefer: "speed", MaxSessions: 3, Decode: "on"})
	if in := h.policyBase(); in.Prefer != "speed" || in.MaxSessions != 3 || !in.Decode {
		t.Errorf("policy base = %+v", in)
	}
	h.configure(HWSettings{Accel: HWAccelNone})
	if h.active() != ffargs.BackendSoftware || h.codecs() != nil {
		t.Errorf("off again: active %q, codecs %v", h.active(), h.codecs())
	}
}

// A new device is a new probe: the report stays as it was until the probe ends,
// then holds the new answer, and close stops a probe still running.
func TestHWStateDeviceChangeReprobes(t *testing.T) {
	if runtime.GOOS != "darwin" {
		t.Skip("candidates are darwin only")
	}
	root, stop := context.WithCancel(context.Background())
	h := &hwState{mode: HWAccelNone, off: true, logger: quiet(), root: root, stop: stop, info: vtInfo(),
		cfg: hw.Config{FFmpeg: "ffmpeg", Run: okRun, Grid: okGrid}}
	h.probe()
	h.wg.Wait()
	if len(h.report()) == 0 {
		t.Fatal("first probe stored nothing")
	}
	h.configure(HWSettings{Accel: HWAccelNone, Device: "/dev/dri/renderD129"})
	h.wg.Wait()
	h.mu.Lock()
	device := h.device
	h.mu.Unlock()
	if device != "/dev/dri/renderD129" || len(h.report()) == 0 {
		t.Errorf("device %q, report %+v", device, h.report())
	}
	h.close()
}

func TestSetHardwareRejectsBadValues(t *testing.T) {
	e := &Engine{hw: &hwState{logger: quiet()}}
	for _, s := range []HWSettings{{Accel: "bogus"}, {MaxSessions: -1}, {Prefer: "x"}, {Decode: "x"}} {
		if err := e.SetHardware(s); err == nil {
			t.Errorf("%+v accepted", s)
		}
	}
	if err := (&Engine{}).SetHardware(HWSettings{}); !errors.Is(err, ErrTranscodeOff) {
		t.Errorf("without transcoding: %v", err)
	}
}
