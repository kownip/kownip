package session

// Upload behaviour shared by both containers, on the MPEG-TS path. The fMP4
// half of "a stopped run stores nothing more" lives with the init tests
// (TestInitColdRun), because an fMP4 run can be stopped by its own init. A
// .ts run has no init, so this test stops it the way a seek does (plan §7.6,
// step 7a) and checks the same invariant: ffmpeg closes the segment it was
// writing on SIGTERM and uploads it with whatever frames it had, and such a
// segment must not reach the cache.

import (
	"context"
	"strings"
	"testing"
)

func TestSegmentUploadStoppingRunMPEGTS(t *testing.T) {
	forEachStorage(t, func(t *testing.T, storage string) {
		h := newHarness(t, storage, nil)
		defer h.finish()

		// A viewer starts a run and goes away before the run produced
		// anything, so the run has no waiter and no use.
		ctx, cancel := context.WithCancel(bg)
		first := h.requestKey(ctx, h.key, 0)
		fr := h.run(0)
		h.waitFor("the request to wait on the run", func() bool { return h.waitersOf(fr) == 1 })
		cancel()
		h.wantErr(first, context.Canceled)

		// A request far past the abandoned run stops it in step 7a and then
		// waits for it to exit. stopLocked sets stopping before it signals
		// ffmpeg, so the upload below reaches a run that is already stopping.
		ctx2, cancel2 := context.WithCancel(bg)
		far := h.requestKey(ctx2, h.key, 50)
		h.waitFor("the abandoned run to stop", func() bool { return h.proc(fr).stopCount() > 0 })

		// ffmpeg uploads while it finishes, before it exits, so the handler is
		// called directly (as in the fMP4 test): the fake process exits at
		// once on Stop and its registration would already be gone.
		body := strings.NewReader("run1:0")
		if status := fr.onUpload("seg-0.ts", body); status == 201 {
			t.Fatalf("a stopping run's MPEG-TS segment upload answered %d", status)
		}
		if h.cache.Has(h.key.Hash(), 0) {
			t.Fatal("an MPEG-TS segment uploaded after the stop was stored")
		}

		cancel2()
		h.wantErr(far, context.Canceled)
	})
}
