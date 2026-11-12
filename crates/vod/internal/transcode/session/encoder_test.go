package session

import (
	"sync/atomic"
	"testing"

	"github.com/kownip/vod/internal/transcode/ffargs"
	"github.com/kownip/vod/internal/transcode/policy"
)

var vtProfile = ffargs.Profile{Backend: ffargs.BackendVideoToolbox}

func hwPolicy(on *atomic.Bool) func(policy.Input) policy.Decision {
	return func(policy.Input) policy.Decision {
		if on == nil || on.Load() {
			return policy.Decision{Profile: vtProfile, Reason: policy.ReasonHardware}
		}
		return policy.Decision{Reason: policy.ReasonOff}
	}
}

func (h *harness) startEvents() []Event {
	h.evMu.Lock()
	defer h.evMu.Unlock()
	var out []Event
	for _, e := range h.events {
		if e.Kind == "start" {
			out = append(out, e)
		}
	}
	return out
}

// HG6 (integration part): a stream that started on one encoder uses the same
// encoder for a run started later by a seek, even after the policy changed
// (plan §8.1).
func TestEncoderFixedPerStream(t *testing.T) {
	var hwOn atomic.Bool
	hwOn.Store(true)
	h := newHarness(t, "memory", func(cfg *Config, _ *fakeStarter) { cfg.Policy = hwPolicy(&hwOn) })
	defer h.finish()

	h.requestKey(bg, testKey("A"), 0)
	h.waitRuns(1)
	hwOn.Store(false)
	h.requestKey(bg, testKey("A"), 9) // too far for run 1: a second run of the same stream
	h.waitRuns(2)
	h.requestKey(bg, testKey("B"), 0) // a new stream follows the new policy
	h.waitRuns(3)

	var got []string
	for _, e := range h.startEvents() {
		got = append(got, e.Encoder)
	}
	want := []string{"videotoolbox", "videotoolbox", ""}
	if len(got) != 3 || got[0] != want[0] || got[1] != want[1] || got[2] != want[2] {
		t.Fatalf("start encoders = %q, want %q", got, want)
	}
}

func TestHashEncoder(t *testing.T) {
	a := testKey("A")
	b := a
	b.Encoder = vtProfile
	if a.Hash() == b.Hash() {
		t.Error("hardware and software streams share a hash")
	}
	c := a
	c.Intent = "bulk"
	if a.Hash() != c.Hash() {
		t.Error("Intent changed the hash")
	}
}

// A hardware run too far ahead is stopped, not paused (plan D12): hardware
// sessions do not survive a long SIGSTOP.
func TestHardwareRunStopsInsteadOfPausing(t *testing.T) {
	h := newHarness(t, "memory", func(cfg *Config, _ *fakeStarter) {
		cfg.MaxAhead = 2
		cfg.Policy = hwPolicy(nil)
	})
	defer h.finish()
	ch := h.requestKey(bg, testKey("A"), 0)
	fr := h.run(0)
	for k := 0; k < 4; k++ {
		fr.emit(k)
	}
	h.seg(ch)
	h.waitFor("run to stop", func() bool { return h.proc(fr).stopCount() > 0 })
	if h.proc(fr).pauseCount() != 0 {
		t.Error("hardware run was paused")
	}
}

// The policy sees the stream's own facts and the hardware streams in use.
func TestPolicyInput(t *testing.T) {
	var seen []policy.Input
	h := newHarness(t, "memory", func(cfg *Config, _ *fakeStarter) {
		cfg.PolicyBase = func() policy.Input { return policy.Input{Mode: "smart", MaxSessions: 1} }
		cfg.Policy = func(in policy.Input) policy.Decision {
			seen = append(seen, in)
			if in.MaxSessions > 0 && in.HWInUse >= in.MaxSessions {
				return policy.Decision{Reason: policy.ReasonMaxSessions}
			}
			return policy.Decision{Profile: vtProfile, Reason: policy.ReasonHardware}
		}
	})
	defer h.finish()
	kb := testKey("B")
	kb.Intent = "bulk"
	h.requestKey(bg, testKey("A"), 0)
	h.waitRuns(1)
	h.requestKey(bg, kb, 0)
	h.waitRuns(2)
	if len(seen) != 2 || seen[0].HWInUse != 0 || seen[1].HWInUse != 1 || seen[1].Intent != policy.IntentBulk || seen[0].Mode != "smart" {
		t.Fatalf("inputs: %+v", seen)
	}
	ev := h.startEvents()
	if ev[0].EncoderWhy != policy.ReasonHardware || ev[1].EncoderWhy != policy.ReasonMaxSessions || ev[1].Encoder != "" {
		t.Fatalf("events: %+v", ev)
	}
}
