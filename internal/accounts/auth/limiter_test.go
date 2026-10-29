package auth

import (
	"testing"
	"time"
)

// stepClock is a fake clock for the limiter unit test.
type stepClock struct {
	t time.Time
}

func (c *stepClock) Now() time.Time { return c.t }

func TestRetryAfterCaps(t *testing.T) {
	clk := &stepClock{t: time.Unix(1_000_000, 0)}
	limiter := NewLimiter(clk.Now)

	for i := 0; i < 9; i++ {
		limiter.Fail("alice")
	}
	if _, blocked := limiter.Blocked("alice"); blocked {
		t.Fatal("blocked before the tenth failure")
	}

	want := []time.Duration{
		time.Minute, 2 * time.Minute, 4 * time.Minute, 8 * time.Minute,
		15 * time.Minute, 15 * time.Minute, 15 * time.Minute,
	}
	for i, wantWait := range want {
		limiter.Fail("alice")
		wait, blocked := limiter.Blocked("alice")
		if !blocked || wait != wantWait {
			t.Fatalf("failure %d: wait = %v, blocked = %v; want %v", i+10, wait, blocked, wantWait)
		}
		clk.t = clk.t.Add(wait)
	}

	limiter.Reset("alice")
	if wait, blocked := limiter.Blocked("alice"); blocked {
		t.Errorf("after Reset: wait = %v, blocked = %v", wait, blocked)
	}
}
