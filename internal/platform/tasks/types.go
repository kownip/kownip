// Package tasks is the persistent task queue behind moss's background work:
// jobs (a scan, a metadata pass) made of tasks (one file to probe, one title
// to refresh). This file and store.go are the storage layer; the scheduler
// that dispatches tasks builds on it. See docs/task-scheduler.md.
package tasks

import (
	"encoding/json"
	"errors"
	"fmt"
	"time"
)

// Priority orders work. A job has one priority, set from what triggered it,
// and its tasks inherit it. Higher runs first.
type Priority int

const (
	// PriorityIdle runs only when nothing else wants the slot (automatic
	// retries of failed items).
	PriorityIdle Priority = iota
	// PriorityBackground work can wait hours (purge, provider-data sweep).
	PriorityBackground
	// PriorityNormal is automatic work that should finish soon (timed scan).
	PriorityNormal
	// PriorityRequested is work a person is waiting for.
	PriorityRequested
)

var priorityNames = [...]string{"idle", "background", "normal", "requested"}

// Valid reports whether p is one of the four levels.
func (p Priority) Valid() bool { return p >= PriorityIdle && p <= PriorityRequested }

// String returns the level's API name.
func (p Priority) String() string {
	if !p.Valid() {
		return fmt.Sprintf("priority(%d)", int(p))
	}
	return priorityNames[p]
}

// ParsePriority is the inverse of Priority.String.
func ParsePriority(s string) (Priority, error) {
	for i, name := range priorityNames {
		if name == s {
			return Priority(i), nil
		}
	}
	return 0, fmt.Errorf("tasks: unknown priority %q", s)
}

// JobState is where a job is in its life. Queued, running and paused jobs are
// active: at most one per (kind, key) exists.
type JobState string

const (
	JobQueued    JobState = "queued" // no task has been claimed yet
	JobRunning   JobState = "running"
	JobPaused    JobState = "paused"
	JobCompleted JobState = "completed" // no task pending or running
	JobFailed    JobState = "failed"    // a task failed fatally
	JobCanceled  JobState = "canceled"
)

// Active reports whether the job still holds its (kind, key).
func (s JobState) Active() bool {
	return s == JobQueued || s == JobRunning || s == JobPaused
}

// TaskState is where a task is. A succeeded task is deleted, so there is no
// such state.
type TaskState string

const (
	TaskPending  TaskState = "pending"
	TaskRunning  TaskState = "running"
	TaskFailed   TaskState = "failed"
	TaskCanceled TaskState = "canceled"
)

// Job is a stored job. Counters satisfy, at every commit:
// TasksTotal = TasksDone + (stored task rows of the job), and
// TasksFailed = (stored tasks of the job in state failed).
// Succeeded tasks are deleted, so only the counters remember them.
// Progress, Result, Params and Warnings are kind-specific JSON, nil when unset.
type Job struct {
	ID          string
	Kind        string
	Key         string
	Priority    Priority
	State       JobState
	CreatedBy   string // user id; empty when moss started the job
	Params      json.RawMessage
	Progress    json.RawMessage
	Result      json.RawMessage
	Warnings    json.RawMessage
	Error       string
	TasksTotal  int
	TasksDone   int
	TasksFailed int
	CreatedAt   time.Time
	StartedAt   time.Time // zero until the first task is claimed
	FinishedAt  time.Time // zero while active
}

// Task is a stored task. JobID is empty for a standalone task.
type Task struct {
	ID          string
	JobID       string
	Kind        string
	Key         string // dedup key; one pending or running task per (Kind, Key)
	Payload     json.RawMessage
	Priority    Priority
	Boost       bool // sorts first at its level after a preemption
	Bumped      bool // the one-level preemption bump was used
	State       TaskState
	Attempts    int // failed attempts so far
	IdleRetries int // automatic idle retries started so far
	RunAfter    time.Time
	RetryAt     time.Time // failed tasks only: when the idle retry is due; zero when none
	Checkpoint  json.RawMessage
	LastError   string
	CreatedAt   time.Time
	StartedAt   time.Time
	FinishedAt  time.Time
}

// PendingTask is what the dispatcher's in-memory index needs about a pending
// task: no payload.
type PendingTask struct {
	ID        string
	JobID     string
	Kind      string
	Key       string
	Priority  Priority
	Boost     bool
	RunAfter  time.Time
	CreatedAt time.Time
}

// NewJob describes a job to insert. Kind and Key are required.
type NewJob struct {
	Kind      string
	Key       string
	Priority  Priority
	CreatedBy string
	Params    json.RawMessage
}

// NewTask describes a task to enqueue. Kind and Key are required; Payload
// defaults to "{}". The kind's SkipIfFailed flag is passed by the scheduler.
type NewTask struct {
	Kind         string
	Key          string
	Payload      json.RawMessage
	RunAfter     time.Time // zero means now
	SkipIfFailed bool      // do nothing when a failed task has this (Kind, Key)
}

// EnqueueResult reports what a batch did. Pending lists the tasks the index
// must add or update: those inserted and those moved up by dedup.
type EnqueueResult struct {
	Added   int // inserted
	Moved   int // already pending elsewhere or lower, taken over and raised (Q7)
	Covered int // already pending or running at the same or a higher level, left alone
	Skipped int // SkipIfFailed hit
	Pending []PendingTask
}

// Cancellation reports what canceling a job did. Running lists tasks that
// were running: the scheduler interrupts them, and each ends with CancelTask.
type Cancellation struct {
	Canceled int
	Running  []string
}

// RequeueOptions says how a running task returns to pending.
type RequeueOptions struct {
	// Preempted raises the priority one level (once per task, capped at
	// requested) and sets Boost.
	Preempted bool
	// RunAfter delays the next run; zero means now.
	RunAfter time.Time
}

// FailSpec describes a task that stops failing.
type FailSpec struct {
	Err     string
	RetryAt time.Time // when the idle retry is due; zero means the task stops
}

// JobData updates a job's JSON columns; nil fields stay as they are.
type JobData struct {
	Progress json.RawMessage
	Result   json.RawMessage
	Warnings json.RawMessage
}

// PrunePolicy bounds history. A zero field disables that rule.
type PrunePolicy struct {
	KeepJobs  int           // keep this many finished jobs, newest first
	MaxAge    time.Duration // drop finished jobs, and finished standalone tasks, older than this
	LogMaxAge time.Duration // drop log lines older than this, for any job
}

// PruneResult counts what Prune deleted.
type PruneResult struct {
	Jobs  int
	Tasks int
	Logs  int
}

// RecoveryResult counts what Recover changed.
type RecoveryResult struct {
	Requeued int // running tasks back to pending
	Canceled int // running tasks of a canceled or failed job, canceled
	Resumed  int // paused jobs resumed
}

// LogLine is one stored job log line. Seq is assigned by AppendLogs.
type LogLine struct {
	Seq     int64
	At      time.Time
	Level   string
	Message string
	Attrs   json.RawMessage
}

var (
	ErrNotFound    = errors.New("tasks: not found")
	ErrNotRunning  = errors.New("tasks: task is not running")
	ErrNotFailed   = errors.New("tasks: task is not failed")
	ErrJobActive   = errors.New("tasks: an active job with this kind and key exists")
	ErrJobInactive = errors.New("tasks: job is not active")
)
