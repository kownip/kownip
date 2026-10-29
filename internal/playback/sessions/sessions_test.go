package sessions

import (
	"testing"
	"time"
)

const (
	testIdle = 30 * time.Second
	testDrop = 5 * time.Minute
)

var t0 = time.Date(2026, 10, 29, 12, 0, 0, 0, time.UTC)

func newRegistry() *Registry { return New(testIdle, testDrop) }

func startAt(t *testing.T, r *Registry, now time.Time, mode string) string {
	t.Helper()
	id, err := r.Start(Session{
		User:      User{ID: "local", Name: "local"},
		Item:      Item{ID: "movie-1", Kind: "movie", Title: "Alien", Year: 1979},
		FileID:    "file-1",
		Mode:      mode,
		ExpiresAt: now.Add(time.Hour),
	}, now)
	if err != nil {
		t.Fatalf("Start: %v", err)
	}
	return id
}

func TestStartAssignsIDAndTimes(t *testing.T) {
	r := newRegistry()
	id := startAt(t, r, t0, "remux")
	if len(id) != 32 {
		t.Fatalf("id %q: want 32 hex chars", id)
	}
	other := startAt(t, r, t0, "remux")
	if id == other {
		t.Fatalf("two sessions share id %q", id)
	}

	views := r.Snapshot(t0)
	if len(views) != 2 {
		t.Fatalf("Snapshot len = %d, want 2", len(views))
	}
	v := views[0]
	if !v.StartedAt.Equal(t0) || !v.LastSeenAt.Equal(t0) {
		t.Errorf("StartedAt/LastSeenAt = %v/%v, want %v", v.StartedAt, v.LastSeenAt, t0)
	}
	if v.Item.Title != "Alien" || v.User.ID != "local" || v.FileID != "file-1" {
		t.Errorf("session fields not kept: %+v", v.Session)
	}
}

func TestLifecycleByGap(t *testing.T) {
	tests := []struct {
		name       string
		after      time.Duration
		wantListed bool
		wantIdle   bool
	}{
		{"fresh", 0, true, false},
		{"just under idle", testIdle - time.Second, true, false},
		{"idle at the gap", testIdle, true, true},
		{"idle before drop", testDrop - time.Second, true, true},
		{"dropped at the gap", testDrop, false, false},
	}
	for _, tt := range tests {
		t.Run(tt.name, func(t *testing.T) {
			r := newRegistry()
			startAt(t, r, t0, "remux")
			views := r.Snapshot(t0.Add(tt.after))
			if got := len(views) == 1; got != tt.wantListed {
				t.Fatalf("listed = %v, want %v", got, tt.wantListed)
			}
			if tt.wantListed && views[0].Idle != tt.wantIdle {
				t.Errorf("Idle = %v, want %v", views[0].Idle, tt.wantIdle)
			}
		})
	}
}

func TestTouchKeepsSessionActive(t *testing.T) {
	r := newRegistry()
	id := startAt(t, r, t0, "remux")

	at := t0.Add(testIdle)
	if !r.Touch(id, at) {
		t.Fatal("Touch of a live session = false")
	}
	views := r.Snapshot(at)
	if views[0].Idle || !views[0].LastSeenAt.Equal(at) {
		t.Errorf("after touch: idle=%v last_seen=%v", views[0].Idle, views[0].LastSeenAt)
	}
}

func TestTouchRevivesDroppedSession(t *testing.T) {
	r := newRegistry()
	id := startAt(t, r, t0, "remux")

	paused := t0.Add(testDrop + time.Minute)
	if got := len(r.Snapshot(paused)); got != 0 {
		t.Fatalf("dropped session still listed: %d", got)
	}
	if !r.Touch(id, paused) {
		t.Fatal("Touch before link expiry = false")
	}
	if got := len(r.Snapshot(paused)); got != 1 {
		t.Errorf("revived session listed = %d, want 1", got)
	}
}

func TestLinkExpiryRemovesSession(t *testing.T) {
	r := newRegistry()
	id := startAt(t, r, t0, "transcode")

	expiry := t0.Add(time.Hour)
	// Keep the session fresh so only the link expiry can end it.
	if !r.Touch(id, expiry.Add(-time.Second)) {
		t.Fatal("Touch before expiry = false")
	}
	if got := len(r.Snapshot(expiry.Add(-time.Second))); got != 1 {
		t.Fatalf("session before expiry listed = %d, want 1", got)
	}
	if got := len(r.Snapshot(expiry)); got != 0 {
		t.Errorf("session at expiry listed = %d, want 0", got)
	}
	if r.Touch(id, expiry) {
		t.Error("Touch after link expiry = true, want false")
	}
}

func TestTouchUnknownAndBytes(t *testing.T) {
	r := newRegistry()
	if r.Touch("missing", t0) {
		t.Error("Touch of unknown session = true")
	}
	r.AddBytes("missing", 10) // must not panic

	id := startAt(t, r, t0, "remux")
	r.AddBytes(id, 100)
	r.AddBytes(id, 23)
	if got := r.Snapshot(t0)[0].Bytes; got != 123 {
		t.Errorf("Bytes = %d, want 123", got)
	}
}

func TestSnapshotNewestFirst(t *testing.T) {
	r := newRegistry()
	older := startAt(t, r, t0, "remux")
	newer := startAt(t, r, t0.Add(time.Second), "remux")

	views := r.Snapshot(t0.Add(time.Second))
	if len(views) != 2 || views[0].ID != newer || views[1].ID != older {
		t.Errorf("order = %s, %s; want newest %s first", views[0].ID, views[1].ID, newer)
	}
}

func TestSnapshotEmptyIsNotNil(t *testing.T) {
	if got := newRegistry().Snapshot(t0); got == nil || len(got) != 0 {
		t.Errorf("Snapshot of empty registry = %#v, want empty non-nil slice", got)
	}
}

func TestCounts(t *testing.T) {
	tests := []struct {
		name           string
		modes          []string
		at             time.Duration
		wantActive     int
		wantTranscodes int
	}{
		{"none", nil, 0, 0, 0},
		{"remux and transcode", []string{"remux", "transcode"}, 0, 2, 1},
		{"idle still counts", []string{"transcode"}, testIdle, 1, 1},
		{"dropped does not count", []string{"transcode", "remux"}, testDrop, 0, 0},
	}
	for _, tt := range tests {
		t.Run(tt.name, func(t *testing.T) {
			r := newRegistry()
			for _, mode := range tt.modes {
				startAt(t, r, t0, mode)
			}
			active, transcodes := r.Counts(t0.Add(tt.at))
			if active != tt.wantActive || transcodes != tt.wantTranscodes {
				t.Errorf("Counts = (%d, %d), want (%d, %d)", active, transcodes, tt.wantActive, tt.wantTranscodes)
			}
		})
	}
}
