package metadata

import (
	"context"
	"errors"
	"fmt"
	"time"

	"github.com/kownip/moss/internal/catalog"
	"github.com/kownip/moss/internal/platform/jobs"
)

// JobKind tags metadata refresh jobs in the shared job runner.
const JobKind = "metadata"

// ErrUnsupportedLibrary is returned by Start, StartSeries or StartLibrary for
// a library of the wrong kind.
var ErrUnsupportedLibrary = errors.New("metadata: unsupported library kind")

// ErrAlreadyRunning is returned by Start, StartSeries or StartLibrary when the
// library has a refresh queued, running or paused; the Job returned alongside
// it is that job.
var ErrAlreadyRunning = jobs.ErrAlreadyRunning

// Job is a snapshot of one library refresh.
type Job struct {
	ID         string     `json:"id"`
	LibraryID  string     `json:"library_id"`
	State      jobs.State `json:"state"`
	CreatedAt  time.Time  `json:"created_at"`           // when the refresh was accepted
	StartedAt  time.Time  `json:"started_at,omitzero"`  // first start; zero while queued
	FinishedAt time.Time  `json:"finished_at,omitzero"` // zero while queued, running or paused
	Progress   Progress   `json:"progress"`             // latest, updated while running
	Result     Result     `json:"result"`               // set when the refresh ends, even if it failed part-way
	Error      string     `json:"error,omitempty"`      // set when State is failed
}

// Manager runs library metadata refreshes as background jobs, one at a time
// per library. The runner is shared with other features and owned by the
// caller, which closes it on shutdown.
type Manager struct {
	svc    *Service
	runner *jobs.Runner
}

func NewManager(svc *Service, runner *jobs.Runner) *Manager {
	return &Manager{svc: svc, runner: runner}
}

// Start begins refreshing every movie of the library in the background and
// returns at once. If that library is already being refreshed it returns the
// running job and ErrAlreadyRunning. ctx only covers the up-front library
// lookup; the refresh itself outlives the caller's request.
func (m *Manager) Start(ctx context.Context, libraryID string) (Job, error) {
	lib, err := m.svc.store.GetLibrary(ctx, libraryID)
	if err != nil {
		return Job{}, fmt.Errorf("metadata: %w", err)
	}
	if lib.Kind != catalog.KindMovies {
		return Job{}, fmt.Errorf("%w: library %q is %q, only movies libraries are supported", ErrUnsupportedLibrary, lib.Name, lib.Kind)
	}
	return m.start(libraryID, func(ctx context.Context, report func(Progress)) (Result, error) {
		return m.svc.RefreshLibrary(ctx, libraryID, report)
	})
}

// StartSeries begins refreshing every series of a shows library in the
// background. It mirrors Start.
func (m *Manager) StartSeries(ctx context.Context, libraryID string) (Job, error) {
	lib, err := m.svc.store.GetLibrary(ctx, libraryID)
	if err != nil {
		return Job{}, fmt.Errorf("metadata: %w", err)
	}
	if lib.Kind != catalog.KindShows {
		return Job{}, fmt.Errorf("%w: library %q is %q, only shows libraries are supported", ErrUnsupportedLibrary, lib.Name, lib.Kind)
	}
	return m.start(libraryID, func(ctx context.Context, report func(Progress)) (Result, error) {
		return m.svc.RefreshSeriesLibrary(ctx, libraryID, report)
	})
}

// StartLibrary begins refreshing every item of the library in the background,
// dispatching on its kind: movies get the movie refresh and shows the series
// refresh. If that library is already being refreshed it returns the running
// job and ErrAlreadyRunning. ctx only covers the up-front library lookup; the
// refresh itself outlives the caller's request.
func (m *Manager) StartLibrary(ctx context.Context, libraryID string) (Job, error) {
	lib, err := m.svc.store.GetLibrary(ctx, libraryID)
	if err != nil {
		return Job{}, fmt.Errorf("metadata: %w", err)
	}
	switch lib.Kind {
	case catalog.KindMovies:
		return m.start(libraryID, func(ctx context.Context, report func(Progress)) (Result, error) {
			return m.svc.RefreshLibrary(ctx, libraryID, report)
		})
	case catalog.KindShows:
		return m.start(libraryID, func(ctx context.Context, report func(Progress)) (Result, error) {
			return m.svc.RefreshSeriesLibrary(ctx, libraryID, report)
		})
	default:
		return Job{}, fmt.Errorf("%w: library %q is %q, only movies and shows libraries are supported", ErrUnsupportedLibrary, lib.Name, lib.Kind)
	}
}

// start runs one library refresh as a job, sharing the one-per-library rule
// across movie and series refreshes.
func (m *Manager) start(libraryID string, refresh func(context.Context, func(Progress)) (Result, error)) (Job, error) {
	job, err := m.runner.Start(JobKind, libraryID, func(ctx context.Context, report func(any)) (any, error) {
		return refresh(ctx, func(p Progress) { report(p) })
	})
	if job.ID == "" {
		return Job{}, err
	}
	return fromJob(job), err
}

// Get returns the refresh job with the given id.
func (m *Manager) Get(id string) (Job, bool) {
	job, ok := m.runner.Get(id)
	if !ok || job.Kind != JobKind {
		return Job{}, false
	}
	return fromJob(job), true
}

// Latest returns the most recent refresh job for the library, running or not.
func (m *Manager) Latest(libraryID string) (Job, bool) {
	job, ok := m.runner.Latest(JobKind, libraryID)
	if !ok {
		return Job{}, false
	}
	return fromJob(job), true
}

// Cancel asks a queued, running or paused refresh to stop. It reports whether
// the job was a metadata refresh.
func (m *Manager) Cancel(id string) bool {
	if _, ok := m.Get(id); !ok {
		return false
	}
	return m.runner.Cancel(id)
}

func fromJob(j jobs.Job) Job {
	progress, _ := j.Progress.(Progress)
	result, _ := j.Result.(Result)
	return Job{
		ID: j.ID, LibraryID: j.Key, State: j.State,
		CreatedAt: j.CreatedAt, StartedAt: j.StartedAt, FinishedAt: j.FinishedAt,
		Progress: progress, Result: result, Error: j.Error,
	}
}
