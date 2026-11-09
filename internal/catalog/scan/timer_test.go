package scan

import (
	"bytes"
	"context"
	"errors"
	"github.com/kownip/moss/internal/platform/tasks"
	"log/slog"
	"strings"
	"sync"
	"testing"
	"time"

	"github.com/kownip/moss/internal/catalog"
)

type fakeLister struct {
	libs []catalog.Library
	err  error
}

func (f *fakeLister) ListLibraries(ctx context.Context) ([]catalog.Library, error) {
	return f.libs, f.err
}

type fakeStarter struct {
	mu    sync.Mutex
	ids   []string
	errFn func(libraryID string) error
	start chan string
	// busy makes StartTimed report an active scan: not started, no error.
	busy bool
}

func (f *fakeStarter) StartTimed(ctx context.Context, libraryID string) (bool, error) {
	f.mu.Lock()
	f.ids = append(f.ids, libraryID)
	f.mu.Unlock()
	if f.start != nil {
		select {
		case f.start <- libraryID:
		default:
		}
	}
	if f.errFn != nil {
		if err := f.errFn(libraryID); err != nil {
			return false, err
		}
	}
	return !f.busy, nil
}

func (f *fakeStarter) started() []string {
	f.mu.Lock()
	defer f.mu.Unlock()
	return append([]string(nil), f.ids...)
}

func newTestTimer(libs []catalog.Library, now time.Time) (*Timer, *fakeStarter, *bytes.Buffer) {
	var buf bytes.Buffer
	log := slog.New(slog.NewTextHandler(&buf, nil))
	starter := &fakeStarter{}
	s := NewTimer(&fakeLister{libs: libs}, starter, log)
	s.Now = func() time.Time { return now }
	return s, starter, &buf
}

func TestTimerStartsDueLibraries(t *testing.T) {
	now := time.Unix(1_000_000, 0)
	due := catalog.Library{ID: "due", ScanIntervalS: 3600, LastScanAt: now.Add(-2 * time.Hour)}
	never := catalog.Library{ID: "never", ScanIntervalS: 60}
	notDue := catalog.Library{ID: "fresh", ScanIntervalS: 3600, LastScanAt: now.Add(-30 * time.Second)}
	manual := catalog.Library{ID: "manual"}
	s, starter, _ := newTestTimer([]catalog.Library{due, never, notDue, manual}, now)

	s.scanDue(context.Background())

	got := starter.started()
	if len(got) != 2 || got[0] != "due" || got[1] != "never" {
		t.Errorf("started = %v, want [due never]", got)
	}
}

func TestTimerSkipsActiveScanWithoutWarning(t *testing.T) {
	now := time.Unix(1_000_000, 0)
	s, starter, log := newTestTimer([]catalog.Library{{ID: "lib", ScanIntervalS: 60}}, now)
	starter.busy = true

	s.scanDue(context.Background())

	if got := starter.started(); len(got) != 1 {
		t.Errorf("started = %v, want one attempt", got)
	}
	if strings.Contains(log.String(), "level=WARN") {
		t.Errorf("an active scan was logged as a warning: %s", log.String())
	}
}

func TestTimerLogsErrorsAndContinues(t *testing.T) {
	now := time.Unix(1_000_000, 0)
	s, starter, log := newTestTimer([]catalog.Library{
		{ID: "bad", ScanIntervalS: 60},
		{ID: "good", ScanIntervalS: 60},
	}, now)
	starter.errFn = func(id string) error {
		if id == "bad" {
			return errors.New("boom")
		}
		return nil
	}

	s.scanDue(context.Background())

	got := starter.started()
	if len(got) != 2 || got[0] != "bad" || got[1] != "good" {
		t.Errorf("started = %v, want [bad good]", got)
	}
	if !strings.Contains(log.String(), "level=WARN") || !strings.Contains(log.String(), "boom") {
		t.Errorf("error not logged at warn: %s", log.String())
	}
}

func TestTimerStartStops(t *testing.T) {
	now := time.Unix(1_000_000, 0)
	starter := &fakeStarter{start: make(chan string, 1)}
	s := NewTimer(&fakeLister{libs: []catalog.Library{{ID: "lib", ScanIntervalS: 60}}}, starter,
		slog.New(slog.NewTextHandler(&bytes.Buffer{}, nil)))
	s.Now = func() time.Time { return now }
	s.Tick = time.Millisecond

	stop := s.Start(context.Background())
	select {
	case <-starter.start:
	case <-time.After(5 * time.Second):
		t.Fatal("timer did not start a scan")
	}
	stop()

	before := len(starter.started())
	time.Sleep(20 * time.Millisecond)
	if after := len(starter.started()); after != before {
		t.Errorf("timer kept running after stop: %d -> %d calls", before, after)
	}
}

// A scan that fails never records LastScanAt, so the scheduler must remember
// its own attempts or it would retry a broken library on every tick.
func TestTimerThrottlesRetriesOfUnrecordedScans(t *testing.T) {
	now := time.Unix(1_000_000, 0)
	s, starter, _ := newTestTimer([]catalog.Library{{ID: "broken", ScanIntervalS: 600}}, now)
	starter.errFn = func(string) error { return errors.New("root missing") }

	for _, offset := range []time.Duration{0, 30 * time.Second, 5 * time.Minute} {
		s.Now = func() time.Time { return now.Add(offset) }
		s.scanDue(context.Background())
	}
	if got := starter.started(); len(got) != 1 {
		t.Errorf("started %d times within one interval, want 1", len(got))
	}

	s.Now = func() time.Time { return now.Add(11 * time.Minute) }
	s.scanDue(context.Background())
	if got := starter.started(); len(got) != 2 {
		t.Errorf("started %d times after the interval, want 2", len(got))
	}
}

// The timer starts a scan, at the normal level and made by the system, for a
// library that is due, and not again while that scan is active or the interval
// has not elapsed.
func TestTimerStartsNormalScans(t *testing.T) {
	ctx := context.Background()
	f := newFixture(t)
	f.write("Dune (2021).mkv", "aa")
	lib := f.lib
	lib.ScanIntervalS = 3600
	now := time.Now()
	timer := NewTimer(&fakeLister{libs: []catalog.Library{lib}}, f.starter, slog.New(slog.NewTextHandler(&bytes.Buffer{}, nil)))
	timer.Now = func() time.Time { return now }
	reached, _ := f.holdWalkAt("")

	timer.scanDue(ctx)
	<-reached
	jobs, err := f.sched.Store().ListJobs(ctx, tasks.JobQueued, tasks.JobRunning)
	if err != nil || len(jobs) != 1 {
		t.Fatalf("jobs = %+v, %v; want one scan", jobs, err)
	}
	if j := jobs[0]; j.Kind != JobKind || j.Key != lib.ID || j.Priority != tasks.PriorityNormal || j.CreatedBy != "" {
		t.Errorf("timed scan = %+v, want a normal %s job for the library made by the system", j, JobKind)
	}

	// Still active: the next tick starts nothing and promotes nothing.
	now = now.Add(2 * time.Hour)
	timer.scanDue(ctx)
	if again, _ := f.sched.Store().ListJobs(ctx, tasks.JobQueued, tasks.JobRunning); len(again) != 1 || again[0].Priority != tasks.PriorityNormal {
		t.Errorf("jobs after a tick during the scan = %+v", again)
	}
	f.sched.CancelJob(ctx, jobs[0].ID)
	f.finish(jobs[0].ID)
}
