package tmdb

import (
	"context"
	"errors"
	"net/http"
	"net/url"
	"reflect"
	"strconv"
	"sync"
	"testing"
	"time"

	"github.com/kownip/moss/internal/catalog/metadata"
)

// bucketClock is a fake clock whose Sleep advances time, so the limiter's waits
// are exact and instant.
type bucketClock struct {
	mu     sync.Mutex
	now    time.Time
	slept  time.Duration
	sleeps int
}

func (c *bucketClock) Now() time.Time {
	c.mu.Lock()
	defer c.mu.Unlock()
	return c.now
}

func (c *bucketClock) Sleep(ctx context.Context, d time.Duration) error {
	if err := ctx.Err(); err != nil {
		return err
	}
	c.mu.Lock()
	c.now = c.now.Add(d)
	c.slept += d
	c.sleeps++
	c.mu.Unlock()
	return nil
}

func (c *bucketClock) advance(d time.Duration) {
	c.mu.Lock()
	c.now = c.now.Add(d)
	c.mu.Unlock()
}

func newBucket(c *bucketClock, rate float64, burst int, share float64) *Limiter {
	return NewLimiter(LimiterConfig{Rate: rate, Burst: burst, TaskShare: share, Now: c.Now, Sleep: c.Sleep})
}

func TestLimiterBurstGoesThroughWithoutWaiting(t *testing.T) {
	c := &bucketClock{now: time.Unix(1000, 0)}
	l := newBucket(c, 10, 10, 1)
	for i := 0; i < 10; i++ {
		if err := l.Wait(context.Background(), false); err != nil {
			t.Fatal(err)
		}
	}
	if c.sleeps != 0 {
		t.Errorf("slept %d times inside the burst", c.sleeps)
	}
}

func TestLimiterHoldsUserCallsToTheRate(t *testing.T) {
	c := &bucketClock{now: time.Unix(1000, 0)}
	l := newBucket(c, 10, 5, 1)
	for i := 0; i < 5+20; i++ { // the burst, then 20 more at 10 a second
		if err := l.Wait(context.Background(), false); err != nil {
			t.Fatal(err)
		}
	}
	if c.slept < 1900*time.Millisecond || c.slept > 2100*time.Millisecond {
		t.Errorf("waited %v for 20 requests past the burst at 10/s, want about 2s", c.slept)
	}
}

func TestLimiterCapsTaskTrafficAtItsShare(t *testing.T) {
	c := &bucketClock{now: time.Unix(1000, 0)}
	l := newBucket(c, 10, 10, 0.5) // tasks: 5/s, bucket of 5
	for i := 0; i < 5+10; i++ {
		if err := l.Wait(context.Background(), true); err != nil {
			t.Fatal(err)
		}
	}
	// 10 requests past the task burst of 5 at 5/s: about 2 seconds, although
	// the full rate would allow them in one.
	if c.slept < 1900*time.Millisecond || c.slept > 2200*time.Millisecond {
		t.Errorf("waited %v, want about 2s", c.slept)
	}
}

func TestLimiterLeavesRoomForUserCallsWhileTasksSaturate(t *testing.T) {
	c := &bucketClock{now: time.Unix(1000, 0)}
	l := newBucket(c, 10, 10, 0.8)
	for i := 0; i < 8; i++ { // tasks drain their share of the bucket
		if err := l.Wait(context.Background(), true); err != nil {
			t.Fatal(err)
		}
	}
	before := c.sleeps
	for i := 0; i < 2; i++ { // the reserved 20% is still there for a user
		if err := l.Wait(context.Background(), false); err != nil {
			t.Fatal(err)
		}
	}
	if c.sleeps != before {
		t.Error("a user call waited although the task share left room")
	}
}

func TestLimiterServesUserCallsBeforeWaitingTasks(t *testing.T) {
	c := &bucketClock{now: time.Unix(1000, 0)}
	l := newBucket(c, 10, 2, 1)
	for i := 0; i < 2; i++ {
		l.Wait(context.Background(), false)
	}
	// Empty bucket. A user call takes its token at once and owes the wait; a
	// task call that comes after sees the debt and waits behind it.
	l.Wait(context.Background(), false)
	start := c.Now()
	l.Wait(context.Background(), true)
	if got := c.Now().Sub(start); got < 100*time.Millisecond {
		t.Errorf("a task call waited %v behind a user debt, want at least 100ms", got)
	}
}

func TestLimiterRefillsOverTime(t *testing.T) {
	c := &bucketClock{now: time.Unix(1000, 0)}
	l := newBucket(c, 10, 4, 1)
	for i := 0; i < 4; i++ {
		l.Wait(context.Background(), false)
	}
	c.advance(time.Second) // the bucket is full again, capped at its size
	before := c.sleeps
	for i := 0; i < 4; i++ {
		l.Wait(context.Background(), false)
	}
	if c.sleeps != before {
		t.Error("the bucket did not refill")
	}
	l.Wait(context.Background(), false)
	if c.sleeps == before {
		t.Error("the bucket refilled beyond its size")
	}
}

func TestLimiterStopsWaitingWhenContextEnds(t *testing.T) {
	c := &bucketClock{now: time.Unix(1000, 0)}
	l := newBucket(c, 1, 1, 1)
	l.Wait(context.Background(), true)
	ctx, cancel := context.WithCancel(context.Background())
	cancel()
	if err := l.Wait(ctx, true); !errors.Is(err, context.Canceled) {
		t.Errorf("err = %v, want canceled", err)
	}
}

func TestLimiterSetRateAppliesAtOnce(t *testing.T) {
	c := &bucketClock{now: time.Unix(1000, 0)}
	l := newBucket(c, 100, 100, 1)
	l.SetRate(1, 1, 1) // shrinks the bucket and the rate
	l.Wait(context.Background(), false)
	l.Wait(context.Background(), false)
	if c.slept < 900*time.Millisecond {
		t.Errorf("waited %v, want about 1s at the new rate", c.slept)
	}
	l.SetRate(0, 0, 0) // zero means the defaults
	if l.rate != DefaultRate || l.burst != DefaultBurst || l.share != DefaultTaskShare {
		t.Errorf("defaults = %v %v %v", l.rate, l.burst, l.share)
	}
}

func TestLimiterDefaults(t *testing.T) {
	l := NewLimiter(LimiterConfig{})
	if l.rate != 40 || l.burst != 40 || l.share != 0.8 {
		t.Errorf("limits = %v %v %v, want 40, 40, 0.8", l.rate, l.burst, l.share)
	}
}

func TestClientUsesTheLimiterClassFromContext(t *testing.T) {
	f := newFake(t)
	c := &bucketClock{now: time.Unix(1000, 0)}
	cfg := keyed()
	cfg.Limiter = newBucket(c, 10, 10, 0.5)
	cl := f.client(cfg)
	// Task traffic: bucket of 5, then waits.
	ctx := metadata.WithTaskTraffic(context.Background())
	for i := 0; i < 7; i++ {
		if _, err := cl.SearchMovie(ctx, metadata.Query{Title: "x"}); err != nil {
			t.Fatal(err)
		}
	}
	if c.sleeps == 0 {
		t.Error("task traffic was not held to its share")
	}
	slept := c.sleeps
	cfg.Limiter = newBucket(c, 10, 10, 0.5)
	cl = f.client(cfg)
	for i := 0; i < 7; i++ { // user traffic: the full bucket of 10
		if _, err := cl.SearchMovie(context.Background(), metadata.Query{Title: "x"}); err != nil {
			t.Fatal(err)
		}
	}
	if c.sleeps != slept {
		t.Error("user traffic was held to the task share")
	}
}

func TestOutagesAreUnavailable(t *testing.T) {
	f := newFake(t)
	f.override = func(w http.ResponseWriter, r *http.Request) bool {
		w.WriteHeader(http.StatusServiceUnavailable)
		return true
	}
	_, err := f.client(keyed()).SearchMovie(context.Background(), metadata.Query{Title: "x"})
	if !errors.Is(err, metadata.ErrUnavailable) {
		t.Errorf("5xx: err = %v, want ErrUnavailable", err)
	}

	f2 := newFake(t)
	f2.override = func(w http.ResponseWriter, r *http.Request) bool {
		w.Header().Set("Retry-After", "0")
		w.WriteHeader(http.StatusTooManyRequests)
		return true
	}
	_, err = f2.client(keyed()).SearchMovie(context.Background(), metadata.Query{Title: "x"})
	if !errors.Is(err, metadata.ErrUnavailable) {
		t.Errorf("429: err = %v, want ErrUnavailable", err)
	}

	f3 := newFake(t)
	cl := f3.client(keyed())
	f3.srv.Close() // connection refused
	_, err = cl.SearchMovie(context.Background(), metadata.Query{Title: "x"})
	if !errors.Is(err, metadata.ErrUnavailable) {
		t.Errorf("transport: err = %v, want ErrUnavailable", err)
	}

	// A rejected key is not an outage, and neither is a missing movie.
	f4 := newFake(t)
	f4.override = func(w http.ResponseWriter, r *http.Request) bool {
		w.WriteHeader(http.StatusUnauthorized)
		return true
	}
	_, err = f4.client(keyed()).SearchMovie(context.Background(), metadata.Query{Title: "x"})
	if err == nil || errors.Is(err, metadata.ErrUnavailable) {
		t.Errorf("401: err = %v, want a plain error", err)
	}
}

func TestChangesPagesAndWindow(t *testing.T) {
	f := newFake(t)
	var mu sync.Mutex
	var queries []url.Values
	f.override = func(w http.ResponseWriter, r *http.Request) bool {
		if r.URL.Path != "/movie/changes" && r.URL.Path != "/tv/changes" {
			return false
		}
		mu.Lock()
		queries = append(queries, r.URL.Query())
		mu.Unlock()
		page, _ := strconv.Atoi(r.URL.Query().Get("page"))
		w.Write([]byte(`{"page":` + strconv.Itoa(page) + `,"total_pages":2,"results":[{"id":` + strconv.Itoa(page*10) + `,"adult":false}]}`))
		return true
	}
	cl := f.client(keyed())
	until := time.Date(2026, 11, 6, 12, 0, 0, 0, time.UTC)
	since := until.Add(-30 * 24 * time.Hour) // older than the window: clamped

	ids, err := cl.MovieChanges(context.Background(), since, until)
	if err != nil {
		t.Fatal(err)
	}
	if !reflect.DeepEqual(ids, []string{"10", "20"}) {
		t.Errorf("ids = %v, want both pages", ids)
	}
	if got := queries[0].Get("start_date"); got != "2026-10-23" {
		t.Errorf("start_date = %s, want clamped to 14 days before until", got)
	}
	if got := queries[0].Get("end_date"); got != "2026-11-06" {
		t.Errorf("end_date = %s", got)
	}
	tv, err := cl.SeriesChanges(context.Background(), until.Add(-time.Hour), until)
	if err != nil || len(tv) != 2 {
		t.Errorf("series changes = %v, %v", tv, err)
	}
	if cl.ChangesWindow() != 14*24*time.Hour {
		t.Errorf("window = %v", cl.ChangesWindow())
	}
}

func TestChangesNotConfigured(t *testing.T) {
	f := newFake(t)
	_, err := f.client(Config{}).MovieChanges(context.Background(), time.Now(), time.Now())
	if !errors.Is(err, metadata.ErrNotConfigured) {
		t.Errorf("err = %v, want ErrNotConfigured", err)
	}
}

func TestChangesBadBody(t *testing.T) {
	f := newFake(t)
	f.override = func(w http.ResponseWriter, r *http.Request) bool {
		w.Write([]byte(`not json`))
		return true
	}
	if _, err := f.client(keyed()).SeriesChanges(context.Background(), time.Now(), time.Now()); err == nil {
		t.Error("a bad body was accepted")
	}
}
