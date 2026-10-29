// Package jobs runs long operations in the background and tracks their
// status. Features start a job with a kind (what it is) and a key (what it
// works on); only one job per kind and key is active at a time.
//
// Each kind has its own concurrency limit. Jobs over the limit wait in a FIFO
// queue with state queued until a running job of that kind finishes.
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
	// StateQueued is a job accepted but not started yet. Its StartedAt is zero.
	// It starts, in FIFO order, when its kind has a free slot.
	StateQueued  State = "queued"
	StateRunning State = "running"
	// StatePaused is a job that was stopped by Pause. It keeps its result,
	// progress and log, holds no concurrency slot and still blocks another job
	// of its kind and key until it is resumed or canceled.
	StatePaused    State = "paused"
	StateCompleted State = "completed"
	StateFailed    State = "failed"
	StateCanceled  State = "canceled"
)

var (
	// ErrAlreadyRunning is returned by Start when a job with the same kind and
	// key is queued, running or paused; the Job returned alongside it is that
	// job.
	ErrAlreadyRunning = errors.New("jobs: a job with this kind and key is already running")
	ErrClosed         = errors.New("jobs: runner is closed")

	// errPaused is the context cause Pause uses to tell execute that the job
	// stopped because of a pause, not a cancel or a failure.
	errPaused = errors.New("jobs: paused")
)

const (
	DefaultMaxHistory = 50
	// DefaultMaxRunningPerKind bounds jobs of one kind in state running at
	// once. Extra jobs wait in FIFO order.
	DefaultMaxRunningPerKind = 2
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
	CreatedAt  time.Time `json:"created_at"`           // when the job was accepted
	StartedAt  time.Time `json:"started_at,omitzero"`  // first start; zero while queued or a never-started pause
	FinishedAt time.Time `json:"finished_at,omitzero"` // zero while queued, running or paused
	Progress   any       `json:"progress,omitempty"`   // latest value passed to report
	Result     any       `json:"result,omitempty"`     // returned by the job function, kept even when it failed
	Error      string    `json:"error,omitempty"`      // set when State is failed

	fn              Func     // rerun by Resume; nil only for a Job the caller built by hand
	logs            *logRing // lives and dies with the job
	cancelRequested bool     // set by Cancel while running, to win over an earlier pause
}

// Func is the work of a job. It should stop soon after ctx is canceled and may
// call report with progress snapshots from any goroutine. It may run again
// from the start after a pause, so it must be idempotent.
type Func func(ctx context.Context, report func(progress any)) (result any, err error)

type key struct{ kind, key string }

type run struct {
	jobID  string
	cancel context.CancelCauseFunc
}

type waiter struct {
	jobID string
}

type Runner struct {
	MaxHistory    int          // jobs remembered, running ones never forgotten; set before first use
	MaxLogEntries int          // log entries kept per job, oldest dropped; set before first use
	Logger        *slog.Logger // failures are logged here
	// MaxRunningPerKind bounds jobs of one kind in state running at once; set
	// it before the first Start. Values below 1 mean DefaultMaxRunningPerKind.
	MaxRunningPerKind int
	// OnFinish, when set, is called once for each job that completes, fails or
	// is canceled, with its final state. It runs after the state is stored and
	// outside the runner's lock, so it may call back into the runner. Set it
	// before the first Start.
	OnFinish func(Job)

	now  func() time.Time
	ctx  context.Context
	stop context.CancelFunc
	wg   sync.WaitGroup

	mu      sync.Mutex
	closed  bool
	jobs    map[string]*Job
	order   []string // job ids, oldest first
	active  map[key]string
	running map[key]run
	counts  map[string]int      // running jobs per kind
	queues  map[string][]waiter // FIFO waiting jobs per kind
}

func NewRunner() *Runner {
	ctx, stop := context.WithCancel(context.Background())
	return &Runner{
		MaxHistory:        DefaultMaxHistory,
		MaxLogEntries:     DefaultMaxLogEntries,
		MaxRunningPerKind: DefaultMaxRunningPerKind,
		Logger:            slog.Default(),
		now:               time.Now,
		ctx:               ctx,
		stop:              stop,
		jobs:              map[string]*Job{},
		active:            map[key]string{},
		running:           map[key]run{},
		counts:            map[string]int{},
		queues:            map[string][]waiter{},
	}
}

func (r *Runner) limit() int {
	if r.MaxRunningPerKind < 1 {
		return DefaultMaxRunningPerKind
	}
	return r.MaxRunningPerKind
}

// SetMaxRunningPerKind changes how many jobs of one kind may run at once.
// Jobs already running keep going; raising the limit starts queued jobs at
// once, lowering it lets running jobs finish. It is safe to call while jobs
// run.
func (r *Runner) SetMaxRunningPerKind(n int) {
	r.mu.Lock()
	defer r.mu.Unlock()
	r.MaxRunningPerKind = n
	if r.closed {
		return
	}
	// A higher limit may leave queued jobs waiting for a slot that is now
	// free.
	for kind := range r.queues {
		for r.counts[kind] < r.limit() {
			before := r.counts[kind]
			r.startNextLocked(kind)
			if r.counts[kind] == before {
				break
			}
		}
	}
}

// SetMaxLogEntries changes the log ring size of jobs started afterwards. The
// rings of running jobs keep their size, so their history is not cut.
func (r *Runner) SetMaxLogEntries(n int) {
	r.mu.Lock()
	defer r.mu.Unlock()
	r.MaxLogEntries = n
}

// Start accepts a job and returns at once. If a job with the same kind and key
// is queued or running it returns that job and ErrAlreadyRunning instead. When
// the kind already has its limit of running jobs, the job is returned in state
// queued and starts later.
func (r *Runner) Start(kind, jobKey string, fn Func) (Job, error) {
	r.mu.Lock()
	defer r.mu.Unlock()
	if r.closed {
		return Job{}, ErrClosed
	}
	k := key{kind, jobKey}
	if id, ok := r.active[k]; ok {
		return *r.jobs[id], ErrAlreadyRunning
	}

	now := r.now()
	job := &Job{ID: newID(), Kind: kind, Key: jobKey, State: StateQueued, CreatedAt: now, fn: fn}
	logLimit := r.MaxLogEntries
	if logLimit < 1 {
		logLimit = DefaultMaxLogEntries
	}
	job.logs = newLogRing(logLimit)
	r.jobs[job.ID] = job
	r.order = append(r.order, job.ID)
	r.active[k] = job.ID
	if r.counts[kind] < r.limit() {
		r.launchLocked(job)
	} else {
		r.queues[kind] = append(r.queues[kind], waiter{jobID: job.ID})
	}
	return *job, nil
}

// launchLocked moves job to running and starts its goroutine. StartedAt keeps
// the first start when a paused job runs again. Callers hold mu.
func (r *Runner) launchLocked(job *Job) {
	job.State = StateRunning
	if job.StartedAt.IsZero() {
		job.StartedAt = r.now()
	}
	ctx, cancel := context.WithCancelCause(r.ctx)
	r.running[key{job.Kind, job.Key}] = run{jobID: job.ID, cancel: cancel}
	r.counts[job.Kind]++
	r.wg.Add(1)
	go r.execute(ctx, cancel, job)
}

func (r *Runner) execute(ctx context.Context, cancel context.CancelCauseFunc, job *Job) {
	defer r.wg.Done()
	defer cancel(context.Canceled)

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
		result, err = job.fn(ctx, func(progress any) {
			r.mu.Lock()
			job.Progress = progress
			r.mu.Unlock()
		})
	}()

	r.mu.Lock()
	job.Result = result
	cause := context.Cause(ctx)
	switch {
	case err == nil:
		job.FinishedAt = r.now()
		job.State = StateCompleted
	case r.closed || job.cancelRequested:
		job.FinishedAt = r.now()
		job.State = StateCanceled
		job.logs.add("warn", "job canceled", r.now(), nil)
	case errors.Is(cause, errPaused):
		// Paused is not final: keep finished_at zero, the active key and the
		// log, and leave the slot to the next queued job.
		job.State = StatePaused
		job.logs.add("warn", "job paused", r.now(), nil)
	case ctx.Err() != nil:
		job.FinishedAt = r.now()
		job.State = StateCanceled
		job.logs.add("warn", "job canceled", r.now(), nil)
	default:
		job.FinishedAt = r.now()
		job.State = StateFailed
		job.Error = err.Error()
		job.logs.add("error", "job failed", r.now(), map[string]any{"error": err.Error()})
		r.Logger.Error("job failed", "kind", job.Kind, "key", job.Key, "job", job.ID, "error", err)
	}
	// A stream must notice the final state even when the job wrote no last
	// line, so wake it here while the state is already updated.
	job.logs.touch()
	k := key{job.Kind, job.Key}
	delete(r.running, k)
	if job.State != StatePaused {
		delete(r.active, k)
	}
	r.counts[job.Kind]--
	if !r.closed {
		r.startNextLocked(job.Kind)
	}
	r.prune()
	final := *job
	r.mu.Unlock()

	// Still inside the WaitGroup, so Close waits for the hook too. A pause is
	// not final, so it gets no hook.
	if r.OnFinish != nil && final.State != StatePaused {
		r.OnFinish(final)
	}
}

// startNextLocked starts the oldest queued job of kind when it has a free
// slot. Callers hold mu.
func (r *Runner) startNextLocked(kind string) {
	if r.counts[kind] >= r.limit() {
		return
	}
	queue := r.queues[kind]
	for len(queue) > 0 {
		w := queue[0]
		queue = queue[1:]
		job, ok := r.jobs[w.jobID]
		if !ok || job.State != StateQueued {
			continue
		}
		r.queues[kind] = queue
		r.launchLocked(job)
		return
	}
	if len(queue) == 0 {
		delete(r.queues, kind)
	} else {
		r.queues[kind] = queue
	}
}

// prune forgets the oldest finished jobs beyond MaxHistory. Callers hold mu.
func (r *Runner) prune() {
	limit := max(r.MaxHistory, 1)
	excess := len(r.order) - limit
	kept := r.order[:0]
	for _, id := range r.order {
		state := r.jobs[id].State
		if excess > 0 && state != StateRunning && state != StateQueued && state != StatePaused {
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

// CountQueued returns how many of jobs are waiting to start.
func CountQueued(jobs []Job) int {
	n := 0
	for _, job := range jobs {
		if job.State == StateQueued {
			n++
		}
	}
	return n
}

// CountPaused returns how many of jobs are paused.
func CountPaused(jobs []Job) int {
	n := 0
	for _, job := range jobs {
		if job.State == StatePaused {
			n++
		}
	}
	return n
}

// Pause stops a queued or running job and reports whether it was either. A
// queued job becomes paused at once without starting; a running job stops
// asynchronously when its function returns, then becomes paused and frees its
// slot. The job keeps its id, result, progress and log.
func (r *Runner) Pause(id string) bool {
	r.mu.Lock()
	defer r.mu.Unlock()
	job, ok := r.jobs[id]
	if !ok {
		return false
	}
	switch job.State {
	case StateQueued:
		r.removeQueuedLocked(job)
		job.State = StatePaused
		job.logs.add("warn", "job paused before it started", r.now(), nil)
		return true
	case StateRunning:
		for _, rn := range r.running {
			if rn.jobID == id {
				rn.cancel(errPaused)
				return true
			}
		}
	}
	return false
}

// Resume returns a paused job to the end of its kind's queue and reports
// whether it was paused. It runs the same function from the start, which must
// be idempotent. A free slot starts it at once; otherwise it waits in state
// queued. StartedAt keeps the first start time.
func (r *Runner) Resume(id string) bool {
	r.mu.Lock()
	defer r.mu.Unlock()
	job, ok := r.jobs[id]
	if !ok || job.State != StatePaused {
		return false
	}
	job.State = StateQueued
	job.cancelRequested = false
	job.logs.add("info", "job resumed", r.now(), nil)
	r.queues[job.Kind] = append(r.queues[job.Kind], waiter{jobID: job.ID})
	if !r.closed {
		r.startNextLocked(job.Kind)
	}
	return true
}

// Cancel stops a queued, running or paused job. It reports whether the job was
// one of those. A queued or paused job becomes canceled at once; a running job
// stops asynchronously when its function returns.
func (r *Runner) Cancel(id string) bool {
	r.mu.Lock()
	job, ok := r.jobs[id]
	if !ok {
		r.mu.Unlock()
		return false
	}
	switch job.State {
	case StateQueued:
		r.removeQueuedLocked(job)
		job.State = StateCanceled
		job.FinishedAt = r.now()
		job.logs.add("warn", "job canceled before it started", job.FinishedAt, nil)
		delete(r.active, key{job.Kind, job.Key})
		final := *job
		r.mu.Unlock()
		if r.OnFinish != nil {
			r.OnFinish(final)
		}
		return true
	case StatePaused:
		job.State = StateCanceled
		job.FinishedAt = r.now()
		job.logs.add("warn", "job canceled while paused", job.FinishedAt, nil)
		delete(r.active, key{job.Kind, job.Key})
		final := *job
		r.mu.Unlock()
		if r.OnFinish != nil {
			r.OnFinish(final)
		}
		return true
	case StateRunning:
		for _, rn := range r.running {
			if rn.jobID == id {
				job.cancelRequested = true
				rn.cancel(context.Canceled)
				r.mu.Unlock()
				return true
			}
		}
	}
	r.mu.Unlock()
	return false
}

// removeQueuedLocked drops job from its queue. Callers hold mu.
func (r *Runner) removeQueuedLocked(job *Job) {
	queue := r.queues[job.Kind]
	for i, w := range queue {
		if w.jobID == job.ID {
			r.queues[job.Kind] = append(queue[:i:i], queue[i+1:]...)
			if len(r.queues[job.Kind]) == 0 {
				delete(r.queues, job.Kind)
			}
			return
		}
	}
}

// Close cancels every queued, paused and running job and waits for running
// ones to stop. Queued and paused jobs become canceled without starting.
// Start fails afterwards.
func (r *Runner) Close() {
	r.mu.Lock()
	r.closed = true
	r.stop()
	now := r.now()
	var canceled []Job
	for kind, queue := range r.queues {
		for _, w := range queue {
			job, ok := r.jobs[w.jobID]
			if !ok || job.State != StateQueued {
				continue
			}
			job.State = StateCanceled
			job.FinishedAt = now
			job.logs.add("warn", "job canceled before it started", now, nil)
			delete(r.active, key{job.Kind, job.Key})
			canceled = append(canceled, *job)
		}
		delete(r.queues, kind)
	}
	for _, job := range r.jobs {
		if job.State != StatePaused {
			continue
		}
		job.State = StateCanceled
		job.FinishedAt = now
		job.logs.add("warn", "job canceled while paused", now, nil)
		delete(r.active, key{job.Kind, job.Key})
		canceled = append(canceled, *job)
	}
	r.mu.Unlock()

	for _, job := range canceled {
		if r.OnFinish != nil {
			r.OnFinish(job)
		}
	}
	r.wg.Wait()
}

func newID() string {
	var b [8]byte
	rand.Read(b[:]) // never fails since Go 1.24
	return hex.EncodeToString(b[:])
}
