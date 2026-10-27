package session

import (
	"context"
	"errors"
	"io"
	"strings"
	"testing"
	"time"

	"github.com/kownip/vod/internal/transcode/initcache"
	"github.com/kownip/vod/internal/transcode/spec"
)

// fmp4Key is testKey for an fMP4 stream: every field but the container is the
// same, so a test that mixes the two tells them apart by their names and hashes.
func fmp4Key(id string) StreamKey {
	k := testKey(id)
	k.FMP4 = true
	return k
}

// newInitHarnessCap is newHarnessCap for an fMP4 stream with a given init store
// and ffmpeg version. A nil store is the Manager's own memory store.
func newInitHarnessCap(t *testing.T, storage string, capBytes int64, inits initcache.Store, version string, mutate func(cfg *Config, st *fakeStarter)) *harness {
	t.Helper()
	h := newHarnessCap(t, storage, capBytes, func(cfg *Config, st *fakeStarter) {
		cfg.Inits = inits
		cfg.FFmpegVersion = version
		if mutate != nil {
			mutate(cfg, st)
		}
	})
	h.key = fmp4Key("item-1")
	return h
}

func newInitHarness(t *testing.T, storage string, inits initcache.Store, version string, mutate func(cfg *Config, st *fakeStarter)) *harness {
	t.Helper()
	return newInitHarnessCap(t, storage, 0, inits, version, mutate)
}

type initResult struct {
	b   []byte
	err error
}

// initRequest calls Init in its own goroutine, so that the test can play ffmpeg
// while the request waits.
func (h *harness) initRequest(ctx context.Context) <-chan initResult {
	ch := make(chan initResult, 1)
	go func() {
		b, err := h.m.Init(ctx, h.key, h.open)
		ch <- initResult{b, err}
	}()
	return ch
}

// wantInit reads an Init result and checks its bytes.
func (h *harness) wantInit(ch <-chan initResult, want string) {
	h.t.Helper()
	select {
	case r := <-ch:
		if r.err != nil {
			h.t.Fatalf("Init: %v", r.err)
		}
		if string(r.b) != want {
			h.t.Fatalf("Init = %q, want %q", r.b, want)
		}
	case <-time.After(5 * time.Second):
		h.t.Fatal("Init did not return")
	}
}

// wantInitErr reads an Init result and checks its error.
func (h *harness) wantInitErr(ch <-chan initResult, target error) {
	h.t.Helper()
	select {
	case r := <-ch:
		if !errors.Is(r.err, target) {
			h.t.Fatalf("Init error = %v, want %v", r.err, target)
		}
	case <-time.After(5 * time.Second):
		h.t.Fatalf("Init did not return, want %v", target)
	}
}

// segWaiter blocks until a segment request is waiting on the run fr started. A
// run that Init started stops as soon as its init is pinned when no segment
// request waits on it, so a test that wants the run to continue must get its
// viewer in place before the init upload.
func (h *harness) segWaiter(fr *fakeRun) {
	h.t.Helper()
	h.waitFor("a segment request to wait on the run", func() bool { return h.waitersOf(fr) == 1 })
}

// initWaitersOf is how many Init requests are waiting on the run that fr
// started.
func (h *harness) initWaitersOf(fr *fakeRun) int {
	p := fr.process()
	h.m.mu.Lock()
	defer h.m.mu.Unlock()
	for _, r := range h.m.runs {
		if r.proc == p {
			return r.initWaiters
		}
	}
	return 0
}

// startOf returns the start event of the run with the given ID.
func (h *harness) startOf(id uint64) (Event, bool) {
	h.evMu.Lock()
	defer h.evMu.Unlock()
	for _, e := range h.events {
		if e.Kind == "start" && e.RunID == id {
			return e, true
		}
	}
	return Event{}, false
}

// A pin of the MPEG-TS hash: cached segments are addressed by it, so a change
// would orphan every segment of a running server. An fMP4 stream must not share
// the MPEG-TS stream's bytes.
func TestStreamKeyHash(t *testing.T) {
	key := StreamKey{
		ID: "item-1", Version: "v1",
		Spec:       spec.Spec{VideoCodec: "h264", MaxHeight: 720, MaxBitrateBPS: 3_000_000},
		VideoPos:   0,
		AudioPos:   1,
		BurnPos:    -1,
		SrcWidth:   1280,
		SrcHeight:  720,
		SegmentMS:  4000,
		DurationMS: 400_000,
	}
	const tsHash = "557dfc86124d57601d5c77dfd1d277ee"
	if got := key.Hash(); got != tsHash {
		t.Fatalf("MPEG-TS stream hash = %s, want the pinned %s", got, tsHash)
	}
	key.FMP4 = true
	if got := key.Hash(); got == tsHash {
		t.Fatalf("an fMP4 stream hashes like the MPEG-TS stream (%s)", got)
	}
}

// TG10 a: the init of a run survives the Manager that produced it, and the
// segments of that run stay usable next to it.
func TestInitRestart(t *testing.T) {
	forEachStorage(t, func(t *testing.T, storage string) {
		inits := newFakeInits()
		a := newInitHarness(t, storage, inits, "v1", nil)
		defer a.finish()

		initCh := a.initRequest(bg)
		fr := a.run(0)
		// A segment request on the same run, so the init-only run keeps going
		// instead of stopping after the pin.
		seg := a.request(bg, 0)
		a.segWaiter(fr)
		if status := fr.uploadInit("init-A"); status != 201 {
			t.Fatalf("init upload: status %d, want 201", status)
		}
		a.wantInit(initCh, "init-A")
		if status := fr.emitM4S(0); status != 201 {
			t.Fatalf("segment upload: status %d, want 201", status)
		}
		if got := a.body(seg); got != "run1:0" {
			t.Fatalf("segment 0 = %q", got)
		}

		// The second Manager is the restart: same store, no process of its own.
		b := newInitHarness(t, storage, inits, "v1", nil)
		defer b.finish()
		b.wantInit(b.initRequest(bg), "init-A")
		if n := b.starter.startCount(); n != 0 {
			t.Fatalf("the restarted Manager started %d processes, want 0", n)
		}
		if n := b.reg.count(); n != 0 {
			t.Fatalf("the restarted Manager registered %d runs, want 0", n)
		}
	})
}

// TG10 b: Config.Inits nil is memory only and never fails.
func TestInitNilStore(t *testing.T) {
	forEachStorage(t, func(t *testing.T, storage string) {
		h := newInitHarness(t, storage, nil, "", nil)
		defer h.finish()

		ch := h.initRequest(bg)
		fr := h.run(0)
		fr.uploadInit("init-M")
		h.wantInit(ch, "init-M")

		// The second request is a memory hit: no new process.
		h.wantInit(h.initRequest(bg), "init-M")
		if n := h.starter.startCount(); n != 1 {
			t.Fatalf("starts = %d, want 1: the memory tier did not keep the init", n)
		}

		// A new Manager has its own memory: it produces the init again.
		b := newInitHarness(t, storage, nil, "", nil)
		defer b.finish()
		ch = b.initRequest(bg)
		b.run(0).uploadInit("init-M")
		b.wantInit(ch, "init-M")
		if n := b.starter.startCount(); n != 1 {
			t.Fatalf("starts = %d, want 1 after a restart without a shared tier", n)
		}
	})
}

// TG10 c: a run whose init differs from the pinned one is a dead encoder, and
// nothing it uploaded reaches the cache.
func TestInitMismatch(t *testing.T) {
	forEachStorage(t, func(t *testing.T, storage string) {
		t.Run("a different init", func(t *testing.T) {
			inits := newFakeInits()
			h := newInitHarness(t, storage, inits, "v1", nil)
			defer h.finish()

			ch := h.initRequest(bg)
			fr := h.run(0)
			first := h.request(bg, 0) // a viewer, so the run keeps going after the pin
			h.segWaiter(fr)
			fr.uploadInit("init-X")
			h.wantInit(ch, "init-X")
			if got := fr.emitM4S(0); got != 201 {
				t.Fatalf("segment 0: status %d", got)
			}
			h.body(first)

			// The run at 0 is still alive and used by a viewer, so a seek past
			// its reach (gapMax is 6 for 4 s segments) gets its own run.
			seg := h.request(bg, 8)
			h.waitRuns(2)
			seeker := h.reg.get(1)
			if status := seeker.uploadInit("init-Y"); status != 409 {
				t.Fatalf("a differing init upload: status %d, want 409", status)
			}
			e := h.waitEnd(2)
			if e.Reason != "error" {
				t.Fatalf("run 2 ended with %q, want error", e.Reason)
			}
			if !errors.Is(e.Err, initcache.ErrMismatch) {
				t.Fatalf("end Err = %v, want initcache.ErrMismatch", e.Err)
			}
			h.wantErr(seg, ErrEncoder)

			// The pinned init is unchanged, and the dead run stores nothing.
			if rows := inits.all(); len(rows) != 1 || string(rows[0]) != "init-X" {
				t.Fatalf("pinned inits = %q, want only init-X", rows)
			}
			// The process is stopped by the mismatch, so a later upload of the
			// run is refused with the mismatch (409) or finds its entry gone
			// (404). Either way nothing is cached.
			if status := seeker.emitM4S(8); status != 409 && status != 404 {
				t.Fatalf("a segment after the mismatch: status %d, want 409 or 404", status)
			}
			if h.cache.Has(h.key.Hash(), 8) {
				t.Fatalf("a segment of the mismatching run reached the cache")
			}
		})

		t.Run("a segment before the init", func(t *testing.T) {
			h := newInitHarness(t, storage, newFakeInits(), "v1", nil)
			defer h.finish()

			seg := h.request(bg, 0)
			fr := h.run(0)
			if status := fr.emitM4S(0); status != 409 {
				t.Fatalf("a segment before the init: status %d, want 409", status)
			}
			e := h.waitEnd(1)
			if e.Reason != "error" {
				t.Fatalf("run ended with %q, want error", e.Reason)
			}
			if !errors.Is(e.Err, initcache.ErrMismatch) {
				t.Fatalf("end Err = %v, want initcache.ErrMismatch", e.Err)
			}
			h.wantErr(seg, ErrEncoder)
			if h.cache.Has(h.key.Hash(), 0) {
				t.Fatalf("the segment reached the cache before the init")
			}
		})

		// ffmpeg opens the first segment's upload while the init's is still being
		// read, and the two handlers run concurrently. The segment is not "before
		// the init" then: it waits for the init to finish.
		t.Run("a segment that arrives while the init is being read", func(t *testing.T) {
			h := newInitHarness(t, storage, newFakeInits(), "v1", nil)
			defer h.finish()

			seg := h.request(bg, 0)
			fr := h.run(0)
			pr, pw := io.Pipe()
			initStatus := make(chan int, 1)
			go func() { initStatus <- fr.upload("init.mp4", pr) }()
			h.waitFor("the init upload to start", func() bool {
				p := fr.process()
				h.m.mu.Lock()
				defer h.m.mu.Unlock()
				for _, r := range h.m.runs {
					if r.proc == p {
						return r.initFin != nil
					}
				}
				return false
			})
			segStatus := make(chan int, 1)
			go func() { segStatus <- fr.emitM4S(0) }()
			// The segment must be waiting, not refused.
			select {
			case st := <-segStatus:
				t.Fatalf("the segment was answered (%d) before the init finished", st)
			case <-time.After(50 * time.Millisecond):
			}
			if _, err := pw.Write([]byte("init-bytes")); err != nil {
				t.Fatal(err)
			}
			pw.Close()
			if st := <-initStatus; st != 201 {
				t.Fatalf("init: status %d, want 201", st)
			}
			if st := <-segStatus; st != 201 {
				t.Fatalf("segment: status %d, want 201", st)
			}
			if got := h.body(seg); got != "run1:0" {
				t.Fatalf("segment body = %q, want run1:0", got)
			}
		})
	})
}

// TG10 d: the init key follows the ffmpeg version and the K-independent
// arguments, so an upgrade or a preset change misses the old row.
func TestInitKeyInvalidation(t *testing.T) {
	forEachStorage(t, func(t *testing.T, storage string) {
		inits := newFakeInits()
		a := newInitHarness(t, storage, inits, "v1", nil)
		defer a.finish()
		ch := a.initRequest(bg)
		a.run(0).uploadInit("init-v1")
		a.wantInit(ch, "init-v1")

		same := newInitHarness(t, storage, inits, "v1", nil)
		defer same.finish()
		same.wantInit(same.initRequest(bg), "init-v1")
		if n := same.starter.startCount(); n != 0 {
			t.Fatalf("same version: starts = %d, want 0", n)
		}

		newVersion := newInitHarness(t, storage, inits, "v2", nil)
		defer newVersion.finish()
		ch = newVersion.initRequest(bg)
		newVersion.run(0).uploadInit("init-v2")
		newVersion.wantInit(ch, "init-v2")
		if n := newVersion.starter.startCount(); n != 1 {
			t.Fatalf("new ffmpeg version: starts = %d, want 1", n)
		}

		newPreset := newInitHarness(t, storage, inits, "v1", func(cfg *Config, _ *fakeStarter) {
			cfg.Preset = "medium"
		})
		defer newPreset.finish()
		ch = newPreset.initRequest(bg)
		newPreset.run(0).uploadInit("init-medium")
		newPreset.wantInit(ch, "init-medium")
		if n := newPreset.starter.startCount(); n != 1 {
			t.Fatalf("new preset: starts = %d, want 1", n)
		}

		// An empty FFmpegVersion is a value, not a wildcard: two Managers that
		// both leave it empty share the row.
		noVersion := newInitHarness(t, storage, inits, "", nil)
		defer noVersion.finish()
		ch = noVersion.initRequest(bg)
		noVersion.run(0).uploadInit("init-none")
		noVersion.wantInit(ch, "init-none")
		sameEmpty := newInitHarness(t, storage, inits, "", nil)
		defer sameEmpty.finish()
		sameEmpty.wantInit(sameEmpty.initRequest(bg), "init-none")
		if n := sameEmpty.starter.startCount(); n != 0 {
			t.Fatalf("empty ffmpeg version: starts = %d, want 0", n)
		}

		if rows := len(inits.all()); rows != 4 {
			t.Fatalf("pinned rows = %d, want 4 (first, version, preset, empty version)", rows)
		}
	})
}

// TG10 e: the init is not subject to the segment cache, so evicting every
// segment does not lose it.
func TestInitPinnedOutlivesSegmentCache(t *testing.T) {
	forEachStorage(t, func(t *testing.T, storage string) {
		inits := newFakeInits()
		// Each segment body is 6 bytes, so a cap of 8 holds exactly one.
		h := newInitHarnessCap(t, storage, 8, inits, "v1", nil)
		defer h.finish()

		ch := h.initRequest(bg)
		fr := h.run(0)
		seg := h.request(bg, 0)
		h.segWaiter(fr)
		// The init is longer than the whole segment cache: if it were stored
		// there, the byte check below would see it.
		fr.uploadInit("init-E-is-far-longer-than-the-segment-cache")
		h.wantInit(ch, "init-E-is-far-longer-than-the-segment-cache")
		fr.emitM4S(0)
		h.body(seg)

		next := h.request(bg, 1)
		fr.emitM4S(1)
		h.body(next)
		if h.cache.Has(h.key.Hash(), 0) {
			t.Fatalf("segment 0 is still cached; the cap did not evict it")
		}
		if n := h.cache.Bytes(); n > 8 {
			t.Fatalf("segment cache holds %d bytes, cap 8", n)
		}

		h.wantInit(h.initRequest(bg), "init-E-is-far-longer-than-the-segment-cache")
		if n := h.starter.startCount(); n != 1 {
			t.Fatalf("starts = %d, want 1: the pinned init must not need a run", n)
		}
	})
}

// TG10 f: a cold init starts one run at segment 0 and stops it with reason init
// once the init is pinned, unless a segment request is using it.
func TestInitColdRun(t *testing.T) {
	forEachStorage(t, func(t *testing.T, storage string) {
		t.Run("stops with reason init", func(t *testing.T) {
			h := newInitHarness(t, storage, newFakeInits(), "v1", nil)
			defer h.finish()

			ch := h.initRequest(bg)
			fr := h.run(0)
			fr.uploadInit("init-C")
			h.wantInit(ch, "init-C")
			e := h.waitEnd(1)
			if e.Reason != "init" {
				t.Fatalf("run ended with %q, want init", e.Reason)
			}
			start, ok := h.startOf(1)
			if !ok {
				t.Fatal("run 1 has no start event")
			}
			if start.StartSegment != 1 {
				t.Fatalf("run started at segment %d, want 1 on the wire", start.StartSegment)
			}
			if n := h.starter.startCount(); n != 1 {
				t.Fatalf("starts = %d, want 1", n)
			}
		})

		t.Run("a stopped run stores nothing more", func(t *testing.T) {
			// ffmpeg closes and uploads the segment it was writing when it gets
			// SIGTERM, with whatever frames it had. That segment is not on the grid.
			h := newInitHarness(t, storage, newFakeInits(), "v1", nil)
			defer h.finish()

			ch := h.initRequest(bg)
			fr := h.run(0)
			fr.uploadInit("init-C")
			h.wantInit(ch, "init-C")
			if e := h.waitEnd(1); e.Reason != "init" {
				t.Fatalf("run ended with %q, want init", e.Reason)
			}
			// The handler is called directly: the fake process exits at once on
			// Stop and its entry is gone, whereas ffmpeg uploads while it
			// finishes, before it exits.
			body := strings.NewReader("run1:0")
			if status := fr.onUpload("seg-0.m4s", body); status == 201 {
				t.Fatalf("a stopping run's segment upload answered %d", status)
			}
			if h.cache.Has(h.key.Hash(), 0) {
				t.Fatal("a segment uploaded after the stop was stored")
			}
		})

		t.Run("two concurrent init requests share one run", func(t *testing.T) {
			h := newInitHarness(t, storage, newFakeInits(), "v1", nil)
			defer h.finish()

			first := h.initRequest(bg)
			fr := h.run(0)
			second := h.initRequest(bg)
			h.waitFor("both init requests to wait", func() bool { return h.initWaitersOf(fr) == 2 })
			fr.uploadInit("init-C")
			h.wantInit(first, "init-C")
			h.wantInit(second, "init-C")
			if n := h.starter.startCount(); n != 1 {
				t.Fatalf("starts = %d, want 1", n)
			}
		})

		t.Run("an init and a segment share one run", func(t *testing.T) {
			h := newInitHarness(t, storage, newFakeInits(), "v1", nil)
			defer h.finish()

			ch := h.initRequest(bg)
			fr := h.run(0)
			seg := h.request(bg, 0)
			h.waitFor("the segment request to wait", func() bool { return h.waitersOf(fr) == 1 })
			fr.uploadInit("init-C")
			h.wantInit(ch, "init-C")
			if status := fr.emitM4S(0); status != 201 {
				t.Fatalf("segment upload: status %d", status)
			}
			if got := h.body(seg); got != "run1:0" {
				t.Fatalf("segment 0 = %q", got)
			}
			if e, ended := h.endOf(1); ended {
				t.Fatalf("run ended with %q although a segment request used it", e.Reason)
			}
			if n := h.starter.startCount(); n != 1 {
				t.Fatalf("starts = %d, want 1", n)
			}
		})

		t.Run("waits on a live run at another segment", func(t *testing.T) {
			h := newInitHarness(t, storage, newFakeInits(), "v1", nil)
			defer h.finish()

			seg := h.request(bg, 5)
			fr := h.run(0)
			ch := h.initRequest(bg)
			h.waitFor("the init request to wait on the run", func() bool { return h.initWaitersOf(fr) == 1 })
			if n := h.starter.startCount(); n != 1 {
				t.Fatalf("the init request started a process although a run was alive: %d starts", n)
			}
			fr.uploadInit("init-5")
			h.wantInit(ch, "init-5")
			fr.emitM4S(5)
			if got := h.body(seg); got != "run1:5" {
				t.Fatalf("segment 5 = %q", got)
			}
			if n := h.reg.count(); n != 1 {
				t.Fatalf("registered %d runs, want the one at segment 5", n)
			}
		})

		t.Run("a seek keeps the run an init waits on", func(t *testing.T) {
			h := newInitHarness(t, storage, newFakeInits(), "v1", func(cfg *Config, _ *fakeStarter) {
				cfg.MaxConcurrent = 2
			})
			defer h.finish()

			ch := h.initRequest(bg)
			initRun := h.run(0)
			seg := h.request(bg, 50)
			h.waitRuns(2)
			seekRun := h.reg.get(1)
			if n := h.proc(initRun).stopCount(); n != 0 {
				t.Fatalf("the seek stopped the run an init request was waiting on")
			}
			initRun.uploadInit("init-S")
			h.wantInit(ch, "init-S")

			// The seek's run pins the same bytes, so it is verified too.
			if status := seekRun.uploadInit("init-S"); status != 201 {
				t.Fatalf("the seek run's init: status %d", status)
			}
			seekRun.emitM4S(50)
			if got := h.body(seg); got != "run2:50" {
				t.Fatalf("segment 50 = %q", got)
			}
			if n := h.reg.count(); n != 2 {
				t.Fatalf("registered %d runs, want 2", n)
			}
		})

		t.Run("the reaper leaves a run an init waits on", func(t *testing.T) {
			h := newInitHarness(t, storage, newFakeInits(), "v1", func(cfg *Config, _ *fakeStarter) {
				cfg.IdleTimeout = 60 * time.Second
			})
			defer h.finish()

			ch := h.initRequest(bg)
			fr := h.run(0)
			h.waitFor("the init request to wait", func() bool { return h.initWaitersOf(fr) == 1 })
			h.clock.Add(61 * time.Second)
			h.m.reap()
			if n := h.proc(fr).stopCount(); n != 0 {
				t.Fatalf("the reaper stopped a run an init request was waiting on")
			}
			fr.uploadInit("init-R")
			h.wantInit(ch, "init-R")
		})
	})
}

// A store that cannot pin is not the encoder's fault: the run keeps its bytes
// and ends normally, and the waiting Init still gets them.
func TestInitStoreFailure(t *testing.T) {
	forEachStorage(t, func(t *testing.T, storage string) {
		inits := newFakeInits()
		inits.failPins(errors.New("database gone"))
		h := newInitHarness(t, storage, inits, "v1", nil)
		defer h.finish()

		ch := h.initRequest(bg)
		fr := h.run(0)
		if status := fr.uploadInit("init-P"); status != 201 {
			t.Fatalf("init upload with a failing store: status %d, want 201", status)
		}
		h.wantInit(ch, "init-P")
		if e := h.waitEnd(1); e.Reason != "init" {
			t.Fatalf("run ended with %q, want init", e.Reason)
		}
	})
}

// The fMP4 upload surface is init.mp4 plus seg-N.m4s, and a TS run's is
// seg-N.ts: a name of the other kind is a protocol error, not a segment.
func TestUploadNamesFMP4(t *testing.T) {
	forEachStorage(t, func(t *testing.T, storage string) {
		inits := newFakeInits()
		h := newInitHarness(t, storage, inits, "v1", nil)
		defer h.finish()

		ch := h.initRequest(bg)
		fr := h.run(0)
		seg := h.request(bg, 0)
		h.segWaiter(fr)
		if status := fr.uploadInit("init-N"); status != 201 {
			t.Fatalf("init upload: status %d", status)
		}
		h.wantInit(ch, "init-N")

		for _, name := range []string{
			"seg-0.ts", "seg-01.m4s", "seg--1.m4s", "seg-+1.m4s", "seg-100.m4s",
			"seg-.m4s", "seg-0.m4s.m4s", "seg-0.M4S", "seg-0", "other.m4s",
			"init.MP4", "init.mp4.bak", "init-0.mp4",
		} {
			if status := fr.upload(name, strings.NewReader("x")); status != 400 {
				t.Errorf("upload %q: status %d, want 400", name, status)
			}
		}
		if n := h.cache.Bytes(); n != 0 {
			t.Fatalf("refused names stored %d bytes", n)
		}

		// An init larger than 1 MiB is refused and does not replace the pin.
		big := strings.Repeat("x", (1<<20)+1)
		if status := fr.upload("init.mp4", strings.NewReader(big)); status != 413 {
			t.Fatalf("a %d byte init: status %d, want 413", len(big), status)
		}
		if rows := inits.all(); len(rows) != 1 || string(rows[0]) != "init-N" {
			t.Fatalf("pinned inits = %q after a refused upload, want only init-N", rows)
		}

		if status := fr.emitM4S(0); status != 201 {
			t.Fatalf("valid segment: status %d", status)
		}
		if got := h.body(seg); got != "run1:0" {
			t.Fatalf("segment 0 = %q", got)
		}

		// A TS run accepts none of the fMP4 names.
		ts := newHarness(t, storage, nil)
		defer ts.finish()
		tsCh := ts.request(bg, 0)
		tsRun := ts.run(0)
		if status := tsRun.upload("init.mp4", strings.NewReader("init")); status != 400 {
			t.Fatalf("init.mp4 on a TS run: status %d, want 400", status)
		}
		if status := tsRun.upload("seg-0.m4s", strings.NewReader("x")); status != 400 {
			t.Fatalf("seg-0.m4s on a TS run: status %d, want 400", status)
		}
		tsRun.emit(0)
		ts.body(tsCh)
	})
}

// Init on a stream that is not fMP4 is a programming error of the caller, not
// an encoder failure.
func TestInitRefusesTS(t *testing.T) {
	h := newHarness(t, "memory", nil)
	defer h.finish()
	_, err := h.m.Init(bg, h.key, h.open)
	if err == nil || errors.Is(err, ErrEncoder) {
		t.Fatalf("Init on a TS stream = %v, want a plain error", err)
	}
	if !strings.Contains(err.Error(), "fMP4") {
		t.Fatalf("Init on a TS stream = %v, want a message that names fMP4", err)
	}
}

// A timed-out or cancelled Init returns, and the run it started keeps going for
// the next request.
func TestInitTimeoutAndCancel(t *testing.T) {
	forEachStorage(t, func(t *testing.T, storage string) {
		h := newInitHarness(t, storage, newFakeInits(), "v1", func(cfg *Config, _ *fakeStarter) {
			cfg.SegmentTimeout = 50 * time.Millisecond
		})
		defer h.finish()

		h.wantInitErr(h.initRequest(bg), ErrTimeout)
		fr := h.run(0)
		if n := h.proc(fr).stopCount(); n != 0 {
			t.Fatalf("a timed-out init request stopped its run")
		}
		ch := h.initRequest(bg)
		fr.uploadInit("init-T")
		h.wantInit(ch, "init-T")

		c := newInitHarness(t, storage, newFakeInits(), "v1", func(cfg *Config, _ *fakeStarter) {
			cfg.SegmentTimeout = 10 * time.Second
		})
		defer c.finish()
		ctx, cancel := context.WithCancel(bg)
		initCh := c.initRequest(ctx)
		c.run(0)
		cancel()
		c.wantInitErr(initCh, context.Canceled)
		if n := c.proc(c.reg.get(0)).stopCount(); n != 0 {
			t.Fatalf("a cancelled init request stopped its run")
		}
	})
}

// Init after Close is refused like Segment is.
func TestInitAfterClose(t *testing.T) {
	h := newInitHarness(t, "memory", newFakeInits(), "v1", nil)
	ctx, cancel := context.WithTimeout(bg, 5*time.Second)
	defer cancel()
	if err := h.m.Close(ctx); err != nil {
		t.Fatalf("Close: %v", err)
	}
	h.wantInitErr(h.initRequest(bg), ErrClosed)
	if _, err := h.m.Init(bg, h.key, h.open); !errors.Is(err, ErrClosed) {
		t.Fatalf("Init after Close = %v, want ErrClosed", err)
	}
}
