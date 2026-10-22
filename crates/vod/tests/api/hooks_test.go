package vod_test

// Stage 6 Part D: request and load hooks. OnRequest fires after the response
// is written; OnLoad fires once per memory-cache miss, never per request.

import (
	"bytes"
	"errors"
	"log/slog"
	"net/http"
	"net/http/httptest"
	"strings"
	"sync"
	"testing"
	"time"

	"github.com/kownip/vod"
)

type hookRecorder struct {
	mu       sync.Mutex
	requests []vod.RequestEvent
	loads    []vod.LoadEvent
}

func (r *hookRecorder) request(e vod.RequestEvent) {
	r.mu.Lock()
	defer r.mu.Unlock()
	r.requests = append(r.requests, e)
}

func (r *hookRecorder) load(e vod.LoadEvent) {
	r.mu.Lock()
	defer r.mu.Unlock()
	r.loads = append(r.loads, e)
}

func (r *hookRecorder) requestsSnapshot() []vod.RequestEvent {
	r.mu.Lock()
	defer r.mu.Unlock()
	return append([]vod.RequestEvent(nil), r.requests...)
}

func (r *hookRecorder) loadsSnapshot() []vod.LoadEvent {
	r.mu.Lock()
	defer r.mu.Unlock()
	return append([]vod.LoadEvent(nil), r.loads...)
}

func hookHandler(t *testing.T, hooks vod.Hooks, extra func(*vod.Options)) http.Handler {
	t.Helper()
	opts := vod.Options{Root: snapshotCorpusDir(t), Hooks: hooks}
	if extra != nil {
		extra(&opts)
	}
	e, err := vod.New(opts)
	if err != nil {
		t.Fatalf("vod.New: %v", err)
	}
	return e.Handler()
}

// TestHookEventOrderAndFields drives one request of each shape and pins the
// fields the media server consumes: kind, segment number, status, bytes
// written, Range, media window and typed error.
func TestHookEventOrderAndFields(t *testing.T) {
	rec := &hookRecorder{}
	h := hookHandler(t, vod.Hooks{OnRequest: rec.request, OnLoad: rec.load}, nil)

	master := get(t, h, "/hls/avc_aac.mp4/master.m3u8")
	segment := get(t, h, "/hls/avc_aac.mp4/seg-1-v1-a1.ts")
	get(t, h, "/hls/no-such.mp4/master.m3u8")

	rangeReq := httptest.NewRequest(http.MethodGet, "/hls/avc_aac.mp4/seg-1-v1-a1.ts", nil)
	rangeReq.Header.Set("Range", "bytes=0-99")
	rangeRec := httptest.NewRecorder()
	h.ServeHTTP(rangeRec, rangeReq)

	headRec := httptest.NewRecorder()
	h.ServeHTTP(headRec, httptest.NewRequest(http.MethodHead, "/hls/avc_aac.mp4/master.m3u8", nil))

	evs := rec.requestsSnapshot()
	if len(evs) != 5 {
		t.Fatalf("request events = %d, want 5: %+v", len(evs), evs)
	}

	type expect struct {
		id      string
		kind    string
		segment int
		status  int
		bytes   int64
		rng     bool
		start   uint64
		end     uint64
	}
	want := []expect{
		{"avc_aac.mp4", "master", 0, 200, int64(master.Body.Len()), false, 0, 0},
		{"avc_aac.mp4", "segment", 1, 200, int64(segment.Body.Len()), false, 0, 4000},
		{"no-such.mp4", "master", 0, 404, int64(len(`failed to open "no-such.mp4"`)) + 1, false, 0, 0},
		{"avc_aac.mp4", "segment", 1, 206, 100, true, 0, 4000},
		{"avc_aac.mp4", "master", 0, 200, 0, false, 0, 0},
	}
	for i, w := range want {
		got := evs[i]
		if got.ID != w.id || got.Kind != w.kind || got.Segment != w.segment ||
			got.Status != w.status || got.Bytes != w.bytes || got.Range != w.rng ||
			got.StartMS != w.start || got.EndMS != w.end {
			t.Errorf("event %d = %+v, want %+v", i, got, w)
		}
		if got.Duration <= 0 {
			t.Errorf("event %d has no duration", i)
		}
		if i == 2 {
			if got.Err == nil {
				t.Error("404 event carries no Err")
			} else if !errors.Is(got.Err, vod.ErrNotFound) {
				t.Errorf("404 Err = %v, want ErrNotFound", got.Err)
			}
		} else if got.Err != nil {
			t.Errorf("event %d Err = %v, want nil", i, got.Err)
		}
	}

	loads := rec.loadsSnapshot()
	if len(loads) != 1 {
		t.Fatalf("load events = %d, want 1 (the cache serves the rest): %+v", len(loads), loads)
	}
	le := loads[0]
	if le.ID != "avc_aac.mp4" || le.Source != "parse" || le.Version == "" ||
		le.ReadAtCalls <= 0 || le.BytesRead <= 0 || le.Err != nil || le.IndexSaved {
		t.Errorf("load event = %+v, want a successful parse with read counters", le)
	}
}

// TestHookPanicIsRecoveredAndLogged proves a panicking callback neither fails
// the request nor escapes: it is recovered and reported through Options.Logger.
func TestHookPanicIsRecoveredAndLogged(t *testing.T) {
	var buf bytes.Buffer
	logger := slog.New(slog.NewTextHandler(&buf, nil))
	h := hookHandler(t, vod.Hooks{
		OnRequest: func(vod.RequestEvent) { panic("request boom") },
		OnLoad:    func(vod.LoadEvent) { panic("load boom") },
	}, func(o *vod.Options) { o.Logger = logger })

	if rec := get(t, h, "/hls/avc_aac.mp4/master.m3u8"); rec.Code != http.StatusOK {
		t.Fatalf("status = %d, want 200 despite a panicking hook", rec.Code)
	}
	logs := buf.String()
	if !strings.Contains(logs, "OnLoad hook panic: load boom") {
		t.Errorf("OnLoad panic not logged:\n%s", logs)
	}
	if !strings.Contains(logs, "OnRequest hook panic: request boom") {
		t.Errorf("OnRequest panic not logged:\n%s", logs)
	}
}

// TestHookLoadOnceForConcurrentColdRequests is the single-flight contract: 20
// concurrent cold requests perform one load and fire one OnLoad.
func TestHookLoadOnceForConcurrentColdRequests(t *testing.T) {
	rec := &hookRecorder{}
	h := hookHandler(t, vod.Hooks{OnLoad: rec.load}, nil)

	var wg sync.WaitGroup
	for i := 0; i < 20; i++ {
		wg.Add(1)
		go func() {
			defer wg.Done()
			rec := httptest.NewRecorder()
			h.ServeHTTP(rec, httptest.NewRequest(http.MethodGet, "/hls/avc_aac.mp4/master.m3u8", nil))
			if rec.Code != http.StatusOK {
				t.Errorf("concurrent status = %d, want 200", rec.Code)
			}
		}()
	}
	wg.Wait()

	if got := len(rec.loadsSnapshot()); got != 1 {
		t.Fatalf("load events = %d, want exactly 1 for 20 concurrent cold requests", got)
	}
}

// TestHookWarmRequestHasNoLoad is the other half: a cache hit fires no OnLoad.
func TestHookWarmRequestHasNoLoad(t *testing.T) {
	rec := &hookRecorder{}
	h := hookHandler(t, vod.Hooks{OnLoad: rec.load}, nil)

	get(t, h, "/hls/avc_aac.mp4/master.m3u8")
	cold := len(rec.loadsSnapshot())
	if cold != 1 {
		t.Fatalf("cold load events = %d, want 1", cold)
	}
	get(t, h, "/hls/avc_aac.mp4/index.m3u8") // same item, warm
	if got := len(rec.loadsSnapshot()); got != cold {
		t.Fatalf("warm request fired %d extra load event(s)", got-cold)
	}
}

// TestHookAuthorizerDenial checks the Part B/D interaction: a denial is
// reported by OnRequest with the mapped status and triggers no OnLoad,
// because no source is opened.
func TestHookAuthorizerDenial(t *testing.T) {
	for _, tc := range []struct {
		name string
		err  error
		want int
	}{
		{"unauthorized", vod.ErrUnauthorized, http.StatusUnauthorized},
		{"forbidden", vod.ErrForbidden, http.StatusForbidden},
	} {
		t.Run(tc.name, func(t *testing.T) {
			rec := &hookRecorder{}
			h := hookHandler(t, vod.Hooks{OnRequest: rec.request, OnLoad: rec.load},
				func(o *vod.Options) {
					o.Authorizer = func(*http.Request, string) error { return tc.err }
				})
			if got := get(t, h, "/hls/avc_aac.mp4/master.m3u8"); got.Code != tc.want {
				t.Fatalf("status = %d, want %d", got.Code, tc.want)
			}
			evs := rec.requestsSnapshot()
			if len(evs) != 1 {
				t.Fatalf("request events = %d, want 1", len(evs))
			}
			if evs[0].Status != tc.want || evs[0].ID != "avc_aac.mp4" {
				t.Errorf("denial event = %+v, want id avc_aac.mp4 status %d", evs[0], tc.want)
			}
			if !errors.Is(evs[0].Err, tc.err) {
				t.Errorf("denial Err = %v, want %v", evs[0].Err, tc.err)
			}
			if got := len(rec.loadsSnapshot()); got != 0 {
				t.Errorf("denial fired %d load event(s), want 0", got)
			}
		})
	}
}

// TestHookDurationIsHandlerTime is a coarse sanity check that Duration is
// wall time rather than a zero value.
func TestHookDurationIsHandlerTime(t *testing.T) {
	rec := &hookRecorder{}
	h := hookHandler(t, vod.Hooks{OnRequest: rec.request}, nil)
	get(t, h, "/hls/avc_aac.mp4/index.m3u8")
	evs := rec.requestsSnapshot()
	if len(evs) != 1 {
		t.Fatalf("events = %d, want 1", len(evs))
	}
	if evs[0].Duration < 0 || evs[0].Duration > time.Minute {
		t.Errorf("Duration = %v", evs[0].Duration)
	}
}
