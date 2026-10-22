package progress

import (
	"context"
	"errors"
	"testing"
	"time"

	"github.com/kownip/moss/internal/platform/config"
	"github.com/kownip/moss/internal/platform/db"
)

func newTestStore(t *testing.T) (*Store, *time.Time) {
	t.Helper()
	database, err := db.Open(config.Config{DBDriver: "sqlite", DBDSN: ":memory:"})
	if err != nil {
		t.Fatal(err)
	}
	t.Cleanup(func() { database.Close() })
	if err := db.Migrate(context.Background(), database); err != nil {
		t.Fatal(err)
	}
	now := time.UnixMilli(1_000)
	return NewStore(database, func() time.Time { return now }), &now
}

func entry(id string) Entry {
	return Entry{
		UserID:     "local",
		OwnerKind:  KindMovie,
		OwnerID:    id,
		PositionMS: 1_000,
		DurationMS: 10_000,
	}
}

func TestUpsertTwiceUpdates(t *testing.T) {
	ctx := context.Background()
	s, now := newTestStore(t)

	e := entry("m1")
	if err := s.Upsert(ctx, e); err != nil {
		t.Fatal(err)
	}
	*now = time.UnixMilli(2_000)
	got, err := s.Get(ctx, "local", KindMovie, "m1")
	if err != nil {
		t.Fatal(err)
	}
	if got.PositionMS != 1_000 || got.UpdatedAt.UnixMilli() != 1_000 {
		t.Fatalf("first upsert = %+v", got)
	}

	e.PositionMS = 5_000
	e.Watched = true
	e.VideoFileID = "f1"
	if err := s.Upsert(ctx, e); err != nil {
		t.Fatal(err)
	}
	got, err = s.Get(ctx, "local", KindMovie, "m1")
	if err != nil {
		t.Fatal(err)
	}
	if got.PositionMS != 5_000 || !got.Watched || got.VideoFileID != "f1" {
		t.Errorf("updated entry = %+v", got)
	}
	if got.UpdatedAt.UnixMilli() != 2_000 {
		t.Errorf("updated_at = %d, want 2000", got.UpdatedAt.UnixMilli())
	}
}

func TestGetNotFound(t *testing.T) {
	s, _ := newTestStore(t)
	if _, err := s.Get(context.Background(), "local", KindMovie, "nope"); !errors.Is(err, ErrNotFound) {
		t.Fatalf("err = %v, want ErrNotFound", err)
	}
}

func TestListContinueOrdersAndExcludesWatched(t *testing.T) {
	ctx := context.Background()
	s, now := newTestStore(t)

	for _, id := range []string{"old", "new", "watched", "zero"} {
		e := entry(id)
		if id == "watched" {
			e.Watched = true
		}
		if id == "zero" {
			e.PositionMS = 0
		}
		if err := s.Upsert(ctx, e); err != nil {
			t.Fatal(err)
		}
		*now = (*now).Add(time.Second)
	}
	// Touch "old" last so it is the newest entry.
	*now = (*now).Add(time.Second)
	if err := s.Upsert(ctx, entry("old")); err != nil {
		t.Fatal(err)
	}

	items, err := s.ListContinue(ctx, "local", 10)
	if err != nil {
		t.Fatal(err)
	}
	if len(items) != 2 {
		t.Fatalf("got %d items, want 2: %+v", len(items), items)
	}
	if items[0].OwnerID != "old" || items[1].OwnerID != "new" {
		t.Errorf("order = %q, %q; want old, new", items[0].OwnerID, items[1].OwnerID)
	}

	limited, err := s.ListContinue(ctx, "local", 1)
	if err != nil {
		t.Fatal(err)
	}
	if len(limited) != 1 || limited[0].OwnerID != "old" {
		t.Errorf("limit 1 = %+v", limited)
	}
}

func TestDeleteIdempotent(t *testing.T) {
	ctx := context.Background()
	s, _ := newTestStore(t)
	if err := s.Upsert(ctx, entry("m1")); err != nil {
		t.Fatal(err)
	}
	for i := 0; i < 2; i++ {
		if err := s.Delete(ctx, "local", KindMovie, "m1"); err != nil {
			t.Fatalf("delete %d: %v", i, err)
		}
	}
	if _, err := s.Get(ctx, "local", KindMovie, "m1"); !errors.Is(err, ErrNotFound) {
		t.Fatalf("err = %v, want ErrNotFound", err)
	}
}
