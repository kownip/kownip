package tasks_test

import (
	"context"
	"strings"
	"sync"
	"testing"
	"time"

	"github.com/kownip/moss/internal/platform/tasks"
)

// Aging, promote, dedup moves and preemption, on a fake clock. The ordering
// tests hold the only worker with a blocker task while the contenders queue up,
// then release it and read the order the others ran in.

// blocked is a one-worker scheduler whose worker is held by a task until
// release is called; tasks of kind "k" record their keys in order.
type blocked struct {
	*harness
	rec     *recorder
	blocker *gate
}

func newBlocked(t *testing.T, ageAfter time.Duration) *blocked {
	t.Helper()
	b := &blocked{rec: &recorder{}, blocker: newGate()}
	b.harness = newHarness(t, tasks.LaneSizes{Workers: 1}, quickKind("k", b.rec),
		tasks.Kind{Name: "block", Handle: b.blocker.handle})
	b.ageAfter = ageAfter
	b.run()
	b.startJob("blocker", "x", tasks.PriorityRequested, nt("block", "x"))
	b.blocker.expectStart(t, "x")
	return b
}

// order releases the blocker and returns the keys of n tasks in the order they ran.
func (b *blocked) order(n int) string {
	b.t.Helper()
	b.blocker.release <- struct{}{}
	b.waitFor("tasks to run", func() bool { return b.rec.count() == n })
	return strings.Join(b.rec.list(), ",")
}

func (b *blocked) job(key string, p tasks.Priority) tasks.Job {
	return b.startJob("j", key, p, nt("k", key))
}

func TestAgedBackgroundTaskOrdersAsNormalOldestFirst(t *testing.T) {
	b := newBlocked(t, 0)
	b.job("bg-old", tasks.PriorityBackground)
	b.fc.Advance(7 * time.Hour)
	b.job("normal-new", tasks.PriorityNormal)
	if got := b.order(2); got != "bg-old,normal-new" {
		t.Errorf("order = %s, want the aged background task first (normal, older)", got)
	}
}

func TestBackgroundTaskBelowThresholdStaysBehindNormal(t *testing.T) {
	b := newBlocked(t, 0)
	b.job("bg", tasks.PriorityBackground)
	b.fc.Advance(5*time.Hour + 59*time.Minute)
	b.job("normal", tasks.PriorityNormal)
	if got := b.order(2); got != "normal,bg" {
		t.Errorf("order = %s, want normal first", got)
	}
}

func TestAgedBackgroundTaskStillRanksBelowRequested(t *testing.T) {
	b := newBlocked(t, 0)
	b.job("bg-old", tasks.PriorityBackground)
	b.fc.Advance(30 * time.Hour)
	b.job("requested-new", tasks.PriorityRequested)
	if got := b.order(2); got != "requested-new,bg-old" {
		t.Errorf("order = %s, want requested first: aging stops at normal", got)
	}
}

func TestNormalTaskNeverAgesToRequested(t *testing.T) {
	b := newBlocked(t, 0)
	b.job("normal-old", tasks.PriorityNormal)
	b.fc.Advance(100 * time.Hour)
	b.job("requested-new", tasks.PriorityRequested)
	if got := b.order(2); got != "requested-new,normal-old" {
		t.Errorf("order = %s, want requested first", got)
	}
}

func TestIdleTaskNeverAges(t *testing.T) {
	b := newBlocked(t, 0)
	b.job("idle-old", tasks.PriorityIdle)
	b.fc.Advance(100 * time.Hour)
	b.job("background-new", tasks.PriorityBackground)
	if got := b.order(2); got != "background-new,idle-old" {
		t.Errorf("order = %s, want background first: idle does not age", got)
	}
}

func TestAgingCountsFromEligibilityNotCreation(t *testing.T) {
	b := newBlocked(t, 0)
	// Created now, but not eligible for ten hours.
	_, _, err := b.s.StartJob(b.ctx, tasks.JobSpec{Kind: "j", Key: "late", Priority: tasks.PriorityBackground},
		tasks.NewTask{Kind: "k", Key: "late", RunAfter: b.fc.Now().Add(10 * time.Hour)})
	if err != nil {
		t.Fatal(err)
	}
	b.fc.Advance(10*time.Hour + 30*time.Minute)
	b.job("normal", tasks.PriorityNormal)
	if got := b.order(2); got != "normal,late" {
		t.Errorf("order = %s, want normal first: the task has been eligible for 30 minutes", got)
	}
}

func TestAgingCountsFromResumeOfAPausedJob(t *testing.T) {
	b := newBlocked(t, 0)
	paused := b.job("bg", tasks.PriorityBackground)
	if err := b.s.PauseJob(b.ctx, paused.ID); err != nil {
		t.Fatal(err)
	}
	b.fc.Advance(10 * time.Hour)
	if err := b.s.ResumeJob(b.ctx, paused.ID); err != nil {
		t.Fatal(err)
	}
	b.job("normal", tasks.PriorityNormal)
	if got := b.order(2); got != "normal,bg" {
		t.Errorf("order = %s, want normal first: time spent paused is not waiting", got)
	}
}

func TestOrderStaysRightWhenOnlySomeBackgroundTasksHaveAged(t *testing.T) {
	b := newBlocked(t, 0)
	b.job("bg-a", tasks.PriorityBackground) // 7h old below: aged
	b.fc.Advance(4 * time.Hour)
	b.job("bg-b", tasks.PriorityBackground) // 3h old below: not yet
	b.fc.Advance(3 * time.Hour)
	b.job("normal-c", tasks.PriorityNormal)
	b.job("requested-d", tasks.PriorityRequested)
	if got := b.order(4); got != "requested-d,bg-a,normal-c,bg-b" {
		t.Errorf("order = %s, want requested-d,bg-a,normal-c,bg-b", got)
	}
}

func TestAgeThresholdSettingIsRead(t *testing.T) {
	b := newBlocked(t, time.Hour)
	b.job("bg-old", tasks.PriorityBackground)
	b.fc.Advance(90 * time.Minute)
	b.job("normal-new", tasks.PriorityNormal)
	if got := b.order(2); got != "bg-old,normal-new" {
		t.Errorf("order = %s, want the background task aged after one hour", got)
	}
}

func TestBackgroundTasksKeepCreationOrderWhileUnaged(t *testing.T) {
	b := newBlocked(t, 0)
	for _, k := range []string{"bg-1", "bg-2", "bg-3"} {
		b.job(k, tasks.PriorityBackground)
		b.fc.Advance(time.Minute)
	}
	if got := b.order(3); got != "bg-1,bg-2,bg-3" {
		t.Errorf("order = %s, want creation order", got)
	}
}

func TestPromoteRaisesTheJobAndItsPendingTasks(t *testing.T) {
	b := newBlocked(t, 0)
	first := b.job("first", tasks.PriorityNormal)
	b.fc.Advance(time.Second)
	second := b.startJob("j", "second", tasks.PriorityBackground, nt("k", "second-1"), nt("k", "second-2"))
	if err := b.s.Promote(b.ctx, second.ID, tasks.PriorityRequested); err != nil {
		t.Fatal(err)
	}
	if got := b.getJob(second.ID).Priority; got != tasks.PriorityRequested {
		t.Errorf("job priority = %s, want requested", got)
	}
	for k, p := range b.pending() {
		if strings.HasPrefix(k, "k/second") && p.Priority != tasks.PriorityRequested {
			t.Errorf("%s pending at %s, want requested", k, p.Priority)
		}
	}
	got := b.order(3)
	if !strings.HasPrefix(got, "second-") || !strings.HasSuffix(got, ",first") {
		t.Errorf("order = %s, want both promoted tasks before the older normal job (%s)", got, first.ID)
	}
}

func TestPromoteOnlyRaises(t *testing.T) {
	b := newBlocked(t, 0)
	job := b.startJob("j", "x", tasks.PriorityNormal, nt("k", "x"))
	for _, p := range []tasks.Priority{tasks.PriorityNormal, tasks.PriorityBackground, tasks.PriorityIdle} {
		if err := b.s.Promote(b.ctx, job.ID, p); err != nil {
			t.Fatal(err)
		}
		if got := b.getJob(job.ID).Priority; got != tasks.PriorityNormal {
			t.Errorf("after promote to %s, job priority = %s, want normal", p, got)
		}
		if got := b.pending()["k/x"].Priority; got != tasks.PriorityNormal {
			t.Errorf("after promote to %s, task priority = %s, want normal", p, got)
		}
	}
	// And it dispatches as normal, behind a requested task started later.
	b.fc.Advance(time.Second)
	b.job("r", tasks.PriorityRequested)
	if got := b.order(2); got != "r,x" {
		t.Errorf("order = %s, want r,x", got)
	}
}

func TestDedupMovesPendingTaskUpToTheRequestedJob(t *testing.T) {
	b := newBlocked(t, 0)
	b.job("normal-a", tasks.PriorityNormal)
	b.fc.Advance(time.Second)
	scheduled := b.job("shared", tasks.PriorityNormal) // job j/shared owns task "shared" at normal
	b.fc.Advance(time.Second)
	b.job("normal-b", tasks.PriorityNormal)
	b.fc.Advance(time.Second)
	// An admin's job finds the same file.
	admin, _, err := b.s.StartJob(b.ctx, tasks.JobSpec{Kind: "scan", Key: "lib", Priority: tasks.PriorityRequested}, nt("k", "shared"))
	if err != nil {
		t.Fatal(err)
	}
	moved := b.taskByKey("k", "shared")
	if moved.JobID != admin.ID || moved.Priority != tasks.PriorityRequested {
		t.Errorf("task = job %s at %s, want the admin job at requested", moved.JobID, moved.Priority)
	}
	if got := b.getJob(admin.ID).TasksTotal; got != 1 {
		t.Errorf("admin job total = %d, want 1", got)
	}
	if got := b.getJob(scheduled.ID).TasksTotal; got != 0 {
		t.Errorf("scheduled job total = %d, want 0 after the move", got)
	}
	if got := b.order(3); got != "shared,normal-a,normal-b" {
		t.Errorf("order = %s, want the moved task first", got)
	}
}

func TestDedupNeverMovesATaskDown(t *testing.T) {
	b := newBlocked(t, 0)
	high := b.job("shared", tasks.PriorityRequested)
	low, _, err := b.s.StartJob(b.ctx, tasks.JobSpec{Kind: "scan", Key: "lib", Priority: tasks.PriorityBackground}, nt("k", "shared"))
	if err != nil {
		t.Fatal(err)
	}
	tk := b.taskByKey("k", "shared")
	if tk.JobID != high.ID || tk.Priority != tasks.PriorityRequested {
		t.Errorf("task = job %s at %s, want it left in the requested job", tk.JobID, tk.Priority)
	}
	if got := b.getJob(low.ID).TasksTotal; got != 0 {
		t.Errorf("lower job total = %d, want 0: it counts the task as covered", got)
	}
	b.order(1)
}

// Preemption.

type preempt struct {
	*harness
	walk, probe *gate
}

// newPreempt is a scheduler with room for four tasks and one disk slot (or
// disk), where "walk" is preemptible and "probe" is not; both need disk.
func newPreempt(t *testing.T, disk int) *preempt {
	t.Helper()
	p := &preempt{walk: newGate(), probe: newGate()}
	p.harness = newHarness(t, tasks.LaneSizes{Workers: 4, Disk: disk},
		tasks.Kind{Name: "walk", Lanes: []string{tasks.LaneDisk}, Preemptible: true, Handle: p.walk.handle},
		tasks.Kind{Name: "probe", Lanes: []string{tasks.LaneDisk}, Handle: p.probe.handle})
	p.run()
	return p
}

// startWalk starts a walk job and waits until it runs.
func (p *preempt) startWalk(key string, level tasks.Priority) tasks.Job {
	p.t.Helper()
	j := p.startJob("scan", key, level, nt("walk", key))
	p.walk.expectStart(p.t, key)
	p.fc.Advance(time.Second)
	return j
}

func (p *preempt) waitPending(kind, key string) tasks.Task {
	return p.waitTask(kind+" "+key+" pending", kind, key, func(tk tasks.Task) bool { return tk.State == tasks.TaskPending })
}

func TestRequestedTaskPreemptsLowerLevelWalkHoldingItsLane(t *testing.T) {
	p := newPreempt(t, 1)
	job := p.startWalk("w", tasks.PriorityNormal)

	p.startJob("req", "r", tasks.PriorityRequested, nt("probe", "r1"), nt("probe", "r2"))
	p.probe.expectStart(t, "r1") // the preemptor gets the freed slot, not the boosted walk
	w := p.waitPending("walk", "w")
	if w.Priority != tasks.PriorityRequested || !w.Boost || !w.Bumped || w.Attempts != 0 {
		t.Errorf("preempted walk = %s boost %v bumped %v attempts %d, want requested, boosted, bumped, 0 attempts",
			w.Priority, w.Boost, w.Bumped, w.Attempts)
	}
	if got := p.getJob(job.ID).Priority; got != tasks.PriorityNormal {
		t.Errorf("walk's job = %s, want its own level (normal) kept", got)
	}

	// The boosted walk takes the next free slot, ahead of the preemptor's other task.
	p.probe.release <- struct{}{}
	p.walk.expectStart(t, "w")
	p.walk.expectQuiet(t)
	p.walk.release <- struct{}{}
	p.probe.expectStart(t, "r2")
	p.probe.release <- struct{}{}
}

func TestPreemptedBackgroundWalkReturnsAtNormalAheadOfNormalWork(t *testing.T) {
	p := newPreempt(t, 1)
	p.startWalk("w", tasks.PriorityBackground)
	p.startJob("scan", "older-normal", tasks.PriorityNormal, nt("probe", "n"))
	p.fc.Advance(time.Second)
	p.startJob("req", "r", tasks.PriorityRequested, nt("probe", "r"))
	p.probe.expectStart(t, "r")
	w := p.waitPending("walk", "w")
	if w.Priority != tasks.PriorityNormal || !w.Boost {
		t.Errorf("preempted walk = %s boost %v, want one level up (normal) and boosted", w.Priority, w.Boost)
	}
	p.probe.release <- struct{}{}
	p.walk.expectStart(t, "w") // before "n", which is normal and older
	p.probe.expectQuiet(t)
	p.walk.release <- struct{}{}
	p.probe.expectStart(t, "n")
	p.probe.release <- struct{}{}
}

func TestBumpIsAppliedOnce(t *testing.T) {
	p := newPreempt(t, 1)
	p.startWalk("w", tasks.PriorityBackground)

	p.startJob("req", "r1", tasks.PriorityRequested, nt("probe", "r1"))
	p.probe.expectStart(t, "r1")
	if w := p.waitPending("walk", "w"); w.Priority != tasks.PriorityNormal {
		t.Fatalf("first preemption: walk at %s, want normal", w.Priority)
	}
	p.probe.release <- struct{}{}
	p.walk.expectStart(t, "w")

	// Preempted again, as a normal task below a new requested one.
	p.startJob("req", "r2", tasks.PriorityRequested, nt("probe", "r2"))
	p.probe.expectStart(t, "r2")
	w := p.waitPending("walk", "w")
	if w.Priority != tasks.PriorityNormal || !w.Boost || !w.Bumped {
		t.Errorf("second preemption: walk = %s boost %v bumped %v, want normal, boosted, bumped (not raised again)",
			w.Priority, w.Boost, w.Bumped)
	}
	p.probe.release <- struct{}{}
	p.walk.expectStart(t, "w")
	p.walk.release <- struct{}{}
}

func TestEqualLevelsNeverPreempt(t *testing.T) {
	p := newPreempt(t, 1)
	p.startWalk("w", tasks.PriorityRequested)
	p.startJob("req", "r", tasks.PriorityRequested, nt("probe", "r"))
	p.probe.expectQuiet(t)
	if tk := p.task("walk", "w"); tk.State != tasks.TaskRunning || tk.Bumped {
		t.Errorf("walk = %s bumped %v, want still running and untouched", tk.State, tk.Bumped)
	}
	p.walk.release <- struct{}{}
	p.probe.expectStart(t, "r")
	p.probe.release <- struct{}{}
}

func TestOnlyRequestedTasksPreempt(t *testing.T) {
	p := newPreempt(t, 1)
	p.startWalk("w", tasks.PriorityIdle)
	p.startJob("scan", "n", tasks.PriorityNormal, nt("probe", "n"))
	p.probe.expectQuiet(t)
	if tk := p.task("walk", "w"); tk.State != tasks.TaskRunning {
		t.Errorf("walk = %s, want running: a normal task does not preempt", tk.State)
	}
	p.walk.release <- struct{}{}
	p.probe.expectStart(t, "n")
	p.probe.release <- struct{}{}
}

func TestNonPreemptibleKindIsNeverAVictim(t *testing.T) {
	p := newPreempt(t, 1)
	p.startJob("scan", "n", tasks.PriorityBackground, nt("probe", "n"))
	p.probe.expectStart(t, "n")
	p.startJob("req", "r", tasks.PriorityRequested, nt("walk", "r"))
	p.walk.expectQuiet(t)
	if tk := p.task("probe", "n"); tk.State != tasks.TaskRunning || tk.Attempts != 0 {
		t.Errorf("probe = %s attempts %d, want left running", tk.State, tk.Attempts)
	}
	p.probe.release <- struct{}{}
	p.walk.expectStart(t, "r")
	p.walk.release <- struct{}{}
}

func TestNobodyIsKilledWhenNoSingleVictimUnblocksTheTask(t *testing.T) {
	// Two workers, one disk slot. The disk is held by a probe (not a victim);
	// a preemptible task holds the other worker. The requested task waits on
	// both lanes, and killing the preemptible one would free only a worker.
	walk, probe := newGate(), newGate()
	h := newHarness(t, tasks.LaneSizes{Workers: 2, Disk: 1},
		tasks.Kind{Name: "walk", Preemptible: true, Handle: walk.handle},
		tasks.Kind{Name: "probe", Lanes: []string{tasks.LaneDisk}, Handle: probe.handle})
	h.run()
	h.startJob("scan", "p", tasks.PriorityBackground, nt("probe", "p"))
	probe.expectStart(t, "p")
	h.startJob("scan", "w", tasks.PriorityBackground, nt("walk", "w"))
	walk.expectStart(t, "w")
	h.startJob("req", "r", tasks.PriorityRequested, nt("probe", "r"))
	probe.expectQuiet(t)
	if tk := h.task("walk", "w"); tk.State != tasks.TaskRunning || tk.Bumped {
		t.Errorf("walk = %s bumped %v, want left running", tk.State, tk.Bumped)
	}
	probe.release <- struct{}{}
	probe.expectStart(t, "r")
	probe.release <- struct{}{}
	walk.release <- struct{}{}
}

func TestNobodyIsKilledWhenOneVictimIsNotEnough(t *testing.T) {
	// Two walks hold two disk slots, then the governor cuts the lane to one:
	// a requested task would need two slots freed, and only one victim is allowed.
	walk, probe := newGate(), newGate()
	var mu sync.Mutex
	diskCap := 2
	f := newFixture(t)
	fc := newFakeClock(f.now)
	s := tasks.New(tasks.Options{Store: f.store, Clock: fc,
		Governor: govFunc(func(lane string, configured int) int {
			mu.Lock()
			defer mu.Unlock()
			if lane == tasks.LaneDisk {
				return diskCap
			}
			return configured
		})})
	s.Register(tasks.Kind{Name: "walk", Lanes: []string{tasks.LaneDisk}, Preemptible: true, Handle: walk.handle})
	s.Register(tasks.Kind{Name: "probe", Lanes: []string{tasks.LaneDisk}, Handle: probe.handle})
	h := &harness{fixture: f, fc: fc, s: s, plog: &syncBuf{}}
	t.Cleanup(h.stop)
	h.run()
	h.startJob("scan", "w1", tasks.PriorityNormal, nt("walk", "w1"))
	h.startJob("scan", "w2", tasks.PriorityNormal, nt("walk", "w2"))
	walk.expectStart(t, "w1", "w2")
	mu.Lock()
	diskCap = 1
	mu.Unlock()
	h.startJob("req", "r", tasks.PriorityRequested, nt("probe", "r"))
	probe.expectQuiet(t)
	for _, k := range []string{"w1", "w2"} {
		if tk := h.task("walk", k); tk.State != tasks.TaskRunning || tk.Bumped {
			t.Errorf("walk %s = %s bumped %v, want left running", k, tk.State, tk.Bumped)
		}
	}
	walk.release <- struct{}{}
	walk.release <- struct{}{}
	mu.Lock()
	diskCap = 2
	mu.Unlock()
	s.Wake()
	probe.expectStart(t, "r")
	probe.release <- struct{}{}
}

func TestNothingIsKilledWhenTheRequestedTaskHasRoom(t *testing.T) {
	p := newPreempt(t, 2)
	p.startWalk("w", tasks.PriorityNormal)
	p.startJob("req", "r", tasks.PriorityRequested, nt("probe", "r"))
	p.probe.expectStart(t, "r")
	if tk := p.task("walk", "w"); tk.State != tasks.TaskRunning || tk.Bumped {
		t.Errorf("walk = %s bumped %v, want left running", tk.State, tk.Bumped)
	}
	p.probe.release <- struct{}{}
	p.walk.release <- struct{}{}
}

func TestVictimIsLowestLevelThenMostRecentlyStarted(t *testing.T) {
	p := newPreempt(t, 3)
	p.startWalk("normal", tasks.PriorityNormal)
	p.startWalk("bg-early", tasks.PriorityBackground)
	p.startWalk("bg-late", tasks.PriorityBackground)
	p.startJob("req", "r", tasks.PriorityRequested, nt("probe", "r"))
	p.probe.expectStart(t, "r")
	if tk := p.waitPending("walk", "bg-late"); !tk.Bumped {
		t.Errorf("bg-late = bumped %v, want it preempted", tk.Bumped)
	}
	for _, k := range []string{"normal", "bg-early"} {
		if tk := p.task("walk", k); tk.State != tasks.TaskRunning || tk.Bumped {
			t.Errorf("walk %s = %s bumped %v, want left running", k, tk.State, tk.Bumped)
		}
	}
	p.probe.release <- struct{}{}
	p.walk.expectStart(t, "bg-late")
	for range 3 {
		p.walk.release <- struct{}{}
	}
}

func TestOnlyOneVictimPerRequestedTask(t *testing.T) {
	// A batch of requested tasks arrives while one walk holds the only slot:
	// the walk is preempted once, not once per task.
	p := newPreempt(t, 1)
	p.startWalk("w", tasks.PriorityNormal)
	p.startJob("req", "r", tasks.PriorityRequested, nt("probe", "r1"), nt("probe", "r2"), nt("probe", "r3"))
	p.probe.next(t)
	p.probe.expectQuiet(t)
	if w := p.task("walk", "w"); w.State != tasks.TaskPending && w.State != tasks.TaskRunning {
		t.Errorf("walk = %s", w.State)
	}
	p.probe.release <- struct{}{}
	p.walk.expectStart(t, "w")
	p.walk.release <- struct{}{}
	for range 2 {
		p.probe.next(t)
		p.probe.release <- struct{}{}
	}
}

func TestPromotingAJobToRequestedPreempts(t *testing.T) {
	p := newPreempt(t, 1)
	p.startWalk("w", tasks.PriorityBackground)
	waiting := p.startJob("scan", "n", tasks.PriorityNormal, nt("probe", "n"))
	p.probe.expectQuiet(t)
	if err := p.s.Promote(p.ctx, waiting.ID, tasks.PriorityRequested); err != nil {
		t.Fatal(err)
	}
	p.probe.expectStart(t, "n")
	if tk := p.waitPending("walk", "w"); !tk.Bumped {
		t.Errorf("walk bumped = %v, want preempted by the promote", tk.Bumped)
	}
	p.probe.release <- struct{}{}
	p.walk.expectStart(t, "w")
	p.walk.release <- struct{}{}
}

func TestDedupMoveIntoARequestedJobPreempts(t *testing.T) {
	p := newPreempt(t, 1)
	p.startWalk("w", tasks.PriorityBackground)
	p.startJob("scan", "lib-a", tasks.PriorityNormal, nt("probe", "shared"))
	p.probe.expectQuiet(t)
	p.startJob("scan", "lib-b", tasks.PriorityRequested, nt("probe", "shared"))
	p.probe.expectStart(t, "shared")
	if tk := p.waitPending("walk", "w"); !tk.Bumped {
		t.Errorf("walk bumped = %v, want preempted by the move", tk.Bumped)
	}
	p.probe.release <- struct{}{}
	p.walk.expectStart(t, "w")
	p.walk.release <- struct{}{}
}

func TestAgedBackgroundTaskNeverPreempts(t *testing.T) {
	p := newPreempt(t, 1)
	p.startWalk("w", tasks.PriorityIdle)
	p.startJob("scan", "bg", tasks.PriorityBackground, nt("probe", "bg"))
	p.fc.Advance(24 * time.Hour)
	p.s.Wake()
	p.probe.expectQuiet(t)
	if tk := p.task("walk", "w"); tk.State != tasks.TaskRunning || tk.Bumped {
		t.Errorf("walk = %s bumped %v, want left running: aging is not a preemption trigger", tk.State, tk.Bumped)
	}
	p.walk.release <- struct{}{}
	p.probe.expectStart(t, "bg")
	p.probe.release <- struct{}{}
}

func TestPreemptedWalkResumesFromItsCheckpoint(t *testing.T) {
	var mu sync.Mutex
	var seen []string
	started := make(chan struct{}, 4)
	h := newHarness(t, tasks.LaneSizes{Disk: 1},
		tasks.Kind{Name: "walk", Lanes: []string{tasks.LaneDisk}, Preemptible: true,
			Handle: func(ctx context.Context, _ tasks.Task, rt tasks.Runtime) error {
				mu.Lock()
				seen = append(seen, string(rt.Checkpoint()))
				first := len(seen) == 1
				mu.Unlock()
				if !first {
					return nil
				}
				rt.SaveCheckpoint(map[string]string{"dir": "m"})
				started <- struct{}{}
				<-ctx.Done()
				return ctx.Err()
			}},
		quickKind("probe", &recorder{}, tasks.LaneDisk))
	h.run()
	h.startJob("scan", "w", tasks.PriorityNormal, nt("walk", "w"))
	<-started
	h.startJob("req", "r", tasks.PriorityRequested, nt("probe", "r"))
	h.waitFor("walk to run again", func() bool {
		mu.Lock()
		defer mu.Unlock()
		return len(seen) == 2
	})
	mu.Lock()
	defer mu.Unlock()
	if seen[0] != "" || seen[1] != `{"dir":"m"}` {
		t.Errorf("checkpoints seen = %q, want the second run to resume from the first's", seen)
	}
}
