package tmdb

import (
	"context"
	"sync"
	"time"
)

// Defaults for the request limiter (Q15). TMDB dropped its old 40 requests per
// 10 seconds limit in December 2019 and documents only an unspecified upper
// bound "somewhere in the 40 requests per second range" (developer.themoviedb.org,
// "Rate Limiting"); it answers 429 beyond it. The default is the documented
// figure, a little under what is believed to be enforced, so it leaves room.
// Image downloads come from the image CDN, not the API, and do not count.
const (
	DefaultRate      = 40.0 // requests per second, every caller
	DefaultBurst     = 40   // bucket size
	DefaultTaskShare = 0.8  // task traffic may use this share of the rate
)

// LimiterConfig configures a Limiter. Zero fields take the defaults.
type LimiterConfig struct {
	Rate      float64 // requests per second for every caller
	Burst     int
	TaskShare float64 // 0 < share <= 1
	// Now and Sleep are the clock; tests inject a fake. Sleep returns early
	// with ctx's error when ctx ends.
	Now   func() time.Time
	Sleep func(ctx context.Context, d time.Duration) error
}

// Limiter is a token bucket written for the TMDB client. Two buckets drain: a
// total one every request takes from, and a smaller one only task traffic takes
// from, so tasks never use more than TaskShare of the rate and at least the
// rest stays free for user-facing calls. A user-facing request takes its token
// at once (the bucket may dip below zero), so it is served before task requests
// that are waiting, which re-check after each wait.
type Limiter struct {
	now   func() time.Time
	sleep func(ctx context.Context, d time.Duration) error

	mu    sync.Mutex
	rate  float64
	burst float64
	share float64
	total float64 // tokens
	task  float64
	last  time.Time
}

// NewLimiter returns a full Limiter.
func NewLimiter(c LimiterConfig) *Limiter {
	l := &Limiter{now: c.Now, sleep: c.Sleep}
	if l.now == nil {
		l.now = time.Now
	}
	if l.sleep == nil {
		l.sleep = sleep
	}
	l.SetRate(c.Rate, c.Burst, c.TaskShare)
	l.total, l.task = l.burst, l.burst*l.share
	l.last = l.now()
	return l
}

// SetRate changes the limits at runtime (writable settings); zero values take
// the defaults. Tokens are clamped to the new bucket sizes.
func (l *Limiter) SetRate(rate float64, burst int, taskShare float64) {
	if rate <= 0 {
		rate = DefaultRate
	}
	if burst <= 0 {
		burst = DefaultBurst
	}
	if taskShare <= 0 || taskShare > 1 {
		taskShare = DefaultTaskShare
	}
	l.mu.Lock()
	defer l.mu.Unlock()
	l.rate, l.burst, l.share = rate, float64(burst), taskShare
	l.total = min(l.total, l.burst)
	l.task = min(l.task, l.burst*l.share)
}

// refill adds the tokens earned since last. Called with mu held.
func (l *Limiter) refill() {
	now := l.now()
	if d := now.Sub(l.last); d > 0 {
		sec := d.Seconds()
		l.total = min(l.total+sec*l.rate, l.burst)
		l.task = min(l.task+sec*l.rate*l.share, l.burst*l.share)
		l.last = now
	}
}

// Wait blocks until a request may go. taskTraffic selects the capped class.
func (l *Limiter) Wait(ctx context.Context, taskTraffic bool) error {
	for {
		l.mu.Lock()
		l.refill()
		if !taskTraffic {
			// User-facing: take now; a deficit delays this caller and every
			// waiting task, never another user call more than the rate.
			l.total--
			wait := time.Duration(0)
			if l.total < 0 {
				wait = time.Duration(-l.total / l.rate * float64(time.Second))
			}
			l.mu.Unlock()
			if wait > 0 {
				return l.sleep(ctx, wait)
			}
			return nil
		}
		if l.total >= 1 && l.task >= 1 {
			l.total--
			l.task--
			l.mu.Unlock()
			return nil
		}
		var need float64
		if l.total < 1 {
			need = (1 - l.total) / l.rate
		}
		if l.task < 1 {
			need = max(need, (1-l.task)/(l.rate*l.share))
		}
		l.mu.Unlock()
		if err := l.sleep(ctx, time.Duration(need*float64(time.Second))+time.Millisecond); err != nil {
			return err
		}
	}
}
