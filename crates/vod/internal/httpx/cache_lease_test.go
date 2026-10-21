package httpx

import (
	"bytes"
	"context"
	"fmt"
	"os"
	"path/filepath"
	"sync"
	"sync/atomic"
	"testing"
	"time"

	"github.com/kownip/vod/internal/source"
	"github.com/kownip/vod/internal/source/sourcetest"
)

// Stage 3 lease/lifecycle tests. The cache now holds one File per entry and
// refcounts it: a File may only close once no request is reading through it.
// These tests use the sourcetest doubles (CloseTracker, BlockingFile) to make
// that ordering observable.

func leaseCorpus(t *testing.T) string {
	t.Helper()
	dir, err := filepath.Abs("../../tests/corpus/files")
	if err != nil {
		t.Fatal(err)
	}
	return dir
}

func leaseEngine(t *testing.T, src source.Source) *Engine {
	t.Helper()
	e, err := NewEngine(src, 4000)
	if err != nil {
		t.Fatalf("NewEngine: %v", err)
	}
	return e
}

func leaseRoute(t *testing.T, uri string) *Route {
	t.Helper()
	r, err := ParseRoute(uri)
	if err != nil {
		t.Fatalf("ParseRoute(%q): %v", uri, err)
	}
	return r
}

// blockingSource wraps every File so its ReadAt calls Hook first.
type blockingSource struct {
	source.Source
	hook func()
}

func (s blockingSource) Open(ctx context.Context, id string) (source.File, error) {
	f, err := s.Source.Open(ctx, id)
	if err != nil {
		return nil, err
	}
	return &sourcetest.BlockingFile{File: f, Hook: s.hook}, nil
}

// TestInvalidateDoesNotCloseUnderReader: Invalidate while a segment read is in
// flight retires the entry but must leave its File open until the read (and the
// lease) finishes. Closing under the reader would turn a correct body into a
// short read.
func TestInvalidateDoesNotCloseUnderReader(t *testing.T) {
	tracker := sourcetest.NewCloseTracker(source.DirSource{Root: leaseCorpus(t)})
	var block atomic.Bool
	entered := make(chan struct{}, 1)
	release := make(chan struct{})
	src := blockingSource{Source: tracker, hook: func() {
		if block.Load() {
			select {
			case entered <- struct{}{}:
			default:
			}
			<-release
		}
	}}
	e := leaseEngine(t, src)
	route := leaseRoute(t, "/hlsfmp4/avc_aac.mp4/seg-1-v1-a1.m4s")

	// Warm the metadata and take one successful sample read.
	a0, rel0, err := e.loadAssetLease(context.Background(), "avc_aac.mp4")
	if err != nil {
		t.Fatalf("warm load: %v", err)
	}
	if _, _, err := e.FragmentBody(route, a0); err != nil {
		t.Fatalf("warm segment: %v", err)
	}
	rel0()

	block.Store(true)
	var (
		body []byte
		rerr error
	)
	done := make(chan struct{})
	go func() {
		defer close(done)
		a, rel, err := e.loadAssetLease(context.Background(), "avc_aac.mp4")
		if err != nil {
			rerr = err
			return
		}
		body, _, rerr = e.FragmentBody(route, a)
		rel() // released before done closes, so the close is observable
	}()

	select {
	case <-entered:
	case <-time.After(10 * time.Second):
		close(release)
		t.Fatal("the segment read never started")
	}

	e.Invalidate("avc_aac.mp4")
	if c := tracker.Closes(); c != 0 {
		close(release)
		<-done
		t.Fatalf("Invalidate closed %d File(s) while a read was in flight; it must wait for the lease", c)
	}

	close(release)
	<-done
	if rerr != nil {
		t.Fatalf("in-flight segment failed after Invalidate: %v", rerr)
	}
	if len(body) == 0 {
		t.Fatal("in-flight segment returned an empty body")
	}
	if c := tracker.Closes(); c != 1 {
		t.Fatalf("after the last lease the retired File must close exactly once; got %d closes", c)
	}
}

// TestEvictionClosesOnlyWithoutLease: inserting the 65th entry evicts the LRU
// tail (the first entry). With a lease held on it the File stays open and
// readable; it closes when the lease is released. Without a lease it closes at
// eviction.
func TestEvictionClosesOnlyWithoutLease(t *testing.T) {
	newFixture := func(t *testing.T) string {
		t.Helper()
		dir := t.TempDir()
		data, err := os.ReadFile(filepath.Join(leaseCorpus(t), "tiny_3s.mp4"))
		if err != nil {
			t.Fatalf("fixture: %v", err)
		}
		for i := 0; i < 65; i++ {
			name := fmt.Sprintf("f%02d.mp4", i)
			if err := os.WriteFile(filepath.Join(dir, name), data, 0o644); err != nil {
				t.Fatalf("write %s: %v", name, err)
			}
		}
		return dir
	}
	load := func(t *testing.T, e *Engine, id string, release bool) func() {
		t.Helper()
		_, rel, err := e.loadAssetLease(context.Background(), id)
		if err != nil {
			t.Fatalf("load %s: %v", id, err)
		}
		if release {
			rel()
			return nil
		}
		return rel
	}

	t.Run("leased oldest entry survives eviction", func(t *testing.T) {
		dir := newFixture(t)
		tracker := sourcetest.NewCloseTracker(source.DirSource{Root: dir})
		e := leaseEngine(t, tracker)

		rel0 := load(t, e, "f00.mp4", false) // held lease on the LRU tail
		for i := 1; i < 65; i++ {
			load(t, e, fmt.Sprintf("f%02d.mp4", i), true)
		}
		if c := tracker.Closes(); c != 0 {
			t.Fatalf("eviction closed %d leased File(s); it must wait for the last release", c)
		}
		rel0()
		if c := tracker.Closes(); c != 1 {
			t.Fatalf("after releasing the evicted entry's lease, closes = %d, want 1", c)
		}
	})

	t.Run("unleased oldest entry closes at eviction", func(t *testing.T) {
		dir := newFixture(t)
		tracker := sourcetest.NewCloseTracker(source.DirSource{Root: dir})
		e := leaseEngine(t, tracker)

		for i := 0; i < 65; i++ {
			load(t, e, fmt.Sprintf("f%02d.mp4", i), true)
		}
		if c := tracker.Closes(); c != 1 {
			t.Fatalf("eviction of an unleased entry closed %d File(s), want exactly 1", c)
		}
	})
}

// TestCloseWaitsForLease: Close retires everything, blocks until the held lease
// is released, then refuses new loads with a 503-class error.
func TestCloseWaitsForLease(t *testing.T) {
	tracker := sourcetest.NewCloseTracker(source.DirSource{Root: leaseCorpus(t)})
	e := leaseEngine(t, tracker)

	_, rel, err := e.loadAssetLease(context.Background(), "avc_aac.mp4")
	if err != nil {
		t.Fatalf("load: %v", err)
	}

	closed := make(chan error, 1)
	go func() { closed <- e.Close() }()

	select {
	case err := <-closed:
		t.Fatalf("Close returned (%v) while a lease was still held", err)
	case <-time.After(100 * time.Millisecond):
	}
	if c := tracker.Closes(); c != 0 {
		t.Fatalf("Close closed %d File(s) before the lease was released", c)
	}

	rel()
	select {
	case err := <-closed:
		if err != nil {
			t.Fatalf("Close: %v", err)
		}
	case <-time.After(10 * time.Second):
		t.Fatal("Close never returned after the lease was released")
	}
	if c := tracker.Closes(); c != 1 {
		t.Fatalf("Close closed %d File(s), want 1", c)
	}

	if _, _, err := e.loadAssetLease(context.Background(), "avc_aac.mp4"); err == nil {
		t.Fatal("load after Close succeeded, want a refusal")
	} else if code := StatusCode(err); code != 503 {
		t.Fatalf("load after Close: status %d (%v), want 503", code, err)
	}
}

// gatedSource counts Open calls and can hold every open after the first on a
// channel, so a test can prove that N concurrent stale requests collapse into
// ONE revalidation open: without single-flight all N would sit in Open.
type gatedSource struct {
	source.Source
	mu      sync.Mutex
	opens   int
	gate    chan struct{}
	blocked bool
}

func (s *gatedSource) Open(ctx context.Context, id string) (source.File, error) {
	s.mu.Lock()
	s.opens++
	block := s.blocked && s.opens > 1
	gate := s.gate
	s.mu.Unlock()
	if block {
		<-gate
	}
	return s.Source.Open(ctx, id)
}

func (s *gatedSource) setGate(gate chan struct{}) {
	s.mu.Lock()
	s.gate = gate
	s.blocked = true
	s.mu.Unlock()
}

func (s *gatedSource) openCount() int {
	s.mu.Lock()
	defer s.mu.Unlock()
	return s.opens
}

// TestRevalidationSingleFlight: after the interval, 50 concurrent requests must
// perform exactly one extra Source.Open (the version check) and no reparse. The
// source holds that open until every request has arrived, so a missing
// single-flight would show up as 50 opens rather than one.
func TestRevalidationSingleFlight(t *testing.T) {
	src := &gatedSource{Source: source.DirSource{Root: leaseCorpus(t)}}
	e := leaseEngine(t, src)

	_, rel, err := e.loadAssetLease(context.Background(), "avc_aac.mp4")
	if err != nil {
		t.Fatalf("warm load: %v", err)
	}
	rel()
	if got := e.LoadCount(); got != 1 {
		t.Fatalf("warm LoadCount = %d, want 1", got)
	}

	// Make the entry stale without sleeping past the production interval.
	e.cache.mu.Lock()
	el, ok := e.cache.items["avc_aac.mp4"]
	if !ok {
		e.cache.mu.Unlock()
		t.Fatal("warm entry is not in the cache")
	}
	el.Value.(*cacheEntry).checkedAt = time.Now().Add(-time.Hour)
	e.cache.mu.Unlock()

	gate := make(chan struct{})
	src.setGate(gate)

	const n = 50
	start := make(chan struct{})
	var wg sync.WaitGroup
	assets := make([]*Asset, n)
	errs := make([]error, n)
	for i := 0; i < n; i++ {
		wg.Add(1)
		go func(i int) {
			defer wg.Done()
			<-start
			a, rel, err := e.loadAssetLease(context.Background(), "avc_aac.mp4")
			if err == nil {
				rel()
			}
			assets[i], errs[i] = a, err
		}(i)
	}
	close(start)

	// Wait for the leader to enter Open, then give every other request time to
	// join its flight before letting the version check finish.
	deadline := time.Now().Add(10 * time.Second)
	for src.openCount() < 2 && time.Now().Before(deadline) {
		time.Sleep(time.Millisecond)
	}
	if src.openCount() < 2 {
		close(gate)
		t.Fatal("no revalidation Open happened")
	}
	time.Sleep(250 * time.Millisecond)
	close(gate)
	wg.Wait()

	for i := 0; i < n; i++ {
		if errs[i] != nil {
			t.Fatalf("caller %d: %v", i, errs[i])
		}
		if assets[i] != assets[0] {
			t.Fatalf("caller %d got a different asset; the version check must not reparse an unchanged file", i)
		}
	}
	if got := src.openCount(); got != 2 {
		t.Fatalf("%d Source.Open calls (%d requests + warm-up), want exactly 2: one warm open and one revalidation", got, n)
	}
	if got := e.LoadCount(); got != 1 {
		t.Fatalf("LoadCount = %d after revalidation, want 1 (no reparse)", got)
	}
}

// TestLoadAssetReleasesLeaseOnContextDone: production leases are released by
// context.AfterFunc when the request's context is cancelled. A Close must then
// return and close the entry without any explicit release call.
func TestLoadAssetReleasesLeaseOnContextDone(t *testing.T) {
	tracker := sourcetest.NewCloseTracker(source.DirSource{Root: leaseCorpus(t)})
	e := leaseEngine(t, tracker)

	ctx, cancel := context.WithCancel(context.Background())
	if _, err := e.LoadAsset(ctx, "avc_aac.mp4"); err != nil {
		t.Fatalf("load: %v", err)
	}
	cancel()

	closed := make(chan error, 1)
	go func() { closed <- e.Close() }()
	select {
	case err := <-closed:
		if err != nil {
			t.Fatalf("Close: %v", err)
		}
	case <-time.After(10 * time.Second):
		t.Fatal("context cancellation did not release the lease; Close is still waiting")
	}
	if c := tracker.Closes(); c != 1 {
		t.Fatalf("close after the context was cancelled = %d, want 1", c)
	}
}

// ctxBoundSource records the context each Open receives; its Files fail every
// read once that context is cancelled, exactly like httpfile (which uses the
// Open context for its later ranged GETs).
type ctxBoundSource struct {
	source.Source
	mu   sync.Mutex
	last context.Context
}

func (s *ctxBoundSource) Open(ctx context.Context, id string) (source.File, error) {
	f, err := s.Source.Open(ctx, id)
	if err != nil {
		return nil, err
	}
	s.mu.Lock()
	s.last = ctx
	s.mu.Unlock()
	return &ctxBoundFile{File: f, ctx: ctx}, nil
}

func (s *ctxBoundSource) openContext() context.Context {
	s.mu.Lock()
	defer s.mu.Unlock()
	return s.last
}

type ctxBoundFile struct {
	source.File
	ctx context.Context
}

func (f *ctxBoundFile) ReadAt(p []byte, off int64) (int, error) {
	if err := f.ctx.Err(); err != nil {
		return 0, err
	}
	return f.File.ReadAt(p, off)
}

// TestOpenContextOutlivesRequest: a cached File must stay readable after the
// context of the request that opened it is cancelled, because the entry serves
// later requests. The File's open context is detached and cancelled only when
// the entry closes.
func TestOpenContextOutlivesRequest(t *testing.T) {
	src := &ctxBoundSource{Source: source.DirSource{Root: leaseCorpus(t)}}
	e := leaseEngine(t, src)
	route := leaseRoute(t, "/hlsfmp4/avc_aac.mp4/seg-1-v1-a1.m4s")

	ctx, cancel := context.WithCancel(context.Background())
	a0, err := e.LoadAsset(ctx, "avc_aac.mp4")
	if err != nil {
		t.Fatalf("load: %v", err)
	}
	if _, _, err := e.FragmentBody(route, a0); err != nil {
		t.Fatalf("warm segment: %v", err)
	}
	cancel()

	// A later request with its own context must still read the held File.
	a1, rel, err := e.loadAssetLease(context.Background(), "avc_aac.mp4")
	if err != nil {
		if got := StatusCode(err); got == 404 {
			t.Fatalf("the cached File was opened with the load request's context: after that request ended its reads fail (%v)", err)
		}
		t.Fatalf("load: %v", err)
	}
	if _, _, err := e.FragmentBody(route, a1); err != nil {
		rel()
		t.Fatalf("segment after the opening request ended: %v (the File's open context must outlive the request)", err)
	}
	rel()

	e.Invalidate("avc_aac.mp4")
	openCtx := src.openContext()
	if openCtx == nil {
		t.Fatal("no Open context recorded")
	}
	// The first request's lease is released by context.AfterFunc, which runs
	// on its own goroutine: the entry closes once that release lands.
	for deadline := time.Now().Add(2 * time.Second); openCtx.Err() == nil; {
		if time.Now().After(deadline) {
			t.Fatal("closing the entry must cancel the File's open context")
		}
		time.Sleep(time.Millisecond)
	}
}

// changeSource wraps a Source and can make every read fail with
// source.ErrChanged, simulating a remote object replaced mid-read.
type changeSource struct {
	source.Source
	fail  atomic.Bool
	opens atomic.Int64
}

func (s *changeSource) Open(ctx context.Context, id string) (source.File, error) {
	f, err := s.Source.Open(ctx, id)
	if err != nil {
		return nil, err
	}
	s.opens.Add(1)
	return &changeFile{File: f, src: s}, nil
}

type changeFile struct {
	source.File
	src *changeSource
}

func (f *changeFile) ReadAt(p []byte, off int64) (int, error) {
	if f.src.fail.Load() {
		return 0, fmt.Errorf("simulated replacement: %w", source.ErrChanged)
	}
	return f.File.ReadAt(p, off)
}

// TestErrChangedReadGives503AndReparses: a sample read that reports
// source.ErrChanged retires the entry and fails the request as 503 (never a
// truncated body); the next request opens and parses the file again.
func TestErrChangedReadGives503AndReparses(t *testing.T) {
	src := &changeSource{Source: source.DirSource{Root: leaseCorpus(t)}}
	e := leaseEngine(t, src)
	route := leaseRoute(t, "/hlsfmp4/avc_aac.mp4/seg-1-v1-a1.m4s")

	a0, rel0, err := e.loadAssetLease(context.Background(), "avc_aac.mp4")
	if err != nil {
		t.Fatalf("warm load: %v", err)
	}
	baseline, _, err := e.FragmentBody(route, a0)
	if err != nil {
		t.Fatalf("warm segment: %v", err)
	}
	rel0()

	src.fail.Store(true)
	a1, rel1, err := e.loadAssetLease(context.Background(), "avc_aac.mp4")
	if err != nil {
		t.Fatalf("load before the failing read: %v", err)
	}
	if _, _, err := e.FragmentBody(route, a1); err == nil {
		rel1()
		t.Fatal("sample read returned source.ErrChanged but the request succeeded")
	} else if code := StatusCode(err); code != 503 {
		rel1()
		t.Fatalf("ErrChanged read: status %d (%v), want 503", code, err)
	}
	rel1()
	if _, ok := e.cache.lookup("avc_aac.mp4"); ok {
		t.Fatal("an ErrChanged read must Invalidate the entry; it is still cached")
	}

	// The next request re-parses (a new Open) and serves the complete body.
	src.fail.Store(false)
	before := src.opens.Load()
	a2, rel2, err := e.loadAssetLease(context.Background(), "avc_aac.mp4")
	if err != nil {
		t.Fatalf("load after ErrChanged: %v", err)
	}
	defer rel2()
	if got := src.opens.Load() - before; got != 1 {
		t.Fatalf("%d Source.Open calls for the re-parse, want 1", got)
	}
	body, _, err := e.FragmentBody(route, a2)
	if err != nil {
		t.Fatalf("segment after reparse: %v", err)
	}
	if !bytes.Equal(body, baseline) {
		t.Fatalf("reparsed segment differs from the baseline (%d vs %d bytes)", len(body), len(baseline))
	}
}

// A lease must never be granted on an entry that was retired between the
// single-flight result and the acquire (Invalidate or eviction closed its
// File in that window): the caller has to retry and find or build a new entry.
func TestAcquireRefusesRetiredEntry(t *testing.T) {
	c := newMetaCache(2)
	ent := &cacheEntry{key: "a", asset: &Asset{}}
	if !c.insert(ent) {
		t.Fatal("insert into an open cache failed")
	}
	if !c.acquire(ent) {
		t.Fatal("acquire on a live entry failed")
	}
	c.release(ent)

	c.invalidate("a")
	if c.acquire(ent) {
		t.Fatal("acquire succeeded on a retired entry whose handle may already be closed")
	}

	// Eviction retires too.
	e1 := &cacheEntry{key: "b", asset: &Asset{}}
	e2 := &cacheEntry{key: "c", asset: &Asset{}}
	e3 := &cacheEntry{key: "d", asset: &Asset{}}
	c.insert(e1)
	c.insert(e2)
	c.insert(e3) // cap 2: evicts e1
	if c.acquire(e1) {
		t.Fatal("acquire succeeded on an evicted entry")
	}
}
