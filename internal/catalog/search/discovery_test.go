package search_test

import (
	"reflect"
	"testing"

	"github.com/kownip/moss/internal/catalog"
	"github.com/kownip/moss/internal/catalog/search"
)

// titleRow stores a titles_metadata row and returns its id.
func (e *env) titleRow(t catalog.TitleMetadata) string {
	e.t.Helper()
	if t.Provider == "" {
		t.Provider = "tmdb"
	}
	if t.Kind == "" {
		t.Kind = catalog.TitleMovie
	}
	t.Detailed = true
	if err := e.store.UpsertTitleMetadata(e.ctx, &t); err != nil {
		e.t.Fatal(err)
	}
	return t.ID
}

func (e *env) link(ownerKind, ownerID, metadataID string) {
	e.t.Helper()
	if err := e.store.LinkMetadata(e.ctx, ownerKind, ownerID, metadataID); err != nil {
		e.t.Fatal(err)
	}
}

// described lists hits as title@library, or title@discovery.
func described(p search.Page) []string {
	out := []string{}
	for _, h := range p.Hits {
		where := h.LibraryName
		if h.Discovery {
			where = "discovery"
		}
		out = append(out, h.Title+"@"+where)
	}
	return out
}

// TestDiscovery covers decision Q1a: stored metadata of titles no visible
// library holds is searchable, ranks after the owned hits of its tier, and a
// title held by a visible library appears once, as that library's hit.
func TestDiscovery(t *testing.T) {
	e := newEnv(t)
	kids := e.library("Kids", catalog.KindMovies)
	adults := e.library("Adults", catalog.KindMovies)
	dune := e.movie(adults, "Dune", 2021, catalog.MovieUpdate{})
	duneRow := e.titleRow(catalog.TitleMetadata{ProviderID: "438631", Title: "Dune", Year: 2021, OriginalLanguage: "en",
		Aliases: []catalog.TitleAlias{{Country: "US", Text: "Dune: Part One"}, {Language: "fr", Text: "Dune : Première partie"}}})
	e.link(catalog.OwnerMovie, dune.ID, duneRow)
	e.titleRow(catalog.TitleMetadata{ProviderID: "841", Title: "Dune", Year: 1984, PosterURL: "https://img.example/dune84.jpg"})
	e.titleRow(catalog.TitleMetadata{ProviderID: "693134", Title: "Dune: Part Two", Year: 2024})
	e.titleRow(catalog.TitleMetadata{Kind: catalog.TitleSeries, ProviderID: "90228", Title: "Dune: Prophecy", Year: 2024})

	run := func(q search.Query) []string {
		t.Helper()
		if q.Limit == 0 {
			q.Limit = 50
		}
		page, err := e.index.Search(e.ctx, q)
		if err != nil {
			t.Fatal(err)
		}
		return described(page)
	}
	all := search.Scope{All: true}
	kidsOnly := search.Scope{Libraries: []string{kids.ID}}

	// Owned before discovery within a tier; the linked row is not repeated.
	if got, want := run(search.Query{Text: "dune", Scope: all}),
		[]string{"Dune@Adults", "Dune@discovery", "Dune: Part Two@discovery", "Dune: Prophecy@discovery"}; !reflect.DeepEqual(got, want) {
		t.Errorf("admin dune = %q, want %q", got, want)
	}
	// A row held only by a hidden library is a plain discovery hit.
	got := run(search.Query{Text: "dune", Scope: kidsOnly})
	if want := []string{"Dune@discovery", "Dune@discovery", "Dune: Part Two@discovery", "Dune: Prophecy@discovery"}; !reflect.DeepEqual(got, want) {
		t.Errorf("kids dune = %q, want %q", got, want)
	}
	page, err := e.index.Search(e.ctx, search.Query{Text: "dune", Scope: kidsOnly, Limit: 50})
	if err != nil {
		t.Fatal(err)
	}
	for _, h := range page.Hits {
		if h.LibraryID != "" || h.LibraryName != "" || h.Provider != "tmdb" || h.ProviderID == "" {
			t.Errorf("discovery hit claims a library or lacks its provider: %+v", h)
		}
		if h.ProviderID == "841" && h.PosterURL != "https://img.example/dune84.jpg" {
			t.Errorf("discovery poster = %q", h.PosterURL)
		}
	}
	// Discovery follows the kind filter, and a library filter names owned titles only.
	if got, want := run(search.Query{Text: "dune", Scope: all, Kinds: []string{search.KindSeries}}),
		[]string{"Dune: Prophecy@discovery"}; !reflect.DeepEqual(got, want) {
		t.Errorf("series dune = %q, want %q", got, want)
	}
	if got, want := run(search.Query{Text: "dune", Scope: all, LibraryID: adults.ID}), []string{"Dune@Adults"}; !reflect.DeepEqual(got, want) {
		t.Errorf("library dune = %q, want %q", got, want)
	}
	// No grants at all: discovery hits only, which any user may see.
	if got, want := run(search.Query{Text: "dune", Scope: search.Scope{Libraries: []string{}}}),
		[]string{"Dune@discovery", "Dune@discovery", "Dune: Part Two@discovery", "Dune: Prophecy@discovery"}; !reflect.DeepEqual(got, want) {
		t.Errorf("no-grant dune = %q, want %q", got, want)
	}

	// Aliases (decision Q19): alternative titles of the configured countries
	// and translations in the configured languages reach the owned entry.
	if got, want := run(search.Query{Text: "part one", Scope: all}), []string{"Dune@Adults"}; !reflect.DeepEqual(got, want) {
		t.Errorf("part one = %q, want %q", got, want)
	}
	page, _ = e.index.Search(e.ctx, search.Query{Text: "part one", Scope: all, Limit: 5})
	if len(page.Hits) == 1 && page.Hits[0].Matched != search.FieldAlias {
		t.Errorf("part one matched = %q, want alias", page.Hits[0].Matched)
	}
	if got := run(search.Query{Text: "premiere", Scope: all}); len(got) != 0 {
		t.Errorf("French alias indexed without being configured: %q", got)
	}
	e.index.SetAliasFilter([]string{"fr"}, nil)
	if err := e.index.Rebuild(e.ctx, nil); err != nil {
		t.Fatal(err)
	}
	if got, want := run(search.Query{Text: "premiere partie", Scope: all}), []string{"Dune@Adults"}; !reflect.DeepEqual(got, want) {
		t.Errorf("premiere partie = %q, want %q", got, want)
	}

	// Paging walks owned and discovery hits once each.
	var walked []string
	var after *search.Cursor
	for i := 0; i < 10; i++ {
		page, err := e.index.Search(e.ctx, search.Query{Text: "dune", Scope: all, After: after, Limit: 1})
		if err != nil {
			t.Fatal(err)
		}
		walked = append(walked, described(page)...)
		if page.Next == nil {
			break
		}
		after = page.Next
	}
	if want := []string{"Dune@Adults", "Dune@discovery", "Dune: Part Two@discovery", "Dune: Prophecy@discovery"}; !reflect.DeepEqual(walked, want) {
		t.Errorf("paged = %q, want %q", walked, want)
	}

	// Unlinking the owned movie makes its row a discovery hit for everyone.
	e.link(catalog.OwnerMovie, dune.ID, "")
	if got := run(search.Query{Text: "dune 2021", Scope: all}); !reflect.DeepEqual(got, []string{"Dune@Adults", "Dune@discovery"}) {
		t.Errorf("after unlink = %q", got)
	}
}

func TestTitleMetadataStore(t *testing.T) {
	e := newEnv(t)
	films := e.library("Films", catalog.KindMovies)

	id := e.titleRow(catalog.TitleMetadata{ProviderID: "194", Title: "Amélie", Overview: "Detailed overview",
		Aliases: []catalog.TitleAlias{{Country: "US", Text: "Amelie from Montmartre"}}})
	// A later search result does not overwrite the detailed row.
	res := catalog.TitleMetadata{Kind: catalog.TitleMovie, Provider: "tmdb", ProviderID: "194", Title: "Amelie (search)",
		Popularity: 9, PosterURL: "https://img.example/a.jpg"}
	if err := e.store.UpsertTitleMetadata(e.ctx, &res); err != nil {
		t.Fatal(err)
	}
	if res.ID != id {
		t.Errorf("search result id = %s, want %s", res.ID, id)
	}
	got, err := e.store.GetTitleMetadata(e.ctx, id)
	if err != nil {
		t.Fatal(err)
	}
	if got.Title != "Amélie" || got.Overview != "Detailed overview" || got.Popularity != 9 ||
		got.PosterURL != "https://img.example/a.jpg" || len(got.Aliases) != 1 {
		t.Errorf("row after search result = %+v", got)
	}

	// Backfill links matched movies that carry a provider id; two movies of
	// the same title share one row.
	m1 := e.movie(films, "Heat", 1995, catalog.MovieUpdate{Overview: "LA crime saga"})
	other := e.library("Other", catalog.KindMovies)
	m2 := e.movie(other, "Heat", 1995, catalog.MovieUpdate{})
	unmatched := e.unmatchedMovie(films, "Heat", 1996)
	for _, m := range []catalog.Movie{m1, m2, unmatched} {
		if err := e.store.SetExternalID(e.ctx, catalog.OwnerMovie, m.ID, "tmdb", "949"); err != nil {
			t.Fatal(err)
		}
	}
	n, err := e.store.BackfillTitleMetadata(e.ctx, "tmdb")
	if err != nil || n != 2 {
		t.Fatalf("backfill = %d, %v; want 2", n, err)
	}
	row, err := e.store.TitleMetadataByProvider(e.ctx, "tmdb", "949")
	if err != nil || row.Title != "Heat" {
		t.Fatalf("backfilled row = %+v, %v", row, err)
	}
	links, err := e.store.TitleLinks(e.ctx, row.ID)
	if err != nil || len(links) != 2 {
		t.Errorf("links = %+v, %v", links, err)
	}
	if n, err := e.store.BackfillTitleMetadata(e.ctx, "tmdb"); err != nil || n != 0 {
		t.Errorf("second backfill = %d, %v", n, err)
	}
	// Linked to visible libraries: shown once per library, never as discovery.
	if got, want := titles(e.search(search.Query{Text: "heat"})), []string{"Heat", "Heat"}; !reflect.DeepEqual(got, want) {
		t.Errorf("heat = %q, want %q", got, want)
	}
}
