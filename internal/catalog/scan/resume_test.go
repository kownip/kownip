package scan

import (
	"context"
	"errors"
	"sync"
	"testing"
	"time"

	"github.com/kownip/moss/internal/vodengine"
)

// resumableEngine blocks the first probe of one path until the test cancels the
// scan, then lets later scans run normally. It counts attempts per path so a
// test can see what a re-run redid.
type resumableEngine struct {
	*fakeEngine
	blockPath string
	started   chan struct{}
	gate      chan struct{}

	mu      sync.Mutex
	probes  map[string]int
	blocked bool
}

func (e *resumableEngine) Probe(ctx context.Context, id string) (*vodengine.MediaInfo, error) {
	f, err := e.store.GetVideoFile(context.Background(), id)
	if err != nil {
		return nil, err
	}
	e.mu.Lock()
	if e.probes == nil {
		e.probes = map[string]int{}
	}
	e.probes[f.RelPath]++
	block := f.RelPath == e.blockPath && !e.blocked
	if block {
		e.blocked = true
	}
	e.mu.Unlock()

	if block {
		close(e.started)
		select {
		case <-e.gate:
		case <-ctx.Done():
			return nil, ctx.Err()
		}
	}
	return e.fakeEngine.Probe(ctx, id)
}

func (e *resumableEngine) attempts(rel string) int {
	e.mu.Lock()
	defer e.mu.Unlock()
	return e.probes[rel]
}

func TestScanResumesAfterCancellation(t *testing.T) {
	f := newFixture(t)
	const (
		first  = "A (2020).mkv"
		second = "B (2021).mkv"
		third  = "C (2022).mkv"
	)
	for _, rel := range []string{first, second, third} {
		f.write(rel, "video")
	}
	engine := &resumableEngine{
		fakeEngine: f.engine,
		blockPath:  second,
		started:    make(chan struct{}),
		gate:       make(chan struct{}),
	}
	f.scanner = New(f.store, engine)
	f.scanner.Workers = 1 // the second file is the one interrupted

	ctx, cancel := context.WithCancel(context.Background())
	type outcome struct {
		res Result
		err error
	}
	done := make(chan outcome, 1)
	go func() {
		res, err := f.scanner.Scan(ctx, f.lib.ID)
		done <- outcome{res, err}
	}()

	select {
	case <-engine.started:
	case <-time.After(5 * time.Second):
		t.Fatal("scan never reached the second file")
	}
	cancel()
	var stopped outcome
	select {
	case stopped = <-done:
	case <-time.After(5 * time.Second):
		t.Fatal("canceled scan did not return")
	}
	if !errors.Is(stopped.err, context.Canceled) {
		t.Fatalf("canceled scan err = %v, want context.Canceled", stopped.err)
	}

	// The first file finished probing; the interrupted and untouched files did
	// not, but all three rows exist from the indexing phase.
	firstDone := f.file(first)
	if firstDone.ProbedAt.IsZero() {
		t.Fatal("first file was not probed before the cancel")
	}
	for _, rel := range []string{second, third} {
		if got := f.file(rel); !got.ProbedAt.IsZero() {
			t.Errorf("%s was recorded as probed despite the cancel", rel)
		}
	}
	probedAt, mediaInfo := firstDone.ProbedAt, string(firstDone.MediaInfo)

	close(engine.gate)
	res := f.scan()

	if res.Found != 3 || res.Added != 0 || res.Unchanged != 1 || res.Updated != 2 {
		t.Errorf("resumed scan result = %+v, want 3 found, 0 added, 1 unchanged, 2 updated", res)
	}
	if engine.attempts(first) != 1 {
		t.Errorf("resumed scan probed %s %d times, want 1: finished work was redone", first, engine.attempts(first))
	}
	for _, rel := range []string{second, third} {
		if got := engine.attempts(rel); got != 2 {
			t.Errorf("%s probe attempts = %d, want 2 (interrupted, then resumed)", rel, got)
		}
		if got := f.file(rel); got.ProbedAt.IsZero() {
			t.Errorf("%s was not probed by the resumed scan", rel)
		}
	}
	again := f.file(first)
	if !again.ProbedAt.Equal(probedAt) || string(again.MediaInfo) != mediaInfo {
		t.Errorf("finished file changed on resume: probed_at %v -> %v, media_info %q -> %q",
			probedAt, again.ProbedAt, mediaInfo, string(again.MediaInfo))
	}
}
