package scan

import (
	"context"
	"errors"
	"sync"
	"testing"
	"time"

	"github.com/kownip/moss/internal/platform/jobs"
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

	// probeAll stops handing out files once the cancel lands, but the hand-off
	// of the third file can run before or after that check. So whether the
	// interrupted run touched it is not fixed; what the resume must do is probe
	// every unfinished file exactly once more.
	beforeResume := map[string]int{}
	for _, rel := range []string{second, third} {
		beforeResume[rel] = engine.attempts(rel)
	}

	close(engine.gate)
	res := f.scan()

	if res.Found != 3 || res.Added != 0 || res.Unchanged != 1 || res.Updated != 2 {
		t.Errorf("resumed scan result = %+v, want 3 found, 0 added, 1 unchanged, 2 updated", res)
	}
	if engine.attempts(first) != 1 {
		t.Errorf("resumed scan probed %s %d times, want 1: finished work was redone", first, engine.attempts(first))
	}
	for _, rel := range []string{second, third} {
		if got, want := engine.attempts(rel), beforeResume[rel]+1; got != want {
			t.Errorf("%s probe attempts = %d, want %d (%d before the resume, then one resumed probe)",
				rel, got, want, beforeResume[rel])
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

// catalogState is the part of a file row an uninterrupted and an interrupted
// scan must agree on. Generated ids and timestamps are left out.
type catalogState struct {
	Size       int64
	Versioned  bool
	Container  string
	DurationMS int64
	Probed     bool
	Removed    bool
}

func snapshotCatalog(t *testing.T, f *fixture) map[string]catalogState {
	t.Helper()
	files, err := f.store.ListVideoFiles(context.Background(), f.lib.ID)
	if err != nil {
		t.Fatal(err)
	}
	out := make(map[string]catalogState, len(files))
	for _, file := range files {
		out[file.RelPath] = catalogState{
			Size: file.Size, Versioned: file.Version != "", Container: file.Container,
			DurationMS: file.DurationMS, Probed: !file.ProbedAt.IsZero(), Removed: file.Removed(),
		}
	}
	return out
}

// TestScanPauseThenResume pauses after every file is probed but before the
// scan finishes, then resumes. The rerun must find the same catalog as an
// uninterrupted scan and must not probe a file again.
func TestScanPauseThenResume(t *testing.T) {
	paths := []string{"A (2020).mkv", "B (2021).mkv", "C (2022).mkv"}

	uninterrupted := newFixture(t)
	for _, rel := range paths {
		uninterrupted.write(rel, "video")
	}
	uninterrupted.scan()
	want := snapshotCatalog(t, uninterrupted)

	f := newFixture(t)
	for _, rel := range paths {
		f.write(rel, "video")
	}
	engine := &resumableEngine{
		fakeEngine: f.engine,
		started:    make(chan struct{}),
		gate:       make(chan struct{}),
	}
	f.scanner = New(f.store, engine)

	runner := jobs.NewRunner()
	runner.MaxRunningPerKind = 1
	t.Cleanup(runner.Close)

	probedAll := make(chan struct{})
	var once sync.Once
	job, err := runner.Start(Kind, f.lib.ID, func(ctx context.Context, report func(any)) (any, error) {
		return f.scanner.ScanWithProgress(ctx, f.lib.ID, func(p Progress) {
			report(p)
			if p.Phase == "probing" && p.ToProbe > 0 && p.Probed == p.ToProbe {
				once.Do(func() { close(probedAll) })
				<-ctx.Done()
			}
		})
	})
	if err != nil {
		t.Fatal(err)
	}
	select {
	case <-probedAll:
	case <-time.After(5 * time.Second):
		t.Fatal("scan never finished probing")
	}
	if !runner.Pause(job.ID) {
		t.Fatal("Pause returned false")
	}
	waitFor(t, "scan to pause", func() bool {
		j, _ := runner.Get(job.ID)
		return j.State == jobs.StatePaused
	})

	paused, _ := runner.Get(job.ID)
	if !paused.FinishedAt.IsZero() {
		t.Errorf("paused job has finished_at %v", paused.FinishedAt)
	}
	res, ok := paused.Result.(Result)
	if !ok || res.Found != len(paths) || res.Added != len(paths) {
		t.Errorf("partial result = %+v, %v; want %d found and added", paused.Result, ok, len(paths))
	}
	progress, _ := paused.Progress.(Progress)
	if progress.Probed != len(paths) || progress.ToProbe != len(paths) {
		t.Errorf("paused progress = %+v, want %d of %d probed", progress, len(paths), len(paths))
	}

	if !runner.Resume(job.ID) {
		t.Fatal("Resume returned false")
	}
	waitFor(t, "scan to finish after resume", func() bool {
		j, _ := runner.Get(job.ID)
		return j.State == jobs.StateCompleted
	})
	done, _ := runner.Get(job.ID)
	if done.FinishedAt.IsZero() {
		t.Error("completed scan has no finished_at")
	}

	got := snapshotCatalog(t, f)
	if len(got) != len(want) {
		t.Fatalf("catalog has %d files, want %d", len(got), len(want))
	}
	for rel, wantState := range want {
		if got[rel] != wantState {
			t.Errorf("%s = %+v, want %+v", rel, got[rel], wantState)
		}
	}
	for _, rel := range paths {
		if n := engine.attempts(rel); n != 1 {
			t.Errorf("%s was probed %d times, want once", rel, n)
		}
	}
}
