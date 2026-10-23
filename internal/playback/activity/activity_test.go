package activity

import (
	"bytes"
	"errors"
	"fmt"
	"log/slog"
	"strings"
	"sync"
	"testing"
	"time"

	"github.com/kownip/moss/internal/vodengine"
)

// fakeClock is a clock the test advances by hand, so the log interval needs no
// sleeping. The consumer goroutine reads it too, hence the mutex.
type fakeClock struct {
	mu sync.Mutex
	t  time.Time
}

func (c *fakeClock) now() time.Time {
	c.mu.Lock()
	defer c.mu.Unlock()
	return c.t
}

func (c *fakeClock) add(d time.Duration) {
	c.mu.Lock()
	defer c.mu.Unlock()
	c.t = c.t.Add(d)
}

func TestHooksNeverBlockOnAFullQueue(t *testing.T) {
	// No consumer: the queue fills and stays full, so every later hook must
	// take the drop path instead of waiting.
	r := newRecorder(nil, Options{Now: time.Now})
	hooks := r.Hooks()
	for i := 0; i < queueSize; i++ {
		hooks.OnRequest(vodengine.RequestEvent{ID: "file", Kind: "segment", Status: 200})
	}
	if got := r.dropped.Load(); got != 0 {
		t.Fatalf("dropped = %d before the queue was full, want 0", got)
	}
	for i := 0; i < 5; i++ {
		hooks.OnLoad(vodengine.LoadEvent{ID: "file", Source: "index"})
	}
	if got := r.dropped.Load(); got != 5 {
		t.Fatalf("dropped = %d after five hooks on a full queue, want 5", got)
	}
}

func TestRingKeepsTheNewestEvents(t *testing.T) {
	now := time.Date(2026, 10, 23, 12, 0, 0, 0, time.UTC)
	r := New(nil, Options{Now: func() time.Time { return now }})
	hooks := r.Hooks()
	const extra = 44
	for i := 0; i < ringSize+extra; i++ {
		hooks.OnRequest(vodengine.RequestEvent{ID: fmt.Sprintf("file-%d", i), Kind: "segment", Status: 200})
	}
	// Close drains what the hooks already queued, so the ring is complete.
	if err := r.Close(); err != nil {
		t.Fatal(err)
	}

	items, dropped := r.snapshot(ringSize)
	if dropped != 0 {
		t.Errorf("dropped = %d, want 0", dropped)
	}
	if len(items) != ringSize {
		t.Fatalf("len(items) = %d, want %d", len(items), ringSize)
	}
	for i, e := range items {
		want := fmt.Sprintf("file-%d", ringSize+extra-1-i)
		if e.FileID != want {
			t.Fatalf("items[%d].file_id = %q, want %q (newest first)", i, e.FileID, want)
		}
	}

	// A smaller limit takes the newest of the ring.
	if items, _ := r.snapshot(3); len(items) != 3 || items[0].FileID != fmt.Sprintf("file-%d", ringSize+extra-1) {
		t.Errorf("limit 3 = %+v", items)
	}
}

func TestCloseIsIdempotentAndLateHooksAreSafe(t *testing.T) {
	r := New(nil, Options{Now: time.Now})
	if err := r.Close(); err != nil {
		t.Fatal(err)
	}
	if err := r.Close(); err != nil {
		t.Fatal(err)
	}

	done := make(chan struct{})
	go func() {
		hooks := r.Hooks()
		for i := 0; i < 1000; i++ {
			hooks.OnRequest(vodengine.RequestEvent{ID: "file", Kind: "segment", Status: 200})
			hooks.OnLoad(vodengine.LoadEvent{ID: "file", Source: "parse"})
		}
		close(done)
	}()
	select {
	case <-done:
	case <-time.After(5 * time.Second):
		t.Fatal("hooks blocked after Close")
	}
	// Events after Close are dropped silently, not counted as queue drops.
	if got := r.dropped.Load(); got != 0 {
		t.Errorf("dropped = %d after Close, want 0", got)
	}
}

func TestLogLineIsRateLimited(t *testing.T) {
	var logs bytes.Buffer
	clk := &fakeClock{t: time.Date(2026, 10, 23, 12, 0, 0, 0, time.UTC)}
	r := newRecorder(
		slog.New(slog.NewTextHandler(&logs, nil)),
		Options{LogInterval: 10 * time.Second, Now: clk.now},
	)

	r.record(Event{Type: "request", Status: 200, Bytes: 100})
	if logs.Len() != 0 {
		t.Fatalf("logged before the first interval:\n%s", logs.String())
	}

	clk.add(11 * time.Second)
	r.record(Event{Type: "request", Status: 500, Bytes: 50, Error: "boom"})
	r.record(Event{Type: "load", Source: "index"})
	if got := strings.Count(logs.String(), "playback activity"); got != 1 {
		t.Fatalf("%d summary lines after one interval, want 1:\n%s", got, logs.String())
	}
	for _, want := range []string{"requests=2", "bytes=150", "errors=1", "loads=0", "dropped=0"} {
		if !strings.Contains(logs.String(), want) {
			t.Errorf("summary line lacks %q:\n%s", want, logs.String())
		}
	}

	// Still inside the interval: no second line.
	clk.add(9 * time.Second)
	r.record(Event{Type: "load", Source: "index"})
	if got := strings.Count(logs.String(), "playback activity"); got != 1 {
		t.Fatalf("%d summary lines inside the interval, want 1:\n%s", got, logs.String())
	}

	// At the interval boundary a new line summarizes only what happened since
	// the previous one: the load recorded at 11s plus the two after it.
	clk.add(time.Second)
	r.record(Event{Type: "load", Source: "parse"})
	if got := strings.Count(logs.String(), "playback activity"); got != 2 {
		t.Fatalf("%d summary lines after the second interval, want 2:\n%s", got, logs.String())
	}
	if !strings.Contains(logs.String(), "loads=3") || !strings.Contains(logs.String(), "requests=0") {
		t.Errorf("second summary line = \n%s", logs.String())
	}
}

func TestLogLineStaysQuietWhenIdle(t *testing.T) {
	var logs bytes.Buffer
	clk := &fakeClock{t: time.Date(2026, 10, 23, 12, 0, 0, 0, time.UTC)}
	r := New(slog.New(slog.NewTextHandler(&logs, nil)), Options{LogInterval: time.Second, Now: clk.now})
	defer r.Close()

	clk.add(time.Hour)
	if logs.Len() != 0 {
		t.Errorf("an idle recorder logged:\n%s", logs.String())
	}
}

func TestDroppedCountsAreReported(t *testing.T) {
	// No consumer, so the queue stays full and the overflow is deterministic.
	r := newRecorder(nil, Options{Now: time.Now})
	hooks := r.Hooks()
	for i := 0; i < queueSize+7; i++ {
		hooks.OnRequest(vodengine.RequestEvent{ID: "file", Kind: "segment", Status: 200})
	}
	if got := r.dropped.Load(); got != 7 {
		t.Fatalf("dropped = %d, want 7", got)
	}
	if _, dropped := r.snapshot(defaultLimit); dropped != 7 {
		t.Errorf("snapshot dropped = %d, want 7", dropped)
	}
}

// The event conversion turns vod's typed errors into a plain string.
func TestErrorsAreFlattened(t *testing.T) {
	r := newRecorder(nil, Options{Now: time.Now})
	hooks := r.Hooks()
	hooks.OnRequest(vodengine.RequestEvent{ID: "f", Kind: "segment", Status: 500, Err: errors.New("write failed")})
	hooks.OnLoad(vodengine.LoadEvent{ID: "f", Source: "parse", Err: errors.New("parse failed")})

	hooks.OnRequest(vodengine.RequestEvent{ID: "f", Kind: "segment", Status: 200})
	// Nothing drains a manually built recorder; read the queued events
	// directly to check the conversion.
	var got []Event
	for len(got) < 3 {
		got = append(got, <-r.events)
	}
	if got[0].Error != "write failed" || got[1].Error != "parse failed" || got[2].Error != "" {
		t.Errorf("errors = %q, %q, %q", got[0].Error, got[1].Error, got[2].Error)
	}
}
