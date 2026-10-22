package vod_test

// Stage 6 Part B: the Authorizer runs on every request the handler serves,
// including segments, Range, HEAD and 304 paths, before the source is opened.

import (
	"errors"
	"fmt"
	"net/http"
	"net/http/httptest"
	"strings"
	"sync"
	"testing"

	"github.com/kownip/vod"
)

type authCall struct {
	method string
	path   string
	id     string
}

func authorizerHandler(t *testing.T, authorize vod.Authorizer) (http.Handler, *[]authCall, *sync.Mutex) {
	t.Helper()
	root := snapshotCorpusDir(t)
	var mu sync.Mutex
	var calls []authCall
	e, err := vod.New(vod.Options{
		Root: root,
		Authorizer: func(r *http.Request, id string) error {
			mu.Lock()
			calls = append(calls, authCall{method: r.Method, path: r.URL.Path, id: id})
			mu.Unlock()
			return authorize(r, id)
		},
	})
	if err != nil {
		t.Fatalf("vod.New: %v", err)
	}
	return e.Handler(), &calls, &mu
}

// TestAuthorizerRunsOnEveryRequestShape covers the master, index, segment,
// Range, HEAD and 304 paths: each one must consult the Authorizer exactly
// once with the decoded item id.
func TestAuthorizerRunsOnEveryRequestShape(t *testing.T) {
	h, calls, mu := authorizerHandler(t, func(*http.Request, string) error { return nil })

	get(t, h, "/hls/avc_aac.mp4/master.m3u8")
	get(t, h, "/hls/avc_aac.mp4/index-v1-a1.m3u8")
	get(t, h, "/hls/avc_aac.mp4/seg-1-v1-a1.ts")

	rangeReq := httptest.NewRequest(http.MethodGet, "/hls/avc_aac.mp4/seg-1-v1-a1.ts", nil)
	rangeReq.Header.Set("Range", "bytes=0-10")
	rangeRec := httptest.NewRecorder()
	h.ServeHTTP(rangeRec, rangeReq)
	if rangeRec.Code != http.StatusPartialContent {
		t.Fatalf("range request status = %d, want 206", rangeRec.Code)
	}

	headRec := httptest.NewRecorder()
	h.ServeHTTP(headRec, httptest.NewRequest(http.MethodHead, "/hls/avc_aac.mp4/master.m3u8", nil))
	if headRec.Code != http.StatusOK {
		t.Fatalf("HEAD status = %d, want 200", headRec.Code)
	}

	first := get(t, h, "/hls/avc_aac.mp4/index.m3u8")
	etag := first.Header().Get("ETag")
	if etag == "" {
		t.Fatal("no ETag to replay")
	}
	cond := httptest.NewRequest(http.MethodGet, "/hls/avc_aac.mp4/index.m3u8", nil)
	cond.Header.Set("If-None-Match", etag)
	condRec := httptest.NewRecorder()
	h.ServeHTTP(condRec, cond)
	if condRec.Code != http.StatusNotModified {
		t.Fatalf("conditional status = %d, want 304", condRec.Code)
	}

	mu.Lock()
	got := append([]authCall(nil), *calls...)
	mu.Unlock()
	if len(got) != 7 {
		t.Fatalf("authorizer calls = %d, want 7: %+v", len(got), got)
	}
	for _, c := range got {
		if c.id != "avc_aac.mp4" {
			t.Errorf("authorizer id = %q, want avc_aac.mp4", c.id)
		}
	}
	if got[3].method != http.MethodGet || got[4].method != http.MethodHead {
		t.Errorf("methods = %q/%q, want GET/HEAD", got[3].method, got[4].method)
	}
}

// TestAuthorizerErrorMapping pins the status each sentinel produces, that the
// body stays short, and that no WWW-Authenticate is added (the media server
// owns that).
func TestAuthorizerErrorMapping(t *testing.T) {
	cases := []struct {
		name string
		err  error
		want int
		text string
	}{
		{"unauthorized", vod.ErrUnauthorized, http.StatusUnauthorized, "Unauthorized"},
		{"wrapped unauthorized", fmt.Errorf("link: %w", vod.ErrUnauthorized), http.StatusUnauthorized, "Unauthorized"},
		{"forbidden", vod.ErrForbidden, http.StatusForbidden, "Forbidden"},
		{"not found", vod.ErrNotFound, http.StatusNotFound, "Not Found"},
		{"other", errors.New("database on fire"), http.StatusInternalServerError, "Internal Server Error"},
	}
	for _, tc := range cases {
		t.Run(tc.name, func(t *testing.T) {
			h, _, _ := authorizerHandler(t, func(*http.Request, string) error { return tc.err })
			rec := get(t, h, "/hls/avc_aac.mp4/master.m3u8")
			if rec.Code != tc.want {
				t.Fatalf("status = %d, want %d", rec.Code, tc.want)
			}
			if body := strings.TrimSpace(rec.Body.String()); body != tc.text {
				t.Errorf("body = %q, want %q", body, tc.text)
			}
			if rec.Header().Get("WWW-Authenticate") != "" {
				t.Error("denial added a WWW-Authenticate header")
			}
			if ct := rec.Header().Get("Content-Type"); !strings.HasPrefix(ct, "text/plain") {
				t.Errorf("Content-Type = %q, want text/plain", ct)
			}
		})
	}
}

// TestAuthorizerRunsBeforeOpen proves the Authorizer decision precedes any
// Source.Open: a missing item denied with ErrUnauthorized is a 401, while the
// same item without an Authorizer is the 404 of a failed open.
func TestAuthorizerRunsBeforeOpen(t *testing.T) {
	h, _, _ := authorizerHandler(t, func(*http.Request, string) error { return vod.ErrUnauthorized })
	if rec := get(t, h, "/hls/does-not-exist.mp4/master.m3u8"); rec.Code != http.StatusUnauthorized {
		t.Errorf("denied missing item: status = %d, want 401 (no existence leak)", rec.Code)
	}

	plain, err := vod.New(vod.Options{Root: snapshotCorpusDir(t)})
	if err != nil {
		t.Fatalf("vod.New: %v", err)
	}
	if rec := get(t, plain.Handler(), "/hls/does-not-exist.mp4/master.m3u8"); rec.Code != http.StatusNotFound {
		t.Errorf("missing item without authorizer: status = %d, want 404", rec.Code)
	}
}
