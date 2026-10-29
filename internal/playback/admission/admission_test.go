package admission

import (
	"testing"
	"time"

	"github.com/kownip/moss/internal/vodengine"
)

type clock struct{ t time.Time }

func (c *clock) now() time.Time { return c.t }

func newLimiter(t *testing.T, maxStreams, vodMax int, ttl time.Duration) (*Limiter, *clock) {
	t.Helper()
	clk := &clock{t: time.Date(2026, 10, 27, 12, 0, 0, 0, time.UTC)}
	l := New(maxStreams, vodMax, ttl)
	l.now = clk.now
	return l, clk
}

func spec(height int) *vodengine.TranscodeSpec {
	return &vodengine.TranscodeSpec{VideoCodec: "h264", MaxHeight: height}
}

func TestUnderCapIsAdmitted(t *testing.T) {
	l, _ := newLimiter(t, 2, 0, time.Hour)

	for i, id := range []string{"a", "b"} {
		if retry, ok := l.Admit(id, spec(720)); !ok {
			t.Fatalf("Admit %d refused, retryAfter %v", i, retry)
		}
	}
}

func TestOverCapIsRefusedWithRetryHint(t *testing.T) {
	l, _ := newLimiter(t, 1, 0, time.Hour)

	if _, ok := l.Admit("a", spec(720)); !ok {
		t.Fatal("first Admit refused")
	}
	retry, ok := l.Admit("b", spec(720))
	if ok {
		t.Fatal("second Admit admitted over the cap")
	}
	if retry != RetryAfter {
		t.Errorf("retryAfter = %v, want %v", retry, RetryAfter)
	}
}

func TestUnlimitedWhenZero(t *testing.T) {
	l, _ := newLimiter(t, 0, 0, time.Hour)

	for i := 0; i < 50; i++ {
		if _, ok := l.Admit("a", spec(720)); !ok {
			t.Fatalf("Admit %d refused with no caps", i)
		}
	}
}

func TestExpiredSlotsFreeCapacity(t *testing.T) {
	l, clk := newLimiter(t, 1, 0, time.Hour)

	if _, ok := l.Admit("a", spec(720)); !ok {
		t.Fatal("first Admit refused")
	}
	clk.t = clk.t.Add(time.Hour + time.Second)
	if _, ok := l.Admit("b", spec(720)); !ok {
		t.Fatal("Admit refused after the first slot's link expired")
	}
}

func TestEndEventReleasesTheStreamViewers(t *testing.T) {
	l, _ := newLimiter(t, 2, 0, time.Hour)
	id, s := "a", spec(720)

	if _, ok := l.Admit(id, s); !ok {
		t.Fatal("first Admit refused")
	}
	l.Observe(vodengine.TranscodeEvent{Kind: "start", ID: id, Spec: *s, Running: 1})
	if _, ok := l.Admit(id, s); !ok {
		t.Fatal("second viewer of the same stream refused")
	}
	if _, ok := l.Admit("b", spec(480)); ok {
		t.Fatal("a third viewer was admitted over the cap")
	}

	l.Observe(vodengine.TranscodeEvent{Kind: "end", ID: id, Spec: *s, Reason: "idle", Running: 0})
	if _, ok := l.Admit("b", spec(480)); !ok {
		t.Fatal("Admit refused after the stream ended")
	}
}

func TestTransientEndKeepsTheViewers(t *testing.T) {
	l, _ := newLimiter(t, 1, 0, time.Hour)
	id, s := "a", spec(720)

	l.Admit(id, s)
	l.Observe(vodengine.TranscodeEvent{Kind: "start", ID: id, Spec: *s, Running: 1})
	l.Observe(vodengine.TranscodeEvent{Kind: "end", ID: id, Spec: *s, Reason: "seek", Running: 0})
	if _, ok := l.Admit("b", spec(480)); ok {
		t.Fatal("a seek freed its viewer's slot")
	}
}

func TestVodCapRefusesANewStream(t *testing.T) {
	l, _ := newLimiter(t, 0, 1, time.Hour)

	l.Observe(vodengine.TranscodeEvent{Kind: "start", ID: "a", Spec: *spec(720), Running: 1})
	retry, ok := l.Admit("b", spec(480))
	if ok {
		t.Fatal("Admit admitted a second stream over vod's cap")
	}
	if retry != RetryAfter {
		t.Errorf("retryAfter = %v, want %v", retry, RetryAfter)
	}
}

func TestVodCapLetsAViewerShareTheRunningStream(t *testing.T) {
	l, _ := newLimiter(t, 0, 1, time.Hour)
	id := "a"

	l.Observe(vodengine.TranscodeEvent{Kind: "start", ID: id, Spec: *spec(720), Running: 1})
	if _, ok := l.Admit(id, spec(720)); !ok {
		t.Fatal("a viewer of the running stream was refused at vod's cap")
	}
	// A different quality is a different stream, so it needs its own run.
	if _, ok := l.Admit(id, spec(480)); ok {
		t.Fatal("a different quality was admitted over vod's cap")
	}
}

func TestRejectCallbackFires(t *testing.T) {
	rejections := 0
	clk := &clock{t: time.Date(2026, 10, 27, 12, 0, 0, 0, time.UTC)}
	l := New(1, 0, time.Hour, WithOnReject(func() { rejections++ }))
	l.now = clk.now

	l.Admit("a", spec(720))
	l.Admit("b", spec(720))
	if rejections != 1 {
		t.Errorf("rejections = %d, want 1", rejections)
	}
}

func TestConcurrentAdmitHonoursTheCap(t *testing.T) {
	l, _ := newLimiter(t, 4, 0, time.Hour)

	const n = 40
	results := make(chan bool, n)
	for i := 0; i < n; i++ {
		go func() {
			_, ok := l.Admit("a", spec(720))
			results <- ok
		}()
	}
	admitted := 0
	for i := 0; i < n; i++ {
		if <-results {
			admitted++
		}
	}
	if admitted != 4 {
		t.Errorf("admitted = %d, want 4", admitted)
	}
}

func TestActiveCountsLiveViewers(t *testing.T) {
	l, clk := newLimiter(t, 4, 0, time.Hour)

	if got := l.Active(); got != 0 {
		t.Errorf("Active with no viewers = %d, want 0", got)
	}
	l.Admit("a", spec(720))
	l.Admit("a", spec(720))
	l.Admit("b", spec(480))
	if got := l.Active(); got != 3 {
		t.Errorf("Active = %d, want 3", got)
	}

	clk.t = clk.t.Add(time.Hour + time.Second)
	if got := l.Active(); got != 0 {
		t.Errorf("Active after the links expired = %d, want 0", got)
	}
}

func TestCapsCanChangeLive(t *testing.T) {
	l := New(1, 0, time.Hour)
	if _, ok := l.Admit("a", nil); !ok {
		t.Fatal("first viewer refused")
	}
	if _, ok := l.Admit("b", nil); ok {
		t.Fatal("second viewer admitted over a cap of 1")
	}
	l.SetMaxStreams(2)
	if _, ok := l.Admit("b", nil); !ok {
		t.Fatal("second viewer refused after the cap was raised")
	}
	l.SetMaxStreams(0)
	if _, ok := l.Admit("c", nil); !ok {
		t.Fatal("viewer refused with no cap")
	}
}
