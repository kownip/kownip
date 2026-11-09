package tasks

import "time"

// Clock is the scheduler's time source, injectable so tests can drive timers.
// At runs f when the clock reaches t, in its own goroutine (or, for a fake
// clock, from its Advance); f must not block. A t in the past fires at once.
// Timers take absolute times so a fake clock advanced between computing t and
// calling At cannot delay the timer.
type Clock interface {
	Now() time.Time
	At(t time.Time, f func()) (stop func() bool)
}

type realClock struct{}

func (realClock) Now() time.Time { return time.Now() }

func (realClock) At(t time.Time, f func()) func() bool {
	return time.AfterFunc(time.Until(t), f).Stop
}
