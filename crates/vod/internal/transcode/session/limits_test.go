package session

import (
	"context"
	"errors"
	"fmt"
	"io"
	"math/rand"
	"sync"
	"testing"
	"time"
)

func (h *harness) countEvents(kind string) int {
	h.evMu.Lock()
	defer h.evMu.Unlock()
	n := 0
	for _, e := range h.events {
		if e.Kind == kind {
			n++
		}
	}
	return n
}

func TestCapacity(t *testing.T) {
	forEachStorage(t, func(t *testing.T, storage string) {
		t.Run("live runs are never stopped to make room", func(t *testing.T) {
			h := newHarness(t, storage, func(cfg *Config, _ *fakeStarter) { cfg.MaxConcurrent = 2 })
			defer h.finish()

			a := h.requestKey(bg, testKey("A"), 0)
			h.waitRuns(1)
			b := h.requestKey(bg, testKey("B"), 0)
			h.waitRuns(2)
			h.wantErr(h.requestKey(bg, testKey("C"), 0), ErrBusy)

			if n := h.countEvents("reject"); n != 1 {
				t.Fatalf("reject events = %d, want 1", n)
			}
			for i := 0; i < 2; i++ {
				if n := h.proc(h.run(i)).stopCount(); n != 0 {
					t.Fatalf("run %d stopped to make room for a rejected stream", i+1)
				}
			}
			h.reg.get(0).emit(0)
			if got := h.body(a); got != "run1:0" {
				t.Fatalf("A = %q", got)
			}
			h.reg.get(1).emit(0)
			if got := h.body(b); got != "run2:0" {
				t.Fatalf("B = %q", got)
			}
		})

		t.Run("an abandoned run is reclaimed before rejecting", func(t *testing.T) {
			h := newHarness(t, storage, func(cfg *Config, _ *fakeStarter) { cfg.MaxConcurrent = 2 })
			defer h.finish()

			a := h.requestKey(bg, testKey("A"), 0)
			h.waitRuns(1)
			ctx, cancel := context.WithCancel(bg)
			b := h.requestKey(ctx, testKey("B"), 0)
			h.waitRuns(2)
			cancel()
			h.wantErr(b, context.Canceled)

			d := h.requestKey(bg, testKey("C"), 0)
			h.waitRuns(3)
			h.reg.get(2).emit(0)
			if got := h.body(d); got != "run3:0" {
				t.Fatalf("C = %q", got)
			}
			if e := h.waitEnd(2); e.Reason != "seek" {
				t.Fatalf("abandoned run ended with %q, want seek", e.Reason)
			}
			h.reg.get(0).emit(0)
			h.body(a)
		})

		t.Run("an idle run is reclaimed before rejecting", func(t *testing.T) {
			h := newHarness(t, storage, func(cfg *Config, _ *fakeStarter) {
				cfg.MaxConcurrent = 1
				cfg.IdleTimeout = 60 * time.Second
			})
			defer h.finish()

			a := h.requestKey(bg, testKey("A"), 0)
			h.waitRuns(1)
			h.reg.get(0).emit(0)
			h.body(a)

			// Idle for more than IdleTimeout/2, with no waiter, so the run is
			// evicted for the new stream.
			h.clock.Add(31 * time.Second)
			d := h.requestKey(bg, testKey("B"), 0)
			h.waitRuns(2)
			h.reg.get(1).emit(0)
			if got := h.body(d); got != "run2:0" {
				t.Fatalf("B = %q", got)
			}
			if e := h.waitEnd(1); e.Reason != "evicted" {
				t.Fatalf("idle run ended with %q, want evicted", e.Reason)
			}
		})
	})
}

func TestTimeoutAndCancel(t *testing.T) {
	forEachStorage(t, func(t *testing.T, storage string) {
		h := newHarness(t, storage, func(cfg *Config, _ *fakeStarter) {
			cfg.SegmentTimeout = 50 * time.Millisecond
		})
		defer h.finish()

		h.wantErr(h.request(bg, 0), ErrTimeout)
		fr := h.run(0)
		if n := h.proc(fr).stopCount(); n != 0 {
			t.Fatalf("a timed-out request stopped its run")
		}
		ch := h.request(bg, 0)
		fr.emit(0)
		if got := h.body(ch); got != "run1:0" {
			t.Fatalf("after the timeout: %q", got)
		}

		ctx, cancel := context.WithCancel(bg)
		ch = h.requestKey(ctx, h.key, 1)
		h.waitFor("the cancelled request to wait", func() bool { return h.waitersOf(fr) == 1 })
		start := time.Now()
		cancel()
		h.wantErr(ch, context.Canceled)
		if d := time.Since(start); d > time.Second {
			t.Fatalf("cancelled request took %v to return", d)
		}
		if n := h.proc(fr).stopCount(); n != 0 {
			t.Fatalf("a cancelled request stopped its run")
		}
	})
}

// On a platform without SIGSTOP (plan D12) a run that is too far ahead is
// stopped, and the first missing segment starts a new run when it is asked for.
func TestThrottleWithoutPause(t *testing.T) {
	forEachStorage(t, func(t *testing.T, storage string) {
		h := newHarness(t, storage, func(cfg *Config, st *fakeStarter) {
			cfg.MaxAhead = 2
			st.pauseUnsupported = true
		})
		defer h.finish()

		first := h.request(bg, 0)
		fr := h.run(0)
		fr.emit(0)
		h.body(first)
		fr.emit(1)
		fr.emit(2) // next is now 3, more than MaxAhead past segment 0

		if e := h.waitEnd(1); e.Reason != "ahead" {
			t.Fatalf("run ended with %q, want ahead", e.Reason)
		}
		for k := 0; k <= 2; k++ {
			if got := h.body(h.request(bg, k)); got != fmt.Sprintf("run1:%d", k) {
				t.Fatalf("segment %d = %q", k, got)
			}
		}
		if n := h.starter.startCount(); n != 1 {
			t.Fatalf("serving cached segments started %d runs, want 1", n)
		}

		ch := h.request(bg, 3)
		h.waitRuns(2)
		h.reg.get(1).emit(3)
		if got := h.body(ch); got != "run2:3" {
			t.Fatalf("segment 3 = %q", got)
		}
		if n := h.starter.startCount(); n != 2 {
			t.Fatalf("starts = %d, want 2", n)
		}
	})
}

func TestThrottlePausesAndResumes(t *testing.T) {
	forEachStorage(t, func(t *testing.T, storage string) {
		h := newHarness(t, storage, func(cfg *Config, _ *fakeStarter) { cfg.MaxAhead = 2 })
		defer h.finish()

		first := h.request(bg, 0)
		fr := h.run(0)
		fr.emit(0)
		h.body(first)
		fr.emit(1)
		fr.emit(2) // next is 3: 3 past lastK 0 is more than MaxAhead
		p := h.proc(fr)
		h.waitFor("the run to pause", func() bool { return p.isPaused() })

		// Within MaxAhead/2 of next the run resumes; farther away it stays paused.
		if got := h.body(h.request(bg, 1)); got != "run1:1" {
			t.Fatalf("segment 1 = %q", got)
		}
		if !p.isPaused() {
			t.Fatalf("resumed by a request 2 behind next")
		}
		if got := h.body(h.request(bg, 2)); got != "run1:2" {
			t.Fatalf("segment 2 = %q", got)
		}
		if p.isPaused() {
			t.Fatalf("not resumed by a request 1 behind next")
		}
		if n := p.pauseCount(); n != 1 {
			t.Fatalf("pauses = %d, want 1", n)
		}
		fr.emit(3)
		if e, ended := h.endOf(1); ended {
			t.Fatalf("run ended (%q) instead of continuing", e.Reason)
		}
	})
}

func TestCloseEndsRunsAndRefusesWork(t *testing.T) {
	forEachStorage(t, func(t *testing.T, storage string) {
		h := newHarness(t, storage, nil)
		defer h.finish()

		a := h.request(bg, 0)
		h.waitRuns(1)
		ctx, cancel := context.WithTimeout(bg, 5*time.Second)
		defer cancel()
		if err := h.m.Close(ctx); err != nil {
			t.Fatalf("Close: %v", err)
		}
		h.wantErr(a, ErrClosed)
		if e := h.waitEnd(1); e.Reason != "closed" {
			t.Fatalf("run ended with %q, want closed", e.Reason)
		}
		if _, err := h.m.Segment(bg, h.key, h.open, 0); !errors.Is(err, ErrClosed) {
			t.Fatalf("Segment after Close = %v, want ErrClosed", err)
		}
	})
}

// The storm of §7.6: viewers seek, play and cancel at random against a capped
// Manager. Invariants are checked while it runs: the run count never exceeds the
// cap, no run stays idle past IdleTimeout + ReapInterval, and every request
// either succeeds or fails with one of the errors a viewer may see.
func TestStorm(t *testing.T) {
	forEachStorage(t, func(t *testing.T, storage string) {
		const segs = 30
		h := newHarness(t, storage, func(cfg *Config, st *fakeStarter) {
			cfg.MaxConcurrent = 4
			cfg.IdleTimeout = 100 * time.Millisecond
			cfg.ReapInterval = 10 * time.Millisecond
			cfg.SegmentTimeout = 2 * time.Second
			cfg.Now = time.Now
			st.autoSegs = segs
			st.pace = time.Millisecond
		})
		key := testKey("storm")
		key.DurationMS = segs * key.SegmentMS
		defer h.finish()

		var violations []string
		var vmu sync.Mutex
		stopMonitor := make(chan struct{})
		monitorDone := make(chan struct{})
		go func() {
			defer close(monitorDone)
			idleLimit := h.m.cfg.IdleTimeout + h.m.cfg.ReapInterval
			for {
				select {
				case <-stopMonitor:
					return
				default:
				}
				h.m.mu.Lock()
				n := len(h.m.runs)
				for _, r := range h.m.runs {
					if !r.stopping && r.waiters == 0 && time.Since(r.lastUsed) > idleLimit {
						vmu.Lock()
						violations = append(violations, fmt.Sprintf("run %d idle %v with no waiter", r.id, time.Since(r.lastUsed)))
						vmu.Unlock()
					}
				}
				h.m.mu.Unlock()
				if n > 4 {
					vmu.Lock()
					violations = append(violations, fmt.Sprintf("%d runs alive, cap 4", n))
					vmu.Unlock()
				}
				time.Sleep(time.Millisecond)
			}
		}()

		deadline := time.Now().Add(2 * time.Second)
		var wg sync.WaitGroup
		errs := make(chan error, 1000)
		var ok, busy, timeout, cancelled int64
		var cmu sync.Mutex
		for v := 0; v < 20; v++ {
			wg.Add(1)
			go func(id int) {
				defer wg.Done()
				rng := rand.New(rand.NewSource(int64(id)))
				k := rng.Intn(segs)
				for time.Now().Before(deadline) {
					ctx, cancel := context.WithTimeout(bg, 5*time.Second)
					switch rng.Intn(4) {
					case 0:
						k = rng.Intn(segs)
					case 1, 2:
						k = (k + 1) % segs
					case 3:
						// A cancelled request: the player seeked away.
						cancel()
						ctx, cancel = context.WithTimeout(bg, time.Duration(rng.Intn(20)+1)*time.Millisecond)
					}
					seg, err := h.m.Segment(ctx, key, h.open, k)
					cancel()
					if err != nil {
						cmu.Lock()
						switch {
						case errors.Is(err, ErrBusy):
							busy++
						case errors.Is(err, ErrTimeout):
							timeout++
						case errors.Is(err, context.Canceled) || errors.Is(err, context.DeadlineExceeded):
							cancelled++
						default:
							cmu.Unlock()
							errs <- fmt.Errorf("viewer %d segment %d: %w", id, k, err)
							return
						}
						cmu.Unlock()
						continue
					}
					cmu.Lock()
					ok++
					cmu.Unlock()
					_, _ = io.Copy(io.Discard, seg)
					_ = seg.Close()
				}
			}(v)
		}
		wg.Wait()
		close(stopMonitor)
		<-monitorDone
		close(errs)
		for err := range errs {
			t.Error(err)
		}
		vmu.Lock()
		for _, v := range violations {
			t.Error(v)
		}
		vmu.Unlock()
		if n := h.starter.startCount(); n == 0 {
			t.Fatal("the storm started no run")
		} else {
			t.Logf("storm: %d starts, %d ok, %d busy, %d timeout, %d cancelled", n, ok, busy, timeout, cancelled)
		}
	})
}

// With two viewers on one run the throttle follows the furthest one: lastK is a
// maximum, so a viewer behind does not pull the run back into range.
func TestThrottleFollowsFurthestViewer(t *testing.T) {
	forEachStorage(t, func(t *testing.T, storage string) {
		h := newHarness(t, storage, func(cfg *Config, _ *fakeStarter) { cfg.MaxAhead = 2 })
		defer h.finish()

		first := h.request(bg, 0)
		fr := h.run(0)
		fr.emit(0)
		h.body(first)
		fr.emit(1)
		far := h.request(bg, 2) // the furthest viewer, at segment 2
		h.waitFor("the furthest viewer to wait", func() bool { return h.waitersOf(fr) == 1 })
		fr.emit(2)
		h.body(far)
		if got := h.body(h.request(bg, 0)); got != "run1:0" { // the viewer behind
			t.Fatalf("segment 0 = %q", got)
		}

		p := h.proc(fr)
		fr.emit(3) // next 4: 2 past the furthest viewer, within MaxAhead
		if n := p.pauseCount(); n != 0 {
			t.Fatalf("paused %d times within MaxAhead of the furthest viewer", n)
		}
		fr.emit(4) // next 5: 3 past the furthest viewer
		h.waitFor("the run to pause", func() bool { return p.isPaused() })
	})
}
