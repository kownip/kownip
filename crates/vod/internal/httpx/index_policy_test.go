// Backlog B2: the index store is a Matroska cache. Only a Matroska file may
// query it; an MP4 or WebVTT load must not spend a lookup that can only miss,
// and must never count one.
package httpx

import (
	"context"
	"os"
	"path/filepath"
	"sync"
	"sync/atomic"
	"testing"

	"github.com/kownip/vod/internal/source"
)

// countingMemStore is an in-memory IndexStore with call counters. The tests
// use it to prove when the engine does and does not touch the store; the
// benchmarks use it so a warm load costs a map lookup, not a database round
// trip.
type countingMemStore struct {
	mu    sync.Mutex
	blobs map[string][]byte
	gets  atomic.Int64
	puts  atomic.Int64
}

func (s *countingMemStore) Get(_ context.Context, id, version string) ([]byte, bool, error) {
	s.gets.Add(1)
	s.mu.Lock()
	defer s.mu.Unlock()
	blob, ok := s.blobs[indexKey(id, version)]
	return blob, ok, nil
}

func (s *countingMemStore) Put(_ context.Context, id, version, _ string, blob []byte) error {
	s.puts.Add(1)
	s.mu.Lock()
	defer s.mu.Unlock()
	if s.blobs == nil {
		s.blobs = make(map[string][]byte)
	}
	s.blobs[indexKey(id, version)] = blob
	return nil
}

func (s *countingMemStore) reset() {
	s.gets.Store(0)
	s.puts.Store(0)
}

// corpusDir locates tests/corpus/files and skips when it is not built.
func corpusDir(tb testing.TB) string {
	tb.Helper()
	dir, err := filepath.Abs("../../tests/corpus/files")
	if err != nil {
		tb.Fatal(err)
	}
	if _, err := os.Stat(filepath.Join(dir, "avc_aac.mkv")); err != nil {
		tb.Skipf("corpus absent: %v", err)
	}
	return dir
}

// indexEngine builds an engine over dir with st as its index store.
func indexEngine(tb testing.TB, dir string, st IndexStore) *Engine {
	tb.Helper()
	e, err := NewEngine(source.DirSource{Root: dir}, 4000)
	if err != nil {
		tb.Fatal(err)
	}
	if st != nil {
		e.SetIndexStore(st)
	}
	tb.Cleanup(func() { _ = e.Close() })
	return e
}

// loadAssetOnce runs one load-pipeline execution for id and releases its
// lease, so the entry stays cached but the test holds no File.
func loadAssetOnce(tb testing.TB, e *Engine, id string) {
	tb.Helper()
	if _, release, err := e.loadAssetLease(context.Background(), id); err != nil {
		tb.Fatalf("load %s: %v", id, err)
	} else {
		release()
	}
}

// TestIndexStoreQueriedOnlyForMKV pins backlog B2's read gate.
func TestIndexStoreQueriedOnlyForMKV(t *testing.T) {
	dir := corpusDir(t)
	cases := []struct {
		name string
		mkv  bool
	}{
		{"avc_aac.mkv", true},
		{"avc_aac.mp4", false},
		{"subs_en.vtt", false},
	}
	for _, c := range cases {
		t.Run(c.name, func(t *testing.T) {
			st := &countingMemStore{}
			e := indexEngine(t, dir, st)

			// The first load of an id cannot know its container without
			// reading the file, and a store hit must read nothing
			// (TestLoadHookIndexHit), so it asks the store once. That answer is
			// what the engine remembers.
			loadAssetOnce(t, e, c.name)
			e.FlushIndexWrites()
			if got := st.gets.Load(); got != 1 {
				t.Fatalf("first load: gets = %d, want 1 (the container is not known yet)", got)
			}
			wantPuts := int64(0)
			if c.mkv {
				wantPuts = 1
			}
			if got := st.puts.Load(); got != wantPuts {
				t.Fatalf("first load: puts = %d, want %d", got, wantPuts)
			}

			// The container is known now. An MP4 or WebVTT file must not query
			// the store at all; an MKV keeps its read-through behaviour.
			e.Invalidate(c.name) // force the load pipeline again
			st.reset()
			loadAssetOnce(t, e, c.name)
			e.FlushIndexWrites()

			wantGets, wantPuts := int64(0), int64(0)
			if c.mkv {
				wantGets = 1
			}
			if got := st.gets.Load(); got != wantGets {
				t.Fatalf("second load: gets = %d, want %d", got, wantGets)
			}
			if got := st.puts.Load(); got != wantPuts {
				t.Fatalf("second load: puts = %d, want 0", got)
			}

			// A skipped lookup must not be counted as a miss either.
			hits, misses := e.IndexStats()
			if c.mkv && (hits != 1 || misses != 1) {
				t.Fatalf("MKV hits/misses = %d/%d, want 1/1 (a miss then a hit)", hits, misses)
			}
			if !c.mkv && (hits != 0 || misses != 1) {
				t.Fatalf("non-MKV hits/misses = %d/%d, want 0/1 (one lookup ever)", hits, misses)
			}
		})
	}
}
