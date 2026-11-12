package session

import (
	"errors"
	"testing"

	"github.com/kownip/vod/internal/transcode/ffargs"
	"github.com/kownip/vod/internal/transcode/policy"
)

// HG5: a hardware run that fails before the stream's first segment is replaced
// by one software restart and the waiting request is served from it.
func TestHardwareFailureBeforeFirstSegmentRestartsInSoftware(t *testing.T) {
	h := newHarness(t, "memory", func(cfg *Config, _ *fakeStarter) { cfg.Policy = hwPolicy(nil) })
	defer h.finish()

	ch := h.requestKey(bg, testKey("A"), 0)
	h.proc(h.run(0)).finish(errors.New("exit status 187"), "Error encoding frame: -17691")
	h.run(1).emit(0) // the software restart
	if got := h.body(ch); got != "run2:0" {
		t.Fatalf("segment = %q, want the software run's", got)
	}
	starts := h.startEvents()
	if len(starts) != 2 || starts[0].Encoder != "videotoolbox" || starts[1].Encoder != "" ||
		starts[1].EncoderWhy != policy.ReasonHardwareFailed {
		t.Fatalf("start events: %+v", starts)
	}
}

// After a segment was served, a hardware failure is the plain transcode error and
// no software run starts (a software retry there would mix encoders, plan §8.3).
func TestHardwareFailureAfterServedSegmentIsAnError(t *testing.T) {
	h := newHarness(t, "memory", func(cfg *Config, _ *fakeStarter) { cfg.Policy = hwPolicy(nil) })
	defer h.finish()

	first := h.requestKey(bg, testKey("A"), 0)
	fr := h.run(0)
	fr.emit(0)
	h.body(first)
	next := h.requestKey(bg, testKey("A"), 1)
	h.waitFor("request 1 to wait on the run", func() bool { return h.waitersOf(fr) == 1 })
	h.proc(fr).finish(errors.New("exit status 187"), "Error encoding frame")
	h.wantErr(next, ErrEncoder)
	if n := len(h.startEvents()); n != 1 {
		t.Fatalf("start events = %d, want 1 (no software run)", n)
	}
}

// After three failures the backend is degraded and a new stream starts in
// software, with the real policy's reason.
func TestRepeatedHardwareFailuresDegradeBackend(t *testing.T) {
	h := newHarness(t, "memory", func(cfg *Config, _ *fakeStarter) {
		cfg.PolicyBase = func() policy.Input { return policy.Input{Mode: "videotoolbox"} }
		cfg.Policy = func(in policy.Input) policy.Decision {
			if in.Degraded["videotoolbox"] {
				return policy.Decision{Reason: policy.ReasonDegraded}
			}
			return policy.Decision{Profile: vtProfile, Reason: policy.ReasonHardware}
		}
	})
	defer h.finish()

	for i, id := range []string{"A", "B", "C"} {
		ch := h.requestKey(bg, testKey(id), 0)
		h.proc(h.run(2*i)).finish(errors.New("exit status 187"), "boom")
		h.run(2*i + 1).emit(0) // software restart
		h.body(ch)
	}
	h.requestKey(bg, testKey("D"), 0)
	h.waitRuns(7)
	starts := h.startEvents()
	last := starts[len(starts)-1]
	if last.Encoder != "" || last.EncoderWhy != policy.ReasonDegraded {
		t.Fatalf("new stream after three failures: %+v", last)
	}
}

// P7: HEVC has no software encoder, so a hardware failure is the plain error
// even before the first segment, and a stream with no hardware for it is refused.
func TestHEVCHasNoSoftwareRestart(t *testing.T) {
	h := newHarness(t, "memory", func(cfg *Config, _ *fakeStarter) { cfg.Policy = hwPolicy(nil) })
	defer h.finish()
	k := testKey("H")
	k.Spec.VideoCodec = "hevc"
	k.FMP4 = true
	ch := h.requestKey(bg, k, 0)
	h.proc(h.run(0)).finish(errors.New("exit status 187"), "boom")
	h.wantErr(ch, ErrEncoder)
	if n := len(h.startEvents()); n != 1 {
		t.Fatalf("start events = %d, want 1 (no software restart)", n)
	}
}

func TestHEVCWithoutHardwareIsRefused(t *testing.T) {
	h := newHarness(t, "memory", func(cfg *Config, _ *fakeStarter) {
		cfg.Policy = func(policy.Input) policy.Decision {
			return policy.Decision{Reason: policy.ReasonCodecUnavailable}
		}
	})
	defer h.finish()
	k := testKey("H")
	k.Spec.VideoCodec = "hevc"
	k.FMP4 = true
	h.wantErr(h.requestKey(bg, k, 0), ErrCodecUnavailable)
	if _, err := h.m.Init(bg, k, nil); !errors.Is(err, ErrCodecUnavailable) {
		t.Errorf("Init err = %v", err)
	}
}

// P6 / HG10: an HDR stream with no chain is refused; with one it is pinned with
// the chain, and a hardware failure restarts only where a software chain exists.
func TestHDRNeedsAToneMap(t *testing.T) {
	h := newHarness(t, "memory", func(cfg *Config, _ *fakeStarter) {
		cfg.Policy = func(in policy.Input) policy.Decision {
			return policy.Decision{Reason: policy.ReasonHDR}
		}
	})
	defer h.finish()
	k := testKey("HDR")
	k.HDR = true
	h.wantErr(h.requestKey(bg, k, 0), ErrHDRUnavailable)

	h2 := newHarness(t, "memory", func(cfg *Config, _ *fakeStarter) {
		cfg.Policy = func(in policy.Input) policy.Decision {
			return policy.Decision{Reason: policy.ReasonHardware, ToneMap: ffargs.ToneMapZscale}
		}
	})
	defer h2.finish()
	k2 := testKey("HDR2")
	k2.HDR = true
	pinned, err := h2.m.pin(k2)
	if err != nil || pinned.ToneMap != ffargs.ToneMapZscale {
		t.Fatalf("pin = %+v, %v", pinned, err)
	}
	if k2.Hash() == testKey("HDR2").Hash() {
		t.Error("an HDR stream must not share a hash with its SDR twin")
	}
}
