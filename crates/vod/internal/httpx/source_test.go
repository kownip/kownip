// Stage 2a: the engine reads through source.Source/source.File. These tests
// pin the migration's contract at the HTTP boundary: identical bytes over a
// non-filesystem Source, no truncated 200 when a File short-reads, a 404 for
// a traversal ID, and the known per-segment Open gap (stage 3 handle reuse).
package httpx_test

import (
	"context"
	"crypto/sha256"
	"io"
	"log"
	"net/http"
	"net/http/httptest"
	"os"
	"path/filepath"
	"strconv"
	"sync"
	"testing"

	"github.com/kownip/vod/internal/httpx"
	"github.com/kownip/vod/internal/httpx/server"
	"github.com/kownip/vod/internal/source"
	"github.com/kownip/vod/internal/source/sourcetest"
)

// sourceCorpus locates the generated corpus. A missing corpus fails unless
// VOD_ALLOW_NO_CORPUS=1, matching the snapshot suite: a skipped safety net is
// not a safety net.
func sourceCorpus(t *testing.T) string {
	t.Helper()
	dir, err := filepath.Abs("../../tests/corpus/files")
	if err != nil {
		t.Fatal(err)
	}
	for _, name := range []string{"avc_aac.mp4", "avc_aac.mkv"} {
		if _, err := os.Stat(filepath.Join(dir, name)); err != nil {
			if os.Getenv("VOD_ALLOW_NO_CORPUS") == "1" {
				t.Skipf("test corpus not built (%v); run: make -C tests corpus", err)
			}
			t.Fatalf("test corpus missing (%v); run: make -C tests corpus, or set VOD_ALLOW_NO_CORPUS=1 to skip", err)
		}
	}
	return dir
}

func sourceEngine(t *testing.T, src source.Source) *httpx.Engine {
	t.Helper()
	e, err := httpx.NewEngine(src, 4000)
	if err != nil {
		t.Fatalf("NewEngine: %v", err)
	}
	return e
}

func sourceMux(e *httpx.Engine) http.Handler {
	return server.New(e, log.New(io.Discard, "", 0)).Mux()
}

func sourceGet(h http.Handler, uri string) *httptest.ResponseRecorder {
	rec := httptest.NewRecorder()
	h.ServeHTTP(rec, httptest.NewRequest(http.MethodGet, "http://vod.test"+uri, nil))
	return rec
}

// TestSourceEngineMatchesDirSource is the byte-equality gate for the
// Source/File migration: the same corpus MP4 and MKV manifests and segments
// over a wrapped (CountingSource) DirSource must hash exactly like an engine
// reading the DirSource directly.
func TestSourceEngineMatchesDirSource(t *testing.T) {
	corpus := sourceCorpus(t)
	direct := sourceMux(sourceEngine(t, source.DirSource{Root: corpus}))
	counting := sourcetest.NewCountingSource(source.DirSource{Root: corpus})
	wrapped := sourceMux(sourceEngine(t, counting))

	uris := []string{
		"/local/hls/content/avc_aac.mp4/index-v1-a1.m3u8",
		"/local/hlsfmp4/content/avc_aac.mp4/seg-1-v1-a1.m4s",
		"/local/hls/content/avc_aac.mkv/index-v1-a1.m3u8",
		"/local/hls/content/avc_aac.mkv/seg-1-v1-a1.ts",
	}
	for _, uri := range uris {
		want := sourceGet(direct, uri)
		if want.Code != http.StatusOK {
			t.Fatalf("%s over DirSource: status %d, want 200", uri, want.Code)
		}
		got := sourceGet(wrapped, uri)
		if got.Code != want.Code {
			t.Errorf("%s over CountingSource: status %d, want %d", uri, got.Code, want.Code)
			continue
		}
		if g, w := sha256.Sum256(got.Body.Bytes()), sha256.Sum256(want.Body.Bytes()); g != w {
			t.Errorf("%s over CountingSource: sha256 %x, want %x", uri, g, w)
		}
	}
	if counting.OpenCalls() == 0 {
		t.Error("the engine never called Source.Open")
	}
}

// spanRecorder records the ReadAt spans performed by opens after the first
// (the metadata load), i.e. the per-request sample span reads.
type spanRecorder struct {
	source.Source
	mu    sync.Mutex
	opens int
	spans [][2]int64
}

func (r *spanRecorder) Open(ctx context.Context, id string) (source.File, error) {
	f, err := r.Source.Open(ctx, id)
	if err != nil {
		return nil, err
	}
	r.mu.Lock()
	idx := r.opens
	r.opens++
	r.mu.Unlock()
	return &spanRecordFile{File: f, rec: r, index: idx}, nil
}

func (r *spanRecorder) record(off, n int64) {
	r.mu.Lock()
	r.spans = append(r.spans, [2]int64{off, n})
	r.mu.Unlock()
}

func (r *spanRecorder) recorded() [][2]int64 {
	r.mu.Lock()
	defer r.mu.Unlock()
	return append([][2]int64(nil), r.spans...)
}

type spanRecordFile struct {
	source.File
	rec   *spanRecorder
	index int
}

func (f *spanRecordFile) ReadAt(p []byte, off int64) (int, error) {
	if f.index > 0 {
		f.rec.record(off, int64(len(p)))
	}
	return f.File.ReadAt(p, off)
}

// shortAfterFirst leaves the metadata load (the first Open) alone and wraps
// every later File — the per-request sample read — in a ShortReadFile that
// fails at limit.
type shortAfterFirst struct {
	source.Source
	limit int64
	mu    sync.Mutex
	opens int
}

func (s *shortAfterFirst) Open(ctx context.Context, id string) (source.File, error) {
	s.mu.Lock()
	n := s.opens
	s.opens++
	s.mu.Unlock()
	f, err := s.Source.Open(ctx, id)
	if err != nil {
		return nil, err
	}
	if n == 0 {
		return f, nil
	}
	return &sourcetest.ShortReadFile{File: f, Limit: s.limit}, nil
}

// TestSourceShortReadMidSegmentFails pins test-plan #10: a File that errors
// in the middle of a segment's span must fail the request, never deliver a
// truncated 200 body. The limit is placed midway through the actual span the
// engine requests, discovered by recording one successful read first.
func TestSourceShortReadMidSegmentFails(t *testing.T) {
	corpus := sourceCorpus(t)
	const uri = "/local/hlsfmp4/content/avc_aac.mp4/seg-1-v1-a1.m4s"

	rec := &spanRecorder{Source: source.DirSource{Root: corpus}}
	if got := sourceGet(sourceMux(sourceEngine(t, rec)), uri); got.Code != http.StatusOK {
		t.Fatalf("baseline %s: status %d, want 200", uri, got.Code)
	}
	spans := rec.recorded()
	if len(spans) != 1 {
		t.Fatalf("recorded %d sample spans for one segment request, want 1: %v", len(spans), spans)
	}
	span := spans[0]
	if span[1] < 2 {
		t.Fatalf("sample span is %d bytes; cannot place a mid-span limit", span[1])
	}
	limit := span[0] + span[1]/2

	src := &shortAfterFirst{Source: source.DirSource{Root: corpus}, limit: limit}
	got := sourceGet(sourceMux(sourceEngine(t, src)), uri)
	if got.Code == http.StatusOK {
		t.Fatalf("a short read at offset %d of span [%d,%d) still served 200 with %d bytes; "+
			"a truncated segment must never be a 200", limit, span[0], span[0]+span[1], got.Body.Len())
	}
}

// TestSourceSegmentOpensKnownGap is test-plan #3: N segment requests should
// cost far fewer than N Source.Open calls. Stage 2a still opens per segment
// (handle reuse is stage 3), so the assertion is written but gated, exactly
// like the other known-gap tests.
func TestSourceSegmentOpensKnownGap(t *testing.T) {
	if os.Getenv("VOD_KNOWN_GAPS") != "1" {
		t.Skip("known gap: per-segment Open until stage 3 (handle reuse)")
	}
	corpus := sourceCorpus(t)
	counting := sourcetest.NewCountingSource(source.DirSource{Root: corpus})
	h := sourceMux(sourceEngine(t, counting))

	seg := func(i int) string {
		return "/local/hlsfmp4/content/avc_aac.mp4/seg-" + strconv.Itoa(i) + "-v1-a1.m4s"
	}
	// Warm the metadata cache (this Open is not a segment Open).
	if got := sourceGet(h, seg(1)); got.Code != http.StatusOK {
		t.Fatalf("warm-up segment: status %d, want 200", got.Code)
	}
	counting.Reset()

	const n = 12
	for i := 0; i < n; i++ {
		if got := sourceGet(h, seg(i%3+1)); got.Code != http.StatusOK {
			t.Fatalf("segment %d: status %d, want 200", i%3+1, got.Code)
		}
	}
	opens := counting.OpenCalls()
	if opens > int64(n)/4 {
		t.Fatalf("%d Source.Open calls for %d warm segment requests; want far fewer (handle reuse, stage 3)", opens, n)
	}
}

// TestSourceTraversalIDNotFound: IDs the engine must never accept are a 404,
// not a filesystem escape.
func TestSourceTraversalIDNotFound(t *testing.T) {
	corpus := sourceCorpus(t)
	e := sourceEngine(t, source.DirSource{Root: corpus})
	for _, id := range []string{"../x", "../../etc/passwd", "a/b", "/abs.mp4"} {
		_, err := e.LoadAsset(context.Background(), id)
		if err == nil {
			t.Errorf("LoadAsset(%q) succeeded, want a 404", id)
			continue
		}
		if code := httpx.StatusCode(err); code != http.StatusNotFound {
			t.Errorf("LoadAsset(%q) status %d, want 404 (%v)", id, code, err)
		}
	}
}

// A WebVTT side file is read whole through File.ReadAt. A File that returns
// fewer bytes than Size() with an error must fail the load: parsing a
// truncated cue list would serve a silently shortened subtitle track.
func TestSourceShortReadWebVTTLoadFails(t *testing.T) {
	dir := sourceCorpus(t)
	src := sourcetest.ShortReadSource{Source: source.DirSource{Root: dir}, Limit: 100}
	e := sourceEngine(t, src)
	if a, err := e.LoadAsset(context.Background(), "subs_en.vtt"); err == nil {
		t.Fatalf("LoadAsset over a short-reading File succeeded (%d bytes retained), want an error", a.FileSize)
	}
}
