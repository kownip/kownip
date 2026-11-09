package tasks

import (
	"context"
	"errors"
	"fmt"
	"io"
	"log/slog"
	"runtime"
	"sort"
	"strings"
	"sync"
	"time"
)

// DefaultLanePause is how long a kind's lanes pause after Unavailable.
const DefaultLanePause = 3 * time.Minute

// JobSpec describes a job to start; see StartJob.
type JobSpec = NewJob

// DefaultAgeAfter is how long a background task waits before it counts as
// normal, when Options.AgeAfter gives none.
const DefaultAgeAfter = 6 * time.Hour

// Options configures a Scheduler. Only Store is required.
type Options struct {
	Store *Store
	// Clock defaults to the real clock. New sets the store's clock to it, so
	// timestamps and timers agree.
	Clock Clock
	// Governor defaults to StaticGovernor.
	Governor Governor
	// Sizes returns the configured lane sizes. It is read at every dispatch
	// round, so a settings change takes effect on the next Wake. Nil means all
	// auto.
	Sizes func() LaneSizes
	// AgeAfter returns how long a background task may wait, from when it became
	// eligible, before it is ordered as normal (Q10). It is read when picking,
	// so a settings change applies on the next Wake. Nil, or a value of zero
	// or less, means DefaultAgeAfter.
	AgeAfter func() time.Duration
	// Logger is the process log that task lines are mirrored to; nil discards.
	Logger *slog.Logger
	// LogEntries caps the stored lines per job; 0 means DefaultLogEntries.
	LogEntries int
	// FlushInterval is how often progress, checkpoints and log lines are
	// written; 0 means one second.
	FlushInterval time.Duration
	// LanePause overrides DefaultLanePause.
	LanePause time.Duration
	// OnStart is called when a task is claimed, with how long it waited since it
	// became eligible; OnFinish when an attempt ends, with its outcome (one of
	// the Outcome constants). Both run on the dispatcher or a worker goroutine,
	// so they must be quick and must not call back into the scheduler.
	OnStart  func(kind string, wait time.Duration)
	OnFinish func(kind, outcome string, took time.Duration)
}

// Scheduler dispatches tasks from the store to handlers. Register kinds, then
// call Run; StartJob, Enqueue and the job controls work once Run has started
// (they are safe to call before, too: dispatch begins at Run).
type Scheduler struct {
	store      *Store
	clock      Clock
	gov        Governor
	sizes      func() LaneSizes
	ageAfter   func() time.Duration
	log        *slog.Logger
	logEntries int
	flushEvery time.Duration
	lanePause  time.Duration
	onStart    func(kind string, wait time.Duration)
	onFinish   func(kind, outcome string, took time.Duration)

	bg     context.Context // lives until Close has drained the workers
	bgStop context.CancelFunc

	mu        sync.Mutex // guards everything below, held across a claim
	kinds     map[string]*Kind
	ix        *index
	used      map[string]int
	laneUntil map[string]time.Time
	// expedite lists preemptors a freed slot was made for; the next pick takes
	// them before anything else (see preempt.go).
	expedite  []string
	running   map[string]*run
	nextRetry time.Time
	haveRetry bool
	started   bool // Run was called: no more Register
	looping   bool // the dispatcher and flusher goroutines were started
	closing   bool

	wake chan struct{}
	wg   sync.WaitGroup // running tasks

	jmu  sync.Mutex // guards jobs
	jobs map[string]*jobBuf

	logs *logHub

	closeOnce  sync.Once
	stopLoop   chan struct{}
	loopExited chan struct{}
	flushStop  chan struct{}
	flushDone  chan struct{}
}

// New returns a Scheduler.
func New(o Options) *Scheduler {
	s := &Scheduler{
		store: o.Store, clock: o.Clock, gov: o.Governor, sizes: o.Sizes, ageAfter: o.AgeAfter, log: o.Logger,
		logEntries: o.LogEntries, flushEvery: o.FlushInterval, lanePause: o.LanePause,
		onStart: o.OnStart, onFinish: o.OnFinish,
		kinds: map[string]*Kind{}, used: map[string]int{}, laneUntil: map[string]time.Time{},
		running: map[string]*run{}, jobs: map[string]*jobBuf{},
		wake:     make(chan struct{}, 1),
		stopLoop: make(chan struct{}), loopExited: make(chan struct{}),
		flushStop: make(chan struct{}), flushDone: make(chan struct{}),
	}
	if s.clock == nil {
		s.clock = realClock{}
	}
	if s.gov == nil {
		s.gov = StaticGovernor{}
	}
	if s.sizes == nil {
		s.sizes = func() LaneSizes { return LaneSizes{} }
	}
	if inner := s.ageAfter; inner == nil {
		s.ageAfter = func() time.Duration { return DefaultAgeAfter }
	} else {
		s.ageAfter = func() time.Duration {
			if d := inner(); d > 0 {
				return d
			}
			return DefaultAgeAfter
		}
	}
	if s.log == nil {
		s.log = slog.New(slog.NewTextHandler(io.Discard, nil))
	}
	if s.logEntries <= 0 {
		s.logEntries = DefaultLogEntries
	}
	if s.flushEvery <= 0 {
		s.flushEvery = time.Second
	}
	if s.lanePause <= 0 {
		s.lanePause = DefaultLanePause
	}
	s.store.SetClock(s.clock.Now)
	s.bg, s.bgStop = context.WithCancel(context.Background())
	s.ix = newIndex(s.lanesOf, s.ageAfter)
	s.logs = newLogHub(s.logEntries)
	return s
}

// Store returns the scheduler's store, for reads (job lists, logs, tasks).
func (s *Scheduler) Store() *Store { return s.store }

// Register adds a kind. It panics on a missing name or handler, a duplicate,
// or a call after Run: all programming errors.
func (s *Scheduler) Register(k Kind) {
	if k.Name == "" || k.Handle == nil {
		panic("tasks: kind needs a name and a handler")
	}
	s.mu.Lock()
	defer s.mu.Unlock()
	if s.started {
		panic("tasks: Register after Run")
	}
	if _, dup := s.kinds[k.Name]; dup {
		panic("tasks: kind registered twice: " + k.Name)
	}
	s.kinds[k.Name] = &k
}

// laneSet is a kind's lanes: workers, its own, or a private one. Called with
// mu held (the index calls it).
func (s *Scheduler) lanesOf(kind string) ([]string, bool) {
	k := s.kinds[kind]
	if k == nil {
		return nil, false
	}
	lanes := []string{LaneWorkers}
	for _, l := range k.Lanes {
		if l != LaneWorkers {
			lanes = append(lanes, l)
		}
	}
	sort.Strings(lanes[1:])
	if len(lanes) == 1 {
		lanes = append(lanes, "kind:"+kind)
	}
	return lanes, true
}

// Wake asks the dispatcher to run a round now. Call it after a settings
// change or when the governor's answer changed.
func (s *Scheduler) Wake() {
	select {
	case s.wake <- struct{}{}:
	default:
	}
}

// Run recovers from the last run (running tasks back to pending, paused jobs
// resumed), loads the index and dispatches until ctx ends or Close is called,
// then closes. It can be called once.
func (s *Scheduler) Run(ctx context.Context) error {
	s.mu.Lock()
	if s.started || s.closing {
		s.mu.Unlock()
		return errors.New("tasks: scheduler already started or closed")
	}
	s.started = true
	s.mu.Unlock()
	rec, err := s.store.Recover(ctx)
	if err != nil {
		return err
	}
	pending, err := s.store.ListPending(ctx)
	if err != nil {
		return err
	}
	next, haveNext, err := s.store.NextRetry(ctx)
	if err != nil {
		return err
	}
	s.mu.Lock()
	now := s.clock.Now()
	skipped := 0
	for _, p := range pending {
		if !s.ix.add(p, now) {
			skipped++
		}
	}
	s.nextRetry, s.haveRetry = next, haveNext
	if s.closing {
		s.mu.Unlock()
		return nil
	}
	s.looping = true
	s.mu.Unlock()
	s.log.Info("tasks: scheduler started", "pending", len(pending)-skipped, "unknown_kind", skipped,
		"requeued", rec.Requeued, "resumed", rec.Resumed)

	go s.flushLoop()
	loopCtx, stop := context.WithCancel(ctx)
	go func() {
		select {
		case <-s.stopLoop:
			stop()
		case <-loopCtx.Done():
		}
	}()
	s.loop(loopCtx)
	stop()
	s.Close()
	return nil
}

// Close stops dispatching, interrupts running tasks so they return to
// pending, waits for them, and flushes buffered progress and logs. It is safe
// to call more than once and from Run's own shutdown.
func (s *Scheduler) Close() {
	s.closeOnce.Do(func() {
		s.mu.Lock()
		s.closing = true
		looping := s.looping
		s.mu.Unlock()
		close(s.stopLoop)
		if looping {
			<-s.loopExited
		}
		s.mu.Lock()
		for _, r := range s.running {
			r.cancel(errShutdown)
		}
		s.mu.Unlock()
		s.wg.Wait()
		if looping {
			close(s.flushStop)
			<-s.flushDone
		}
		s.flush()
		s.bgStop()
	})
}

func (s *Scheduler) loop(ctx context.Context) {
	defer close(s.loopExited)
	var stop func() bool
	for {
		next, ok := s.round(ctx)
		if stop != nil {
			stop()
			stop = nil
		}
		if ok {
			stop = s.clock.At(next, s.Wake)
		}
		select {
		case <-ctx.Done():
			if stop != nil {
				stop()
			}
			return
		case <-s.wake:
		}
	}
}

// round starts every task it can, and returns when the dispatcher should wake
// next on its own (a run_after, a lane pause ending, a retry coming due).
func (s *Scheduler) round(ctx context.Context) (time.Time, bool) {
	s.dueRetries(ctx)

	s.mu.Lock()
	defer s.mu.Unlock()
	for !s.closing && ctx.Err() == nil {
		now := s.clock.Now()
		s.ix.promoteDue(now)
		caps := s.capacities()
		s.pruneExpedite()
		e := s.ix.pick(now, s.expedite, func(lanes []string) bool { return s.room(lanes, caps, now) })
		if e == nil {
			break
		}
		s.unexpedite(e.ID)
		for _, l := range e.lanes {
			s.used[l]++
		}
		task, ok, err := s.store.Claim(ctx, e.ID)
		if err != nil || !ok {
			s.unuse(e.lanes)
			switch {
			case err != nil:
				if ctx.Err() == nil {
					s.log.Error("tasks: claim", "task", e.ID, "err", err)
				}
				s.ix.add(e.PendingTask, now)
				s.clock.At(now.Add(5*time.Second), s.Wake)
				return s.nextWake(now)
			case s.ix.paused[e.JobID]:
				s.ix.add(e.PendingTask, now) // paused between pick and claim: hold it
			}
			continue // otherwise a stale entry: the task is no longer pending
		}
		if s.onStart != nil {
			s.onStart(task.Kind, max(now.Sub(e.since), 0))
		}
		s.start(e, task)
	}
	return s.nextWake(s.clock.Now())
}

func (s *Scheduler) capacities() map[string]int {
	configured := s.sizes().Resolve(runtime.GOMAXPROCS(0))
	caps := make(map[string]int, len(configured))
	for lane, n := range configured {
		caps[lane] = s.gov.Capacity(lane, n)
	}
	return caps
}

// room reports whether every lane has a free slot and none is paused.
func (s *Scheduler) room(lanes []string, caps map[string]int, now time.Time) bool {
	for _, l := range lanes {
		if until, ok := s.laneUntil[l]; ok && until.After(now) {
			return false
		}
		if c, ok := caps[l]; ok && s.used[l] >= c {
			return false
		}
	}
	return true
}

func (s *Scheduler) unuse(lanes []string) {
	for _, l := range lanes {
		if s.used[l]--; s.used[l] <= 0 {
			delete(s.used, l)
		}
	}
}

func (s *Scheduler) nextWake(now time.Time) (time.Time, bool) {
	next, ok := s.ix.nextDue()
	consider := func(t time.Time) {
		if !ok || t.Before(next) {
			next, ok = t, true
		}
	}
	for l, until := range s.laneUntil {
		if !until.After(now) {
			delete(s.laneUntil, l)
			continue
		}
		consider(until)
	}
	if s.haveRetry {
		consider(s.nextRetry)
	}
	return next, ok
}

// dueRetries requeues failed tasks whose retry_at has passed, at idle.
func (s *Scheduler) dueRetries(ctx context.Context) {
	s.mu.Lock()
	due := s.haveRetry && !s.nextRetry.After(s.clock.Now())
	s.mu.Unlock()
	if !due {
		return
	}
	for ctx.Err() == nil {
		list, err := s.store.DueRetries(ctx, 100)
		if err != nil {
			s.log.Error("tasks: due retries", "err", err)
			return
		}
		if len(list) == 0 {
			break
		}
		for _, t := range list {
			requeued, err := s.store.RetryFailed(ctx, t.ID, PriorityIdle, true)
			switch {
			case errors.Is(err, ErrJobInactive):
				err = s.store.StopRetry(ctx, t.ID)
			case errors.Is(err, ErrNotFailed), errors.Is(err, ErrNotFound):
				err = nil
			}
			if err != nil {
				s.log.Error("tasks: idle retry", "task", t.ID, "err", err)
				return
			}
			if requeued {
				s.reindex(t.ID)
			}
		}
	}
	next, ok, err := s.store.NextRetry(ctx)
	if err != nil {
		s.log.Error("tasks: next retry", "err", err)
		return
	}
	s.mu.Lock()
	s.nextRetry, s.haveRetry = next, ok
	s.mu.Unlock()
}

func pendingFrom(t Task) PendingTask {
	return PendingTask{ID: t.ID, JobID: t.JobID, Kind: t.Kind, Key: t.Key, Priority: t.Priority,
		Boost: t.Boost, RunAfter: t.RunAfter, CreatedAt: t.CreatedAt}
}

// reindex reads a task that went (back) to pending (a retry, a requeue after
// an interruption) and puts it in the index. It never checks preemption: only
// new work does, and a requeued preempted task must not preempt in turn.
func (s *Scheduler) reindex(id string) {
	t, err := s.store.GetTask(s.bg, id)
	if err != nil || t.State != TaskPending {
		return
	}
	s.mu.Lock()
	s.ix.add(pendingFrom(t), s.clock.Now())
	s.mu.Unlock()
	s.Wake()
}

// indexPending adds tasks that were enqueued, retried by a person or moved up
// by dedup, and checks whether a requested one should preempt.
func (s *Scheduler) indexPending(ps ...PendingTask) {
	s.mu.Lock()
	now := s.clock.Now()
	for _, p := range ps {
		s.ix.add(p, now)
	}
	s.afterAdd(ps)
	s.mu.Unlock()
	s.Wake()
}

// prepare checks the kinds of new tasks and applies each kind's SkipIfFailed.
func (s *Scheduler) prepare(tasks []NewTask) ([]NewTask, error) {
	s.mu.Lock()
	defer s.mu.Unlock()
	out := make([]NewTask, len(tasks))
	for i, nt := range tasks {
		k := s.kinds[nt.Kind]
		if k == nil {
			return nil, fmt.Errorf("tasks: unknown kind %q", nt.Kind)
		}
		nt.SkipIfFailed = k.SkipIfFailed
		out[i] = nt
	}
	return out, nil
}

// StartJob starts a job with seed tasks. If a job with the same kind and key
// is active, none is created: that job is raised to spec.Priority (it never
// goes down), the seed joins it, and promoted is true. Callers that mean "a
// person asked" pass PriorityRequested (Q12).
func (s *Scheduler) StartJob(ctx context.Context, spec JobSpec, seed ...NewTask) (job Job, promoted bool, err error) {
	seed, err = s.prepare(seed)
	if err != nil {
		return Job{}, false, err
	}
	var res EnqueueResult
	for {
		job, res, err = s.store.InsertJob(ctx, spec, seed...)
		if !errors.Is(err, ErrJobActive) {
			break
		}
		if err = s.Promote(ctx, job.ID, spec.Priority); errors.Is(err, ErrJobInactive) {
			continue
		} else if err != nil {
			return Job{}, false, err
		}
		if err = s.enqueueJob(ctx, job.ID, seed); errors.Is(err, ErrJobInactive) {
			continue
		} else if err != nil {
			return Job{}, false, err
		}
		job, err = s.store.GetJob(ctx, job.ID)
		return job, true, err
	}
	if err != nil {
		return Job{}, false, err
	}
	s.indexPending(res.Pending...)
	if len(seed) == 0 {
		if err := s.store.CompleteEmpty(ctx, job.ID); err != nil {
			return Job{}, false, err
		}
		job, err = s.store.GetJob(ctx, job.ID)
		if err != nil {
			return Job{}, false, err
		}
	}
	return job, false, nil
}

// Enqueue adds standalone tasks at priority p (a per-title refresh).
func (s *Scheduler) Enqueue(ctx context.Context, p Priority, tasks ...NewTask) error {
	tasks, err := s.prepare(tasks)
	if err != nil {
		return err
	}
	res, err := s.store.EnqueueStandalone(ctx, p, tasks...)
	if err != nil {
		return err
	}
	s.indexPending(res.Pending...)
	return nil
}

func (s *Scheduler) enqueueJob(ctx context.Context, jobID string, tasks []NewTask) error {
	if len(tasks) == 0 {
		return nil
	}
	res, err := s.store.Enqueue(ctx, jobID, tasks...)
	if err != nil {
		return err
	}
	s.indexPending(res.Pending...)
	return nil
}

// Promote raises a job and its pending tasks to p; it never lowers anything.
func (s *Scheduler) Promote(ctx context.Context, jobID string, p Priority) error {
	changed, err := s.store.PromoteJob(ctx, jobID, p)
	if err != nil || !changed {
		return err
	}
	s.mu.Lock()
	now := s.clock.Now()
	raised := s.ix.raiseJob(jobID, p, now)
	for _, r := range s.running { // a running task is at its job's level too
		if r.task.JobID == jobID && r.level < p {
			r.level = p
		}
	}
	s.afterAdd(raised)
	s.mu.Unlock()
	s.Wake()
	return nil
}

// PauseJob stops dispatching a job's pending tasks. Running preemptible tasks
// are interrupted and requeued; others finish. Pause does not survive a restart.
func (s *Scheduler) PauseJob(ctx context.Context, id string) error {
	s.mu.Lock()
	wasPaused := s.ix.paused[id]
	s.ix.hold(id, s.clock.Now())
	s.mu.Unlock()
	if _, err := s.store.PauseJob(ctx, id); err != nil {
		if !wasPaused {
			s.mu.Lock()
			s.ix.release(id, s.clock.Now())
			s.mu.Unlock()
			s.Wake()
		}
		return err
	}
	s.mu.Lock()
	for _, r := range s.running {
		if r.task.JobID == id && r.kind.Preemptible {
			r.cancel(errPaused)
		}
	}
	s.mu.Unlock()
	return nil
}

// ResumeJob makes a paused job's tasks eligible again.
func (s *Scheduler) ResumeJob(ctx context.Context, id string) error {
	if _, err := s.store.ResumeJob(ctx, id); err != nil {
		return err
	}
	s.mu.Lock()
	s.ix.release(id, s.clock.Now())
	s.mu.Unlock()
	s.Wake()
	return nil
}

// CancelJob cancels a job: pending tasks are canceled, running ones
// interrupted (they end canceled).
func (s *Scheduler) CancelJob(ctx context.Context, id string) error {
	c, err := s.store.CancelJob(ctx, id)
	if err != nil {
		return err
	}
	s.mu.Lock()
	s.ix.removeJob(id)
	s.interrupt(c.Running, errCanceled)
	s.mu.Unlock()
	s.Wake()
	return nil
}

// interrupt cancels running tasks with cause; mu is held.
func (s *Scheduler) interrupt(ids []string, cause error) {
	for _, id := range ids {
		if r := s.running[id]; r != nil {
			r.cancel(cause)
		}
	}
}

// RetryTask requeues a failed task at requested with its attempts reset. A
// task superseded by a newer one with the same key is left alone (nil).
func (s *Scheduler) RetryTask(ctx context.Context, id string) error {
	requeued, err := s.store.RetryFailed(ctx, id, PriorityRequested, false)
	if err != nil || !requeued {
		return err
	}
	t, err := s.store.GetTask(ctx, id)
	if err != nil {
		return err
	}
	s.indexPending(pendingFrom(t))
	return nil
}

// LaneStat is a lane's use. Capacity is what the governor allows now.
type LaneStat struct {
	Name        string
	Used        int
	Capacity    int
	PausedUntil time.Time // zero unless the lane is paused
}

// Lanes reports the sized lanes, for metrics and the admin queue view.
func (s *Scheduler) Lanes() []LaneStat {
	s.mu.Lock()
	defer s.mu.Unlock()
	now := s.clock.Now()
	var out []LaneStat
	for lane, c := range s.capacities() {
		st := LaneStat{Name: lane, Used: s.used[lane], Capacity: c}
		if until := s.laneUntil[lane]; until.After(now) {
			st.PausedUntil = until
		}
		out = append(out, st)
	}
	sort.Slice(out, func(i, j int) bool { return out[i].Name < out[j].Name })
	return out
}

// RunningTask is a task a worker holds.
type RunningTask struct {
	ID, JobID, Kind, Key string
	Priority             Priority
	StartedAt            time.Time
	Lanes                []string
}

// RunningTasks lists the running tasks, oldest first.
func (s *Scheduler) RunningTasks() []RunningTask {
	s.mu.Lock()
	defer s.mu.Unlock()
	out := make([]RunningTask, 0, len(s.running))
	for _, r := range s.running {
		out = append(out, RunningTask{ID: r.task.ID, JobID: r.task.JobID, Kind: r.task.Kind, Key: r.task.Key,
			Priority: r.level, StartedAt: r.started, Lanes: r.lanes})
	}
	sort.Slice(out, func(i, j int) bool {
		if !out[i].StartedAt.Equal(out[j].StartedAt) {
			return out[i].StartedAt.Before(out[j].StartedAt)
		}
		return strings.Compare(out[i].ID, out[j].ID) < 0
	})
	return out
}
