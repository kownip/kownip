package httpx

import (
	"context"
	"errors"
	"os"
	"path/filepath"
	"sync"
	"testing"
	"time"

	"github.com/kownip/vod/internal/source"
)

// TestSingleFlightOneParse is the backlog-C2 gate: N concurrent cold
// LoadAsset calls for the same file must perform exactly one parse. The
// start gate releases all goroutines at once so their cache misses overlap;
// without the single-flight group each miss would parse independently and
// LoadCount would read N.
func TestSingleFlightOneParse(t *testing.T) {
	data, err := os.ReadFile("../../tests/corpus/files/avc_aac.mp4")
	if err != nil {
		t.Fatalf("corpus: %v", err)
	}
	dir := t.TempDir()
	path := filepath.Join(dir, "avc_aac.mp4")
	if err := os.WriteFile(path, data, 0o644); err != nil {
		t.Fatal(err)
	}
	engine, err := NewEngine(source.DirSource{Root: dir}, 4000)
	if err != nil {
		t.Fatal(err)
	}

	const n = 20
	start := make(chan struct{})
	var wg sync.WaitGroup
	assets := make([]*Asset, n)
	errs := make([]error, n)
	for i := 0; i < n; i++ {
		wg.Add(1)
		go func(i int) {
			defer wg.Done()
			<-start
			assets[i], errs[i] = engine.LoadAsset(context.Background(), filepath.Base(path))
		}(i)
	}
	close(start)
	wg.Wait()

	for i := 0; i < n; i++ {
		if errs[i] != nil {
			t.Fatalf("caller %d: %v", i, errs[i])
		}
		if assets[i] != assets[0] {
			t.Fatalf("caller %d got a distinct asset pointer: single-flight did not share the parse", i)
		}
	}
	if got := engine.LoadCount(); got != 1 {
		t.Fatalf("LoadCount = %d, want exactly 1 parse for %d concurrent cold loads", got, n)
	}
	// A warm call must not parse again.
	if _, err := engine.LoadAsset(context.Background(), filepath.Base(path)); err != nil {
		t.Fatal(err)
	}
	if got := engine.LoadCount(); got != 1 {
		t.Fatalf("LoadCount = %d after a warm load, want still 1", got)
	}
}

// TestSingleFlightErrorShared proves the failure half of backlog C2: a parse
// error is delivered to every waiter, and it is NOT cached as success — the
// next request retries the load instead of replaying the error or serving an
// empty asset.
func TestSingleFlightErrorShared(t *testing.T) {
	dir := t.TempDir()
	missing := filepath.Join(dir, "no-such-file.mp4")
	engine, err := NewEngine(source.DirSource{Root: dir}, 4000)
	if err != nil {
		t.Fatal(err)
	}
	// Hold the leader so all N callers join one flight deterministically
	// (a failing load is too fast for overlap by timing alone). The 10 s
	// backstop only fires if the test itself breaks; the test closes
	// release once the leader is in and every waiter has had its chance to
	// join.
	release := make(chan struct{})
	engine.beforeLoad = func() {
		select {
		case <-release:
		case <-time.After(10 * time.Second):
		}
	}

	const n = 20
	start := make(chan struct{})
	var wg sync.WaitGroup
	errs := make([]error, n)
	for i := 0; i < n; i++ {
		wg.Add(1)
		go func(i int) {
			defer wg.Done()
			<-start
			_, errs[i] = engine.LoadAsset(context.Background(), filepath.Base(missing))
		}(i)
	}
	close(start)
	// Wait for the leader to enter the load, give every released waiter a
	// generous window to join its flight, then let the load fail once.
	deadline := time.Now().Add(10 * time.Second)
	for engine.LoadCount() == 0 && time.Now().Before(deadline) {
		time.Sleep(time.Millisecond)
	}
	if engine.LoadCount() == 0 {
		close(release)
		t.Fatal("leader never entered the load")
	}
	time.Sleep(500 * time.Millisecond)
	close(release)
	wg.Wait()

	for i := 0; i < n; i++ {
		if errs[i] == nil {
			t.Fatalf("caller %d: want the load error, got success", i)
		}
		var se *StatusError
		if !errors.As(errs[i], &se) || se.StatusCode() != 404 {
			t.Fatalf("caller %d: want a 404 StatusError, got %v", i, errs[i])
		}
	}
	if got := engine.LoadCount(); got != 1 {
		t.Fatalf("LoadCount = %d, want exactly 1 load for %d concurrent failing calls", got, n)
	}

	// The error must not be cached: a retry runs the load again.
	if _, err := engine.LoadAsset(context.Background(), filepath.Base(missing)); err == nil {
		t.Fatal("want the load error again, got success")
	}
	if got := engine.LoadCount(); got != 2 {
		t.Fatalf("LoadCount = %d after a retry, want 2 (errors are never cached)", got)
	}
}
