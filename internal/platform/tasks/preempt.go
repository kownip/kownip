package tasks

import (
	"log/slog"
	"time"
)

// Preemption (Q8, Q11). When a requested task is enqueued, promoted or moved
// into a requested job and cannot be dispatched because a lane it needs is
// full, one running task may be interrupted to make room. All of these hold:
//   - the victim is of a preemptible kind, at a strictly lower level, and holds
//     every lane the task is blocked on, so that one victim unblocks it;
//   - nothing is killed when no single victim would do (including a lane that
//     is paused after Unavailable, which a kill cannot reopen);
//   - among victims: lowest level, then most recently started.
//
// The victim is canceled with errPreempted and requeued one level up, once,
// with boost (the store does that). The preemptor is expedited, so the freed
// slot goes to it and not back to the boosted victim. Requeued victims are
// indexed without a preemption check, so a bumped task never preempts.

// freeing counts the running tasks already being preempted that hold lane.
func (s *Scheduler) freeing(lane string) int {
	n := 0
	for _, r := range s.running {
		if !r.preempting {
			continue
		}
		for _, l := range r.lanes {
			if l == lane {
				n++
				break
			}
		}
	}
	return n
}

// afterAdd checks preemption for tasks that entered or moved in the index
// (enqueue, promote, dedup move). mu is held.
func (s *Scheduler) afterAdd(ps []PendingTask) {
	var caps map[string]int
	now := s.clock.Now()
	for _, p := range ps {
		if p.Priority != PriorityRequested || p.Boost {
			continue // only a requested task at its own level preempts
		}
		e := s.ix.byID[p.ID]
		if e == nil || e.loc != locReady || e.Priority != PriorityRequested {
			continue // waiting, held, or gone: not dispatchable for other reasons
		}
		if caps == nil {
			caps = s.capacities()
		}
		s.preemptFor(e, caps, now)
	}
}

func (s *Scheduler) preemptFor(e *entry, caps map[string]int, now time.Time) {
	var blocked []string
	for _, l := range e.lanes {
		if until, ok := s.laneUntil[l]; ok && until.After(now) {
			return // paused: no kill reopens it
		}
		c, ok := caps[l]
		if !ok {
			continue
		}
		over := s.used[l] - s.freeing(l) - c + 1 // slots to free; <= 0 means room, or a slot already on its way
		switch {
		case over <= 0:
		case over == 1:
			blocked = append(blocked, l)
		default:
			return // one victim cannot unblock it
		}
	}
	if len(blocked) == 0 {
		return
	}
	var victim *run
	for _, r := range s.running {
		if !r.kind.Preemptible || r.preempting || r.ctx.Err() != nil || r.level >= e.Priority ||
			!holdsAll(r.lanes, blocked) {
			continue
		}
		if victim == nil || worseVictim(r, victim) {
			victim = r
		}
	}
	if victim == nil {
		return
	}
	victim.preempting = true
	s.expedite = append(s.expedite, e.ID)
	s.log.Info("tasks: preempting", "victim", victim.task.ID, "victim_kind", victim.task.Kind,
		"victim_level", victim.level.String(), "for", e.ID, "for_kind", e.Kind, slog.Any("lanes", blocked))
	victim.cancel(errPreempted)
}

// worseVictim reports whether a is a better victim than b: lower level, then
// started later, then by id for a stable choice.
func worseVictim(a, b *run) bool {
	if a.level != b.level {
		return a.level < b.level
	}
	if !a.started.Equal(b.started) {
		return a.started.After(b.started)
	}
	return a.task.ID < b.task.ID
}

func holdsAll(have, need []string) bool {
	for _, n := range need {
		found := false
		for _, h := range have {
			if h == n {
				found = true
				break
			}
		}
		if !found {
			return false
		}
	}
	return true
}

// pruneExpedite drops preemptors that left the index without being picked
// (canceled, paused). mu is held.
func (s *Scheduler) pruneExpedite() {
	kept := s.expedite[:0]
	for _, id := range s.expedite {
		if e := s.ix.byID[id]; e != nil && e.loc == locReady {
			kept = append(kept, id)
		}
	}
	s.expedite = kept
}

func (s *Scheduler) unexpedite(id string) {
	for i, x := range s.expedite {
		if x == id {
			s.expedite = append(s.expedite[:i], s.expedite[i+1:]...)
			return
		}
	}
}
