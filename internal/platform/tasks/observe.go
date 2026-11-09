package tasks

import (
	"context"
	"time"
)

// Outcomes of a task attempt, as reported to Options.OnFinish.
const (
	OutcomeSucceeded   = "succeeded"
	OutcomeFailed      = "failed"      // out of attempts, or failed permanently or fatally
	OutcomeRetried     = "retried"     // failed, will run again after a backoff
	OutcomeCanceled    = "canceled"    // the job was canceled
	OutcomeInterrupted = "interrupted" // preempted, paused, shut down, or a dependency was unavailable; runs again
)

// Outcomes lists every outcome, for metrics that pre-register their labels.
var Outcomes = []string{OutcomeSucceeded, OutcomeFailed, OutcomeRetried, OutcomeCanceled, OutcomeInterrupted}

// QueueStat is the dispatcher's view for the admin queue page.
type QueueStat struct {
	Lanes   []LaneStat
	Pending map[Priority]int // tasks waiting to run, by their effective priority; paused jobs' tasks are not counted
	Running int
}

// Queue reports the lanes, how many tasks wait at each priority and how many run.
func (s *Scheduler) Queue() QueueStat {
	q := QueueStat{Lanes: s.Lanes(), Pending: map[Priority]int{}}
	s.mu.Lock()
	defer s.mu.Unlock()
	q.Running = len(s.running)
	for _, e := range s.ix.byID {
		if e.loc == locHeld || s.ix.paused[e.JobID] {
			continue
		}
		q.Pending[s.effectivePriority(e)]++
	}
	return q
}

// effectivePriority is the level an entry is ordered by now: an aged
// background entry counts as normal even if the next pick has not moved it.
func (s *Scheduler) effectivePriority(e *entry) Priority {
	if e.Priority == PriorityBackground && (e.aged || s.ix.agedBy(e.since, s.clock.Now())) {
		return PriorityNormal
	}
	return e.Priority
}

// TaskInfo is a stored task with what the scheduler adds: the kind's attempt
// budget and whether aging raised it.
type TaskInfo struct {
	Task
	MaxAttempts int
	Aged        bool
}

// Describe reads a task. It wraps ErrNotFound for a task that is gone, which
// is every finished one: a succeeded task's row is deleted.
func (s *Scheduler) Describe(ctx context.Context, id string) (TaskInfo, error) {
	t, err := s.store.GetTask(ctx, id)
	if err != nil {
		return TaskInfo{}, err
	}
	info := TaskInfo{Task: t, MaxAttempts: DefaultMaxAttempts}
	s.mu.Lock()
	defer s.mu.Unlock()
	if k := s.kinds[t.Kind]; k != nil {
		info.MaxAttempts = k.maxAttempts()
	}
	if e := s.ix.byID[id]; e != nil {
		info.Aged = e.Priority == PriorityBackground && s.effectivePriority(e) == PriorityNormal
	}
	return info, nil
}

// PruneEvery is how often RunPrune prunes after its first pass.
const PruneEvery = time.Hour

// RunPrune prunes finished jobs, tasks and log lines by the policy, once now
// and then every PruneEvery, until ctx ends. The policy is read at each pass,
// so a settings change applies at the next one. A plain goroutine, not a task (Q4).
func (s *Scheduler) RunPrune(ctx context.Context, policy func() PrunePolicy) {
	for {
		if res, err := s.store.Prune(ctx, policy()); err != nil {
			if ctx.Err() != nil {
				return
			}
			s.log.Warn("tasks: prune failed", "error", err)
		} else if res.Jobs+res.Tasks+res.Logs > 0 {
			s.log.Info("tasks: pruned history", "jobs", res.Jobs, "tasks", res.Tasks, "log_lines", res.Logs)
		}
		fired := make(chan struct{})
		stop := s.clock.At(s.clock.Now().Add(PruneEvery), func() { close(fired) })
		select {
		case <-ctx.Done():
			stop()
			return
		case <-fired:
		}
	}
}
