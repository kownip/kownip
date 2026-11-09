package tasks

import (
	"container/heap"
	"strings"
	"time"
)

// The index mirrors the pending tasks for the dispatcher (Q1). It is not safe
// for concurrent use: the scheduler's lock guards it.
//
// An entry is in exactly one place: a ready heap of its lane-set bucket
// (eligible now), the waiting heap (run_after in the future), or the held set
// of a paused job.
//
// Aging (Q10) is time-dependent, and a heap cannot order by a value that
// changes under it. So a background entry that has not aged waits in the
// bucket's bg heap, ordered like everything else, and also in its wait heap,
// ordered by when it became eligible; pick moves the ones past the threshold
// into the ready heap, flagged aged, where they order as normal. A comparison
// never reads the clock, and only the top of the wait heap needs checking. The database stays the source of truth: a stale entry is
// dropped when its claim fails.

type location int

const (
	locNone location = iota
	locReady
	locWaiting
	locHeld
)

type entry struct {
	PendingTask
	lanes  []string
	bucket *bucket
	loc    location
	heap   *entryHeap // the ready or bg heap holding it, when loc is locReady
	idx    [3]int     // position in each heap, by heap slot
	// since is when the task became eligible: created, run_after, or the
	// last resume of its job. Aging counts from it.
	since time.Time
	// aged is set when a background entry has waited past the threshold; it
	// is then ordered as normal. Cleared whenever the entry leaves a heap.
	aged bool
}

type bucket struct {
	lanes []string
	ready entryHeap // everything but background entries that have not aged
	bg    entryHeap // background entries that have not aged
	wait  entryHeap // the same entries, longest-waiting first, to find the ones that age
}

// Heap slots: where an entry keeps its position in a heap of that kind.
const (
	slotMain = iota // ready, bg, and the waiting heap
	slotWait
)

type entryHeap struct {
	items []*entry
	less  func(a, b *entry) bool
	slot  int
}

func (h *entryHeap) Len() int           { return len(h.items) }
func (h *entryHeap) Less(i, j int) bool { return h.less(h.items[i], h.items[j]) }
func (h *entryHeap) Swap(i, j int) {
	h.items[i], h.items[j] = h.items[j], h.items[i]
	h.items[i].idx[h.slot], h.items[j].idx[h.slot] = i, j
}
func (h *entryHeap) Push(x any) {
	e := x.(*entry)
	e.idx[h.slot] = len(h.items)
	h.items = append(h.items, e)
}
func (h *entryHeap) Pop() any {
	n := len(h.items) - 1
	e := h.items[n]
	h.items[n] = nil
	h.items = h.items[:n]
	return e
}
func (h *entryHeap) top() *entry { return h.items[0] }

type index struct {
	byID    map[string]*entry
	buckets map[string]*bucket
	waiting entryHeap
	held    map[string]map[string]*entry // paused job id -> entries
	paused  map[string]bool
	// lanesOf returns a kind's lane set; false for an unregistered kind.
	lanesOf func(kind string) ([]string, bool)
	// ageAfter is the aging threshold, read at each use so a settings change
	// applies at once.
	ageAfter func() time.Duration
}

func newIndex(lanesOf func(string) ([]string, bool), ageAfter func() time.Duration) *index {
	return &index{
		byID:    map[string]*entry{},
		buckets: map[string]*bucket{},
		waiting: entryHeap{less: func(a, b *entry) bool {
			if !a.RunAfter.Equal(b.RunAfter) {
				return a.RunAfter.Before(b.RunAfter)
			}
			return better(a, b)
		}},
		held:    map[string]map[string]*entry{},
		paused:  map[string]bool{},
		lanesOf: lanesOf, ageAfter: ageAfter,
	}
}

// effective is the priority an entry is ordered by: its own, except that an
// aged background entry counts as normal. Only background ages, one step.
func effective(e *entry) Priority {
	if e.aged && e.Priority == PriorityBackground {
		return PriorityNormal
	}
	return e.Priority
}

// byWait orders the wait heap: longest eligible first, then the usual order.
func byWait(a, b *entry) bool {
	if !a.since.Equal(b.since) {
		return a.since.Before(b.since)
	}
	return better(a, b)
}

// agedBy reports whether an entry eligible since `since` has waited longer
// than the threshold at now.
func (ix *index) agedBy(since, now time.Time) bool {
	return now.Sub(since) > ix.ageAfter()
}

// better orders entries: effective priority desc, boost desc, created asc, id.
func better(a, b *entry) bool {
	if pa, pb := effective(a), effective(b); pa != pb {
		return pa > pb
	}
	if a.Boost != b.Boost {
		return a.Boost
	}
	if !a.CreatedAt.Equal(b.CreatedAt) {
		return a.CreatedAt.Before(b.CreatedAt)
	}
	return a.ID < b.ID
}

func (ix *index) len() int { return len(ix.byID) }

// add inserts a pending task or updates the entry of one already indexed
// (dedup moves and promotions). It returns false for an unregistered kind.
func (ix *index) add(p PendingTask, now time.Time) bool {
	e := ix.byID[p.ID]
	if e != nil {
		ix.detach(e)
		e.PendingTask = p
	} else {
		e = &entry{PendingTask: p}
	}
	lanes, ok := ix.lanesOf(p.Kind)
	if !ok {
		delete(ix.byID, p.ID)
		return false
	}
	ix.byID[p.ID] = e
	e.lanes = lanes
	e.since = p.CreatedAt
	if p.RunAfter.After(e.since) {
		e.since = p.RunAfter
	}
	ix.place(e, now)
	return true
}

func (ix *index) place(e *entry, now time.Time) {
	switch {
	case ix.paused[e.JobID]:
		m := ix.held[e.JobID]
		if m == nil {
			m = map[string]*entry{}
			ix.held[e.JobID] = m
		}
		m[e.ID] = e
		e.loc = locHeld
	case e.RunAfter.After(now):
		heap.Push(&ix.waiting, e)
		e.loc = locWaiting
	default:
		key := strings.Join(e.lanes, ",")
		b := ix.buckets[key]
		if b == nil {
			b = &bucket{lanes: e.lanes, ready: entryHeap{less: better}, bg: entryHeap{less: better},
				wait: entryHeap{less: byWait, slot: slotWait}}
			ix.buckets[key] = b
		}
		e.bucket = b
		switch {
		case e.Priority != PriorityBackground:
			e.heap = &b.ready
		case ix.agedBy(e.since, now):
			e.aged = true
			e.heap = &b.ready
		default:
			e.heap = &b.bg
			heap.Push(&b.wait, e)
		}
		heap.Push(e.heap, e)
		e.loc = locReady
	}
}

func (ix *index) detach(e *entry) {
	switch e.loc {
	case locReady:
		if e.heap == &e.bucket.bg {
			heap.Remove(&e.bucket.wait, e.idx[slotWait])
		}
		heap.Remove(e.heap, e.idx[slotMain])
	case locWaiting:
		heap.Remove(&ix.waiting, e.idx[slotMain])
	case locHeld:
		delete(ix.held[e.JobID], e.ID)
	}
	e.loc, e.bucket, e.heap, e.aged = locNone, nil, nil, false
}

func (ix *index) remove(id string) {
	if e := ix.byID[id]; e != nil {
		ix.detach(e)
		delete(ix.byID, id)
	}
}

// promoteDue moves waiting entries whose run_after has passed to the ready heaps.
func (ix *index) promoteDue(now time.Time) {
	for ix.waiting.Len() > 0 && !ix.waiting.top().RunAfter.After(now) {
		e := heap.Pop(&ix.waiting).(*entry)
		e.loc = locNone
		ix.place(e, now)
	}
}

// nextDue is the earliest run_after among waiting entries.
func (ix *index) nextDue() (time.Time, bool) {
	if ix.waiting.Len() == 0 {
		return time.Time{}, false
	}
	return ix.waiting.top().RunAfter, true
}

// age moves background entries past the threshold into the ready heaps, where
// they order as normal.
func (ix *index) age(now time.Time) {
	limit := ix.ageAfter()
	for _, b := range ix.buckets {
		for b.wait.Len() > 0 && now.Sub(b.wait.top().since) > limit {
			e := heap.Pop(&b.wait).(*entry)
			heap.Remove(&b.bg, e.idx[slotMain])
			e.aged, e.heap = true, &b.ready
			heap.Push(&b.ready, e)
		}
	}
}

// pick removes and returns the best ready entry among buckets whose lanes
// have room, or nil. A bucket without room is skipped whole, so a full lane
// never blocks work that needs other lanes (no head-of-line blocking). The
// caller re-adds the entry if it cannot start it. An entry named in first
// that is ready and has room goes before any other: it is the preemptor a
// freed slot was made for.
func (ix *index) pick(now time.Time, first []string, room func(lanes []string) bool) *entry {
	ix.age(now)
	for _, id := range first {
		if e := ix.byID[id]; e != nil && e.loc == locReady && room(e.bucket.lanes) {
			ix.remove(id)
			return e
		}
	}
	var best *entry
	for _, b := range ix.buckets {
		if b.ready.Len()+b.bg.Len() == 0 || !room(b.lanes) {
			continue
		}
		// Unaged background entries rank below the ready ones, so the best
		// of the two tops is the bucket's best.
		for _, h := range []*entryHeap{&b.ready, &b.bg} {
			if h.Len() == 0 {
				continue
			}
			if t := h.top(); best == nil || better(t, best) {
				best = t
			}
		}
	}
	if best != nil {
		ix.remove(best.ID)
	}
	return best
}

// hold takes a job's entries out of dispatch until release.
func (ix *index) hold(jobID string, now time.Time) {
	if jobID == "" {
		return
	}
	ix.paused[jobID] = true
	for _, e := range ix.entriesOf(jobID) {
		if e.loc != locHeld {
			ix.detach(e)
			ix.place(e, now)
		}
	}
}

func (ix *index) release(jobID string, now time.Time) {
	delete(ix.paused, jobID)
	for _, e := range ix.held[jobID] {
		ix.detach(e)
		e.since = now // eligible again from the resume
		ix.place(e, now)
	}
	delete(ix.held, jobID)
}

// removeJob drops every entry of a canceled or failed job.
func (ix *index) removeJob(jobID string) {
	for _, e := range ix.entriesOf(jobID) {
		ix.detach(e)
		delete(ix.byID, e.ID)
	}
	delete(ix.held, jobID)
	delete(ix.paused, jobID)
}

// raiseJob raises a job's entries to p, clearing their boost like the store,
// and returns the entries it raised.
func (ix *index) raiseJob(jobID string, p Priority, now time.Time) []PendingTask {
	var raised []PendingTask
	for _, e := range ix.entriesOf(jobID) {
		if e.Priority < p {
			ix.detach(e)
			e.Priority, e.Boost = p, false
			ix.place(e, now)
			raised = append(raised, e.PendingTask)
		}
	}
	return raised
}

func (ix *index) entriesOf(jobID string) []*entry {
	var out []*entry
	if jobID == "" {
		return nil
	}
	for _, e := range ix.byID {
		if e.JobID == jobID {
			out = append(out, e)
		}
	}
	return out
}
