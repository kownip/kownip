package policy

import (
	"testing"
	"time"

	"github.com/kownip/vod/internal/transcode/ffargs"
	"github.com/kownip/vod/internal/transcode/hw"
)

func vtOK() []hw.Status {
	return []hw.Status{{Name: "videotoolbox", Usable: true, Speed: 7.9, Profile: ffargs.Profile{Backend: ffargs.BackendVideoToolbox}}, {Name: "software", Usable: true}}
}

func base() Input {
	return Input{GOOS: "darwin", Mode: "smart", Report: vtOK(), SoftwareSpd: 13, SegmentMS: 4000,
		Source: Source{Width: 1920, Height: 1080, FPS: 23.976}}
}

// HG6: one row per item of plan §8.2 and §9.
func TestChoose(t *testing.T) {
	vt := ffargs.Profile{Backend: ffargs.BackendVideoToolbox}
	mut := func(f func(*Input)) Input { in := base(); f(&in); return in }
	cases := []struct {
		name   string
		in     Input
		want   ffargs.Profile
		reason string
	}{
		{"off", mut(func(i *Input) { i.Mode = "" }), ffargs.Profile{}, ReasonOff},
		{"none", mut(func(i *Input) { i.Mode = "none" }), ffargs.Profile{}, ReasonOff},
		{"probe pending", mut(func(i *Input) { i.Report = nil }), ffargs.Profile{}, ReasonProbePending},
		{"smart efficient", base(), vt, ReasonHardware},
		{"named backend", mut(func(i *Input) { i.Mode = "videotoolbox" }), vt, ReasonHardware},
		{"named unusable", mut(func(i *Input) {
			i.Mode = "videotoolbox"
			i.Report = []hw.Status{{Name: "videotoolbox", Reason: hw.ReasonDriverError}}
		}), ffargs.Profile{}, ReasonUnusable},
		{"named not probed", mut(func(i *Input) { i.Mode = "vaapi" }), ffargs.Profile{}, ReasonUnusable},
		{"smart none", mut(func(i *Input) {
			i.Report = []hw.Status{{Name: "videotoolbox", Usable: true, Speed: 1, Profile: ffargs.Profile{Backend: ffargs.BackendVideoToolbox}}}
		}), ffargs.Profile{}, ReasonSmartNone},
		{"degraded", mut(func(i *Input) { i.Degraded = map[string]bool{"videotoolbox": true} }), ffargs.Profile{}, ReasonDegraded},
		{"source too big", mut(func(i *Input) { i.Source.Width, i.Source.Height = 8192, 4320 }), ffargs.Profile{}, ReasonSource},
		{"hdr no tonemap", mut(func(i *Input) { i.Source.HDR = true }), ffargs.Profile{}, ReasonHDR},
		{"hdr with tonemap", mut(func(i *Input) {
			i.Source.HDR = true
			i.ToneMap = map[string]ffargs.ToneMap{"videotoolbox": ffargs.ToneMapZscale}
		}), vt, ReasonHardware},
		{"max sessions reached", mut(func(i *Input) { i.MaxSessions = 2; i.HWInUse = 2 }), ffargs.Profile{}, ReasonMaxSessions},
		{"max sessions free", mut(func(i *Input) { i.MaxSessions = 2; i.HWInUse = 1 }), vt, ReasonHardware},
		{"bulk, software faster", mut(func(i *Input) { i.Intent = IntentBulk }), ffargs.Profile{}, ReasonFastSoftware},
		{"speed, software faster", mut(func(i *Input) { i.Prefer = PreferSpeed }), ffargs.Profile{}, ReasonFastSoftware},
		{"bulk, hardware faster", mut(func(i *Input) { i.Intent = IntentBulk; i.SoftwareSpd = 3 }), vt, ReasonFast},
		{"bulk, software unknown", mut(func(i *Input) { i.Intent = IntentBulk; i.SoftwareSpd = 0 }), vt, ReasonFast},
	}
	for _, c := range cases {
		got := Choose(c.in)
		if got.Profile != c.want || got.Reason != c.reason {
			t.Errorf("%s: got %+v, want %+v / %s", c.name, got, c.want, c.reason)
		}
	}
}

func TestGridStrategyG(t *testing.T) {
	g := base()
	g.Mode = "videotoolbox"
	g.Report = []hw.Status{{Name: "videotoolbox", Usable: true, Speed: 8, FixedGOP: true, Profile: ffargs.Profile{Backend: ffargs.BackendVideoToolbox}}}
	g.Source.FPS = 25 // 25 x 4 s = 100 frames
	if d := Choose(g); d.Reason != ReasonHardware {
		t.Errorf("25 fps: %+v", d)
	}
	g.Source.FPS = 23.976 // 95.904 frames
	if d := Choose(g); d.Reason != ReasonGrid {
		t.Errorf("23.976 fps: %+v", d)
	}
	g.Source.FPS, g.Source.VFR = 25, true
	if d := Choose(g); d.Reason != ReasonGrid {
		t.Errorf("vfr: %+v", d)
	}
}

// HG5: three failures within five minutes degrade a backend for ten.
func TestHealth(t *testing.T) {
	h := NewHealth()
	t0 := time.Unix(1000, 0)
	h.Fail("videotoolbox", t0)
	h.Fail("videotoolbox", t0.Add(time.Minute))
	if h.Degraded(t0.Add(2 * time.Minute))["videotoolbox"] {
		t.Fatal("degraded after 2 failures")
	}
	h.Fail("videotoolbox", t0.Add(2*time.Minute))
	if !h.Degraded(t0.Add(3 * time.Minute))["videotoolbox"] {
		t.Fatal("not degraded after 3 failures")
	}
	if h.Degraded(t0.Add(13 * time.Minute))["videotoolbox"] {
		t.Fatal("still degraded after the cooldown")
	}
	// Failures older than the window do not count.
	h = NewHealth()
	h.Fail("x", t0)
	h.Fail("x", t0.Add(time.Minute))
	h.Fail("x", t0.Add(10*time.Minute))
	if h.Degraded(t0.Add(11 * time.Minute))["x"] {
		t.Fatal("old failures counted")
	}
}

func TestFullMode(t *testing.T) {
	in := base()
	in.Decode = true
	if d := Choose(in); !d.Profile.Full || d.Profile.Backend != ffargs.BackendVideoToolbox {
		t.Fatalf("decode on: %+v", d)
	}
	in.Burn = true
	if d := Choose(in); d.Profile.Full {
		t.Errorf("full mode with burn-in: %+v", d)
	}
	in.Burn, in.Decode = false, false
	if d := Choose(in); d.Profile.Full {
		t.Errorf("full mode with decode off: %+v", d)
	}
}

// P7: HEVC and AV1 are hardware-only.
func TestCodecChoice(t *testing.T) {
	in := base()
	in.Report[0].Codecs = []string{"h264", "hevc"}
	in.Codec = "hevc"
	d := Choose(in)
	if !d.Profile.Hardware() || d.Profile.Codec != "hevc" {
		t.Fatalf("hevc with a passing backend: %+v", d)
	}
	in.Codec = "av1"
	if d := Choose(in); d.Reason != ReasonCodecUnavailable || d.Profile.Hardware() {
		t.Errorf("av1 nobody passed: %+v", d)
	}
	in.Codec = "hevc"
	in.Degraded = map[string]bool{"videotoolbox": true}
	if d := Choose(in); d.Reason != ReasonCodecUnavailable {
		t.Errorf("hevc on a degraded backend must not fall to software: %+v", d)
	}
	in.Degraded, in.Mode = nil, "none"
	if d := Choose(in); d.Reason != ReasonCodecUnavailable {
		t.Errorf("hevc with hardware off: %+v", d)
	}
}

// P6 / HG10: an HDR source runs only with a chain that passed the probe.
func TestToneMapChoice(t *testing.T) {
	in := base()
	in.Source.HDR = true
	if d := Choose(in); d.ToneMap != ffargs.ToneMapNone || d.Reason != ReasonHDR {
		t.Errorf("no chain: %+v", d)
	}
	in.ToneMap = map[string]ffargs.ToneMap{"software": ffargs.ToneMapZscale}
	if d := Choose(in); d.Profile.Hardware() || d.ToneMap != ffargs.ToneMapZscale {
		t.Errorf("software chain only: %+v", d)
	}
	in.ToneMap["videotoolbox"] = ffargs.ToneMapVT
	if d := Choose(in); d.Reason != ReasonHDR || d.ToneMap != ffargs.ToneMapZscale {
		t.Errorf("VT chain needs full mode: %+v", d)
	}
	in.Decode = true
	if d := Choose(in); !d.Profile.Full || d.ToneMap != ffargs.ToneMapVT {
		t.Errorf("VT chain, full: %+v", d)
	}
	in.Burn = true
	if d := Choose(in); d.Profile.Hardware() || d.ToneMap != ffargs.ToneMapZscale {
		t.Errorf("VT chain with burn-in: %+v", d)
	}
}
