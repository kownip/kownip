// Backlog B2: one cold parse per MKV version. A Probe (ingest) and concurrent
// serving loads of the same cold file must share one parse and one store
// write instead of each doing its own.
package httpx

import (
	"context"
	"sync"
	"testing"
	"time"
)

// TestIndexProbeAndLoadShareOneColdParse fires one Probe and several loads at a
// cold MKV. The Probe is held inside the flight until a load has joined, so the
// overlap is deterministic rather than a race the test hopes to win.
func TestIndexProbeAndLoadShareOneColdParse(t *testing.T) {
	dir := corpusDir(t)
	st := &countingMemStore{}
	e := indexEngine(t, dir, st)

	leader := make(chan struct{})
	joined := make(chan struct{}, 1)
	release := make(chan struct{})
	var leaderOnce sync.Once
	e.indexFlightSeam = func(isLeader bool) {
		if isLeader {
			// Once: with the flight disabled this runs twice, which is the
			// defect the assertions below report.
			leaderOnce.Do(func() { close(leader) })
			<-release
			return
		}
		select {
		case joined <- struct{}{}:
		default:
		}
	}

	type probeResult struct {
		asset *Asset
		err   error
	}
	probe := make(chan probeResult, 1)
	go func() {
		asset, _, err := e.ProbeAsset(context.Background(), "avc_aac.mkv")
		probe <- probeResult{asset, err}
	}()
	waitFor(t, leader, "the Probe to lead the index flight")

	const loads = 8
	var wg sync.WaitGroup
	wg.Add(loads)
	assets := make([]*Asset, loads)
	for i := 0; i < loads; i++ {
		go func() {
			defer wg.Done()
			asset, release, err := e.loadAssetLease(context.Background(), "avc_aac.mkv")
			if err != nil {
				t.Errorf("load: %v", err)
				return
			}
			if asset == nil {
				t.Error("load returned no asset")
			}
			assets[i] = asset
			release()
		}()
	}
	waitFor(t, joined, "a load to join the Probe's flight")
	close(release)
	wg.Wait()
	pr := <-probe
	if pr.err != nil {
		t.Fatalf("Probe: %v", pr.err)
	}
	e.FlushIndexWrites()

	// Probe fills bitrates in its own Tracks, while the loads share the one
	// cache entry (loadEntry sets its File). The two must not share Tracks.
	if pr.asset == nil || assets[0] == nil || len(pr.asset.Tracks) == 0 {
		t.Fatal("Probe or load returned no tracks")
	}
	if &pr.asset.Tracks[0] == &assets[0].Tracks[0] {
		t.Fatal("Probe and a load share a Tracks array")
	}

	if got := e.IndexParseCount(); got != 1 {
		t.Fatalf("cold parses = %d, want 1", got)
	}
	if got := st.gets.Load(); got != 1 {
		t.Fatalf("store gets = %d, want 1", got)
	}
	if got := st.puts.Load(); got != 1 {
		t.Fatalf("store puts = %d, want 1", got)
	}
	// The loads still share one cache entry: one loadEntry, not one per request.
	if got := e.LoadCount(); got != 1 {
		t.Fatalf("cache loads = %d, want 1", got)
	}
}

func waitFor(t *testing.T, ch <-chan struct{}, what string) {
	t.Helper()
	select {
	case <-ch:
	case <-time.After(10 * time.Second):
		t.Fatalf("timed out waiting for %s", what)
	}
}
