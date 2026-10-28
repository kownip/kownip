// Package jobs runs long operations in the background and tracks their
// status. Features start a job with a kind (what it is) and a key (what it
// works on); only one job per kind and key runs at a time.
//
// The Runner lives in the server process. Moving jobs to a table that a
// separate worker process claims would change this package, not its callers.
package jobs

import (
	"context"
	"crypto/rand"
	"encoding/hex"
	"errors"
	"fmt"
	"log/slog"
	"sync"
	"time"
)

type State string

const (
	StateRunning   State = "running"
	StateSucceeded State = "succeeded"
	StateFailed    State = "failed"
	StateCanceled  State = "canceled"
)

var (
	// ErrAlreadyRunning is returned by Start when a job with the same kind and
	// key is running; the Job returned alongside it is the running one.
	ErrAlreadyRunning = errors.New("jobs: a job with this kind and key is already running")
	ErrClosed         = errors.New("jobs: runner is closed")
)

const (
	DefaultMaxHistory = 50
	// DefaultMaxLogEntries caps the log ring of one job.
	DefaultMaxLogEntries = 500
)

// Job is a snapshot of one run. The log ring is not part of the snapshot; use
// Runner.Logs to read it.
type Job struct {
	ID         string    `json:"id"`
	Kind       string    `json:"kind"`
	Key        string    `json:"key"`
	State      State     `json:"state"`
	StartedAt  time.Time `json:"started_at"`
	FinishedAt time.Time `json:"finished_at,omitzero"` // zero while running
	Progress   any       `json:"progress,omitempty"`   // latest value passed to report
	Result     any       `json:"result,omitempty"`     // returned by the job function, kept even when it failed
	Error      string    `json:"error,omitempty"`      // set when State is failed

	logs *logRing // lives and dies with the job
}

// Func is the work of a job. It should stop soon after ctx is canceled and may
// call report with progress snapshots from any goroutine.
type Func func(ctx context.Context, report func(progress any)) (result any, err error)

type key struct{ kind, key string }

type run struct {
	jobID  string
	cancel context.CancelFunc
}

type Runner struct {
	MaxHistory    int          // jobs remembered, running ones never forgotten; set before first use
	MaxLogEntries int          // log entries kept per job, oldest dropped; set before first use
	Logger        *slog.Logger // failures are logged here
	// OnFinish, when set, is called once for each job that succeeds, fails or
	// is canceled, with its final state. It runs after the state is stored and
	// outside the runner's lock, so it may call back into the runner. Set it
	// before the first Start.
	OnFinish func(Job)

	now  func() time.Time
	ctx  context.Context
	stop context.CancelFunc
	wg   sync.WaitGroup

	mu      sync.Mutex
	jobs    map[string]*Job
	order   []string // job ids, oldest first
	running map[key]run
}

func NewRunner() *Runner {
	ctx, stop := context.WithCancel(context.Background())
	return &Runner{
		MaxHistory:    DefaultMaxHistory,
		MaxLogEntries: DefaultMaxLogEntries,
		Logger:        slog.Default(),
		now:           time.Now,
		ctx:           ctx,
		stop:          stop,
		jobs:          map[string]*Job{},
		running:       map[key]run{},
	}
}

// Start runs fn in the background and returns at once. If a job with the same
// kind and key is running it returns that job and ErrAlreadyRunning instead.
func (r *Runner) Start(kind, jobKey string, fn Func) (Job, error) {
	r.mu.Lock()
	defer r.mu.Unlock()
	if r.ctx.Err() != nil {
		return Job{}, ErrClosed
	}
	k := key{kind, jobKey}
	if existing, ok := r.running[k]; ok {
		return *r.jobs[existing.jobID], ErrAlreadyRunning
	}

	job := &Job{ID: newID(), Kind: kind, Key: jobKey, State: StateRunning, StartedAt: r.now()}
	logLimit := r.MaxLogEntries
	if logLimit < 1 {
		logLimit = DefaultMaxLogEntries
	}
	job.logs = newLogRing(logLimit)
	ctx, cancel := context.WithCancel(r.ctx)
	r.jobs[job.ID] = job
	r.order = append(r.order, job.ID)
	r.running[k] = run{jobID: job.ID, cancel: cancel}
	r.wg.Add(1)
	go r.execute(ctx, cancel, job, fn)
	return *job, nil
}

func (r *Runner) execute(ctx context.Context, cancel context.CancelFunc, job *Job, fn Func) {
	defer r.wg.Done()
	defer cancel()

	// The job's own log lines go to its ring, not the process log. Jobs read
	// it with Logger(ctx).
	ctx = context.WithValue(ctx, loggerKey{}, slog.New(&ringHandler{ring: job.logs}))

	var (
		result any
		err    error
	)
	func() {
		defer func() {
			if p := recover(); p != nil {
				err = fmt.Errorf("%s job panicked: %v", job.Kind, p)
			}
		}()
		result, err = fn(ctx, func(progress any) {
			r.mu.Lock()
			job.Progress = progress
			r.mu.Unlock()
		})
	}()

	r.mu.Lock()
	job.Result = result
	job.FinishedAt = r.now()
	switch {
	case err == nil:
		job.State = StateSucceeded
	case ctx.Err() != nil:
		job.State = StateCanceled
	default:
		job.State = StateFailed
		job.Error = err.Error()
		job.logs.add("error", "job failed", r.now(), map[string]any{"error": err.Error()})
		r.Logger.Error("job failed", "kind", job.Kind, "key", job.Key, "job", job.ID, "error", err)
	}
	delete(r.running, key{job.Kind, job.Key})
	r.prune()
	final := *job
	r.mu.Unlock()

	// Still inside the WaitGroup, so Close waits for the hook too.
	if r.OnFinish != nil {
		r.OnFinish(final)
	}
}

// prune forgets the oldest finished jobs beyond MaxHistory. Callers hold mu.
func (r *Runner) prune() {
	limit := max(r.MaxHistory, 1)
	excess := len(r.order) - limit
	kept := r.order[:0]
	for _, id := range r.order {
		if excess > 0 && r.jobs[id].State != StateRunning {
			delete(r.jobs, id)
			excess--
			continue
		}
		kept = append(kept, id)
	}
	r.order = kept
}

// Get returns the job with the given id.
func (r *Runner) Get(id string) (Job, bool) {
	r.mu.Lock()
	defer r.mu.Unlock()
	job, ok := r.jobs[id]
	if !ok {
		return Job{}, false
	}
	return *job, true
}

// Latest returns the most recent job with the kind and key, running or not.
func (r *Runner) Latest(kind, jobKey string) (Job, bool) {
	r.mu.Lock()
	defer r.mu.Unlock()
	for i := len(r.order) - 1; i >= 0; i-- {
		if job := r.jobs[r.order[i]]; job.Kind == kind && job.Key == jobKey {
			return *job, true
		}
	}
	return Job{}, false
}

// List returns every remembered job, newest first.
func (r *Runner) List() []Job {
	r.mu.Lock()
	defer r.mu.Unlock()
	out := make([]Job, 0, len(r.order))
	for i := len(r.order) - 1; i >= 0; i-- {
		out = append(out, *r.jobs[r.order[i]])
	}
	return out
}

// Cancel asks a running job to stop. It reports whether the job was running.
func (r *Runner) Cancel(id string) bool {
	r.mu.Lock()
	defer r.mu.Unlock()
	for _, rn := range r.running {
		if rn.jobID == id {
			rn.cancel()
			return true
		}
	}
	return false
}

// Close cancels every running job and waits for them to stop. Start fails
// afterwards.
func (r *Runner) Close() {
	r.stop()
	r.wg.Wait()
}

func newID() string {
	var b [8]byte
	rand.Read(b[:]) // never fails since Go 1.24
	return hex.EncodeToString(b[:])
}
