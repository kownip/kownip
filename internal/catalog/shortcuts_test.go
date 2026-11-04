package catalog

import (
	"context"
	"errors"
	"reflect"
	"testing"

	"github.com/kownip/moss/internal/platform/db/dbtest"
)

// TestShortcutsBelongToTheirUser checks the store's rules: a user lists, reads,
// changes and deletes only their own shortcuts, in position order.
func TestShortcutsBelongToTheirUser(t *testing.T) {
	ctx := context.Background()
	database := dbtest.Open(t)
	s := NewStore(database)
	for _, id := range []string{"u1", "u2"} {
		if _, err := database.ExecContext(ctx, s.q("INSERT INTO users (id, username, display_name, created_at, updated_at) VALUES (?, ?, ?, ?, ?)"),
			id, id, id, 1, 1); err != nil {
			t.Fatal(err)
		}
	}

	later := &Shortcut{UserID: "u1", Name: "Later", Filter: []byte(`{"kind":"movie"}`), Position: 2}
	first := &Shortcut{UserID: "u1", Name: "Anime", Filter: []byte(`{"genre":"Anime"}`), Pinned: true, Position: 1}
	theirs := &Shortcut{UserID: "u2", Name: "Theirs", Filter: []byte(`{}`)}
	for _, sc := range []*Shortcut{later, first, theirs} {
		if err := s.CreateShortcut(ctx, sc); err != nil {
			t.Fatal(err)
		}
	}

	list, err := s.ListShortcuts(ctx, "u1")
	if err != nil {
		t.Fatal(err)
	}
	var names []string
	for _, sc := range list {
		names = append(names, sc.Name)
	}
	if !reflect.DeepEqual(names, []string{"Anime", "Later"}) {
		t.Errorf("u1 lists %v, want position order without u2's shortcut", names)
	}

	if _, err := s.GetShortcut(ctx, "u2", first.ID); !errors.Is(err, ErrNotFound) {
		t.Errorf("u2 reads u1's shortcut: err = %v, want ErrNotFound", err)
	}
	if err := s.DeleteShortcut(ctx, "u2", first.ID); !errors.Is(err, ErrNotFound) {
		t.Errorf("u2 deletes u1's shortcut: err = %v, want ErrNotFound", err)
	}

	got, err := s.GetShortcut(ctx, "u1", first.ID)
	if err != nil {
		t.Fatal(err)
	}
	got.Name, got.Pinned, got.Position = "Anime shows", false, 5
	got.Filter = []byte(`{"kind":"series"}`)
	if err := s.SaveShortcut(ctx, &got); err != nil {
		t.Fatal(err)
	}
	again, _ := s.GetShortcut(ctx, "u1", first.ID)
	if again.Name != "Anime shows" || again.Pinned || again.Position != 5 || string(again.Filter) != `{"kind":"series"}` {
		t.Errorf("saved shortcut = %+v", again)
	}

	if err := s.DeleteShortcut(ctx, "u1", first.ID); err != nil {
		t.Fatal(err)
	}
	if _, err := s.GetShortcut(ctx, "u1", first.ID); !errors.Is(err, ErrNotFound) {
		t.Errorf("deleted shortcut: err = %v, want ErrNotFound", err)
	}
	if err := s.SaveShortcut(ctx, &got); !errors.Is(err, ErrNotFound) {
		t.Errorf("saving a deleted shortcut: err = %v, want ErrNotFound", err)
	}
}
