package tasks

import (
	"context"
	"errors"
	"testing"
	"time"

	"github.com/kownip/moss/internal/platform/db/dbtest"
)

// These tests drive afterAdd directly with synthetic running tasks, for the
// rules a black-box scenario cannot reach (a bumped task is requested-level
// and boosted, so no real victim ever sits below it).

type preemptRig struct {
	t   *testing.T
	s   *Scheduler
	now time.Time
}

func newPreemptRig(t *testing.T) *preemptRig {
	t.Helper()
	s := New(Options{Store: NewStore(dbtest.Open(t)), Sizes: func() LaneSizes { return LaneSizes{Workers: 4, Disk: 2} }})
	noop := func(context.Context, Task, Runtime) error { return nil }
	s.Register(Kind{Name: "walk", Lanes: []string{LaneDisk}, Preemptible: true, Handle: noop})
	s.Register(Kind{Name: "probe", Lanes: []string{LaneDisk}, Handle: noop})
	t.Cleanup(s.Close)
	return &preemptRig{t: t, s: s, now: time.Now()}
}

// running makes a task hold its kind's lanes, as a claim would.
func (r *preemptRig) running(id, kind string, level Priority) *run {
	lanes, _ := r.s.lanesOf(kind)
	ctx, cancel := context.WithCancelCause(context.Background())
	run := &run{task: Task{ID: id, Kind: kind, Priority: level}, kind: r.s.kinds[kind], lanes: lanes,
		ctx: ctx, cancel: cancel, started: r.now, level: level}
	r.s.running[id] = run
	for _, l := range lanes {
		r.s.used[l]++
	}
	return run
}

func (r *preemptRig) add(p PendingTask) {
	p.RunAfter, p.CreatedAt = r.now, r.now
	r.s.ix.add(p, r.now)
	r.s.afterAdd([]PendingTask{p})
}

func preempted(run *run) bool { return errors.Is(context.Cause(run.ctx), errPreempted) }

func TestBumpedTaskNeverPreempts(t *testing.T) {
	r := newPreemptRig(t)
	victim := r.running("w", "walk", PriorityNormal)
	other := r.running("w2", "walk", PriorityNormal) // disk is full: 2 of 2
	r.add(PendingTask{ID: "bumped", Kind: "probe", Key: "b", Priority: PriorityRequested, Boost: true})
	if preempted(victim) || preempted(other) {
		t.Fatal("a boosted requested task preempted")
	}
	r.add(PendingTask{ID: "fresh", Kind: "probe", Key: "f", Priority: PriorityRequested})
	if !preempted(victim) && !preempted(other) {
		t.Fatal("a fresh requested task did not preempt")
	}
}

func TestNoPreemptionWhileTheLaneIsPausedAfterUnavailable(t *testing.T) {
	r := newPreemptRig(t)
	victim := r.running("w", "walk", PriorityNormal)
	other := r.running("w2", "walk", PriorityNormal)
	r.s.laneUntil[LaneDisk] = r.now.Add(time.Minute)
	r.add(PendingTask{ID: "r", Kind: "probe", Key: "r", Priority: PriorityRequested})
	if preempted(victim) || preempted(other) {
		t.Fatal("preempted for a lane a kill cannot reopen")
	}
}

func TestSecondRequestedTaskDoesNotKillAgainWhileASlotIsBeingFreed(t *testing.T) {
	r := newPreemptRig(t)
	a := r.running("a", "walk", PriorityNormal)
	b := r.running("b", "walk", PriorityNormal) // disk is full: 2 of 2
	r.add(PendingTask{ID: "r1", Kind: "probe", Key: "r1", Priority: PriorityRequested})
	if !preempted(a) && !preempted(b) {
		t.Fatal("first requested task did not preempt")
	}
	r.add(PendingTask{ID: "r2", Kind: "probe", Key: "r2", Priority: PriorityRequested})
	if preempted(a) && preempted(b) {
		t.Fatal("a second victim was killed for a slot already being freed")
	}
	if len(r.s.expedite) != 1 || r.s.expedite[0] != "r1" {
		t.Errorf("expedite = %v, want [r1]", r.s.expedite)
	}
}
