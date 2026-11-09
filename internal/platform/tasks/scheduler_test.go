package tasks_test

import (
	"bytes"
	"context"
	"encoding/json"
	"errors"
	"log/slog"
	"strings"
	"sync"
	"testing"
	"time"

	"github.com/kownip/moss/internal/platform/db"
	"github.com/kownip/moss/internal/platform/tasks"
)

// The scheduler tests run real goroutines on a fake clock: time moves only
// when a test calls Advance, and tests wait for effects by polling the store.

type syncBuf struct {
	mu sync.Mutex
	b  bytes.Buffer
}

func (s *syncBuf) Write(p []byte) (int, error) {
	s.mu.Lock()
	defer s.mu.Unlock()
	return s.b.Write(p)
}

func (s *syncBuf) String() string {
	s.mu.Lock()
	defer s.mu.Unlock()
	return s.b.String()
}

type harness struct {
	*fixture
	fc    *fakeClock
	sizes tasks.LaneSizes
	// ageAfter is the aging threshold; zero means the default. Set it before run.
	ageAfter time.Duration
	plog     *syncBuf
	obs      *observed
	s        *tasks.Scheduler
	cancel   context.CancelFunc
	done     chan struct{}
}

func newHarness(t *testing.T, sizes tasks.LaneSizes, kinds ...tasks.Kind) *harness {
	t.Helper()
	f := newFixture(t)
	h := &harness{fixture: f, fc: newFakeClock(f.now), sizes: sizes, plog: &syncBuf{}, obs: &observed{}}
	h.s = h.newScheduler(kinds...)
	t.Cleanup(h.stop)
	return h
}

func (h *harness) newScheduler(kinds ...tasks.Kind) *tasks.Scheduler {
	s := tasks.New(tasks.Options{
		Store: h.store, Clock: h.fc, Sizes: func() tasks.LaneSizes { return h.sizes },
		AgeAfter: func() time.Duration { return h.ageAfter },
		Logger:   slog.New(slog.NewTextHandler(h.plog, &slog.HandlerOptions{Level: slog.LevelDebug})),
		OnStart:  h.obs.start, OnFinish: h.obs.finish,
	})
	for _, k := range kinds {
		s.Register(k)
	}
	return s
}

// run starts the scheduler's Run loop.
func (h *harness) run() {
	var ctx context.Context
	ctx, h.cancel = context.WithCancel(context.Background())
	h.done = make(chan struct{})
	go func() {
		defer close(h.done)
		if err := h.s.Run(ctx); err != nil {
			h.t.Errorf("Run: %v", err)
		}
	}()
}

func (h *harness) stop() {
	h.s.Close()
	if h.cancel != nil {
		h.cancel()
		<-h.done
	}
}

func (h *harness) waitFor(what string, cond func() bool) {
	h.t.Helper()
	deadline := time.Now().Add(5 * time.Second)
	for !cond() {
		if time.Now().After(deadline) {
			h.t.Fatalf("timed out waiting for %s", what)
		}
		time.Sleep(time.Millisecond)
	}
}

// settle lets the scheduler act on something that should not happen, so a
// following check of "nothing changed" is meaningful.
func settle() { time.Sleep(40 * time.Millisecond) }

func (h *harness) task(kind, key string) tasks.Task { return h.taskByKey(kind, key) }

func (h *harness) waitTask(what, kind, key string, cond func(tasks.Task) bool) tasks.Task {
	h.t.Helper()
	var tk tasks.Task
	h.waitFor(what, func() bool {
		var id string
		if err := h.db.QueryRow(db.Rebind(h.db, "SELECT id FROM tasks WHERE kind = ? AND key = ? ORDER BY created_at DESC"), kind, key).Scan(&id); err != nil {
			return false
		}
		var err error
		if tk, err = h.store.GetTask(h.ctx, id); err != nil {
			return false
		}
		return cond(tk)
	})
	return tk
}

func (h *harness) waitJob(what, id string, cond func(tasks.Job) bool) tasks.Job {
	h.t.Helper()
	var j tasks.Job
	h.waitFor(what, func() bool {
		var err error
		j, err = h.store.GetJob(h.ctx, id)
		return err == nil && cond(j)
	})
	return j
}

type recorder struct {
	mu   sync.Mutex
	keys []string
}

func (r *recorder) add(k string) {
	r.mu.Lock()
	r.keys = append(r.keys, k)
	r.mu.Unlock()
}

func (r *recorder) list() []string {
	r.mu.Lock()
	defer r.mu.Unlock()
	return append([]string(nil), r.keys...)
}

func (r *recorder) count() int { return len(r.list()) }

func quickKind(name string, rec *recorder, lanes ...string) tasks.Kind {
	return tasks.Kind{Name: name, Lanes: lanes, Handle: func(_ context.Context, t tasks.Task, _ tasks.Runtime) error {
		rec.add(t.Key)
		return nil
	}}
}

// gate is a handler that reports it started, then blocks until released.
type gate struct {
	started chan string
	release chan struct{}
}

func newGate() *gate { return &gate{started: make(chan string, 64), release: make(chan struct{}, 64)} }

func (g *gate) handle(ctx context.Context, t tasks.Task, _ tasks.Runtime) error {
	g.started <- t.Key
	select {
	case <-g.release:
		return nil
	case <-ctx.Done():
		return ctx.Err()
	}
}

func (g *gate) expectStart(t *testing.T, want ...string) {
	t.Helper()
	got := map[string]bool{}
	for range want {
		select {
		case k := <-g.started:
			got[k] = true
		case <-time.After(5 * time.Second):
			t.Fatalf("timed out waiting for starts %v (got %v)", want, got)
		}
	}
	for _, k := range want {
		if !got[k] {
			t.Errorf("started %v, want %v", got, want)
			return
		}
	}
}

// next waits for one start of any task and returns its key. Tasks seeded in
// one batch share a creation time, so their order is not defined.
func (g *gate) next(t *testing.T) string {
	t.Helper()
	select {
	case k := <-g.started:
		return k
	case <-time.After(5 * time.Second):
		t.Fatal("timed out waiting for a start")
	}
	return ""
}

func (g *gate) expectQuiet(t *testing.T) {
	t.Helper()
	settle()
	select {
	case k := <-g.started:
		t.Fatalf("unexpected start of %s", k)
	default:
	}
}

func nt(kind, key string) tasks.NewTask { return tasks.NewTask{Kind: kind, Key: key} }

func (h *harness) startJob(kind, key string, p tasks.Priority, seed ...tasks.NewTask) tasks.Job {
	h.t.Helper()
	j, _, err := h.s.StartJob(h.ctx, tasks.JobSpec{Kind: kind, Key: key, Priority: p}, seed...)
	if err != nil {
		h.t.Fatal(err)
	}
	return j
}

func TestOrdering(t *testing.T) {
	rec := &recorder{}
	h := newHarness(t, tasks.LaneSizes{Workers: 1}, quickKind("k", rec))
	// Created in this order, one second apart, before dispatch starts.
	for _, j := range []struct {
		key string
		p   tasks.Priority
	}{
		{"normal-a", tasks.PriorityNormal}, {"requested-a", tasks.PriorityRequested},
		{"background-a", tasks.PriorityBackground}, {"idle-a", tasks.PriorityIdle},
		{"normal-b", tasks.PriorityNormal}, {"requested-b", tasks.PriorityRequested},
	} {
		h.startJob("j", j.key, j.p, nt("k", j.key))
		h.fc.Advance(time.Second)
	}
	h.run()
	h.waitFor("six tasks", func() bool { return rec.count() == 6 })
	want := []string{"requested-a", "requested-b", "normal-a", "normal-b", "background-a", "idle-a"}
	if got := rec.list(); strings.Join(got, ",") != strings.Join(want, ",") {
		t.Errorf("order = %v, want %v", got, want)
	}
}

func TestBoostSortsFirstAtItsLevel(t *testing.T) {
	rec := &recorder{}
	h := newHarness(t, tasks.LaneSizes{Workers: 1}, quickKind("k", rec))
	h.startJob("j", "a", tasks.PriorityNormal, nt("k", "a"))
	h.fc.Advance(time.Second)
	h.startJob("j", "b", tasks.PriorityNormal, nt("k", "b"))
	// A preempted task is requeued boosted; the store sets that, the index must honour it.
	b := h.task("k", "b")
	if _, err := h.db.Exec(db.Rebind(h.db, "UPDATE tasks SET boost = 1 WHERE id = ?"), b.ID); err != nil {
		t.Fatal(err)
	}
	h.run()
	h.waitFor("two tasks", func() bool { return rec.count() == 2 })
	if got := rec.list(); got[0] != "b" {
		t.Errorf("order = %v, want the boosted task first", got)
	}
}

func TestRunAfterWaitsForTheClock(t *testing.T) {
	rec := &recorder{}
	h := newHarness(t, tasks.LaneSizes{}, quickKind("k", rec))
	h.run()
	if err := h.s.Enqueue(h.ctx, tasks.PriorityNormal,
		tasks.NewTask{Kind: "k", Key: "later", RunAfter: h.fc.Now().Add(time.Hour)}, nt("k", "now")); err != nil {
		t.Fatal(err)
	}
	h.waitFor("the immediate task", func() bool { return rec.count() == 1 })
	h.fc.Advance(59 * time.Minute)
	settle()
	if rec.count() != 1 {
		t.Fatalf("run_after task ran early: %v", rec.list())
	}
	h.fc.Advance(time.Minute)
	h.waitFor("the delayed task", func() bool { return rec.count() == 2 })
}

func TestLanesAndNoHeadOfLineBlocking(t *testing.T) {
	disk, tmdb, free := newGate(), newGate(), newGate()
	h := newHarness(t, tasks.LaneSizes{Workers: 4, Disk: 2, TMDB: 1},
		tasks.Kind{Name: "d", Lanes: []string{tasks.LaneDisk}, Handle: disk.handle},
		tasks.Kind{Name: "t", Lanes: []string{tasks.LaneTMDB}, Handle: tmdb.handle},
		tasks.Kind{Name: "f", Handle: free.handle},
	)
	h.run()
	// Oldest first: the third disk task and the second tmdb task are blocked by
	// their lanes, and the free task behind them still runs.
	for _, n := range []tasks.NewTask{nt("d", "d1"), nt("d", "d2"), nt("d", "d3"), nt("t", "t1"), nt("t", "t2"), nt("f", "f1")} {
		if err := h.s.Enqueue(h.ctx, tasks.PriorityNormal, n); err != nil {
			t.Fatal(err)
		}
		h.fc.Advance(time.Millisecond)
	}
	disk.expectStart(t, "d1", "d2")
	tmdb.expectStart(t, "t1")
	free.expectStart(t, "f1")
	disk.expectQuiet(t)
	tmdb.expectQuiet(t)

	used := map[string]int{}
	for _, l := range h.s.Lanes() {
		used[l.Name] = l.Used
	}
	if used[tasks.LaneWorkers] != 4 || used[tasks.LaneDisk] != 2 || used[tasks.LaneTMDB] != 1 {
		t.Errorf("lanes used = %v, want workers 4, disk 2, tmdb 1", used)
	}

	disk.release <- struct{}{}
	disk.expectStart(t, "d3")
	tmdb.expectQuiet(t)
	tmdb.release <- struct{}{}
	tmdb.expectStart(t, "t2")
	for i := 0; i < 3; i++ {
		disk.release <- struct{}{}
	}
	tmdb.release <- struct{}{}
	free.release <- struct{}{}
}

func TestWorkersLaneCapsEverything(t *testing.T) {
	a, b := newGate(), newGate()
	h := newHarness(t, tasks.LaneSizes{Workers: 2},
		tasks.Kind{Name: "a", Handle: a.handle}, tasks.Kind{Name: "b", Handle: b.handle})
	h.run()
	for _, n := range []tasks.NewTask{nt("a", "1"), nt("a", "2"), nt("b", "3")} {
		if err := h.s.Enqueue(h.ctx, tasks.PriorityNormal, n); err != nil {
			t.Fatal(err)
		}
		h.fc.Advance(time.Millisecond)
	}
	a.expectStart(t, "1", "2")
	b.expectQuiet(t)
	a.release <- struct{}{}
	b.expectStart(t, "3")
	a.release <- struct{}{}
	b.release <- struct{}{}
}

func TestLaneSizesChangeOnWake(t *testing.T) {
	g := newGate()
	h := newHarness(t, tasks.LaneSizes{Workers: 1}, tasks.Kind{Name: "g", Handle: g.handle})
	h.run()
	for _, k := range []string{"1", "2"} {
		if err := h.s.Enqueue(h.ctx, tasks.PriorityNormal, nt("g", k)); err != nil {
			t.Fatal(err)
		}
		h.fc.Advance(time.Millisecond)
	}
	g.expectStart(t, "1")
	g.expectQuiet(t)
	h.sizes = tasks.LaneSizes{Workers: 2} // a settings change, then a wake
	h.s.Wake()
	g.expectStart(t, "2")
	g.release <- struct{}{}
	g.release <- struct{}{}
}

func TestLaneSizesResolve(t *testing.T) {
	got := tasks.LaneSizes{}.Resolve(2)
	if got[tasks.LaneWorkers] != 4 || got[tasks.LaneDisk] != 4 || got[tasks.LaneCPU] != 1 || got[tasks.LaneTMDB] != 1 {
		t.Errorf("auto sizes for 2 procs = %v", got)
	}
	got = tasks.LaneSizes{}.Resolve(16)
	if got[tasks.LaneWorkers] != 16 || got[tasks.LaneCPU] != 8 {
		t.Errorf("auto sizes for 16 procs = %v", got)
	}
	got = tasks.LaneSizes{Workers: 3, Disk: 1, CPU: 5, TMDB: 2}.Resolve(16)
	if got[tasks.LaneWorkers] != 3 || got[tasks.LaneDisk] != 1 || got[tasks.LaneCPU] != 5 || got[tasks.LaneTMDB] != 2 {
		t.Errorf("explicit sizes = %v", got)
	}
}

type govFunc func(lane string, configured int) int

func (g govFunc) Capacity(lane string, configured int) int { return g(lane, configured) }

func TestGovernorSetsCapacity(t *testing.T) {
	g := newGate()
	f := newFixture(t)
	fc := newFakeClock(f.now)
	var mu sync.Mutex
	diskCap := 1
	s := tasks.New(tasks.Options{
		Store: f.store, Clock: fc,
		Governor: govFunc(func(lane string, configured int) int {
			mu.Lock()
			defer mu.Unlock()
			if lane == tasks.LaneDisk {
				return diskCap
			}
			return configured
		}),
	})
	s.Register(tasks.Kind{Name: "d", Lanes: []string{tasks.LaneDisk}, Handle: g.handle})
	h := &harness{fixture: f, fc: fc, s: s, plog: &syncBuf{}}
	t.Cleanup(h.stop)
	h.run()
	for _, k := range []string{"1", "2"} {
		if err := s.Enqueue(f.ctx, tasks.PriorityNormal, nt("d", k)); err != nil {
			t.Fatal(err)
		}
		fc.Advance(time.Millisecond)
	}
	g.expectStart(t, "1")
	g.expectQuiet(t)
	mu.Lock()
	diskCap = 2
	mu.Unlock()
	s.Wake()
	g.expectStart(t, "2")
	g.release <- struct{}{}
	g.release <- struct{}{}
}

// flaky always fails and records when it ran and at what priority.
type flaky struct {
	mu    sync.Mutex
	times []time.Time
	prios []tasks.Priority
	fc    *fakeClock
}

func (f *flaky) handle(_ context.Context, t tasks.Task, _ tasks.Runtime) error {
	f.mu.Lock()
	f.times = append(f.times, f.fc.Now())
	f.prios = append(f.prios, t.Priority)
	f.mu.Unlock()
	return errors.New("nope")
}

func (f *flaky) calls() int {
	f.mu.Lock()
	defer f.mu.Unlock()
	return len(f.times)
}

func TestRetriesBackoffAndIdleChain(t *testing.T) {
	fl := &flaky{}
	h := newHarness(t, tasks.LaneSizes{}, tasks.Kind{Name: "flaky", Handle: fl.handle, MaxAttempts: 3,
		Backoff: tasks.Steps(time.Minute, 10*time.Minute)})
	fl.fc = h.fc
	h.run()
	job := h.startJob("j", "x", tasks.PriorityNormal, nt("flaky", "a"))
	start := h.fc.Now()

	// Attempt 1 fails: pending again, one minute out, attempts used 1.
	tk := h.waitTask("attempt 1 failed", "flaky", "a", func(tk tasks.Task) bool {
		return fl.calls() == 1 && tk.State == tasks.TaskPending && tk.Attempts == 1
	})
	if !tk.RunAfter.Equal(start.Add(time.Minute)) {
		t.Errorf("run_after = %v, want %v", tk.RunAfter, start.Add(time.Minute))
	}
	h.fc.Advance(59 * time.Second)
	settle()
	if fl.calls() != 1 {
		t.Fatal("retried before the backoff elapsed")
	}
	h.fc.Advance(time.Second)
	t2 := h.fc.Now()
	tk = h.waitTask("attempt 2 failed", "flaky", "a", func(tk tasks.Task) bool {
		return fl.calls() == 2 && tk.State == tasks.TaskPending && tk.Attempts == 2
	})
	if !tk.RunAfter.Equal(t2.Add(10 * time.Minute)) {
		t.Errorf("run_after = %v, want %v", tk.RunAfter, t2.Add(10*time.Minute))
	}

	// Attempt 3 fails for good: failed, idle retry in a day; the job completes.
	h.fc.Advance(10 * time.Minute)
	t3 := h.fc.Now()
	tk = h.waitTask("failed", "flaky", "a", func(tk tasks.Task) bool { return fl.calls() == 3 && tk.State == tasks.TaskFailed })
	if tk.Attempts != 3 || !tk.RetryAt.Equal(t3.Add(24*time.Hour)) {
		t.Errorf("after attempts: attempts %d retry_at %v, want 3 and %v", tk.Attempts, tk.RetryAt, t3.Add(24*time.Hour))
	}
	j := h.waitJob("job completed", job.ID, func(j tasks.Job) bool { return j.State == tasks.JobCompleted })
	if j.TasksFailed != 1 {
		t.Errorf("job tasks_failed = %d, want 1", j.TasksFailed)
	}

	// The idle chain: one attempt each after 1 day, 3 days, 1 week; then it stops.
	for i, step := range []struct {
		wait time.Duration
		next time.Duration
	}{{24 * time.Hour, 72 * time.Hour}, {72 * time.Hour, 168 * time.Hour}, {168 * time.Hour, 0}} {
		h.fc.Advance(step.wait)
		now := h.fc.Now()
		tk = h.waitTask("idle retry fails", "flaky", "a", func(tk tasks.Task) bool {
			return fl.calls() == 4+i && tk.State == tasks.TaskFailed && tk.IdleRetries == i+1
		})
		if step.next == 0 {
			if !tk.RetryAt.IsZero() {
				t.Errorf("last idle retry left retry_at %v", tk.RetryAt)
			}
		} else if !tk.RetryAt.Equal(now.Add(step.next)) {
			t.Errorf("idle retry %d: retry_at %v, want %v", i+1, tk.RetryAt, now.Add(step.next))
		}
		if fl.prios[3+i] != tasks.PriorityIdle {
			t.Errorf("idle retry %d ran at %v, want idle", i+1, fl.prios[3+i])
		}
	}
	h.fc.Advance(1000 * time.Hour)
	settle()
	if fl.calls() != 6 {
		t.Errorf("calls = %d, want 6 (3 attempts, 3 idle retries) and then nothing", fl.calls())
	}
}

func TestPermanentFailsAtOnceAndKeepsIdleRetries(t *testing.T) {
	var calls int32
	var mu sync.Mutex
	h := newHarness(t, tasks.LaneSizes{}, tasks.Kind{Name: "perm", MaxAttempts: 3, Handle: func(context.Context, tasks.Task, tasks.Runtime) error {
		mu.Lock()
		calls++
		mu.Unlock()
		return tasks.Permanent(errors.New("bad file"))
	}})
	h.run()
	h.startJob("j", "x", tasks.PriorityNormal, nt("perm", "a"))
	now := h.fc.Now()
	tk := h.waitTask("failed", "perm", "a", func(tk tasks.Task) bool { return tk.State == tasks.TaskFailed })
	if tk.Attempts != 1 || tk.LastError != "bad file" || !tk.RetryAt.Equal(now.Add(24*time.Hour)) {
		t.Errorf("task = attempts %d error %q retry_at %v", tk.Attempts, tk.LastError, tk.RetryAt)
	}
	mu.Lock()
	defer mu.Unlock()
	if calls != 1 {
		t.Errorf("calls = %d, want 1", calls)
	}
}

func TestFatalToJobFailsTheJob(t *testing.T) {
	rec := &recorder{}
	h := newHarness(t, tasks.LaneSizes{Workers: 1},
		tasks.Kind{Name: "fatal", Handle: func(context.Context, tasks.Task, tasks.Runtime) error {
			return tasks.FatalToJob(errors.New("root is gone"))
		}},
		quickKind("k", rec))
	// The sibling waits an hour, so it is still pending when the other fails.
	job := h.startJob("j", "x", tasks.PriorityNormal, nt("fatal", "a"),
		tasks.NewTask{Kind: "k", Key: "b", RunAfter: h.fc.Now().Add(time.Hour)})
	h.run()
	j := h.waitJob("job failed", job.ID, func(j tasks.Job) bool { return j.State == tasks.JobFailed })
	if j.Error != "root is gone" {
		t.Errorf("job error = %q", j.Error)
	}
	settle()
	if rec.count() != 0 {
		t.Errorf("a sibling ran after the job failed: %v", rec.list())
	}
	if tk := h.task("k", "b"); tk.State != tasks.TaskCanceled {
		t.Errorf("sibling state = %s, want canceled", tk.State)
	}
}

func TestUnavailablePausesTheLane(t *testing.T) {
	var mu sync.Mutex
	var tmdbCalls []string
	rec := &recorder{}
	h := newHarness(t, tasks.LaneSizes{TMDB: 1},
		tasks.Kind{Name: "m", Lanes: []string{tasks.LaneTMDB}, Handle: func(_ context.Context, t tasks.Task, _ tasks.Runtime) error {
			mu.Lock()
			tmdbCalls = append(tmdbCalls, t.Key)
			n := len(tmdbCalls)
			mu.Unlock()
			if n == 1 {
				return tasks.Unavailable(errors.New("tmdb 503"))
			}
			return nil
		}},
		quickKind("d", rec, tasks.LaneDisk))
	h.run()
	start := h.fc.Now()
	for _, k := range []string{"a", "b"} {
		if err := h.s.Enqueue(h.ctx, tasks.PriorityNormal, nt("m", k)); err != nil {
			t.Fatal(err)
		}
		h.fc.Advance(time.Millisecond)
	}
	h.waitTask("a requeued", "m", "a", func(tk tasks.Task) bool {
		return tk.State == tasks.TaskPending && tk.Attempts == 0 && tk.LastError == ""
	})
	var paused time.Time
	h.waitFor("lane paused", func() bool {
		for _, l := range h.s.Lanes() {
			if l.Name == tasks.LaneTMDB {
				paused = l.PausedUntil
			}
		}
		return !paused.IsZero()
	})
	if want := start.Add(time.Millisecond * 2).Add(tasks.DefaultLanePause); paused.Before(start.Add(tasks.DefaultLanePause)) || paused.After(want) {
		t.Errorf("paused until %v, want about %v", paused, start.Add(tasks.DefaultLanePause))
	}

	// Other lanes keep working; the paused lane stays quiet.
	if err := h.s.Enqueue(h.ctx, tasks.PriorityNormal, nt("d", "x")); err != nil {
		t.Fatal(err)
	}
	h.waitFor("disk task", func() bool { return rec.count() == 1 })
	settle()
	mu.Lock()
	n := len(tmdbCalls)
	mu.Unlock()
	if n != 1 {
		t.Fatalf("tmdb tasks ran during the pause: %v", tmdbCalls)
	}

	h.fc.Advance(tasks.DefaultLanePause)
	h.waitFor("tmdb tasks resume", func() bool {
		mu.Lock()
		defer mu.Unlock()
		return len(tmdbCalls) == 3
	})
	mu.Lock()
	defer mu.Unlock()
	if strings.Join(tmdbCalls, ",") != "a,a,b" {
		t.Errorf("tmdb calls = %v, want a (unavailable), a, b", tmdbCalls)
	}
}

func TestPauseResumeJob(t *testing.T) {
	g := newGate()
	h := newHarness(t, tasks.LaneSizes{Workers: 1}, tasks.Kind{Name: "k", Handle: g.handle})
	job := h.startJob("j", "x", tasks.PriorityNormal, nt("k", "1"), nt("k", "2"), nt("k", "3"))
	h.run()
	g.next(t)
	if err := h.s.PauseJob(h.ctx, job.ID); err != nil {
		t.Fatal(err)
	}
	g.release <- struct{}{} // not preemptible: it finishes
	h.waitFor("task 1 done", func() bool { return h.getJob(job.ID).TasksDone == 1 })
	g.expectQuiet(t)
	if st := h.getJob(job.ID).State; st != tasks.JobPaused {
		t.Fatalf("job state = %s, want paused", st)
	}
	if err := h.s.ResumeJob(h.ctx, job.ID); err != nil {
		t.Fatal(err)
	}
	g.next(t)
	g.release <- struct{}{}
	g.next(t)
	g.release <- struct{}{}
	h.waitJob("job completed", job.ID, func(j tasks.Job) bool { return j.State == tasks.JobCompleted })
}

func TestPauseInterruptsPreemptibleAndResumesFromCheckpoint(t *testing.T) {
	started := make(chan struct{}, 4)
	var mu sync.Mutex
	var seen []string
	h := newHarness(t, tasks.LaneSizes{}, tasks.Kind{Name: "walk", Preemptible: true,
		Handle: func(ctx context.Context, tk tasks.Task, rt tasks.Runtime) error {
			mu.Lock()
			seen = append(seen, string(rt.Checkpoint()))
			first := len(seen) == 1
			mu.Unlock()
			if !first {
				return nil
			}
			rt.SaveCheckpoint(map[string]string{"dir": "b"})
			started <- struct{}{}
			<-ctx.Done()
			return ctx.Err()
		}})
	h.run()
	job := h.startJob("j", "x", tasks.PriorityNormal, nt("walk", "lib"))
	<-started
	if err := h.s.PauseJob(h.ctx, job.ID); err != nil {
		t.Fatal(err)
	}
	tk := h.waitTask("walk requeued", "walk", "lib", func(tk tasks.Task) bool { return tk.State == tasks.TaskPending })
	if tk.Attempts != 0 || string(tk.Checkpoint) != `{"dir":"b"}` {
		t.Errorf("requeued task = attempts %d checkpoint %s, want 0 and the saved one", tk.Attempts, tk.Checkpoint)
	}
	settle()
	mu.Lock()
	n := len(seen)
	mu.Unlock()
	if n != 1 {
		t.Fatalf("paused job's task ran again: %v", seen)
	}
	if err := h.s.ResumeJob(h.ctx, job.ID); err != nil {
		t.Fatal(err)
	}
	h.waitJob("job completed", job.ID, func(j tasks.Job) bool { return j.State == tasks.JobCompleted })
	mu.Lock()
	defer mu.Unlock()
	if len(seen) != 2 || seen[0] != "" || seen[1] != `{"dir":"b"}` {
		t.Errorf("checkpoints seen = %q, want [\"\" {\"dir\":\"b\"}]", seen)
	}
}

func TestCancelJobInterruptsAndCancelsPending(t *testing.T) {
	g := newGate()
	h := newHarness(t, tasks.LaneSizes{Workers: 1}, tasks.Kind{Name: "k", Handle: g.handle})
	job := h.startJob("j", "x", tasks.PriorityNormal, nt("k", "1"), nt("k", "2"), nt("k", "3"))
	h.run()
	running := g.next(t)
	if err := h.s.CancelJob(h.ctx, job.ID); err != nil {
		t.Fatal(err)
	}
	h.waitTask("running task canceled", "k", running, func(tk tasks.Task) bool { return tk.State == tasks.TaskCanceled })
	g.expectQuiet(t)
	for _, k := range []string{"1", "2", "3"} {
		if tk := h.task("k", k); tk.State != tasks.TaskCanceled {
			t.Errorf("task %s state = %s, want canceled", k, tk.State)
		}
	}
	if st := h.getJob(job.ID).State; st != tasks.JobCanceled {
		t.Errorf("job state = %s, want canceled", st)
	}
	h.waitFor("lane freed", func() bool { return len(h.s.RunningTasks()) == 0 })
}

func TestRestartRecovery(t *testing.T) {
	rec := &recorder{}
	h := newHarness(t, tasks.LaneSizes{}, quickKind("k", rec))
	// State a crash leaves behind: a running task, and a paused job.
	j1 := h.startJob("j", "one", tasks.PriorityNormal, nt("k", "a"), nt("k", "b"))
	var id string
	for _, p := range h.pending() {
		if p.Key == "a" {
			id = p.ID
		}
	}
	h.claim(id)
	j2 := h.startJob("j", "two", tasks.PriorityNormal, nt("k", "c"))
	if _, err := h.store.PauseJob(h.ctx, j2.ID); err != nil {
		t.Fatal(err)
	}

	h.run()
	h.waitFor("all three tasks", func() bool { return rec.count() == 3 })
	h.waitJob("job one completed", j1.ID, func(j tasks.Job) bool { return j.State == tasks.JobCompleted })
	j := h.waitJob("job two completed", j2.ID, func(j tasks.Job) bool { return j.State == tasks.JobCompleted })
	if j.TasksDone != 1 {
		t.Errorf("job two done = %d, want 1", j.TasksDone)
	}
}

func TestShutdownRequeuesAndResumes(t *testing.T) {
	var mu sync.Mutex
	var seen []string
	started := make(chan struct{}, 2)
	handle := func(ctx context.Context, tk tasks.Task, rt tasks.Runtime) error {
		mu.Lock()
		seen = append(seen, string(rt.Checkpoint()))
		first := len(seen) == 1
		mu.Unlock()
		if !first {
			return nil
		}
		rt.SaveCheckpoint(map[string]int{"n": 7})
		started <- struct{}{}
		<-ctx.Done()
		return ctx.Err()
	}
	h := newHarness(t, tasks.LaneSizes{}, tasks.Kind{Name: "k", Handle: handle, Preemptible: true})
	job := h.startJob("j", "x", tasks.PriorityNormal, nt("k", "a"))
	h.run()
	<-started
	h.s.Close() // no clock advance: Close itself must flush the checkpoint
	<-h.done
	tk := h.task("k", "a")
	if tk.State != tasks.TaskPending || tk.Attempts != 0 || string(tk.Checkpoint) != `{"n":7}` {
		t.Fatalf("after shutdown: state %s attempts %d checkpoint %s", tk.State, tk.Attempts, tk.Checkpoint)
	}
	if j := h.getJob(job.ID); j.State != tasks.JobRunning {
		t.Errorf("job state = %s, want running", j.State)
	}

	h2 := h.newScheduler(tasks.Kind{Name: "k", Handle: handle})
	h.s = h2
	h.run()
	h.waitJob("job completed", job.ID, func(j tasks.Job) bool { return j.State == tasks.JobCompleted })
	mu.Lock()
	defer mu.Unlock()
	if len(seen) != 2 || seen[1] != `{"n":7}` {
		t.Errorf("checkpoints seen = %q, want the second run to resume from the first", seen)
	}
}

func TestTimeoutCountsAsFailedAttempt(t *testing.T) {
	started := make(chan struct{}, 4)
	h := newHarness(t, tasks.LaneSizes{}, tasks.Kind{Name: "slow", Timeout: 5 * time.Minute, MaxAttempts: 3,
		Backoff: tasks.Steps(time.Minute), Handle: func(ctx context.Context, _ tasks.Task, _ tasks.Runtime) error {
			started <- struct{}{}
			<-ctx.Done()
			return ctx.Err()
		}})
	h.run()
	h.startJob("j", "x", tasks.PriorityNormal, nt("slow", "a"))
	<-started
	h.fc.Advance(4*time.Minute + 59*time.Second)
	settle()
	if n := len(h.s.RunningTasks()); n != 1 {
		t.Fatalf("running = %d before the timeout, want 1", n)
	}
	h.fc.Advance(time.Second)
	tk := h.waitTask("timed out", "slow", "a", func(tk tasks.Task) bool { return tk.State == tasks.TaskPending && tk.Attempts == 1 })
	if !strings.Contains(tk.LastError, "timed out") {
		t.Errorf("last_error = %q, want a timeout", tk.LastError)
	}
}

func TestNoProgressCancelsAHungTask(t *testing.T) {
	started := make(chan struct{}, 1)
	poke, ack := make(chan struct{}), make(chan struct{})
	h := newHarness(t, tasks.LaneSizes{}, tasks.Kind{Name: "walk", NoProgress: 30 * time.Minute, MaxAttempts: 1,
		Handle: func(ctx context.Context, _ tasks.Task, rt tasks.Runtime) error {
			started <- struct{}{}
			for {
				select {
				case <-poke:
					rt.Report(map[string]int{"n": 1})
					ack <- struct{}{}
				case <-ctx.Done():
					return ctx.Err()
				}
			}
		}})
	h.run()
	h.startJob("j", "x", tasks.PriorityNormal, nt("walk", "lib"))
	<-started
	h.fc.Advance(29 * time.Minute)
	poke <- struct{}{}
	<-ack
	h.fc.Advance(29 * time.Minute) // 58 minutes in, 29 since the report
	settle()
	if n := len(h.s.RunningTasks()); n != 1 {
		t.Fatalf("running = %d, want the task alive after a report", n)
	}
	h.fc.Advance(2 * time.Minute)
	tk := h.waitTask("no progress", "walk", "lib", func(tk tasks.Task) bool { return tk.State == tasks.TaskFailed })
	if !strings.Contains(tk.LastError, "no progress") {
		t.Errorf("last_error = %q, want no progress", tk.LastError)
	}
}

func TestPanicIsRecoveredAndLogged(t *testing.T) {
	var mu sync.Mutex
	calls := 0
	h := newHarness(t, tasks.LaneSizes{}, tasks.Kind{Name: "p", Backoff: tasks.Steps(time.Minute),
		Handle: func(context.Context, tasks.Task, tasks.Runtime) error {
			mu.Lock()
			calls++
			n := calls
			mu.Unlock()
			if n == 1 {
				panic("boom")
			}
			return nil
		}})
	h.run()
	job := h.startJob("j", "x", tasks.PriorityNormal, nt("p", "a"))
	tk := h.waitTask("retry after panic", "p", "a", func(tk tasks.Task) bool { return tk.State == tasks.TaskPending && tk.Attempts == 1 })
	if tk.LastError != "panic: boom" {
		t.Errorf("last_error = %q", tk.LastError)
	}
	h.fc.Advance(time.Minute)
	h.waitJob("job completed", job.ID, func(j tasks.Job) bool { return j.State == tasks.JobCompleted })

	var logs []tasks.LogLine
	h.waitFor("job log written", func() bool {
		var err error
		logs, err = h.store.JobLogs(h.ctx, job.ID, 0, 0)
		return err == nil && len(logs) > 0
	})
	var panicLine *tasks.LogLine
	for i := range logs {
		if logs[i].Message == "task panicked" {
			panicLine = &logs[i]
		}
	}
	if panicLine == nil {
		t.Fatalf("no panic line in the job log: %+v", logs)
	}
	var attrs map[string]any
	if err := json.Unmarshal(panicLine.Attrs, &attrs); err != nil {
		t.Fatal(err)
	}
	if !strings.Contains(attrs["stack"].(string), "goroutine") || attrs["kind"] != "p" || attrs["key"] != "a" || attrs["task"] != tk.ID {
		t.Errorf("panic attrs = %v", attrs)
	}
	if !strings.Contains(h.plog.String(), "task panicked") {
		t.Error("panic missing from the process log")
	}
}

func TestProgressResultWarningsAndCheckpointFlushOncePerTick(t *testing.T) {
	g := newGate()
	h := newHarness(t, tasks.LaneSizes{}, tasks.Kind{Name: "k", Handle: func(ctx context.Context, tk tasks.Task, rt tasks.Runtime) error {
		rt.Report(map[string]int{"n": 1})
		rt.Report(map[string]int{"n": 2})
		rt.SaveCheckpoint(map[string]int{"cp": 9})
		rt.SetResult(func(prev json.RawMessage) any { return map[string]int{"found": 1} })
		rt.SetResult(func(prev json.RawMessage) any {
			var m map[string]int
			_ = json.Unmarshal(prev, &m)
			m["found"]++
			return m
		})
		rt.Warn("changes feed gap")
		return g.handle(ctx, tk, rt)
	}})
	h.run()
	job := h.startJob("j", "x", tasks.PriorityNormal, nt("k", "a"))
	g.expectStart(t, "a")
	settle()
	if j := h.getJob(job.ID); j.Progress != nil || j.Result != nil || h.task("k", "a").Checkpoint != nil {
		t.Fatalf("flushed before the tick: progress %s result %s", j.Progress, j.Result)
	}
	h.waitFor("flush on a tick", func() bool {
		h.fc.Advance(time.Second)
		return h.getJob(job.ID).Progress != nil && h.task("k", "a").Checkpoint != nil
	})
	j := h.getJob(job.ID)
	if string(j.Progress) != `{"n":2}` || string(j.Result) != `{"found":2}` || string(j.Warnings) != `["changes feed gap"]` {
		t.Errorf("job = progress %s result %s warnings %s", j.Progress, j.Result, j.Warnings)
	}
	if cp := h.task("k", "a").Checkpoint; string(cp) != `{"cp":9}` {
		t.Errorf("checkpoint = %s", cp)
	}
	g.release <- struct{}{}
	h.waitJob("job completed", job.ID, func(j tasks.Job) bool { return j.State == tasks.JobCompleted })
}

func TestLiveStreamStoredLogAndProcessMirror(t *testing.T) {
	g := newGate()
	h := newHarness(t, tasks.LaneSizes{}, tasks.Kind{Name: "k", Handle: func(ctx context.Context, tk tasks.Task, rt tasks.Runtime) error {
		log := rt.Logger()
		log.Debug("deep detail", "n", 1)
		log.Info("walked", "dir", "/a")
		log.Warn("odd file")
		return g.handle(ctx, tk, rt)
	}})
	all, cancelAll := h.s.Subscribe(tasks.LogFilter{})
	defer cancelAll()
	warns, cancelWarns := h.s.Subscribe(tasks.LogFilter{MinLevel: "warn"})
	defer cancelWarns()
	other, cancelOther := h.s.Subscribe(tasks.LogFilter{Kind: "nothing"})
	defer cancelOther()
	h.run()
	job := h.startJob("j", "x", tasks.PriorityNormal, nt("k", "a"))
	g.expectStart(t, "a")
	h.waitFor("lines buffered", func() bool { return len(h.s.Recent(tasks.LogFilter{Kind: "k"})) >= 4 })

	var msgs []string
	for len(msgs) < 4 {
		select {
		case e := <-all:
			msgs = append(msgs, e.Message)
			if e.JobID != job.ID || e.Kind != "k" || e.Key != "a" {
				t.Errorf("event = %+v", e)
			}
		case <-time.After(5 * time.Second):
			t.Fatalf("live stream gave %v", msgs)
		}
	}
	if got := strings.Join(msgs, "|"); got != "task started|deep detail|walked|odd file" {
		t.Errorf("live lines = %q", got)
	}
	if e := <-warns; e.Message != "odd file" {
		t.Errorf("warn-level subscriber got %q", e.Message)
	}
	select {
	case e := <-other:
		t.Errorf("filtered subscriber got %q", e.Message)
	default:
	}
	g.release <- struct{}{}
	h.waitJob("job completed", job.ID, func(j tasks.Job) bool { return j.State == tasks.JobCompleted })
	h.waitFor("recent lines dropped", func() bool { return len(h.s.Recent(tasks.LogFilter{})) == 0 })

	// Stored: info and above only, with the duration line kept out of the job log.
	var logs []tasks.LogLine
	h.waitFor("stored log", func() bool {
		var err error
		logs, err = h.store.JobLogs(h.ctx, job.ID, 0, 0)
		return err == nil && len(logs) == 2
	})
	if logs[0].Message != "walked" || logs[0].Level != "info" || logs[1].Message != "odd file" || logs[1].Level != "warn" {
		t.Errorf("stored log = %+v", logs)
	}
	plog := h.plog.String()
	for _, want := range []string{"msg=walked", "msg=\"odd file\"", "msg=\"deep detail\"", "msg=\"task finished\"", "duration_ms=", "kind=k"} {
		if !strings.Contains(plog, want) {
			t.Errorf("process log lacks %q:\n%s", want, plog)
		}
	}
}

func TestSubscribeCancelClosesChannel(t *testing.T) {
	h := newHarness(t, tasks.LaneSizes{})
	ch, cancel := h.s.Subscribe(tasks.LogFilter{})
	cancel()
	cancel()
	if _, ok := <-ch; ok {
		t.Error("channel still open after cancel")
	}
}

func TestStartJobOnActiveJobPromotesIt(t *testing.T) {
	rec := &recorder{}
	h := newHarness(t, tasks.LaneSizes{Workers: 1}, quickKind("k", rec))
	first := h.startJob("scan", "lib", tasks.PriorityNormal, nt("k", "a"))
	again, promoted, err := h.s.StartJob(h.ctx, tasks.JobSpec{Kind: "scan", Key: "lib", Priority: tasks.PriorityRequested}, nt("k", "b"))
	if err != nil || !promoted || again.ID != first.ID {
		t.Fatalf("second start = %v promoted %v err %v, want the first job", again.ID, promoted, err)
	}
	if again.Priority != tasks.PriorityRequested || again.TasksTotal != 2 {
		t.Errorf("job = priority %s total %d, want requested and 2", again.Priority, again.TasksTotal)
	}
	for k, p := range h.pending() {
		if p.Priority != tasks.PriorityRequested {
			t.Errorf("%s pending at %s, want requested", k, p.Priority)
		}
	}
	// A different, lower start never lowers it.
	_, _, err = h.s.StartJob(h.ctx, tasks.JobSpec{Kind: "scan", Key: "lib", Priority: tasks.PriorityBackground})
	if err != nil {
		t.Fatal(err)
	}
	if p := h.getJob(first.ID).Priority; p != tasks.PriorityRequested {
		t.Errorf("priority after a lower start = %s", p)
	}
	h.run()
	h.waitJob("completed", first.ID, func(j tasks.Job) bool { return j.State == tasks.JobCompleted })
}

func TestRetryTaskRunsAtRequested(t *testing.T) {
	var mu sync.Mutex
	var prios []tasks.Priority
	fail := true
	h := newHarness(t, tasks.LaneSizes{}, tasks.Kind{Name: "k", MaxAttempts: 1, Handle: func(_ context.Context, tk tasks.Task, _ tasks.Runtime) error {
		mu.Lock()
		defer mu.Unlock()
		prios = append(prios, tk.Priority)
		if fail {
			return errors.New("first")
		}
		return nil
	}})
	h.run()
	h.startJob("j", "x", tasks.PriorityBackground, nt("k", "a"))
	tk := h.waitTask("failed", "k", "a", func(tk tasks.Task) bool { return tk.State == tasks.TaskFailed })
	mu.Lock()
	fail = false
	mu.Unlock()
	if err := h.s.RetryTask(h.ctx, tk.ID); err != nil {
		t.Fatal(err)
	}
	h.waitFor("second run", func() bool {
		mu.Lock()
		defer mu.Unlock()
		return len(prios) == 2
	})
	mu.Lock()
	defer mu.Unlock()
	if prios[0] != tasks.PriorityBackground || prios[1] != tasks.PriorityRequested {
		t.Errorf("priorities = %v, want background then requested", prios)
	}
}

func TestEnqueueFromHandlerJoinsTheJob(t *testing.T) {
	rec := &recorder{}
	h := newHarness(t, tasks.LaneSizes{}, quickKind("child", rec),
		tasks.Kind{Name: "parent", Handle: func(ctx context.Context, _ tasks.Task, rt tasks.Runtime) error {
			if err := rt.Enqueue(ctx, nt("child", "c1"), nt("child", "c2")); err != nil {
				return err
			}
			return rt.EnqueueInto(ctx, tasks.JobSpec{Kind: "other", Key: "y", Priority: tasks.PriorityBackground}, nt("child", "c3"))
		}})
	h.run()
	job := h.startJob("j", "x", tasks.PriorityNormal, nt("parent", "p"))
	h.waitJob("job completed", job.ID, func(j tasks.Job) bool { return j.State == tasks.JobCompleted })
	h.waitFor("children", func() bool { return rec.count() == 3 })
	if j := h.getJob(job.ID); j.TasksTotal != 3 || j.TasksDone != 3 {
		t.Errorf("job counters = total %d done %d, want 3 and 3", j.TasksTotal, j.TasksDone)
	}
}

func TestUnknownKindIsRefused(t *testing.T) {
	h := newHarness(t, tasks.LaneSizes{})
	if err := h.s.Enqueue(h.ctx, tasks.PriorityNormal, nt("nope", "a")); err == nil {
		t.Error("enqueue of an unregistered kind succeeded")
	}
	if _, _, err := h.s.StartJob(h.ctx, tasks.JobSpec{Kind: "j", Key: "x", Priority: tasks.PriorityNormal}, nt("nope", "a")); err == nil {
		t.Error("start with an unregistered kind succeeded")
	}
}

func TestStartJobWithNoTasksCompletesAtOnce(t *testing.T) {
	h := newHarness(t, tasks.LaneSizes{Workers: 1}, quickKind("k", &recorder{}))
	j, promoted, err := h.s.StartJob(h.ctx, tasks.JobSpec{Kind: "metadata", Key: "empty-lib", Priority: tasks.PriorityRequested})
	if err != nil || promoted {
		t.Fatalf("start = promoted %v err %v", promoted, err)
	}
	if j.State != tasks.JobCompleted || j.FinishedAt.IsZero() || j.TasksTotal != 0 {
		t.Errorf("empty job = %+v, want completed with a finish time", j)
	}
	// The (kind, key) slot is free again.
	again, promoted, err := h.s.StartJob(h.ctx, tasks.JobSpec{Kind: "metadata", Key: "empty-lib", Priority: tasks.PriorityRequested}, nt("k", "a"))
	if err != nil || promoted || again.ID == j.ID {
		t.Errorf("start after an empty job = %v promoted %v err %v, want a new job", again.ID, promoted, err)
	}
}
