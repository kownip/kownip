package tasks_test

import (
	"sort"
	"sync"
	"time"
)

// fakeClock fires timers only from Advance, in time order.
type fakeClock struct {
	mu     sync.Mutex
	now    time.Time
	timers map[int]*fakeTimer
	next   int
}

type fakeTimer struct {
	when time.Time
	f    func()
}

func newFakeClock(start time.Time) *fakeClock {
	return &fakeClock{now: start, timers: map[int]*fakeTimer{}}
}

func (c *fakeClock) Now() time.Time {
	c.mu.Lock()
	defer c.mu.Unlock()
	return c.now
}

func (c *fakeClock) At(t time.Time, f func()) func() bool {
	c.mu.Lock()
	defer c.mu.Unlock()
	if !t.After(c.now) {
		go f()
		return func() bool { return false }
	}
	id := c.next
	c.next++
	c.timers[id] = &fakeTimer{when: t, f: f}
	return func() bool {
		c.mu.Lock()
		defer c.mu.Unlock()
		_, ok := c.timers[id]
		delete(c.timers, id)
		return ok
	}
}

// Advance moves time forward, running each timer that falls due on the way.
func (c *fakeClock) Advance(d time.Duration) {
	c.mu.Lock()
	target := c.now.Add(d)
	c.mu.Unlock()
	for {
		c.mu.Lock()
		ids := make([]int, 0, len(c.timers))
		for id, t := range c.timers {
			if !t.when.After(target) {
				ids = append(ids, id)
			}
		}
		if len(ids) == 0 {
			c.now = target
			c.mu.Unlock()
			return
		}
		sort.Slice(ids, func(i, j int) bool { return c.timers[ids[i]].when.Before(c.timers[ids[j]].when) })
		t := c.timers[ids[0]]
		delete(c.timers, ids[0])
		if t.when.After(c.now) {
			c.now = t.when
		}
		c.mu.Unlock()
		t.f()
	}
}
