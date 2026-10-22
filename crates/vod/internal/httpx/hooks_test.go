// Stage 6 Part D: load-hook behaviour around the persistent index.
package httpx_test

import (
	"testing"
	"time"

	"github.com/kownip/vod/internal/httpx"
)

func waitLoad(t *testing.T, events <-chan httpx.LoadEvent) httpx.LoadEvent {
	t.Helper()
	select {
	case ev := <-events:
		return ev
	case <-time.After(5 * time.Second):
		t.Fatal("load hook did not fire")
		return httpx.LoadEvent{}
	}
}

// TestLoadHookIndexHit proves a database hit reports Source "index", no file
// reads and IndexSaved false (a hit never writes back).
func TestLoadHookIndexHit(t *testing.T) {
	dir := sourceCorpus(t)
	st := newIndexStore(t, indexDB(t))

	cold, _ := engineWith(t, dir, st)
	if rec := idxGet(sourceMux(cold), "/hls/avc_aac.mkv/master.m3u8"); rec.Code != 200 {
		t.Fatalf("cold master = %d", rec.Code)
	}
	cold.FlushIndexWrites()

	e, _ := engineWith(t, dir, st)
	events := make(chan httpx.LoadEvent, 8)
	e.SetLoadHook(func(ev httpx.LoadEvent) { events <- ev })
	if rec := idxGet(sourceMux(e), "/hls/avc_aac.mkv/master.m3u8"); rec.Code != 200 {
		t.Fatalf("index-backed master = %d", rec.Code)
	}

	ev := waitLoad(t, events)
	if ev.ID != "avc_aac.mkv" || ev.Source != "index" || ev.Version == "" {
		t.Errorf("load event = %+v, want Source \"index\" with a version", ev)
	}
	if ev.IndexSaved {
		t.Error("an index hit reported IndexSaved=true")
	}
	if ev.ReadAtCalls != 0 || ev.BytesRead != 0 {
		t.Errorf("index hit read the file: calls=%d bytes=%d", ev.ReadAtCalls, ev.BytesRead)
	}
	if ev.Err != nil {
		t.Errorf("index hit Err = %v", ev.Err)
	}
	select {
	case extra := <-events:
		t.Errorf("unexpected second load event: %+v", extra)
	default:
	}
	if hits, misses := e.IndexStats(); hits != 1 || misses != 0 {
		t.Errorf("index hits/misses = %d/%d, want 1/0", hits, misses)
	}
}

// TestLoadHookColdParseIndexSaved proves the cold-parse event is held until the
// background index save finishes, and reports whether that save succeeded.
func TestLoadHookColdParseIndexSaved(t *testing.T) {
	dir := sourceCorpus(t)
	st := newIndexStore(t, indexDB(t))
	e, _ := engineWith(t, dir, st)

	events := make(chan httpx.LoadEvent, 8)
	e.SetLoadHook(func(ev httpx.LoadEvent) { events <- ev })
	if rec := idxGet(sourceMux(e), "/hls/avc_aac.mkv/master.m3u8"); rec.Code != 200 {
		t.Fatalf("master = %d", rec.Code)
	}

	ev := waitLoad(t, events)
	if ev.Source != "parse" || !ev.IndexSaved {
		t.Errorf("load event = %+v, want Source \"parse\" with IndexSaved=true", ev)
	}
	if ev.ReadAtCalls <= 0 || ev.BytesRead <= 0 {
		t.Errorf("cold parse counters = %d calls / %d bytes, want > 0", ev.ReadAtCalls, ev.BytesRead)
	}
	// The event fires only after the save, so the row must already be there.
	e.FlushIndexWrites()
	if _, ok, err := st.Get(t.Context(), "avc_aac.mkv", ev.Version); err != nil || !ok {
		t.Errorf("index row missing after IndexSaved=true: ok=%v err=%v", ok, err)
	}
}

// TestLoadHookFailedSaveIsReported proves a failed background write reports
// IndexSaved=false without failing the load.
func TestLoadHookFailedSaveIsReported(t *testing.T) {
	dir := sourceCorpus(t)
	st := newIndexStore(t, indexDB(t))
	st.failPut = true
	e, _ := engineWith(t, dir, st)

	events := make(chan httpx.LoadEvent, 8)
	e.SetLoadHook(func(ev httpx.LoadEvent) { events <- ev })
	if rec := idxGet(sourceMux(e), "/hls/avc_aac.mkv/master.m3u8"); rec.Code != 200 {
		t.Fatalf("master with a failing store = %d", rec.Code)
	}

	ev := waitLoad(t, events)
	if ev.Source != "parse" {
		t.Errorf("Source = %q, want parse", ev.Source)
	}
	if ev.IndexSaved {
		t.Error("a failed save reported IndexSaved=true")
	}
	if ev.Err != nil {
		t.Errorf("a failed best-effort save polluted LoadEvent.Err: %v", ev.Err)
	}
}
