package search_test

import (
	"context"
	"encoding/json"
	"io"
	"log/slog"
	"net/http"
	"net/http/httptest"
	"net/url"
	"strings"
	"testing"
	"time"

	"github.com/kownip/moss/internal/catalog"
	"github.com/kownip/moss/internal/catalog/search"
	"github.com/kownip/moss/internal/platform/api"
	"github.com/kownip/moss/internal/platform/identity"
	"github.com/kownip/moss/internal/platform/jobs"
)

// grants is an identity.Access that maps user ids to library ids.
type grants map[string][]string

func (g grants) Libraries(_ context.Context, userID string) ([]string, error) { return g[userID], nil }

type hitBody struct {
	Kind          string `json:"kind"`
	ID            string `json:"id"`
	Title         string `json:"title"`
	Subtitle      string `json:"subtitle"`
	Year          int    `json:"year"`
	SeasonNumber  int    `json:"season_number"`
	EpisodeNumber int    `json:"episode_number"`
	LibraryID     string `json:"library_id"`
	LibraryName   string `json:"library_name"`
	Parent        *struct {
		ID    string `json:"id"`
		Title string `json:"title"`
	} `json:"parent"`
	PosterURL string           `json:"poster_url"`
	Tier      string           `json:"tier"`
	Matched   string           `json:"matched"`
	Snippet   []search.Segment `json:"snippet"`
}

type searchBody struct {
	Items      []hitBody `json:"items"`
	NextCursor *string   `json:"next_cursor"`
}

type httpEnv struct {
	*env
	mux    *api.Mux
	runner *jobs.Runner
	access identity.Access
}

func newHTTPEnv(t *testing.T, access identity.Access) *httpEnv {
	e := newEnv(t)
	runner := jobs.NewRunner()
	t.Cleanup(runner.Close)
	mux := api.NewMux()
	log := slog.New(slog.NewTextHandler(io.Discard, nil))
	search.NewHandler(e.index, log).WithAccess(access).WithJobs(runner).Routes(mux)
	return &httpEnv{env: e, mux: mux, runner: runner, access: access}
}

// newMux serves the search routes over e, with online search from online
// and stored titles from e's store.
func newMux(e *env, access identity.Access, online *search.Online) *api.Mux {
	mux := api.NewMux()
	log := slog.New(slog.NewTextHandler(io.Discard, nil))
	search.NewHandler(e.index, log).WithAccess(access).WithTitles(e.store).WithOnline(online).Routes(mux)
	return mux
}

func (h *httpEnv) do(method, target string, user *identity.User) *httptest.ResponseRecorder {
	h.t.Helper()
	req := httptest.NewRequest(method, target, nil)
	if user != nil {
		req = req.WithContext(identity.WithUser(req.Context(), *user))
	}
	rec := httptest.NewRecorder()
	h.mux.ServeHTTP(rec, req)
	return rec
}

func (h *httpEnv) get(target string, user *identity.User) searchBody {
	h.t.Helper()
	rec := h.do(http.MethodGet, target, user)
	if rec.Code != http.StatusOK {
		h.t.Fatalf("GET %s = %d %s", target, rec.Code, rec.Body)
	}
	var b searchBody
	if err := json.Unmarshal(rec.Body.Bytes(), &b); err != nil {
		h.t.Fatal(err)
	}
	if b.Items == nil {
		h.t.Fatalf("GET %s: items is null", target)
	}
	return b
}

func TestHTTPShape(t *testing.T) {
	admin := &identity.User{ID: "admin", IsAdmin: true}
	h := newHTTPEnv(t, grants{})
	films := h.library("Films", catalog.KindMovies)
	shows := h.library("Shows", catalog.KindShows)
	m := h.movie(films, "Night Watch", 2004, catalog.MovieUpdate{Overview: "A vampire hunter in Moscow."})
	if err := h.store.ReplaceImages(h.ctx, catalog.OwnerMovie, m.ID, catalog.ImagePoster,
		[]catalog.Image{{FilePath: "p.jpg"}}); err != nil {
		t.Fatal(err)
	}
	ser, eps := h.series(shows, "The Wire", 2002, "The Target")
	if err := h.store.ReplaceImages(h.ctx, catalog.OwnerSeries, ser.ID, catalog.ImagePoster,
		[]catalog.Image{{FilePath: "s.jpg"}}); err != nil {
		t.Fatal(err)
	}

	b := h.get("/api/v1/search?q=night", admin)
	if len(b.Items) != 1 || b.NextCursor != nil {
		t.Fatalf("night = %+v", b)
	}
	got := b.Items[0]
	if got.Kind != "movie" || got.ID != m.ID || got.Title != "Night Watch" || got.Year != 2004 ||
		got.LibraryID != films.ID || got.LibraryName != "Films" || got.Subtitle != "2004 · Films" ||
		got.PosterURL != "/images/movies/"+m.ID+"/poster" || got.Tier != "title_prefix" ||
		got.Matched != "title" || got.Snippet != nil || got.Parent != nil {
		t.Errorf("movie hit = %+v", got)
	}

	b = h.get("/api/v1/search?q=vampire", admin)
	if len(b.Items) != 1 || b.Items[0].Tier != "other" || b.Items[0].Matched != "overview" || len(b.Items[0].Snippet) == 0 {
		t.Errorf("vampire = %+v", b.Items)
	}

	b = h.get("/api/v1/search?q="+url.QueryEscape("the target"), admin)
	if len(b.Items) != 1 {
		t.Fatalf("the target = %+v", b.Items)
	}
	got = b.Items[0]
	if got.Kind != "episode" || got.ID != eps[0].ID || got.Parent == nil || got.Parent.ID != ser.ID ||
		got.Parent.Title != "The Wire" || got.SeasonNumber != 1 || got.EpisodeNumber != 1 ||
		got.Subtitle != "The Wire · S01E01" || got.Tier != "exact" ||
		got.PosterURL != "/images/series/"+ser.ID+"/poster" {
		t.Errorf("episode hit = %+v", got)
	}

	b = h.get("/api/v1/search?q=shows", admin)
	if len(b.Items) != 1 || b.Items[0].Kind != "library" || b.Items[0].ID != shows.ID || b.Items[0].Subtitle != "Library" {
		t.Errorf("library hit = %+v", b.Items)
	}

	// Kind filters: repeated, comma separated, unknown.
	for target, want := range map[string]int{
		"/api/v1/search?q=t&kind=episode":                  1,
		"/api/v1/search?q=t&kind=movie,series":             1, // The Wire
		"/api/v1/search?q=t&kind=movie&kind=series":        1,
		"/api/v1/search?q=t&kind=setting":                  0,
		"/api/v1/search?q=t&kind=setting&kind=episode":     1,
		"/api/v1/search?q=t&library_id=" + films.ID:        0,
		"/api/v1/search?q=night&library_id=" + films.ID:    1,
		"/api/v1/search?q=night&library_id=" + shows.ID:    0,
		"/api/v1/search?q=night&library_id=missing":        0,
		"/api/v1/search?q=" + url.QueryEscape(`"*`):        0,
		"/api/v1/search?q=" + url.QueryEscape("s01e01"):    1,
		"/api/v1/search?q=" + url.QueryEscape("WIRE s1e1"): 1,
	} {
		if got := len(h.get(target, admin).Items); got != want {
			t.Errorf("GET %s = %d hits, want %d", target, got, want)
		}
	}
}

func TestHTTPErrors(t *testing.T) {
	admin := &identity.User{ID: "admin", IsAdmin: true}
	h := newHTTPEnv(t, grants{})
	for target, code := range map[string]string{
		"/api/v1/search":                               "invalid_query",
		"/api/v1/search?q=":                            "invalid_query",
		"/api/v1/search?q=%20%20":                      "invalid_query",
		"/api/v1/search?q=" + strings.Repeat("a", 201): "invalid_query",
		"/api/v1/search?q=a&limit=0":                   "invalid_limit",
		"/api/v1/search?q=a&limit=51":                  "invalid_limit",
		"/api/v1/search?q=a&limit=x":                   "invalid_limit",
		"/api/v1/search?q=a&cursor=%%%":                "invalid_query_string",
		"/api/v1/search?q=a&cursor=bm90LWpzb24":        "invalid_cursor",
		"/api/v1/search?q=a&cursor=e30":                "invalid_cursor", // {}
	} {
		rec := h.do(http.MethodGet, target, admin)
		var body struct {
			Error struct{ Code string } `json:"error"`
		}
		_ = json.Unmarshal(rec.Body.Bytes(), &body)
		if rec.Code != http.StatusBadRequest || body.Error.Code != code {
			t.Errorf("GET %s = %d %q, want 400 %q", target, rec.Code, body.Error.Code, code)
		}
	}
	if rec := h.do(http.MethodGet, "/api/v1/search?q="+strings.Repeat("é", 200), admin); rec.Code != http.StatusOK {
		t.Errorf("200-rune query = %d, want 200", rec.Code)
	}
}

// TestHTTPAccess checks the handler takes its scope from the signed-in user:
// administrators see every library, users only their grants, and a request
// without a user sees nothing.
func TestHTTPAccess(t *testing.T) {
	g := grants{}
	h := newHTTPEnv(t, g)
	kids := h.library("Kids", catalog.KindMovies)
	adults := h.library("Adults", catalog.KindMovies)
	h.movie(kids, "Toy Story", 1995, catalog.MovieUpdate{})
	h.movie(adults, "Toy Soldiers", 1991, catalog.MovieUpdate{})
	g["kid"] = []string{kids.ID}

	count := func(user *identity.User, target string) int { return len(h.get(target, user).Items) }
	admin := &identity.User{ID: "admin", IsAdmin: true}
	kid := &identity.User{ID: "kid"}
	stranger := &identity.User{ID: "stranger"}
	if n := count(admin, "/api/v1/search?q=toy"); n != 2 {
		t.Errorf("admin hits = %d, want 2", n)
	}
	if n := count(kid, "/api/v1/search?q=toy"); n != 1 {
		t.Errorf("kid hits = %d, want 1", n)
	}
	if n := count(kid, "/api/v1/search?q=adults"); n != 0 {
		t.Errorf("kid sees the hidden library: %d hits", n)
	}
	if n := count(kid, "/api/v1/search?q=toy&library_id="+adults.ID); n != 0 {
		t.Errorf("kid reaches a hidden library through library_id: %d hits", n)
	}
	if n := count(stranger, "/api/v1/search?q=toy"); n != 0 {
		t.Errorf("user without grants hits = %d, want 0", n)
	}
	if n := count(nil, "/api/v1/search?q=toy"); n != 0 {
		t.Errorf("anonymous hits = %d, want 0", n)
	}
	// Revoking the grant hides the hits again.
	g["kid"] = nil
	if n := count(kid, "/api/v1/search?q=toy"); n != 0 {
		t.Errorf("hits after revoke = %d, want 0", n)
	}

	// Cursors survive the round trip through the API.
	g["kid"] = []string{kids.ID, adults.ID}
	first := h.get("/api/v1/search?q=toy&limit=1", kid)
	if len(first.Items) != 1 || first.NextCursor == nil {
		t.Fatalf("first page = %+v", first)
	}
	second := h.get("/api/v1/search?q=toy&limit=1&cursor="+url.QueryEscape(*first.NextCursor), kid)
	if len(second.Items) != 1 || second.Items[0].ID == first.Items[0].ID || second.NextCursor != nil {
		t.Errorf("second page = %+v", second)
	}
}

func TestHTTPReindex(t *testing.T) {
	h := newHTTPEnv(t, nil)
	films := h.library("Films", catalog.KindMovies)
	h.movie(films, "Heat", 1995, catalog.MovieUpdate{})
	rec := h.do(http.MethodPost, "/api/v1/admin/search/reindex", nil)
	if rec.Code != http.StatusAccepted {
		t.Fatalf("reindex = %d %s", rec.Code, rec.Body)
	}
	var job jobs.Job
	if err := json.Unmarshal(rec.Body.Bytes(), &job); err != nil {
		t.Fatal(err)
	}
	if job.Kind != search.JobKind || job.Key != search.JobKey || rec.Header().Get("Location") != "/api/v1/jobs/"+job.ID {
		t.Errorf("job = %+v, location %q", job, rec.Header().Get("Location"))
	}
	var done jobs.Job
	for deadline := time.Now().Add(5 * time.Second); time.Now().Before(deadline); time.Sleep(5 * time.Millisecond) {
		if done, _ = h.runner.Get(job.ID); !done.FinishedAt.IsZero() {
			break
		}
	}
	if done.State != jobs.StateCompleted {
		t.Fatalf("job state = %s (%s)", done.State, done.Error)
	}
	if p, ok := done.Result.(search.Progress); !ok || p.Done != 2 || p.Total != 2 {
		t.Errorf("job result = %#v, want 2 of 2 entries", done.Result)
	}
	if n := len(h.get("/api/v1/search?q=heat", nil).Items); n != 1 {
		t.Errorf("hits after reindex = %d, want 1", n)
	}
}
