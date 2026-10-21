// Stage 4b: persistent MKV index wired into the load path.
package httpx_test

import (
	"context"
	"crypto/sha256"
	"database/sql"
	"net/http"
	"net/http/httptest"
	"errors"
	"fmt"
	"os"
	"path/filepath"
	"sync"
	"sync/atomic"
	"testing"

	"github.com/kownip/vod/internal/httpx"
	"github.com/kownip/vod/internal/indexstore"
	"github.com/kownip/vod/internal/source"
	"github.com/kownip/vod/internal/source/sourcetest"

	_ "modernc.org/sqlite"
)

type countingStore struct {
	httpx.IndexStore
	gets, puts atomic.Int64
	failGet    bool
	failPut    bool
}

func (c *countingStore) Get(ctx context.Context, id, v string) ([]byte, bool, error) {
	c.gets.Add(1)
	if c.failGet {
		return nil, false, errors.New("store down")
	}
	return c.IndexStore.Get(ctx, id, v)
}

func (c *countingStore) Put(ctx context.Context, id, v, f string, b []byte) error {
	c.puts.Add(1)
	if c.failPut {
		return errors.New("store down")
	}
	return c.IndexStore.Put(ctx, id, v, f, b)
}

func indexDB(t *testing.T) *sql.DB {
	t.Helper()
	dsn := fmt.Sprintf("file:%s?_pragma=busy_timeout(5000)&_pragma=journal_mode(WAL)", filepath.Join(t.TempDir(), "i.db"))
	db, err := sql.Open("sqlite", dsn)
	if err != nil {
		t.Fatal(err)
	}
	db.SetMaxOpenConns(4)
	t.Cleanup(func() { _ = db.Close() })
	return db
}

func newIndexStore(t *testing.T, db *sql.DB) *countingStore {
	t.Helper()
	st, err := indexstore.New(db, indexstore.SQLite)
	if err != nil {
		t.Fatal(err)
	}
	return &countingStore{IndexStore: st}
}

// engineWith builds an engine over the corpus, optionally with a store.
func engineWith(t *testing.T, dir string, st httpx.IndexStore) (*httpx.Engine, *sourcetest.CountingSource) {
	t.Helper()
	cs := sourcetest.NewCountingSource(source.DirSource{Root: dir})
	e := sourceEngine(t, cs)
	if st != nil {
		e.SetIndexStore(st)
	}
	t.Cleanup(func() { _ = e.Close() })
	return e, cs
}

var indexURIs = []string{
	"/hls/avc_aac.mkv/master.m3u8",
	"/hls/avc_aac.mkv/index-v1-a1.m3u8",
	"/hls/avc_aac.mkv/seg-1-v1-a1.ts",
	"/hlsfmp4/avc_aac.mkv/index-v1-a1.m3u8",
	"/dash/avc_aac.mkv/manifest.mpd",
}

func hashes(t *testing.T, e *httpx.Engine) []string {
	t.Helper()
	h := sourceMux(e)
	var out []string
	for _, u := range indexURIs {
		rec := idxGet(h, u)
		if rec.Code != 200 {
			t.Fatalf("GET %s = %d: %s", u, rec.Code, rec.Body.String())
		}
		out = append(out, fmt.Sprintf("%x", sha256.Sum256(rec.Body.Bytes())))
	}
	return out
}

func TestIndexWarmEngineIdenticalAndReadsNoClusters(t *testing.T) {
	dir := sourceCorpus(t)
	plain, _ := engineWith(t, dir, nil)
	want := hashes(t, plain)

	st := newIndexStore(t, indexDB(t))
	cold, coldSrc := engineWith(t, dir, st)
	if got := hashes(t, cold); fmt.Sprint(got) != fmt.Sprint(want) {
		t.Fatal("cold engine with store differs from engine without store")
	}
	cold.FlushIndexWrites()
	if st.puts.Load() != 1 {
		t.Fatalf("puts after cold load = %d, want 1", st.puts.Load())
	}
	_, coldBytes := coldSrc.OpenCalls(), coldSrc.BytesRead()

	// A second process: fresh engine, same database.
	warm, warmSrc := engineWith(t, dir, st)
	h := sourceMux(warm)
	if rec := idxGet(h, "/hls/avc_aac.mkv/master.m3u8"); rec.Code != 200 {
		t.Fatalf("warm master = %d", rec.Code)
	}
	hits, misses := warm.IndexStats()
	if hits != 1 || misses != 0 {
		t.Fatalf("warm hits/misses = %d/%d, want 1/0", hits, misses)
	}
	if warmSrc.BytesRead() > 70<<10 || warmSrc.BytesRead()*10 > coldBytes {
		t.Fatalf("warm manifest read %d bytes (cold %d): cluster bytes were read", warmSrc.BytesRead(), coldBytes)
	}
	if got := hashes(t, warm); fmt.Sprint(got) != fmt.Sprint(want) {
		t.Fatal("warm (index) engine bodies differ from cold-parse bodies")
	}
	warm.FlushIndexWrites()
	if st.puts.Load() != 1 {
		t.Fatalf("a store hit wrote back: puts = %d", st.puts.Load())
	}
}

func TestIndexBadBlobIsAMissAndIsRewritten(t *testing.T) {
	dir := sourceCorpus(t)
	db := indexDB(t)
	st := newIndexStore(t, db)
	e1, _ := engineWith(t, dir, st)
	want := hashes(t, e1)
	e1.FlushIndexWrites()

	for name, mutate := range map[string]string{
		"garbage":   `UPDATE vod_index SET blob = x'0102030405'`,
		"truncated": `UPDATE vod_index SET blob = substr(blob, 1, length(blob)/2)`,
	} {
		t.Run(name, func(t *testing.T) {
			if _, err := db.Exec(mutate); err != nil {
				t.Fatal(err)
			}
			before := st.puts.Load()
			e2, _ := engineWith(t, dir, st)
			if got := hashes(t, e2); fmt.Sprint(got) != fmt.Sprint(want) {
				t.Fatal("bodies differ after a bad blob")
			}
			e2.FlushIndexWrites()
			if hits, misses := e2.IndexStats(); hits != 0 || misses != 1 {
				t.Fatalf("hits/misses = %d/%d, want 0/1", hits, misses)
			}
			if st.puts.Load() != before+1 {
				t.Fatal("bad blob was not rewritten by the cold parse")
			}
		})
	}
}

func TestIndexStoreFailuresDoNotFailRequests(t *testing.T) {
	dir := sourceCorpus(t)
	plain, _ := engineWith(t, dir, nil)
	want := hashes(t, plain)
	st := newIndexStore(t, indexDB(t))
	st.failGet, st.failPut = true, true
	e, _ := engineWith(t, dir, st)
	if got := hashes(t, e); fmt.Sprint(got) != fmt.Sprint(want) {
		t.Fatal("bodies differ when the store is down")
	}
	e.FlushIndexWrites()
}

func TestIndexConcurrentColdLoadsParseAndWriteOnce(t *testing.T) {
	dir := sourceCorpus(t)
	st := newIndexStore(t, indexDB(t))
	e, _ := engineWith(t, dir, st)
	h := sourceMux(e)
	var wg sync.WaitGroup
	for i := 0; i < 20; i++ {
		wg.Add(1)
		go func() {
			defer wg.Done()
			if rec := idxGet(h, "/hls/avc_aac.mkv/master.m3u8"); rec.Code != 200 {
				t.Errorf("status %d", rec.Code)
			}
		}()
	}
	wg.Wait()
	e.FlushIndexWrites()
	if e.LoadCount() != 1 || st.puts.Load() != 1 || st.gets.Load() != 1 {
		t.Fatalf("loads/gets/puts = %d/%d/%d, want 1/1/1", e.LoadCount(), st.gets.Load(), st.puts.Load())
	}
}

func TestIndexProbeWarmsAndUsesTheIndex(t *testing.T) {
	dir := sourceCorpus(t)
	st := newIndexStore(t, indexDB(t))
	e1, _ := engineWith(t, dir, st)
	a1, v1, err := e1.ProbeAsset(context.Background(), "avc_aac.mkv")
	if err != nil {
		t.Fatal(err)
	}
	e1.FlushIndexWrites()
	if st.puts.Load() != 1 {
		t.Fatalf("Probe puts = %d, want 1", st.puts.Load())
	}
	e2, src2 := engineWith(t, dir, st)
	a2, v2, err := e2.ProbeAsset(context.Background(), "avc_aac.mkv")
	if err != nil {
		t.Fatal(err)
	}
	if hits, _ := e2.IndexStats(); hits != 1 || v1 != v2 || len(a1.Tracks) != len(a2.Tracks) || a1.DurationMillis != a2.DurationMillis {
		t.Fatalf("probe via index differs: hits=%d v=%q/%q", hits, v1, v2)
	}
	if src2.BytesRead() > 70<<10 {
		t.Fatalf("index-backed probe read %d bytes", src2.BytesRead())
	}
	// Probe itself still never touches the serving cache.
	if e2.LoadCount() != 0 {
		t.Fatal("Probe loaded into the serving cache")
	}
}

func TestIndexNewVersionIsAMiss(t *testing.T) {
	dir := t.TempDir()
	src := sourceCorpus(t)
	copyFile(t, filepath.Join(src, "avc_aac.mkv"), filepath.Join(dir, "m.mkv"))
	st := newIndexStore(t, indexDB(t))
	e1, _ := engineWith(t, dir, st)
	idxGet(sourceMux(e1), "/hls/m.mkv/master.m3u8")
	e1.FlushIndexWrites()
	// Replace with different content (different size => different Version).
	copyFile(t, filepath.Join(src, "avc_flac.mkv"), filepath.Join(dir, "m.mkv"))
	e2, _ := engineWith(t, dir, st)
	if rec := idxGet(sourceMux(e2), "/hls/m.mkv/master.m3u8"); rec.Code != 200 {
		t.Fatalf("status %d", rec.Code)
	}
	if hits, misses := e2.IndexStats(); hits != 0 || misses != 1 {
		t.Fatalf("hits/misses = %d/%d, want 0/1 after the file changed", hits, misses)
	}
}

func copyFile(t *testing.T, from, to string) {
	t.Helper()
	b, err := os.ReadFile(from)
	if err != nil {
		t.Fatal(err)
	}
	if err := os.WriteFile(to, b, 0o644); err != nil {
		t.Fatal(err)
	}
}

// idxGet cancels the request context when done, which releases the engine's
// lease on the cache entry (a Background-context request would block Close).
func idxGet(h http.Handler, uri string) *httptest.ResponseRecorder {
	ctx, cancel := context.WithCancel(context.Background())
	defer cancel()
	rec := httptest.NewRecorder()
	h.ServeHTTP(rec, httptest.NewRequest(http.MethodGet, "http://vod.test"+uri, nil).WithContext(ctx))
	return rec
}
