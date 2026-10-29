package auth

import (
	"strings"
	"sync"
	"time"
)

const (
	// freeFailures is how many consecutive failures a username gets before
	// the limiter blocks it.
	freeFailures = 10
	// baseLock is the first block, doubled for every failure after it.
	baseLock = time.Minute
	// maxLock caps the doubling.
	maxLock = 15 * time.Minute
	// maxEntries bounds the memory the limiter may use.
	maxEntries = 10000
	// staleAfter is how long an idle entry is kept before it is pruned.
	staleAfter = time.Hour
)

// Limiter slows repeated failed sign-ins per username, in memory. State is
// lost on restart.
type Limiter struct {
	mu      sync.Mutex
	now     func() time.Time
	entries map[string]*entry
}

type entry struct {
	failures    int
	lockedUntil time.Time
	lastFail    time.Time
}

// NewLimiter returns a Limiter that reads the clock through now. A nil now
// means time.Now.
func NewLimiter(now func() time.Time) *Limiter {
	if now == nil {
		now = time.Now
	}
	return &Limiter{now: now, entries: map[string]*entry{}}
}

// Blocked reports whether username is locked out and how long is left.
func (l *Limiter) Blocked(username string) (retryAfter time.Duration, blocked bool) {
	l.mu.Lock()
	defer l.mu.Unlock()
	e, ok := l.entries[strings.ToLower(username)]
	if !ok {
		return 0, false
	}
	now := l.now()
	if now.Before(e.lockedUntil) {
		return e.lockedUntil.Sub(now), true
	}
	return 0, false
}

// Fail records one failed sign-in for username and locks it after enough
// consecutive failures.
func (l *Limiter) Fail(username string) {
	l.mu.Lock()
	defer l.mu.Unlock()
	key := strings.ToLower(username)
	e, ok := l.entries[key]
	if !ok {
		e = &entry{}
		l.entries[key] = e
	}
	now := l.now()
	e.failures++
	e.lastFail = now
	if e.failures >= freeFailures {
		e.lockedUntil = now.Add(lockFor(e.failures - freeFailures))
	}
	if len(l.entries) > maxEntries {
		l.pruneLocked(now)
	}
}

// Reset forgets the failures of username, so a success starts it clean.
func (l *Limiter) Reset(username string) {
	l.mu.Lock()
	defer l.mu.Unlock()
	delete(l.entries, strings.ToLower(username))
}

// lockFor returns the block length for the given number of failures past the
// free ones: 1m, 2m, 4m, 8m and then 15m.
func lockFor(over int) time.Duration {
	if over >= 5 {
		return maxLock
	}
	wait := baseLock << over
	if wait > maxLock {
		return maxLock
	}
	return wait
}

// pruneLocked drops idle entries whose lock has passed. Callers hold l.mu.
func (l *Limiter) pruneLocked(now time.Time) {
	for key, e := range l.entries {
		if now.Sub(e.lastFail) > staleAfter && !now.Before(e.lockedUntil) {
			delete(l.entries, key)
		}
	}
}
