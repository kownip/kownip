package tasks

import (
	"context"
	"encoding/json"
	"errors"
	"log/slog"
	"time"
)

// DefaultMaxAttempts is a kind's attempt budget when MaxAttempts is zero.
const DefaultMaxAttempts = 3

// Kind is registered once per task type by the feature that owns it.
type Kind struct {
	Name   string
	Handle func(ctx context.Context, t Task, rt Runtime) error
	// Lanes are the lanes the task holds besides the implicit "workers" lane.
	// They are fixed per kind: the dispatcher's index holds no payloads, so a
	// task's lanes cannot depend on it. A kind with no lane gets a private
	// unlimited one, so an Unavailable pause still has something to pause.
	Lanes []string
	// Preemptible tasks are interrupted and requeued when their job is paused
	// (and when a requested task needs their lane).
	Preemptible bool
	// SkipIfFailed makes a failed task with the same key block a new one.
	SkipIfFailed bool
	// MaxAttempts is the attempts before the task fails; 0 means 3.
	MaxAttempts int
	// Backoff is the wait before attempt n+1 once n attempts failed (n >= 1);
	// nil means DefaultBackoff.
	Backoff func(failed int) time.Duration
	// Timeout ends a task that runs longer than this; 0 means none. A timeout
	// counts as a failed attempt.
	Timeout time.Duration
	// NoProgress ends a task that has not reported progress, saved a
	// checkpoint or enqueued children for this long; 0 means no check.
	NoProgress time.Duration
}

func (k Kind) maxAttempts() int {
	if k.MaxAttempts > 0 {
		return k.MaxAttempts
	}
	return DefaultMaxAttempts
}

func (k Kind) backoff(failed int) time.Duration {
	if k.Backoff != nil {
		return k.Backoff(failed)
	}
	return DefaultBackoff(failed)
}

// DefaultBackoff waits one minute, then ten, then an hour.
var DefaultBackoff = Steps(time.Minute, 10*time.Minute, time.Hour)

// Steps returns a backoff function that waits d[0] after the first failure,
// d[1] after the second, and the last step from then on.
func Steps(d ...time.Duration) func(failed int) time.Duration {
	return func(failed int) time.Duration {
		if len(d) == 0 {
			return 0
		}
		i := failed - 1
		if i < 0 {
			i = 0
		}
		if i >= len(d) {
			i = len(d) - 1
		}
		return d[i]
	}
}

// idleRetryDelays is the automatic retry chain after a task fails for good:
// the delay before idle retry n+1 (Q20). After the last one the task stops.
var idleRetryDelays = []time.Duration{24 * time.Hour, 3 * 24 * time.Hour, 7 * 24 * time.Hour}

// Runtime is what a running handler may do. Its methods are safe for
// concurrent use.
type Runtime interface {
	// Enqueue adds children to the handler's job at the job's priority, or, for
	// a standalone task, standalone tasks at its own priority.
	Enqueue(ctx context.Context, tasks ...NewTask) error
	// EnqueueInto starts or joins another job (scan to metadata) with the same
	// rules as Scheduler.StartJob.
	EnqueueInto(ctx context.Context, job JobSpec, tasks ...NewTask) error
	// Report sets the job's progress, flushed at most once a second. It counts
	// as liveness for the NoProgress check.
	Report(progress any)
	// Checkpoint is where a restarted task resumes; nil on a first run.
	Checkpoint() json.RawMessage
	// SaveCheckpoint stores the task's checkpoint, flushed at most once a
	// second and always when the task stops or is interrupted.
	SaveCheckpoint(cp any)
	// SetResult merges into the job result: fn gets the current result (nil
	// when unset) and returns the new one.
	SetResult(fn func(prev json.RawMessage) any)
	// Warn adds a job warning.
	Warn(msg string)
	// Logger writes to the job log (info and above, batched), the live stream
	// (all levels) and the process log.
	Logger() *slog.Logger
}

type steer int

const (
	steerPermanent steer = iota + 1
	steerFatal
	steerUnavailable
)

type steerError struct {
	err  error
	kind steer
}

func (e *steerError) Error() string { return e.err.Error() }
func (e *steerError) Unwrap() error { return e.err }

func steered(err error, k steer) error {
	if err == nil {
		return nil
	}
	return &steerError{err: err, kind: k}
}

// Permanent fails the task now, with no further attempts; the idle retries
// still follow.
func Permanent(err error) error { return steered(err, steerPermanent) }

// FatalToJob fails the task and the whole job (a missing library root).
func FatalToJob(err error) error { return steered(err, steerFatal) }

// Unavailable says a dependency is down (TMDB): the task is requeued without
// using an attempt and its lanes pause.
func Unavailable(err error) error { return steered(err, steerUnavailable) }

func steerOf(err error) steer {
	var se *steerError
	if errors.As(err, &se) {
		return se.kind
	}
	return 0
}

// Cancel causes. A running task's context is canceled with one of them, and the
// worker decides the outcome from it.
var (
	errShutdown   = errors.New("tasks: scheduler closing")
	errCanceled   = errors.New("tasks: job canceled")
	errPaused     = errors.New("tasks: job paused")
	errPreempted  = errors.New("tasks: preempted")
	errTimeout    = errors.New("tasks: timed out")
	errNoProgress = errors.New("tasks: no progress")
)
