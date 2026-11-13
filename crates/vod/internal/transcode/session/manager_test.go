package session

import (
	"context"
	"errors"
	"fmt"
	"io"
	"path/filepath"
	"strings"
	"sync"
	"testing"
	"time"

	"github.com/kownip/vod/internal/transcode/loopback"
	"github.com/kownip/vod/internal/transcode/spec"
	"github.com/kownip/vod/internal/transcode/store"
)

// Every test runs against a memory cache and against a disk cache in a fresh
// directory, as §7.6 requires.
func forEachStorage(t *testing.T, fn func(t *testing.T, storage string)) {
	t.Helper()
	for _, storage := range []string{"memory", "disk"} {
		t.Run(storage, func(t *testing.T) {
			fn(t, storage)
		})
	}
}

func newCache(t *testing.T, storage string) *store.Cache {
	t.Helper()
	return newCacheCap(t, storage, 0)
}

func newCacheCap(t *testing.T, storage string, capBytes int64) *store.Cache {
	t.Helper()
	cfg := store.Config{Storage: storage, CacheBytes: capBytes, Logger: discardLogger()}
	if storage == "disk" {
		cfg.WorkDir = filepath.Join(t.TempDir(), "work")
	}
	c, err := store.New(cfg)
	if err != nil {
		t.Fatalf("store.New(%s): %v", storage, err)
	}
	t.Cleanup(func() { _ = c.Close() })
	return c
}

// testKey is a 100-segment stream of 4 s segments, so that a request more than
// gapMax (6) segments away is far.
func testKey(id string) StreamKey {
	return StreamKey{
		ID: id, Version: "v1",
		Spec:       spec.Spec{VideoCodec: "h264", MaxHeight: 720, MaxBitrateBPS: 3_000_000},
		VideoPos:   0,
		AudioPos:   1,
		BurnPos:    -1,
		SrcWidth:   1280,
		SrcHeight:  720,
		SegmentMS:  4000,
		DurationMS: 400_000,
	}
}

type result struct {
	seg store.Segment
	err error
}

// harness wires a Manager to the fakes and records its events.
type harness struct {
	t       *testing.T
	m       *Manager
	reg     *fakeRegistrar
	starter *fakeStarter
	clock   *fakeClock
	cache   *store.Cache
	key     StreamKey

	mu       sync.Mutex // guards opens and releases
	opens    int
	releases int
	openErr  error // when set, the Opener fails

	evMu   sync.Mutex
	events []Event
}

func newHarness(t *testing.T, storage string, mutate func(cfg *Config, st *fakeStarter)) *harness {
	t.Helper()
	return newHarnessCap(t, storage, 0, mutate)
}

// newHarnessCap is newHarness with an explicit cache cap; 0 keeps the default.
func newHarnessCap(t *testing.T, storage string, capBytes int64, mutate func(cfg *Config, st *fakeStarter)) *harness {
	t.Helper()
	h := &harness{
		t:     t,
		reg:   &fakeRegistrar{},
		clock: newFakeClock(),
		key:   testKey("item-1"),
	}
	h.starter = &fakeStarter{reg: h.reg}
	h.cache = newCacheCap(t, storage, capBytes)
	cfg := Config{
		FFmpeg:       "/fake/ffmpeg",
		Cache:        h.cache,
		Starter:      h.starter,
		Loopback:     h.reg,
		Logger:       discardLogger(),
		OnEvent:      h.onEvent,
		Now:          h.clock.Now,
		ReapInterval: time.Hour,
		ExitGrace:    50 * time.Millisecond,
	}
	if mutate != nil {
		mutate(&cfg, h.starter)
	}
	m, err := New(cfg)
	if err != nil {
		t.Fatalf("New: %v", err)
	}
	h.m = m
	return h
}

func (h *harness) onEvent(e Event) {
	h.evMu.Lock()
	defer h.evMu.Unlock()
	h.events = append(h.events, e)
}

func (h *harness) open(context.Context) (loopback.File, time.Time, func(), error) {
	h.mu.Lock()
	defer h.mu.Unlock()
	if h.openErr != nil {
		// Nothing was leased, so there is nothing to release.
		return nil, time.Time{}, nil, h.openErr
	}
	h.opens++
	return memFile("source"), time.Time{}, func() {
		h.mu.Lock()
		h.releases++
		h.mu.Unlock()
	}, nil
}

// request calls Segment in its own goroutine, so that the test can play ffmpeg
// while the request waits.
func (h *harness) request(ctx context.Context, k int) <-chan result {
	return h.requestKey(ctx, h.key, k)
}

func (h *harness) requestKey(ctx context.Context, key StreamKey, k int) <-chan result {
	ch := make(chan result, 1)
	go func() {
		seg, err := h.m.Segment(ctx, key, h.open, k)
		ch <- result{seg, err}
	}()
	return ch
}

func (h *harness) seg(ch <-chan result) store.Segment {
	h.t.Helper()
	select {
	case r := <-ch:
		if r.err != nil {
			h.t.Fatalf("Segment: %v", r.err)
		}
		return r.seg
	case <-time.After(5 * time.Second):
		h.t.Fatal("Segment did not return")
	}
	return nil
}

// body reads and closes the segment a request returned.
func (h *harness) body(ch <-chan result) string {
	h.t.Helper()
	seg := h.seg(ch)
	b, err := io.ReadAll(seg)
	if err != nil {
		h.t.Fatalf("read segment: %v", err)
	}
	if err := seg.Close(); err != nil {
		h.t.Fatalf("close segment: %v", err)
	}
	return string(b)
}

func (h *harness) wantErr(ch <-chan result, target error) {
	h.t.Helper()
	select {
	case r := <-ch:
		if !errors.Is(r.err, target) {
			h.t.Fatalf("Segment error = %v, want %v", r.err, target)
		}
	case <-time.After(5 * time.Second):
		h.t.Fatalf("Segment did not return, want %v", target)
	}
}

func (h *harness) waitFor(what string, cond func() bool) {
	h.t.Helper()
	deadline := time.Now().Add(5 * time.Second)
	for !cond() {
		if time.Now().After(deadline) {
			h.t.Fatalf("timed out waiting for %s", what)
		}
		time.Sleep(time.Millisecond)
	}
}

// waitRuns waits until n runs have been registered and returns the n-th (1-based).
func (h *harness) waitRuns(n int) {
	h.t.Helper()
	h.waitFor(fmt.Sprintf("%d registrations", n), func() bool { return h.reg.count() >= n })
}

// run returns the i-th registration (0-based), waiting for it to exist.
func (h *harness) run(i int) *fakeRun {
	h.t.Helper()
	h.waitRuns(i + 1)
	return h.reg.get(i)
}

// waitersOf is how many requests are blocked on the run that fr started.
func (h *harness) waitersOf(fr *fakeRun) int {
	p := fr.process()
	h.m.mu.Lock()
	defer h.m.mu.Unlock()
	for _, r := range h.m.runs {
		if r.proc == p {
			return r.waiters
		}
	}
	return 0
}

// endOf returns the end event of the run with the given ID, if it has ended.
func (h *harness) endOf(id uint64) (Event, bool) {
	h.evMu.Lock()
	defer h.evMu.Unlock()
	for _, e := range h.events {
		if e.Kind == "end" && e.RunID == id {
			return e, true
		}
	}
	return Event{}, false
}

func (h *harness) waitEnd(id uint64) Event {
	h.t.Helper()
	var e Event
	h.waitFor(fmt.Sprintf("run %d to end", id), func() bool {
		var ok bool
		e, ok = h.endOf(id)
		return ok
	})
	return e
}

// serve plays ffmpeg for fr: it uploads segments from..to-1, each one once a
// request is waiting on the run, which is how a viewer drives the encoder. It
// runs in its own goroutine, so it reports with Errorf, never Fatal.
func (h *harness) serve(fr *fakeRun, from, to int) <-chan struct{} {
	done := make(chan struct{})
	go func() {
		defer close(done)
		for k := from; k < to; k++ {
			deadline := time.Now().Add(5 * time.Second)
			for h.waitersOf(fr) < 1 {
				if time.Now().After(deadline) {
					h.t.Errorf("serve: no request on run %d for segment %d", fr.id, k)
					return
				}
				time.Sleep(time.Millisecond)
			}
			fr.emit(k)
		}
	}()
	return done
}

// proc returns the process of fr once Start has set it.
func (h *harness) proc(fr *fakeRun) *fakeProc {
	h.t.Helper()
	h.waitFor(fmt.Sprintf("run %d to start", fr.id), func() bool { return fr.process() != nil })
	return fr.process()
}

// finish closes the Manager and checks the invariants every test must end with:
// each start has exactly one end, every registration was unregistered, and every
// opened source was released.
func (h *harness) finish() {
	h.t.Helper()
	ctx, cancel := context.WithTimeout(context.Background(), 10*time.Second)
	defer cancel()
	if err := h.m.Close(ctx); err != nil {
		h.t.Fatalf("Close: %v", err)
	}
	h.evMu.Lock()
	events := append([]Event(nil), h.events...)
	h.evMu.Unlock()
	starts := map[uint64]int{}
	ends := map[uint64]int{}
	for _, e := range events {
		switch e.Kind {
		case "start":
			starts[e.RunID]++
		case "end":
			ends[e.RunID]++
		}
	}
	for id, n := range starts {
		if n != 1 || ends[id] != 1 {
			h.t.Errorf("run %d: %d starts, %d ends", id, n, ends[id])
		}
	}
	for id := range ends {
		if starts[id] == 0 {
			h.t.Errorf("run %d: end without start", id)
		}
	}
	if n := h.m.Running(); n != 0 {
		h.t.Errorf("Running() = %d after Close", n)
	}
	for i := 0; i < h.reg.count(); i++ {
		fr := h.reg.get(i)
		fr.gate.RLock()
		u := fr.unregisters
		fr.gate.RUnlock()
		if u != 1 {
			h.t.Errorf("registration %d unregistered %d times", fr.id, u)
		}
	}
	h.mu.Lock()
	if h.opens != h.releases {
		h.t.Errorf("opened %d sources, released %d", h.opens, h.releases)
	}
	h.mu.Unlock()
	_ = h.cache.Close()
}

// failingBody is an upload whose connection breaks after its first bytes.
func failingBody() io.Reader {
	return io.MultiReader(strings.NewReader("partial"), errReader{io.ErrUnexpectedEOF})
}

type errReader struct{ err error }

func (r errReader) Read([]byte) (int, error) { return 0, r.err }

var bg = context.Background()

func TestBasics(t *testing.T) {
	forEachStorage(t, func(t *testing.T, storage string) {
		h := newHarness(t, storage, nil)
		defer h.finish()

		first := h.request(bg, 0)
		fr := h.run(0)
		if status := fr.emit(0); status != 201 {
			t.Fatalf("upload 0: status %d", status)
		}
		if got := h.body(first); got != "run1:0" {
			t.Fatalf("segment 0 = %q", got)
		}

		second := h.request(bg, 1)
		fr.emit(1)
		if got := h.body(second); got != "run1:1" {
			t.Fatalf("segment 1 = %q", got)
		}
		if n := h.reg.count(); n != 1 {
			t.Fatalf("sequential requests registered %d runs, want 1", n)
		}
	})
}

func TestWaitVersusRestart(t *testing.T) {
	forEachStorage(t, func(t *testing.T, storage string) {
		t.Run("fast run is waited for", func(t *testing.T) {
			h := newHarness(t, storage, nil)
			defer h.finish()
			first := h.request(bg, 0)
			h.run(0).emit(0)
			h.body(first)

			// Distance 1 from the run's next segment, and the run is fast: wait.
			ch := h.request(bg, 2)
			fr := h.run(0)
			fr.emit(1)
			fr.emit(2)
			if got := h.body(ch); got != "run1:2" {
				t.Fatalf("segment 2 = %q", got)
			}
			if n := h.reg.count(); n != 1 {
				t.Fatalf("registered %d runs, want 1: a fast run must be waited for", n)
			}
		})

		t.Run("slow run is not waited for", func(t *testing.T) {
			h := newHarness(t, storage, nil)
			defer h.finish()
			first := h.request(bg, 0)
			fr := h.run(0)
			// The first segment takes 10 s, so each segment costs 10 s: a segment
			// two ahead is slower than a new run.
			h.clock.Add(10 * time.Second)
			fr.emit(0)
			h.body(first)

			ch := h.request(bg, 2)
			h.waitRuns(2)
			h.reg.get(1).emit(2)
			if got := h.body(ch); got != "run2:2" {
				t.Fatalf("segment 2 = %q, want the new run's output", got)
			}
		})

		t.Run("request past the gap starts a run", func(t *testing.T) {
			h := newHarness(t, storage, nil)
			defer h.finish()
			first := h.request(bg, 0)
			h.run(0).emit(0)
			h.body(first)

			// gapMax for 4 s segments is 6, so 8 is 7 ahead of next (1).
			ch := h.request(bg, 8)
			h.waitRuns(2)
			h.reg.get(1).emit(8)
			if got := h.body(ch); got != "run2:8" {
				t.Fatalf("segment 8 = %q", got)
			}
		})
	})
}

func TestSeekAway(t *testing.T) {
	forEachStorage(t, func(t *testing.T, storage string) {
		h := newHarness(t, storage, func(cfg *Config, _ *fakeStarter) {
			cfg.IdleTimeout = 60 * time.Second
		})
		defer h.finish()

		first := h.request(bg, 0)
		h.run(0).emit(0)
		h.body(first)

		far := h.request(bg, 50)
		h.waitRuns(2)
		h.reg.get(1).emit(50)
		h.body(far)

		// Run 1 has been used, so the seek does not stop it. Only the reaper
		// stops it, and only after IdleTimeout.
		if n := h.reg.get(0).process().stopCount(); n != 0 {
			t.Fatalf("run 1 stopped by the seek")
		}
		h.clock.Add(59 * time.Second)
		keep := h.request(bg, 51)
		h.reg.get(1).emit(51)
		h.body(keep)
		h.m.reap()
		if n := h.reg.get(0).process().stopCount(); n != 0 {
			t.Fatalf("run 1 stopped before IdleTimeout")
		}

		h.clock.Add(2 * time.Second)
		h.m.reap()
		e := h.waitEnd(1)
		if e.Reason != "idle" {
			t.Fatalf("run 1 ended with %q, want idle", e.Reason)
		}
		if n := h.reg.get(1).process().stopCount(); n != 0 {
			t.Fatalf("run 2 stopped although its viewer kept asking")
		}
	})
}

func TestScrub(t *testing.T) {
	forEachStorage(t, func(t *testing.T, storage string) {
		h := newHarness(t, storage, nil)
		defer h.finish()

		// Ten far requests, each cancelled before its segment is ready.
		for i := 0; i < 10; i++ {
			k := 2 + 9*i
			ctx, cancel := context.WithCancel(bg)
			ch := h.request(ctx, k)
			h.waitRuns(i + 1)
			if n := h.m.Running(); n > 2 {
				t.Fatalf("%d runs alive during a scrub", n)
			}
			cancel()
			h.wantErr(ch, context.Canceled)
		}

		// The last one is not cancelled and must be served.
		last := h.request(bg, 95)
		fr := h.run(10)
		if n := h.m.Running(); n > 2 {
			t.Fatalf("%d runs alive at the last request", n)
		}
		fr.emit(95)
		if got := h.body(last); got != "run11:95" {
			t.Fatalf("last request = %q", got)
		}
		for id := uint64(1); id <= 10; id++ {
			if e := h.waitEnd(id); e.Reason != "seek" {
				t.Fatalf("abandoned run %d ended with %q, want seek", id, e.Reason)
			}
		}
	})
}

// A request waiting on a run that the merge stops is planned again and served by
// the run that produces its segment. It never sees an encoder failure.
func TestStoppedRunIsNotAFailure(t *testing.T) {
	forEachStorage(t, func(t *testing.T, storage string) {
		h := newHarness(t, storage, nil)
		defer h.finish()

		a := h.request(bg, 0) // run 1 at 0; its first segment is not yet finished
		h.waitRuns(1)
		b := h.request(bg, 2) // not reached by run 1 (no segment finished yet): run 2 at 2
		h.waitRuns(2)
		h.reg.get(1).emit(2) // run 2 owns segment 2, so segment 2 is cached
		h.run(0).emit(0)
		h.body(a)

		w := h.request(bg, 3) // run 1 reaches 3 (speed unknown, none is slower): waits on it
		h.waitFor("the request to wait on run 1", func() bool { return h.waitersOf(h.reg.get(0)) == 1 })
		h.run(0).emit(1) // run 1 has caught up with cached segment 2, and merges
		e := h.waitEnd(1)
		if e.Reason != "merged" {
			t.Fatalf("run 1 ended with %q, want merged", e.Reason)
		}
		h.reg.get(1).emit(3)
		if got := h.body(w); got != "run2:3" {
			t.Fatalf("segment 3 = %q, want run 2's output", got)
		}
		if got := h.body(b); got != "run2:2" {
			t.Fatalf("segment 2 = %q", got)
		}
		h.m.mu.Lock()
		failed := len(h.m.streams[h.key.Hash()].failedAt)
		h.m.mu.Unlock()
		if failed != 0 {
			t.Fatalf("failedAt has %d entries after a stop", failed)
		}
	})
}

func TestRealFailure(t *testing.T) {
	forEachStorage(t, func(t *testing.T, storage string) {
		h := newHarness(t, storage, nil)
		defer h.finish()

		first := h.request(bg, 0)
		h.proc(h.run(0)).finish(errors.New("exit status 1"), "boom: bad input")
		h.wantErr(first, ErrEncoder)
		if e := h.waitEnd(1); e.Reason != "error" || e.Err == nil {
			t.Fatalf("end = %q / %v, want error with a cause", e.Reason, e.Err)
		}

		// An immediate retry is refused without a new start.
		h.wantErr(h.request(bg, 0), ErrEncoder)
		if n := h.starter.startCount(); n != 1 {
			t.Fatalf("starts = %d after a refused retry, want 1", n)
		}

		h.clock.Add(failureMemo)
		again := h.request(bg, 0)
		h.run(1).emit(0)
		if got := h.body(again); got != "run2:0" {
			t.Fatalf("after the memo expired: %q", got)
		}
	})
}

func TestExitZeroBeforeSegmentIsPastEnd(t *testing.T) {
	forEachStorage(t, func(t *testing.T, storage string) {
		h := newHarness(t, storage, nil)
		defer h.finish()

		first := h.request(bg, 0)
		fr := h.run(0)
		fr.emit(0)
		h.body(first)
		for k := 1; k < 5; k++ {
			fr.emit(k)
		}
		ch := h.request(bg, 7)
		h.waitFor("the request to wait on the run", func() bool { return h.waitersOf(fr) == 1 })
		fr.process().finish(nil, "")
		h.wantErr(ch, ErrPastEnd)
	})
}

// ffmpeg does not wait for the reply to its last PUT, so it can exit before the
// upload of its last segment has reached vod. The segment must still be stored.
func TestLastUploadArrivingAfterCleanExit(t *testing.T) {
	forEachStorage(t, func(t *testing.T, storage string) {
		h := newHarness(t, storage, func(cfg *Config, _ *fakeStarter) { cfg.ExitGrace = 5 * time.Second })
		defer h.finish()

		last := h.key.Segments() - 1
		ch := h.request(bg, last)
		h.waitFor("the run to start", func() bool { return h.reg.count() == 1 })
		fr := h.run(0)
		fr.process().finish(nil, "")
		time.Sleep(50 * time.Millisecond) // the exit is seen before the upload lands
		fr.emit(last)
		if got := h.body(ch); got == "" {
			t.Fatal("last segment is empty")
		}
	})
}

func TestTwoViewersSamePosition(t *testing.T) {
	forEachStorage(t, func(t *testing.T, storage string) {
		h := newHarness(t, storage, nil)
		defer h.finish()

		const segs = 10
		var wg sync.WaitGroup
		errs := make(chan error, 2)
		for v := 0; v < 2; v++ {
			wg.Add(1)
			go func() {
				defer wg.Done()
				for k := 0; k < segs; k++ {
					seg, err := h.m.Segment(bg, h.key, h.open, k)
					if err != nil {
						errs <- fmt.Errorf("segment %d: %w", k, err)
						return
					}
					b, _ := io.ReadAll(seg)
					_ = seg.Close()
					if want := fmt.Sprintf("run1:%d", k); string(b) != want {
						errs <- fmt.Errorf("segment %d = %q, want %q", k, b, want)
						return
					}
				}
			}()
		}
		h.serve(h.run(0), 0, segs)
		wg.Wait()
		close(errs)
		for err := range errs {
			t.Error(err)
		}
		if n := h.reg.count(); n != 1 {
			t.Fatalf("two viewers at one position registered %d runs, want 1", n)
		}
	})
}

func TestTwoViewersFarApart(t *testing.T) {
	forEachStorage(t, func(t *testing.T, storage string) {
		h := newHarness(t, storage, nil)
		defer h.finish()

		// Each viewer plays in order: request the segment, let its run encode
		// it, and read it back. A run is never left without a waiter.
		play := func(from, to int, runIdx int, name string) {
			for k := from; k < to; k++ {
				ch := h.request(bg, k)
				h.run(runIdx).emit(k)
				if got := h.body(ch); got != fmt.Sprintf("%s:%d", name, k) {
					t.Fatalf("segment %d = %q", k, got)
				}
			}
		}
		play(0, 10, 0, "run1")  // viewer A
		play(50, 60, 1, "run2") // viewer B, far away: its own run
		if n := h.reg.count(); n != 2 {
			t.Fatalf("registered %d runs, want 2", n)
		}
		for id := uint64(1); id <= 2; id++ {
			if _, ended := h.endOf(id); ended {
				t.Fatalf("run %d ended while its viewer was still watching", id)
			}
		}
	})
}

func TestCatchUpMerge(t *testing.T) {
	forEachStorage(t, func(t *testing.T, storage string) {
		h := newHarness(t, storage, nil)
		defer h.finish()

		a := h.request(bg, 0) // run 1 at 0
		h.waitRuns(1)
		b := h.request(bg, 10) // run 2 at 10: run 1 has no finished segment to reach 10
		h.waitRuns(2)
		h.reg.get(1).emit(10)
		if got := h.body(b); got != "run2:10" {
			t.Fatalf("segment 10 = %q", got)
		}

		// Run 1 comes up to 9; its next segment, 10, is already cached, so it
		// merges and stops.
		fa := h.run(0)
		fa.emit(0)
		h.body(a)
		for k := 1; k <= 9; k++ {
			fa.emit(k)
		}
		if e := h.waitEnd(1); e.Reason != "merged" {
			t.Fatalf("run 1 ended with %q, want merged", e.Reason)
		}

		// The viewer carries on: 10 from the cache, 11 from run 2.
		c10 := h.request(bg, 10)
		if got := h.body(c10); got != "run2:10" {
			t.Fatalf("segment 10 after the merge = %q", got)
		}
		c11 := h.request(bg, 11)
		h.reg.get(1).emit(11)
		if got := h.body(c11); got != "run2:11" {
			t.Fatalf("segment 11 = %q", got)
		}
		if n := h.reg.count(); n != 2 {
			t.Fatalf("registered %d runs, want 2", n)
		}
	})
}

// A segment the run has passed is not reached by it. Once the cache has evicted
// it, a request must start a run there; waiting on the old run would wait for a
// segment that run will never produce again.
func TestEvictedPassedSegmentStartsRun(t *testing.T) {
	forEachStorage(t, func(t *testing.T, storage string) {
		// Each segment is 6 bytes, so the cap holds one of the two segments below.
		h := newHarnessCap(t, storage, 8, func(cfg *Config, _ *fakeStarter) {
			cfg.SegmentTimeout = 2 * time.Second
		})
		defer h.finish()

		first := h.request(bg, 0)
		fr := h.run(0)
		fr.emit(0)
		h.body(first)
		fr.emit(1)
		if h.cache.Has(h.key.Hash(), 0) {
			t.Fatalf("segment 0 is still cached; the cap did not evict it")
		}

		ch := h.request(bg, 0)
		h.waitRuns(2)
		h.reg.get(1).emit(0)
		if got := h.body(ch); got != "run2:0" {
			t.Fatalf("segment 0 = %q, want the new run's output", got)
		}
		if n := h.starter.startCount(); n != 2 {
			t.Fatalf("starts = %d, want 2", n)
		}
	})
}

// A source that cannot be opened, and an ffmpeg that cannot be started, are both
// encoder failures. A failed start is remembered like a real failure, so a
// retry does not spawn another process at once.
func TestStartAndOpenFailures(t *testing.T) {
	forEachStorage(t, func(t *testing.T, storage string) {
		h := newHarness(t, storage, nil)
		defer h.finish()

		h.mu.Lock()
		h.openErr = errors.New("source gone")
		h.mu.Unlock()
		h.wantErr(h.request(bg, 0), ErrEncoder)
		if n := h.reg.count(); n != 0 {
			t.Fatalf("a source that would not open was registered %d times", n)
		}

		h.mu.Lock()
		h.openErr = nil
		h.mu.Unlock()
		h.starter.mu.Lock()
		h.starter.err = errors.New("no such file")
		h.starter.mu.Unlock()
		h.wantErr(h.request(bg, 0), ErrEncoder)
		h.wantErr(h.request(bg, 0), ErrEncoder)
		if n := h.reg.count(); n != 1 {
			t.Fatalf("a failed start was retried at once: %d registrations", n)
		}

		h.starter.mu.Lock()
		h.starter.err = nil
		h.starter.mu.Unlock()
		h.clock.Add(failureMemo)
		ch := h.request(bg, 0)
		h.run(1).emit(0)
		if got := h.body(ch); got != "run2:0" {
			t.Fatalf("after the memo: %q", got)
		}
	})
}

func TestDuplicateSegmentKeepsFirstCopy(t *testing.T) {
	forEachStorage(t, func(t *testing.T, storage string) {
		h := newHarness(t, storage, nil)
		defer h.finish()

		a := h.request(bg, 0) // run 1 at 0
		h.waitRuns(1)
		b := h.request(bg, 5) // run 2 at 5
		h.waitRuns(2)

		if status := h.reg.get(1).emit(5); status != 201 {
			t.Fatalf("upload 5 from run 2: status %d", status)
		}
		held := h.seg(b) // a reader holds the first copy
		if status := h.reg.get(0).emit(5); status != 201 {
			t.Fatalf("duplicate upload 5 from run 1: status %d", status)
		}
		if n := h.cache.Bytes(); n != int64(len("run2:5")) {
			t.Fatalf("cache holds %d bytes, want only the first copy", n)
		}
		b5, err := io.ReadAll(held)
		if err != nil || string(b5) != "run2:5" {
			t.Fatalf("held segment = %q, %v; want the first copy", b5, err)
		}
		_ = held.Close()
		h.reg.get(0).emit(0)
		h.body(a)
	})
}

func TestCutOffUploadStoresNothing(t *testing.T) {
	forEachStorage(t, func(t *testing.T, storage string) {
		h := newHarness(t, storage, nil)
		defer h.finish()

		ch := h.request(bg, 0)
		fr := h.run(0)
		if status := fr.upload("seg-0.ts", failingBody()); status != 400 {
			t.Fatalf("cut-off upload: status %d, want 400", status)
		}
		if h.cache.Has(h.key.Hash(), 0) || h.cache.Bytes() != 0 {
			t.Fatalf("a cut-off upload left a segment in the cache")
		}
		h.m.mu.Lock()
		r := h.m.runs[0]
		next, stopping := r.next, r.stopping
		h.m.mu.Unlock()
		if next != 0 || stopping {
			t.Fatalf("cut-off upload moved next to %d (stopping %v)", next, stopping)
		}

		// A later complete upload answers the waiter.
		if status := fr.emit(0); status != 201 {
			t.Fatalf("complete upload: status %d", status)
		}
		if got := h.body(ch); got != "run1:0" {
			t.Fatalf("segment 0 = %q", got)
		}
	})
}

func TestBadNamesRefused(t *testing.T) {
	forEachStorage(t, func(t *testing.T, storage string) {
		h := newHarness(t, storage, nil)
		defer h.finish()

		ch := h.request(bg, 0)
		fr := h.run(0)
		for _, name := range []string{
			"seg-01.ts", "seg--1.ts", "seg-+1.ts", "seg-100.ts", "seg-.ts",
			"seg-0.ts.ts", "seg-0.TS", "seg-0", "other.ts", "seg-x.ts",
		} {
			if status := fr.upload(name, strings.NewReader("x")); status != 400 {
				t.Errorf("upload %q: status %d, want 400", name, status)
			}
		}
		if n := h.cache.Bytes(); n != 0 {
			t.Fatalf("refused names stored %d bytes", n)
		}
		if status := fr.upload("ffmpeg.m3u8", strings.NewReader("#EXTM3U")); status != 201 {
			t.Fatalf("playlist upload: status %d, want 201", status)
		}
		if status := fr.emit(99); status != 201 {
			t.Fatalf("last valid segment: status %d", status)
		}
		fr.emit(0)
		h.body(ch)
	})
}

var _ Registrar = (*fakeRegistrar)(nil)

// A playlist request refreshes the idle clock of the stream's runs, so a viewer
// who is reading the playlist keeps its encoder.
func TestTouchRefreshesIdleClock(t *testing.T) {
	forEachStorage(t, func(t *testing.T, storage string) {
		h := newHarness(t, storage, func(cfg *Config, _ *fakeStarter) {
			cfg.IdleTimeout = 60 * time.Second
		})
		defer h.finish()

		first := h.request(bg, 0)
		h.run(0).emit(0)
		h.body(first)

		h.clock.Add(59 * time.Second)
		h.m.Touch(h.key)
		h.clock.Add(2 * time.Second) // 61 s since the run was used, 2 s since Touch
		h.m.reap()
		if n := h.proc(h.run(0)).stopCount(); n != 0 {
			t.Fatalf("a touched run was reaped")
		}

		h.clock.Add(60 * time.Second)
		h.m.reap()
		if e := h.waitEnd(1); e.Reason != "idle" {
			t.Fatalf("run ended with %q, want idle", e.Reason)
		}
	})
}
