package scan

import (
	"context"
	"fmt"
	"time"

	"github.com/kownip/moss/internal/platform/jobs"
)

// Kind tags scan jobs in the shared job runner.
const Kind = "scan"

type State = jobs.State

const (
	StateQueued    = jobs.StateQueued
	StateRunning   = jobs.StateRunning
	StatePaused    = jobs.StatePaused
	StateCompleted = jobs.StateCompleted
	StateFailed    = jobs.StateFailed
	StateCanceled  = jobs.StateCanceled
)

// ErrAlreadyRunning is returned by Start when the library has a scan queued,
// running or paused; the Job returned alongside it is that job.
var ErrAlreadyRunning = jobs.ErrAlreadyRunning

// Job is a snapshot of one scan run.
type Job struct {
	ID         string    `json:"id"`
	LibraryID  string    `json:"library_id"`
	State      State     `json:"state"`
	CreatedAt  time.Time `json:"created_at"`           // when the scan was accepted
	StartedAt  time.Time `json:"started_at,omitzero"`  // first start; zero while queued
	FinishedAt time.Time `json:"finished_at,omitzero"` // zero while queued, running or paused
	Progress   Progress  `json:"progress"`             // latest, updated while running
	Result     Result    `json:"result"`               // set when the scan ends, even if it failed part-way
	Error      string    `json:"error,omitempty"`      // set when State is failed
}

// Manager starts library scans as background jobs, one at a time per library.
// The runner is shared with other features and owned by the caller, which
// closes it on shutdown.
type Manager struct {
	scanner *Scanner
	runner  *jobs.Runner
}

func NewManager(scanner *Scanner, runner *jobs.Runner) *Manager {
	return &Manager{scanner: scanner, runner: runner}
}

// Start begins scanning the library in the background and returns at once. If
// that library already has a scan queued, running or paused it returns that job
// and ErrAlreadyRunning. ctx only covers the up-front library lookup; the scan
// itself outlives the caller's request.
func (m *Manager) Start(ctx context.Context, libraryID string) (Job, error) {
	if _, err := m.scanner.store.GetLibrary(ctx, libraryID); err != nil {
		return Job{}, fmt.Errorf("scan: %w", err)
	}
	job, err := m.runner.Start(Kind, libraryID, func(ctx context.Context, report func(any)) (any, error) {
		return m.scanner.ScanWithProgress(ctx, libraryID, func(p Progress) { report(p) })
	})
	if job.ID == "" {
		return Job{}, err
	}
	return fromJob(job), err
}

// Get returns the scan job with the given id.
func (m *Manager) Get(id string) (Job, bool) {
	job, ok := m.runner.Get(id)
	if !ok || job.Kind != Kind {
		return Job{}, false
	}
	return fromJob(job), true
}

// Latest returns the most recent scan job for the library, running or finished.
func (m *Manager) Latest(libraryID string) (Job, bool) {
	job, ok := m.runner.Latest(Kind, libraryID)
	if !ok {
		return Job{}, false
	}
	return fromJob(job), true
}

// Cancel asks a queued, running or paused scan to stop. It reports whether the
// job was a scan.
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
