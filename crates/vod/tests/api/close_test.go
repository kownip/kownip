package vod_test

// Stage 8 item 3: Close refuses new loads, waits for index writes and leases,
// and force-closes remaining Files when CloseTimeout expires.

import (
	"context"
	"errors"
	"net/http"
	"net/http/httptest"
	"sync"
	"testing"
	"time"

	"github.com/kownip/vod"
)

// closeSpy wraps a Source and counts how often a File it opened is closed.
type closeSpy struct {
	src vod.Source

	mu     sync.Mutex
	closes int
}

func (s *closeSpy) Open(ctx context.Context, id string) (vod.File, error) {
	f, err := s.src.Open(ctx, id)
	if err != nil {
		return nil, err
	}
	return &closeCountFile{File: f, spy: s}, nil
}

func (s *closeSpy) count() int {
	s.mu.Lock()
	defer s.mu.Unlock()
	return s.closes
}

type closeCountFile struct {
	vod.File
	spy *closeSpy
}

func (f *closeCountFile) Close() error {
	f.spy.mu.Lock()
	f.spy.closes++
	f.spy.mu.Unlock()
	return f.File.Close()
}

func TestCloseIsImmediateWithNoLeases(t *testing.T) {
	e := newEngine(t, vod.Options{Root: snapshotCorpusDir(t), CloseTimeout: time.Second})
	started := time.Now()
	if err := e.Close(); err != nil {
		t.Fatalf("Close: %v", err)
	}
	if took := time.Since(started); took > 500*time.Millisecond {
		t.Errorf("Close took %v with no leases, want immediate", took)
	}
}

// TestCloseWaitsForReleasedLease proves a normal Close completes without the
// timeout once the request context is cancelled (the production path: the
// server cancels r.Context when the handler returns).
func TestCloseWaitsForReleasedLease(t *testing.T) {
	spy := &closeSpy{src: vod.DirSource{Root: snapshotCorpusDir(t)}}
	e := newEngine(t, vod.Options{Source: spy, CloseTimeout: 5 * time.Second})

	ctx, cancel := context.WithCancel(context.Background())
	req := httptest.NewRequest(http.MethodGet, "/hls/avc_aac.mp4/master.m3u8", nil).WithContext(ctx)
	rec := httptest.NewRecorder()
	e.Handler().ServeHTTP(rec, req)
	if rec.Code != http.StatusOK {
		t.Fatalf("status = %d, want 200", rec.Code)
	}
	cancel()

	done := make(chan error, 1)
	go func() { done <- e.Close() }()
	select {
	case err := <-done:
		if err != nil {
			t.Fatalf("Close after lease release: %v", err)
		}
	case <-time.After(10 * time.Second):
		t.Fatal("Close never returned after the lease was released")
	}
	if got := spy.count(); got == 0 {
		t.Error("Close did not close the File")
	}
}

// TestCloseTimeoutForceCloses is the never-ending-lease case: a request built
// with a background context keeps its lease, so Close must give up at
// CloseTimeout, force-close the File, and report ErrCloseTimeout.
func TestCloseTimeoutForceCloses(t *testing.T) {
	spy := &closeSpy{src: vod.DirSource{Root: snapshotCorpusDir(t)}}
	e := newEngine(t, vod.Options{Source: spy, CloseTimeout: 100 * time.Millisecond})

	// httptest.NewRequest's context is never cancelled: the lease is held.
	rec := get(t, e.Handler(), "/hls/avc_aac.mp4/master.m3u8")
	if rec.Code != http.StatusOK {
		t.Fatalf("status = %d, want 200", rec.Code)
	}
	if got := spy.count(); got != 0 {
		t.Fatalf("File closed before Close: %d", got)
	}

	started := time.Now()
	err := e.Close()
	took := time.Since(started)
	if err == nil {
		t.Fatal("Close returned nil with a lease that never ends")
	}
	if !errors.Is(err, vod.ErrCloseTimeout) {
		t.Errorf("Close error = %v, want ErrCloseTimeout", err)
	}
	if took < 100*time.Millisecond || took > 5*time.Second {
		t.Errorf("Close took %v, want close to CloseTimeout (~100ms)", took)
	}
	if got := spy.count(); got == 0 {
		t.Error("Close did not force-close the leased File")
	}

	// No new loads after Close.
	if rec := get(t, e.Handler(), "/hls/avc_aac.mp4/master.m3u8"); rec.Code != http.StatusServiceUnavailable {
		t.Errorf("request after Close: status = %d, want 503", rec.Code)
	}
}
