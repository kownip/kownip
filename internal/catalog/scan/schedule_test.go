package scan

import (
	"bytes"
	"context"
	"errors"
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
}

func (f *fakeStarter) Start(ctx context.Context, libraryID string) (Job, error) {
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
			return Job{}, err
		}
	}
	return Job{ID: "job-" + libraryID, LibraryID: libraryID, State: StateRunning}, nil
}

func (f *fakeStarter) started() []string {
	f.mu.Lock()
	defer f.mu.Unlock()
	return append([]string(nil), f.ids...)
}

func newTestScheduler(libs []catalog.Library, now time.Time) (*Scheduler, *fakeStarter, *bytes.Buffer) {
	var buf bytes.Buffer
	log := slog.New(slog.NewTextHandler(&buf, nil))
	starter := &fakeStarter{}
	s := NewScheduler(&fakeLister{libs: libs}, starter, log)
	s.Now = func() time.Time { return now }
	return s, starter, &buf
}

func TestSchedulerStartsDueLibraries(t *testing.T) {
	now := time.Unix(1_000_000, 0)
	due := catalog.Library{ID: "due", ScanIntervalS: 3600, LastScanAt: now.Add(-2 * time.Hour)}
	never := catalog.Library{ID: "never", ScanIntervalS: 60}
	notDue := catalog.Library{ID: "fresh", ScanIntervalS: 3600, LastScanAt: now.Add(-30 * time.Second)}
	manual := catalog.Library{ID: "manual"}
	s, starter, _ := newTestScheduler([]catalog.Library{due, never, notDue, manual}, now)

	s.scanDue(context.Background())

	got := starter.started()
	if len(got) != 2 || got[0] != "due" || got[1] != "never" {
		t.Errorf("started = %v, want [due never]", got)
	}
}

func TestSchedulerSkipsAlreadyRunningWithoutWarning(t *testing.T) {
	now := time.Unix(1_000_000, 0)
	s, starter, log := newTestScheduler([]catalog.Library{{ID: "lib", ScanIntervalS: 60}}, now)
	starter.errFn = func(string) error { return ErrAlreadyRunning }

	s.scanDue(context.Background())

	if got := starter.started(); len(got) != 1 {
		t.Errorf("started = %v, want one attempt", got)
	}
	if strings.Contains(log.String(), "level=WARN") {
		t.Errorf("already running was logged as a warning: %s", log.String())
	}
}

func TestSchedulerLogsErrorsAndContinues(t *testing.T) {
	now := time.Unix(1_000_000, 0)
	s, starter, log := newTestScheduler([]catalog.Library{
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

func TestSchedulerStartStops(t *testing.T) {
	now := time.Unix(1_000_000, 0)
	starter := &fakeStarter{start: make(chan string, 1)}
	s := NewScheduler(&fakeLister{libs: []catalog.Library{{ID: "lib", ScanIntervalS: 60}}}, starter,
		slog.New(slog.NewTextHandler(&bytes.Buffer{}, nil)))
	s.Now = func() time.Time { return now }
	s.Tick = time.Millisecond

	stop := s.Start(context.Background())
	select {
	case <-starter.start:
	case <-time.After(5 * time.Second):
		t.Fatal("scheduler did not start a scan")
	}
	stop()

	before := len(starter.started())
	time.Sleep(20 * time.Millisecond)
	if after := len(starter.started()); after != before {
		t.Errorf("scheduler kept running after stop: %d -> %d calls", before, after)
	}
}

// A scan that fails never records LastScanAt, so the scheduler must remember
// its own attempts or it would retry a broken library on every tick.
func TestSchedulerThrottlesRetriesOfUnrecordedScans(t *testing.T) {
	now := time.Unix(1_000_000, 0)
	s, starter, _ := newTestScheduler([]catalog.Library{{ID: "broken", ScanIntervalS: 600}}, now)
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
