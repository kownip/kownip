package catalog

import (
	"context"
	"testing"
)

func TestCreditsReplaceAndRollback(t *testing.T) {
	ctx := context.Background()
	s := newTestStore(t)
	lib := mustLibrary(t, s)
	m := mustMovie(t, s, lib, "Film", 2000)
	order := 0
	credits := []Credit{
		{ProviderID: "1", Name: "Actor", Kind: "cast", Character: "A", Order: &order},
		{ProviderID: "1", Name: "Actor", Kind: "cast", Character: "B", Order: &order},
		{ProviderID: "2", Name: "Director", Kind: "crew", Job: "Director"},
	}
	if err := s.ReplaceCredits(ctx, OwnerMovie, m.ID, "tmdb", credits); err != nil {
		t.Fatal(err)
	}
	cast, err := s.ListCredits(ctx, OwnerMovie, m.ID, "cast", 50)
	if err != nil || len(cast) != 2 || cast[0].Character != "A" || cast[1].Character != "B" {
		t.Fatalf("cast = %+v, %v", cast, err)
	}
	if err := s.ReplaceCredits(ctx, OwnerMovie, m.ID, "tmdb", []Credit{{Kind: "cast"}}); err == nil {
		t.Fatal("expected invalid credit error")
	}
	cast, err = s.ListCredits(ctx, OwnerMovie, m.ID, "cast", 50)
	if err != nil || len(cast) != 2 {
		t.Fatalf("rollback cast = %+v, %v", cast, err)
	}
	if err := s.ReplaceCredits(ctx, OwnerMovie, m.ID, "tmdb", nil); err != nil {
		t.Fatal(err)
	}
	cast, err = s.ListCredits(ctx, OwnerMovie, m.ID, "cast", 50)
	if err != nil || len(cast) != 0 {
		t.Fatalf("cleared cast = %+v, %v", cast, err)
	}
}
