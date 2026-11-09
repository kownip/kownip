package tasks

import (
	"context"
	"encoding/json"
	"errors"
	"fmt"
	"log/slog"
	"runtime/debug"
	"sync"
	"time"
)

// run is a claimed task and what its worker needs.
type run struct {
	task    Task
	kind    *Kind
	lanes   []string
	ctx     context.Context
	cancel  context.CancelCauseFunc
	started time.Time
	// preempting is set, under Scheduler.mu, once the scheduler has canceled
	// the task to free its lanes for a requested task.
	preempting bool
	// level is the task's job level now, under Scheduler.mu: task.Priority is
	// a copy from the claim, and a promote can raise the job meanwhile.
	level  Priority
	job    *jobBuf // nil for a standalone task
	logger *slog.Logger

	mu           sync.Mutex
	cp           json.RawMessage
	cpDirty      bool
	lastProgress time.Time
	stops        []func() bool
}

func (r *run) touch(now time.Time) {
	r.mu.Lock()
	r.lastProgress = now
	r.mu.Unlock()
}

// start launches a worker for a claimed task; mu is held and the lanes are
// already counted.
func (s *Scheduler) start(e *entry, task Task) {
	k := s.kinds[task.Kind]
	ctx, cancel := context.WithCancelCause(s.bg)
	now := s.clock.Now()
	r := &run{task: task, kind: k, lanes: e.lanes, ctx: ctx, cancel: cancel, started: now, lastProgress: now, level: task.Priority}
	r.logger = slog.New(&taskHandler{s: s, r: r})
	r.job = s.acquireJob(task.JobID)
	s.running[task.ID] = r
	s.wg.Add(1)
	go s.work(r)
}

func (s *Scheduler) work(r *run) {
	defer s.wg.Done()
	k := r.kind
	if k.Timeout > 0 {
		r.addStop(s.clock.At(r.started.Add(k.Timeout), func() {
			r.cancel(fmt.Errorf("%w after %s", errTimeout, k.Timeout))
		}))
	}
	if k.NoProgress > 0 {
		s.watch(r)
	}
	s.emit(r, slog.LevelDebug, "task started", false, slog.Int("attempt", r.task.Attempts+1))

	err := s.invoke(r)
	r.stopTimers()
	s.finish(r, err)

	s.mu.Lock()
	delete(s.running, r.task.ID)
	s.unuse(r.lanes)
	s.mu.Unlock()
	r.cancel(nil)
	s.logs.forget(r.task.ID)
	s.releaseJob(r.task.JobID)
	s.Wake()
}

func (r *run) addStop(stop func() bool) {
	r.mu.Lock()
	r.stops = append(r.stops, stop)
	r.mu.Unlock()
}

func (r *run) stopTimers() {
	r.mu.Lock()
	stops := r.stops
	r.stops = nil
	r.mu.Unlock()
	for _, stop := range stops {
		stop()
	}
}

// watch arms the no-progress check: it fires NoProgress after the last sign
// of life and re-arms for the remainder if there was one meanwhile.
func (s *Scheduler) watch(r *run) {
	np := r.kind.NoProgress
	r.mu.Lock()
	last := r.lastProgress
	r.mu.Unlock()
	if !s.clock.Now().Before(last.Add(np)) {
		r.cancel(fmt.Errorf("%w for %s", errNoProgress, np))
		return
	}
	r.addStop(s.clock.At(last.Add(np), func() {
		if r.ctx.Err() == nil {
			s.watch(r)
		}
	}))
}

func (s *Scheduler) invoke(r *run) (err error) {
	defer func() {
		if p := recover(); p != nil {
			err = fmt.Errorf("panic: %v", p)
			s.emit(r, slog.LevelError, "task panicked", true, slog.Any("panic", p), slog.String("stack", string(debug.Stack())))
		}
	}()
	return r.kind.Handle(r.ctx, r.task, &runtime_{s: s, r: r})
}

// finish ends the attempt: it saves the checkpoint, then applies the outcome
// in the store and the index.
func (s *Scheduler) finish(r *run, err error) {
	ctx, t := s.bg, r.task
	dur := s.clock.Now().Sub(r.started)
	durAttr := slog.Int64("duration_ms", dur.Milliseconds())
	if err != nil {
		s.flushCheckpoint(r) // a restart resumes from here
	}
	s.flushResult(r)
	cause := context.Cause(r.ctx)
	outcome := OutcomeFailed
	defer func() {
		if s.onFinish != nil {
			s.onFinish(t.Kind, outcome, dur)
		}
	}()
	switch {
	case err == nil:
		outcome = OutcomeSucceeded
		s.emit(r, slog.LevelDebug, "task finished", false, durAttr)
		s.storeErr(r, "succeed", s.store.Succeed(ctx, t.ID))
		return
	case errors.Is(cause, errShutdown):
		outcome = OutcomeInterrupted
		s.emit(r, slog.LevelDebug, "task interrupted: shutdown", false, durAttr)
		s.requeue(r, RequeueOptions{})
		return
	case errors.Is(cause, errPaused):
		outcome = OutcomeInterrupted
		s.emit(r, slog.LevelDebug, "task interrupted: job paused", false, durAttr)
		s.requeue(r, RequeueOptions{})
		return
	case errors.Is(cause, errPreempted):
		outcome = OutcomeInterrupted
		s.emit(r, slog.LevelDebug, "task interrupted: preempted", false, durAttr)
		s.requeue(r, RequeueOptions{Preempted: true})
		return
	case errors.Is(cause, errCanceled):
		outcome = OutcomeCanceled
		s.emit(r, slog.LevelDebug, "task canceled", false, durAttr)
		if err := s.store.CancelTask(ctx, t.ID); err != nil && !errors.Is(err, ErrNotRunning) {
			s.storeErr(r, "cancel", err)
		}
		return
	case errors.Is(cause, errTimeout) || errors.Is(cause, errNoProgress):
		err = cause
	}

	switch steerOf(err) {
	case steerUnavailable:
		outcome = OutcomeInterrupted
		until := s.clock.Now().Add(s.lanePause)
		s.mu.Lock()
		for _, l := range r.lanes {
			if l != LaneWorkers {
				s.laneUntil[l] = until
			}
		}
		s.mu.Unlock()
		s.emit(r, slog.LevelWarn, "dependency unavailable: lanes paused", true, durAttr, slog.String("error", err.Error()),
			slog.Time("until", until))
		s.requeue(r, RequeueOptions{})
	case steerFatal:
		s.emit(r, slog.LevelError, "task failed fatally: job failed", true, durAttr, slog.String("error", err.Error()))
		c, ferr := s.store.FailFatal(ctx, t.ID, err.Error())
		if ferr != nil {
			s.storeErr(r, "fail fatal", ferr)
			return
		}
		s.mu.Lock()
		s.ix.removeJob(t.JobID) // no-op for a standalone task
		s.interrupt(c.Running, errCanceled)
		s.mu.Unlock()
	case steerPermanent:
		s.emit(r, slog.LevelError, "task failed permanently", true, durAttr, slog.String("error", err.Error()))
		s.fail(r, err)
	default:
		attempts := t.Attempts + 1
		// An idle retry gets one attempt; the others up to the kind's budget.
		if t.IdleRetries == 0 && attempts < r.kind.maxAttempts() {
			outcome = OutcomeRetried
			wait := r.kind.backoff(attempts)
			s.emit(r, slog.LevelWarn, "task failed, will retry", true, durAttr, slog.String("error", err.Error()),
				slog.Duration("backoff", wait))
			if rerr := s.store.Retry(ctx, t.ID, err.Error(), s.clock.Now().Add(wait)); rerr != nil {
				s.storeErr(r, "retry", rerr)
				return
			}
			s.reindex(t.ID)
			return
		}
		s.emit(r, slog.LevelError, "task failed", true, durAttr, slog.String("error", err.Error()))
		s.fail(r, err)
	}
}

// flushResult writes a job result the task set before the outcome is applied.
// Applying it can complete the job, and a client that sees a finished job must
// see its result too; the final flush at releaseJob comes after the state
// change. Only a pending result forces a write, so a probe finishing costs
// nothing.
func (s *Scheduler) flushResult(r *run) {
	b := r.job
	if b == nil {
		return
	}
	b.mu.Lock()
	dirty := b.dirty.result || b.dirty.warnings
	b.mu.Unlock()
	if dirty {
		s.flushJob(b)
	}
}

// fail ends the task as failed and schedules the next idle retry (Q20).
func (s *Scheduler) fail(r *run, err error) {
	spec := FailSpec{Err: err.Error()}
	if n := r.task.IdleRetries; n < len(idleRetryDelays) {
		spec.RetryAt = s.clock.Now().Add(idleRetryDelays[n])
	}
	if ferr := s.store.Fail(s.bg, r.task.ID, spec); ferr != nil {
		s.storeErr(r, "fail", ferr)
		return
	}
	if !spec.RetryAt.IsZero() {
		s.mu.Lock()
		if !s.haveRetry || spec.RetryAt.Before(s.nextRetry) {
			s.nextRetry, s.haveRetry = spec.RetryAt, true
		}
		s.mu.Unlock()
	}
}

func (s *Scheduler) requeue(r *run, opts RequeueOptions) {
	if err := s.store.Requeue(s.bg, r.task.ID, opts); err != nil {
		s.storeErr(r, "requeue", err)
		return
	}
	s.reindex(r.task.ID)
}

func (s *Scheduler) storeErr(r *run, op string, err error) {
	if err != nil {
		s.log.Error("tasks: "+op, "task", r.task.ID, "kind", r.task.Kind, "err", err)
	}
}

func (s *Scheduler) flushCheckpoint(r *run) {
	r.mu.Lock()
	cp, dirty := r.cp, r.cpDirty
	r.cpDirty = false
	r.mu.Unlock()
	if !dirty {
		return
	}
	if err := s.store.SaveCheckpoint(s.bg, r.task.ID, cp); err != nil && !errors.Is(err, ErrNotRunning) {
		r.mu.Lock()
		r.cpDirty = true
		r.mu.Unlock()
		s.storeErr(r, "save checkpoint", err)
	}
}

// jobBuf buffers a job's progress, result and warnings between flushes. It
// lives while a task of the job runs.
type jobBuf struct {
	id      string
	flushMu sync.Mutex
	refs    int // guarded by Scheduler.jmu

	mu       sync.Mutex
	loaded   bool
	progress json.RawMessage
	result   json.RawMessage
	warnings []string
	dirty    struct{ progress, result, warnings bool }
}

func (s *Scheduler) acquireJob(id string) *jobBuf {
	if id == "" {
		return nil
	}
	s.jmu.Lock()
	defer s.jmu.Unlock()
	b := s.jobs[id]
	if b == nil {
		b = &jobBuf{id: id}
		s.jobs[id] = b
	}
	b.refs++
	return b
}

// releaseJob flushes a job's buffers when its last running task ends, which is
// what writes the final progress and log lines of a finished job.
func (s *Scheduler) releaseJob(id string) {
	if id == "" {
		return
	}
	s.jmu.Lock()
	defer s.jmu.Unlock()
	b := s.jobs[id]
	if b == nil {
		return
	}
	if b.refs--; b.refs > 0 {
		return
	}
	s.flushJob(b)
	delete(s.jobs, id)
}

func (s *Scheduler) flushJob(b *jobBuf) {
	b.flushMu.Lock()
	defer b.flushMu.Unlock()
	b.mu.Lock()
	var d JobData
	d2 := b.dirty
	if d2.progress {
		d.Progress = b.progress
	}
	if d2.result {
		d.Result = b.result
	}
	if d2.warnings {
		d.Warnings, _ = json.Marshal(b.warnings)
	}
	b.dirty.progress, b.dirty.result, b.dirty.warnings = false, false, false
	b.mu.Unlock()
	if d.Progress != nil || d.Result != nil || d.Warnings != nil {
		if err := s.store.UpdateJob(s.bg, b.id, d); err != nil && !errors.Is(err, ErrNotFound) {
			s.log.Error("tasks: update job", "job", b.id, "err", err)
			b.mu.Lock()
			b.dirty.progress = b.dirty.progress || d.Progress != nil
			b.dirty.result = b.dirty.result || d.Result != nil
			b.dirty.warnings = b.dirty.warnings || d.Warnings != nil
			b.mu.Unlock()
		}
	}
	if lines := s.logs.take(b.id); len(lines) > 0 {
		s.writeLogs(b.id, lines)
	}
}

// load reads the stored result and warnings once, so merges start from them.
// b.mu is held.
func (s *Scheduler) load(b *jobBuf) {
	if b.loaded {
		return
	}
	b.loaded = true
	job, err := s.store.GetJob(s.bg, b.id)
	if err != nil {
		return
	}
	b.result = job.Result
	_ = json.Unmarshal(job.Warnings, &b.warnings)
}

// runtime_ implements Runtime for one running task.
type runtime_ struct {
	s *Scheduler
	r *run
}

var _ Runtime = (*runtime_)(nil)

func (rt *runtime_) Enqueue(ctx context.Context, tasks ...NewTask) error {
	rt.r.touch(rt.s.clock.Now())
	tasks, err := rt.s.prepare(tasks)
	if err != nil {
		return err
	}
	if rt.r.task.JobID == "" {
		res, err := rt.s.store.EnqueueStandalone(ctx, rt.r.task.Priority, tasks...)
		if err != nil {
			return err
		}
		rt.s.indexPending(res.Pending...)
		return nil
	}
	return rt.s.enqueueJob(ctx, rt.r.task.JobID, tasks)
}

func (rt *runtime_) EnqueueInto(ctx context.Context, spec JobSpec, tasks ...NewTask) error {
	rt.r.touch(rt.s.clock.Now())
	_, _, err := rt.s.StartJob(ctx, spec, tasks...)
	return err
}

func (rt *runtime_) Report(progress any) {
	rt.r.touch(rt.s.clock.Now())
	b := rt.r.job
	raw, err := json.Marshal(progress)
	if b == nil || err != nil {
		return
	}
	b.mu.Lock()
	b.progress, b.dirty.progress = raw, true
	b.mu.Unlock()
}

func (rt *runtime_) Checkpoint() json.RawMessage { return rt.r.task.Checkpoint }

func (rt *runtime_) SaveCheckpoint(cp any) {
	raw, err := json.Marshal(cp)
	if err != nil {
		return
	}
	r := rt.r
	r.mu.Lock()
	r.cp, r.cpDirty, r.lastProgress = raw, true, rt.s.clock.Now()
	r.mu.Unlock()
}

func (rt *runtime_) SetResult(fn func(prev json.RawMessage) any) {
	b := rt.r.job
	if b == nil {
		return
	}
	b.mu.Lock()
	defer b.mu.Unlock()
	rt.s.load(b)
	raw, err := json.Marshal(fn(b.result))
	if err != nil {
		return
	}
	b.result, b.dirty.result = raw, true
}

func (rt *runtime_) Warn(msg string) {
	if b := rt.r.job; b != nil {
		b.mu.Lock()
		rt.s.load(b)
		b.warnings = append(b.warnings, msg)
		b.dirty.warnings = true
		b.mu.Unlock()
	}
	rt.s.emit(rt.r, slog.LevelWarn, msg, true)
}

func (rt *runtime_) Logger() *slog.Logger { return rt.r.logger }
