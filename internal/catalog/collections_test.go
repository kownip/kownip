package catalog

import (
	"context"
	"errors"
	"testing"
)

func collectionRef(id, name string) *CollectionRef {
	return &CollectionRef{Provider: "tmdb", ProviderID: id, Name: name}
}

// applyCollection gives movie m the provider's collection ref with the
// otherwise empty update, so only the collection changes.
func applyCollection(t *testing.T, s *Store, m Movie, ref *CollectionRef) {
	t.Helper()
	u := MovieUpdate{Title: m.Title, SortTitle: m.SortTitle, Year: m.Year, MatchStatus: MatchMatched, Collection: ref}
	if ref != nil {
		u.CollectionName = ref.Name
	}
	if err := s.ApplyMovieMetadata(context.Background(), m.ID, u); err != nil {
		t.Fatal(err)
	}
}

func TestCollectionFromProviderSharesOneRowPerLibrary(t *testing.T) {
	ctx := context.Background()
	s := newTestStore(t)
	lib := mustLibrary(t, s)
	first := mustMovie(t, s, lib, "Batman Begins", 2005)
	second := mustMovie(t, s, lib, "The Dark Knight", 2008)
	applyCollection(t, s, first, collectionRef("263", "Batman Collection"))
	applyCollection(t, s, second, collectionRef("263", "Batman Collection"))

	got, err := s.GetMovie(ctx, first.ID)
	if err != nil {
		t.Fatal(err)
	}
	if got.CollectionID == "" || got.CollectionName != "Batman Collection" {
		t.Fatalf("movie collection = %q %q", got.CollectionID, got.CollectionName)
	}
	again, _ := s.GetMovie(ctx, second.ID)
	if again.CollectionID != got.CollectionID {
		t.Fatalf("second movie collection = %q, want %q", again.CollectionID, got.CollectionID)
	}
	c, err := s.CollectionByID(ctx, got.CollectionID)
	if err != nil {
		t.Fatal(err)
	}
	if c.Name != "Batman Collection" || c.ItemCount != 2 || c.LibraryID != lib.ID || c.Provider != "tmdb" {
		t.Fatalf("collection = %+v", c)
	}
}

func TestCollectionClearedAndLockedName(t *testing.T) {
	ctx := context.Background()
	s := newTestStore(t)
	lib := mustLibrary(t, s)
	m := mustMovie(t, s, lib, "Heat", 1995)
	applyCollection(t, s, m, collectionRef("9", "Crime"))

	// A refresh without a collection clears the link.
	applyCollection(t, s, m, nil)
	if got, _ := s.GetMovie(ctx, m.ID); got.CollectionID != "" {
		t.Fatalf("collection after clear = %q", got.CollectionID)
	}

	// A locked collection_name keeps the collection the user chose.
	applyCollection(t, s, m, collectionRef("9", "Crime"))
	if err := s.SetLockedFields(ctx, m.ID, []string{"collection_name"}); err != nil {
		t.Fatal(err)
	}
	applyCollection(t, s, m, nil)
	if got, _ := s.GetMovie(ctx, m.ID); got.CollectionID == "" {
		t.Fatal("a locked collection_name lost its collection")
	}
}

func TestCollectionMembersInReleaseOrder(t *testing.T) {
	ctx := context.Background()
	s := newTestStore(t)
	lib := mustLibrary(t, s)
	late := mustMovie(t, s, lib, "Late", 2010)
	early := mustMovie(t, s, lib, "Early", 1999)
	for _, m := range []Movie{late, early} {
		applyCollection(t, s, m, collectionRef("1", "Series"))
	}
	if err := s.ApplyMovieMetadata(ctx, late.ID, MovieUpdate{Title: "Late", SortTitle: "late", Year: 2010,
		ReleaseDate: "2010-01-01", MatchStatus: MatchMatched, Collection: collectionRef("1", "Series")}); err != nil {
		t.Fatal(err)
	}
	if err := s.ApplyMovieMetadata(ctx, early.ID, MovieUpdate{Title: "Early", SortTitle: "early", Year: 1999,
		ReleaseDate: "1999-06-01", MatchStatus: MatchMatched, Collection: collectionRef("1", "Series")}); err != nil {
		t.Fatal(err)
	}
	c, err := s.CollectionsPage(ctx, lib.ID, 1, "", "", 10)
	if err != nil || len(c) != 1 {
		t.Fatalf("page = %+v, %v", c, err)
	}
	members, err := s.CollectionMembers(ctx, c[0].ID)
	if err != nil {
		t.Fatal(err)
	}
	if len(members) != 2 || members[0].ID != early.ID || members[1].ID != late.ID {
		t.Fatalf("members = %+v, want early then late", members)
	}
}

func TestCollectionsPageMinItemsAndCursor(t *testing.T) {
	ctx := context.Background()
	s := newTestStore(t)
	lib := mustLibrary(t, s)
	// Alpha and Beta have two movies each; Solo has one.
	for i, name := range []string{"Alpha", "Alpha", "Beta", "Beta", "Solo"} {
		m := mustMovie(t, s, lib, name, 2000+i)
		applyCollection(t, s, m, collectionRef(name, name))
	}

	all, err := s.CollectionsPage(ctx, lib.ID, 2, "", "", 10)
	if err != nil {
		t.Fatal(err)
	}
	if len(all) != 2 || all[0].Name != "Alpha" || all[1].Name != "Beta" {
		t.Fatalf("min 2 = %+v", all)
	}
	one, err := s.CollectionsPage(ctx, lib.ID, 1, "", "", 10)
	if err != nil || len(one) != 3 {
		t.Fatalf("min 1 = %d, %v", len(one), err)
	}

	first, _ := s.CollectionsPage(ctx, lib.ID, 1, "", "", 1)
	next, err := s.CollectionsPage(ctx, lib.ID, 1, first[0].Name, first[0].ID, 1)
	if err != nil || len(next) != 1 || next[0].Name != "Beta" {
		t.Fatalf("second page = %+v, %v", next, err)
	}

	if _, err := s.CollectionByID(ctx, "ghost"); !errors.Is(err, ErrNotFound) {
		t.Fatalf("missing collection = %v", err)
	}
}

// The overview comes with the provider's collection and survives a later
// update that has none, such as a failed lookup.
func TestCollectionOverviewIsStoredAndKept(t *testing.T) {
	ctx := context.Background()
	s := newTestStore(t)
	lib := mustLibrary(t, s)
	m := mustMovie(t, s, lib, "Batman Begins", 2005)

	withOverview := &CollectionRef{Provider: "tmdb", ProviderID: "263", Name: "Batman Collection", Overview: "Gotham's knight."}
	applyCollection(t, s, m, withOverview)
	got, err := s.GetMovie(ctx, m.ID)
	if err != nil {
		t.Fatal(err)
	}
	c, err := s.CollectionByID(ctx, got.CollectionID)
	if err != nil {
		t.Fatal(err)
	}
	if c.Overview != "Gotham's knight." {
		t.Fatalf("overview = %q, want the provider's", c.Overview)
	}

	applyCollection(t, s, m, collectionRef("263", "Batman Collection"))
	c, err = s.CollectionByID(ctx, got.CollectionID)
	if err != nil {
		t.Fatal(err)
	}
	if c.Overview != "Gotham's knight." {
		t.Errorf("overview after an update without one = %q, want it kept", c.Overview)
	}
}
