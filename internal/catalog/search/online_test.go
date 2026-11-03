package search_test

import (
	"context"
	"encoding/json"
	"errors"
	"net/http"
	"sync"
	"testing"
	"time"

	"github.com/kownip/moss/internal/catalog"
	"github.com/kownip/moss/internal/catalog/metadata"
	"github.com/kownip/moss/internal/catalog/metadata/tmdb"
	"github.com/kownip/moss/internal/catalog/metadata/tmdb/tmdbstub"
	"github.com/kownip/moss/internal/catalog/search"
	"github.com/kownip/moss/internal/platform/identity"
	"github.com/kownip/moss/internal/platform/secrets"
)

// fakeProvider answers online searches from a fixed list and counts calls.
type fakeProvider struct {
	mu    sync.Mutex
	calls int
	err   error
	res   map[string][]search.OnlineResult // kind -> results
}

func (f *fakeProvider) Name() string { return "tmdb" }

func (f *fakeProvider) Search(_ context.Context, kind, _ string, _ int) ([]search.OnlineResult, error) {
	f.mu.Lock()
	defer f.mu.Unlock()
	f.calls++
	return f.res[kind], f.err
}

type onlineBody struct {
	Items []struct {
		Kind      string `json:"kind"`
		ID        string `json:"id"`
		Title     string `json:"title"`
		LibraryID string `json:"library_id"`
		Discovery bool   `json:"discovery"`
		PosterURL string `json:"poster_url"`
	} `json:"items"`
	Providers []search.ProviderStatus `json:"providers"`
}

// TestOnlineSearchStore runs online search over the real index on both
// drivers: results are stored as discovery rows, a title a visible library
// holds comes back as that library's hit, answers are cached, and the policy
// is enforced.
func TestOnlineSearchStore(t *testing.T) {
	h := newHTTPEnv(t, grants{"bob": nil})
	adults := h.library("Adults", catalog.KindMovies)
	owned := h.movie(adults, "Dune", 2021, catalog.MovieUpdate{})
	row := h.titleRow(catalog.TitleMetadata{ProviderID: "438631", Title: "Dune", Year: 2021})
	h.link(catalog.OwnerMovie, owned.ID, row)

	fake := &fakeProvider{res: map[string][]search.OnlineResult{
		search.KindMovie: {
			{ProviderID: "438631", Title: "Dune", Year: 2021, Popularity: 60},
			{ProviderID: "693134", Title: "Dune: Part Two", Year: 2024, Popularity: 70, PosterURL: "https://img.example/2.jpg"},
		},
		search.KindSeries: {{ProviderID: "90228", Title: "Dune: Prophecy", Year: 2024, Popularity: 20}},
	}}
	policy := search.DefaultOnlinePolicy
	var pmu sync.Mutex
	online := search.NewOnline(h.index, h.store, []search.OnlineProvider{fake}, func() search.OnlinePolicy {
		pmu.Lock()
		defer pmu.Unlock()
		return policy
	})
	h.mux = newMux(h.env, h.access, online)

	get := func(user identity.User, target string) (int, onlineBody, http.Header) {
		t.Helper()
		rec := h.do(http.MethodGet, target, &user)
		var b onlineBody
		_ = json.Unmarshal(rec.Body.Bytes(), &b)
		return rec.Code, b, rec.Header()
	}
	admin := identity.User{ID: "admin", IsAdmin: true}
	bob := identity.User{ID: "bob"}

	// The admin sees the owned Dune as the library's hit.
	code, b, _ := get(admin, "/api/v1/search/online?q=dune")
	if code != http.StatusOK || len(b.Items) != 3 {
		t.Fatalf("admin online = %d %+v", code, b)
	}
	if b.Items[0].Title != "Dune: Part Two" || !b.Items[0].Discovery || b.Items[0].PosterURL != "https://img.example/2.jpg" {
		t.Errorf("first = %+v", b.Items[0])
	}
	if b.Items[1].ID != owned.ID || b.Items[1].Discovery || b.Items[1].LibraryID != adults.ID {
		t.Errorf("owned = %+v", b.Items[1])
	}
	if fake.calls != 2 {
		t.Errorf("provider calls = %d, want 2 (movie and series)", fake.calls)
	}
	// Bob cannot see Adults: the same row is a plain discovery hit, answered
	// from the cache.
	code, b, _ = get(bob, "/api/v1/search/online?q=DUNE")
	if code != http.StatusOK || len(b.Items) != 3 || b.Items[1].ID != row || !b.Items[1].Discovery || b.Items[1].LibraryID != "" {
		t.Errorf("bob online = %d %+v", code, b)
	}
	if fake.calls != 2 || !b.Providers[0].Cached {
		t.Errorf("cache missed: calls %d, providers %+v", fake.calls, b.Providers)
	}
	// Type-ahead now finds the stored rows.
	page, err := h.index.Search(h.ctx, search.Query{Text: "prophecy", Scope: search.Scope{Libraries: []string{}}, Limit: 5})
	if err != nil || len(page.Hits) != 1 || !page.Hits[0].Discovery {
		t.Errorf("type-ahead after online = %+v, %v", page.Hits, err)
	}

	// Policy: a per-user limit of provider requests, then users switched off.
	pmu.Lock()
	policy = search.OnlinePolicy{UsersAllowed: true, PerMinute: 1}
	pmu.Unlock()
	if code, _, _ := get(bob, "/api/v1/search/online?q=heat"); code != http.StatusOK {
		t.Errorf("bob first new query = %d", code)
	}
	code, _, hdr := get(bob, "/api/v1/search/online?q=alien")
	if code != http.StatusTooManyRequests || hdr.Get("Retry-After") == "" {
		t.Errorf("bob over the limit = %d %v", code, hdr)
	}
	if code, _, _ := get(bob, "/api/v1/search/online?q=heat"); code != http.StatusOK {
		t.Errorf("cached query over the limit = %d, want 200", code)
	}
	pmu.Lock()
	policy = search.OnlinePolicy{UsersAllowed: false}
	pmu.Unlock()
	if code, _, _ := get(bob, "/api/v1/search/online?q=dune"); code != http.StatusForbidden {
		t.Errorf("disabled for users = %d", code)
	}
	if code, _, _ := get(admin, "/api/v1/search/online?q=dune"); code != http.StatusOK {
		t.Errorf("admin while disabled = %d", code)
	}

	// Provider failures.
	pmu.Lock()
	policy = search.DefaultOnlinePolicy
	pmu.Unlock()
	fake.err = errors.New("boom")
	if code, _, _ := get(admin, "/api/v1/search/online?q=fresh"); code != http.StatusBadGateway {
		t.Errorf("provider error = %d, want 502", code)
	}
	fake.err = search.ErrProviderNotConfigured
	if code, _, _ := get(admin, "/api/v1/search/online?q=other"); code != http.StatusServiceUnavailable {
		t.Errorf("not configured = %d, want 503", code)
	}
}

// TestSweepTitles: provider data older than the max age is fetched again
// when a library holds it and deleted otherwise (TMDB terms, section 1.C).
func TestSweepTitles(t *testing.T) {
	e := newEnv(t)
	stub := tmdbstub.Start(nil)
	defer stub.Close()
	svc := metadata.NewService(e.store, []metadata.Provider{tmdb.New(tmdb.Config{APIKey: secrets.New("stub"), BaseURL: stub.URL()})},
		metadata.Config{DataDir: t.TempDir()})

	films := e.library("Films", catalog.KindMovies)
	m := e.unmatchedMovie(films, "Amelie", 2001)
	if _, err := svc.RefreshMovie(e.ctx, m.ID); err != nil {
		t.Fatal(err)
	}
	disc := e.titleRow(catalog.TitleMetadata{ProviderID: "693134", Title: "Dune: Part Two", Year: 2024})
	fresh := e.titleRow(catalog.TitleMetadata{ProviderID: "841", Title: "Dune", Year: 1984})
	old := time.Now().Add(-200 * 24 * time.Hour).UnixMilli()
	if _, err := e.db.ExecContext(e.ctx, e.q("UPDATE titles_metadata SET fetched_at = ? WHERE id <> ?"), old, fresh); err != nil {
		t.Fatal(err)
	}

	res, err := svc.SweepTitles(e.ctx, 150*24*time.Hour)
	if err != nil {
		t.Fatal(err)
	}
	if res.Refreshed != 1 || res.Deleted != 1 || res.Failed != 0 {
		t.Errorf("sweep = %+v, want 1 refreshed and 1 deleted", res)
	}
	if _, err := e.store.GetTitleMetadata(e.ctx, disc); !errors.Is(err, catalog.ErrNotFound) {
		t.Errorf("expired discovery row = %v, want deleted", err)
	}
	if _, err := e.store.GetTitleMetadata(e.ctx, fresh); err != nil {
		t.Errorf("fresh discovery row: %v", err)
	}
	row, err := e.store.TitleMetadataByProvider(e.ctx, "tmdb", "194")
	if err != nil || time.Since(row.FetchedAt) > time.Hour {
		t.Errorf("linked row after sweep = %+v, %v; want fetched again", row, err)
	}
	// The deleted row has left the index too.
	page := e.search(search.Query{Text: "part two"})
	if len(page.Hits) != 0 {
		t.Errorf("deleted row still searchable: %+v", page.Hits)
	}
	// A max age beyond TMDB's limit is capped.
	if _, err := e.db.ExecContext(e.ctx, e.q("UPDATE titles_metadata SET fetched_at = ? WHERE id = ?"), old, fresh); err != nil {
		t.Fatal(err)
	}
	if res, err := svc.SweepTitles(e.ctx, 365*24*time.Hour); err != nil || res.Deleted != 1 {
		t.Errorf("sweep with a year's max age = %+v, %v; want the 200-day-old row deleted", res, err)
	}
}
