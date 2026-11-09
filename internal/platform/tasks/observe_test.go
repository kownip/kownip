package tasks_test

import (
	"context"
	"errors"
	"sync"
	"testing"
	"time"

	"github.com/kownip/moss/internal/platform/tasks"
)

// observed records the scheduler's OnStart and OnFinish calls.
type observed struct {
	mu       sync.Mutex
	starts   []time.Duration
	finishes []string // kind:outcome
}

func (o *observed) start(_ string, wait time.Duration) {
	o.mu.Lock()
	defer o.mu.Unlock()
	o.starts = append(o.starts, wait)
}

func (o *observed) finish(kind, outcome string, _ time.Duration) {
	o.mu.Lock()
	defer o.mu.Unlock()
	o.finishes = append(o.finishes, kind+":"+outcome)
}

func (o *observed) snapshot() ([]time.Duration, []string) {
	o.mu.Lock()
	defer o.mu.Unlock()
	return append([]time.Duration(nil), o.starts...), append([]string(nil), o.finishes...)
}

func (o *observed) count(want string) int {
	_, f := o.snapshot()
	n := 0
	for _, got := range f {
		if got == want {
			n++
		}
	}
	return n
}

func TestObserverSeesQueueWaitAndEveryOutcome(t *testing.T) {
	failing := tasks.Kind{Name: "bad", MaxAttempts: 2, Backoff: tasks.Steps(time.Minute),
		Handle: func(context.Context, tasks.Task, tasks.Runtime) error { return errors.New("boom") }}
	perm := tasks.Kind{Name: "perm", Handle: func(context.Context, tasks.Task, tasks.Runtime) error {
		return tasks.Permanent(errors.New("never"))
	}}
	rec := &recorder{}
	h := newHarness(t, tasks.LaneSizes{Workers: 1}, failing, perm, quickKind("ok", rec))
	// The task waits 90 seconds on the fake clock before a worker is free.
	if err := h.s.Enqueue(h.ctx, tasks.PriorityNormal, nt("ok", "a")); err != nil {
		t.Fatal(err)
	}
	h.fc.Advance(90 * time.Second)
	h.run()
	h.waitFor("the task to succeed", func() bool { return h.obs.count("ok:succeeded") == 1 })
	starts, _ := h.obs.snapshot()
	if len(starts) != 1 || starts[0] != 90*time.Second {
		t.Errorf("queue wait = %v, want [1m30s]", starts)
	}

	// Two attempts: the first is retried, the second is out of attempts.
	if err := h.s.Enqueue(h.ctx, tasks.PriorityNormal, nt("bad", "b")); err != nil {
		t.Fatal(err)
	}
	h.waitFor("the retry", func() bool { return h.obs.count("bad:retried") == 1 })
	h.fc.Advance(time.Minute)
	h.waitFor("the failure", func() bool { return h.obs.count("bad:failed") == 1 })

	if err := h.s.Enqueue(h.ctx, tasks.PriorityNormal, nt("perm", "c")); err != nil {
		t.Fatal(err)
	}
	h.waitFor("the permanent failure", func() bool { return h.obs.count("perm:failed") == 1 })
}

func TestObserverSeesCancelAndInterruption(t *testing.T) {
	g := newGate()
	h := newHarness(t, tasks.LaneSizes{Workers: 2}, tasks.Kind{Name: "g", Handle: g.handle, Preemptible: true})
	h.run()
	cancelMe := h.startJob("j", "cancel", tasks.PriorityNormal, nt("g", "c"))
	g.expectStart(t, "c")
	if err := h.s.CancelJob(h.ctx, cancelMe.ID); err != nil {
		t.Fatal(err)
	}
	h.waitFor("the canceled outcome", func() bool { return h.obs.count("g:canceled") == 1 })

	pauseMe := h.startJob("j", "pause", tasks.PriorityNormal, nt("g", "p"))
	g.expectStart(t, "p")
	if err := h.s.PauseJob(h.ctx, pauseMe.ID); err != nil {
		t.Fatal(err)
	}
	h.waitFor("the interrupted outcome", func() bool { return h.obs.count("g:interrupted") == 1 })
}

func TestQueueCountsPendingByPriorityAndRunning(t *testing.T) {
	g := newGate()
	h := newHarness(t, tasks.LaneSizes{Workers: 1}, tasks.Kind{Name: "g", Handle: g.handle})
	h.run()
	h.startJob("j", "run", tasks.PriorityNormal, nt("g", "1"))
	g.expectStart(t, "1")
	h.startJob("j", "wait-req", tasks.PriorityRequested, nt("g", "2"))
	h.startJob("j", "wait-idle", tasks.PriorityIdle, nt("g", "3"))
	h.startJob("j", "wait-idle2", tasks.PriorityIdle, nt("g", "4"))
	h.waitFor("the queue to fill", func() bool { return h.s.Queue().Pending[tasks.PriorityIdle] == 2 })

	q := h.s.Queue()
	if q.Running != 1 || q.Pending[tasks.PriorityRequested] != 1 || q.Pending[tasks.PriorityNormal] != 0 {
		t.Errorf("queue = %+v, want 1 running, 1 requested pending, 2 idle", q)
	}
	if len(q.Lanes) == 0 || q.Lanes[0].Used < 0 {
		t.Errorf("lanes = %+v", q.Lanes)
	}
	for i := 0; i < 4; i++ {
		g.release <- struct{}{}
	}
}

func TestPausedJobsTasksAreNotCountedAsPending(t *testing.T) {
	g := newGate()
	h := newHarness(t, tasks.LaneSizes{Workers: 1}, tasks.Kind{Name: "g", Handle: g.handle})
	h.run()
	h.startJob("j", "run", tasks.PriorityNormal, nt("g", "1"))
	g.expectStart(t, "1")
	waiting := h.startJob("j", "w", tasks.PriorityNormal, nt("g", "2"))
	h.waitFor("a pending task", func() bool { return h.s.Queue().Pending[tasks.PriorityNormal] == 1 })
	if err := h.s.PauseJob(h.ctx, waiting.ID); err != nil {
		t.Fatal(err)
	}
	if got := h.s.Queue().Pending[tasks.PriorityNormal]; got != 0 {
		t.Errorf("pending normal = %d after pausing its job, want 0", got)
	}
	g.release <- struct{}{}
}

func TestDescribeReportsAttemptBudgetAndAging(t *testing.T) {
	g := newGate()
	h := newHarness(t, tasks.LaneSizes{Workers: 1}, tasks.Kind{Name: "g", Handle: g.handle, MaxAttempts: 5})
	h.ageAfter = time.Hour
	h.run()
	h.startJob("j", "run", tasks.PriorityNormal, nt("g", "1"))
	g.expectStart(t, "1")
	h.startJob("j", "bg", tasks.PriorityBackground, nt("g", "2"))
	tk := h.waitTask("the background task", "g", "2", func(tasks.Task) bool { return true })

	info, err := h.s.Describe(h.ctx, tk.ID)
	if err != nil {
		t.Fatal(err)
	}
	if info.MaxAttempts != 5 || info.Aged || info.Priority != tasks.PriorityBackground {
		t.Errorf("info = %+v, want 5 attempts, not aged, background", info)
	}
	h.fc.Advance(2 * time.Hour)
	info, err = h.s.Describe(h.ctx, tk.ID)
	if err != nil {
		t.Fatal(err)
	}
	if !info.Aged || info.Priority != tasks.PriorityBackground {
		t.Errorf("info = %+v, want aged with the stored priority unchanged", info)
	}
	if _, err := h.s.Describe(h.ctx, "no-such-task"); !errors.Is(err, tasks.ErrNotFound) {
		t.Errorf("unknown task error = %v, want ErrNotFound", err)
	}
	g.release <- struct{}{}
	g.release <- struct{}{}
}

func TestFailedTasksListsAKindsFailuresNewestFirst(t *testing.T) {
	f := newFixture(t)
	job, _, err := f.store.InsertJob(f.ctx, tasks.NewJob{Kind: "j", Key: "k", Priority: tasks.PriorityNormal},
		nt("probe", "a"), nt("probe", "b"), nt("other", "c"))
	if err != nil {
		t.Fatal(err)
	}
	for _, key := range []string{"a", "b", "c"} {
		kind := "probe"
		if key == "c" {
			kind = "other"
		}
		id := f.taskByKey(kind, key).ID
		if _, ok, err := f.store.Claim(f.ctx, id); err != nil || !ok {
			t.Fatalf("claim %s: %v %v", key, ok, err)
		}
		if err := f.store.Fail(f.ctx, id, tasks.FailSpec{Err: "bad " + key}); err != nil {
			t.Fatal(err)
		}
		f.advance(time.Second)
	}
	got, err := f.store.FailedTasks(f.ctx, "probe", 0)
	if err != nil {
		t.Fatal(err)
	}
	if len(got) != 2 || got[0].Key != "b" || got[1].Key != "a" || got[0].JobID != job.ID {
		t.Errorf("failed probes = %+v, want b then a", got)
	}
	if got, _ := f.store.FailedTasks(f.ctx, "probe", 1); len(got) != 1 {
		t.Errorf("limited list has %d entries, want 1", len(got))
	}
}

func TestRunPruneAppliesThePolicyNowAndEveryHour(t *testing.T) {
	h := newHarness(t, tasks.LaneSizes{}, quickKind("q", &recorder{}))
	for _, key := range []string{"a", "b", "c"} {
		j := h.startJob("j", key, tasks.PriorityNormal, nt("q", key))
		if err := h.s.CancelJob(h.ctx, j.ID); err != nil {
			t.Fatal(err)
		}
		h.fc.Advance(time.Second)
	}
	keep := 2
	var mu sync.Mutex
	policy := func() tasks.PrunePolicy {
		mu.Lock()
		defer mu.Unlock()
		return tasks.PrunePolicy{KeepJobs: keep}
	}
	ctx, cancel := context.WithCancel(context.Background())
	done := make(chan struct{})
	go func() { defer close(done); h.s.RunPrune(ctx, policy) }()
	defer func() { cancel(); <-done }()

	count := func() int {
		jobs, err := h.store.ListJobs(h.ctx)
		if err != nil {
			t.Fatal(err)
		}
		return len(jobs)
	}
	h.waitFor("the first pass to keep two jobs", func() bool { return count() == 2 })

	mu.Lock()
	keep = 1 // a settings change applies at the next pass
	mu.Unlock()
	h.fc.Advance(tasks.PruneEvery + time.Second)
	h.waitFor("the hourly pass to keep one job", func() bool { return count() == 1 })
}

func TestLatestJobReturnsTheNewestOfAKindAndKey(t *testing.T) {
	f := newFixture(t)
	if _, ok, err := f.store.LatestJob(f.ctx, "scan", "lib"); err != nil || ok {
		t.Fatalf("no job: ok %v, err %v", ok, err)
	}
	first, _, err := f.store.InsertJob(f.ctx, tasks.NewJob{Kind: "scan", Key: "lib", Priority: tasks.PriorityNormal})
	if err != nil {
		t.Fatal(err)
	}
	if _, err := f.store.CancelJob(f.ctx, first.ID); err != nil {
		t.Fatal(err)
	}
	f.advance(time.Second)
	second, _, err := f.store.InsertJob(f.ctx, tasks.NewJob{Kind: "scan", Key: "lib", Priority: tasks.PriorityNormal})
	if err != nil {
		t.Fatal(err)
	}
	if _, _, err := f.store.InsertJob(f.ctx, tasks.NewJob{Kind: "scan", Key: "other", Priority: tasks.PriorityNormal}); err != nil {
		t.Fatal(err)
	}
	got, ok, err := f.store.LatestJob(f.ctx, "scan", "lib")
	if err != nil || !ok || got.ID != second.ID {
		t.Errorf("latest = %+v, %v, %v; want %s", got, ok, err, second.ID)
	}
}
