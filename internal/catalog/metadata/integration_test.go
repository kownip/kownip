package metadata_test

import (
	"context"
	"encoding/json"
	"io"
	"log/slog"
	"net/http"
	"net/http/httptest"
	"os"
	"path/filepath"
	"strings"
	"sync/atomic"
	"testing"

	"github.com/kownip/moss/internal/catalog"
	"github.com/kownip/moss/internal/catalog/metadata"
	"github.com/kownip/moss/internal/catalog/metadata/tmdb"
	"github.com/kownip/moss/internal/platform/config"
	"github.com/kownip/moss/internal/platform/db"
	"github.com/kownip/moss/internal/platform/secrets"
)

const apiKey = "test-api-key-123"

// world wires the real TMDB client, the real SQLite catalog store and the real
// service to a fake TMDB server and a fake image CDN.
type world struct {
	t       *testing.T
	store   *catalog.Store
	svc     *metadata.Service
	lib     catalog.Library
	dataDir string
	movieJS []byte

	searches, details, configs, images atomic.Int32
	tvSearches, tvDetails, tvSeasons   atomic.Int32
}

func readFixture(t *testing.T, name string) []byte {
	t.Helper()
	b, err := os.ReadFile(filepath.Join("tmdb", "testdata", name))
	if err != nil {
		t.Fatal(err)
	}
	return b
}

func newWorld(t *testing.T, key string) *world {
	t.Helper()
	w := &world{t: t, dataDir: t.TempDir(), movieJS: readFixture(t, "movie.json")}

	cdn := httptest.NewServer(http.HandlerFunc(func(rw http.ResponseWriter, r *http.Request) {
		w.images.Add(1)
		rw.Header().Set("Content-Type", "image/jpeg")
		io.WriteString(rw, "JPEGDATA:"+r.URL.Path)
	}))
	t.Cleanup(cdn.Close)

	api := httptest.NewServer(http.HandlerFunc(func(rw http.ResponseWriter, r *http.Request) {
		if r.URL.Query().Get("api_key") != apiKey {
			http.Error(rw, `{"status_message":"Invalid API key"}`, http.StatusUnauthorized)
			return
		}
		switch {
		case r.URL.Path == "/search/movie":
			w.searches.Add(1)
			rw.Write(readFixture(t, "search.json"))
		case r.URL.Path == "/movie/603":
			w.details.Add(1)
			rw.Write(w.movieJS)
		case r.URL.Path == "/search/tv":
			w.tvSearches.Add(1)
			rw.Write(readFixture(t, "tv_search.json"))
		case r.URL.Path == "/tv/1399":
			w.tvDetails.Add(1)
			rw.Write(readFixture(t, "tv.json"))
		case r.URL.Path == "/tv/1399/season/1":
			w.tvSeasons.Add(1)
			rw.Write(readFixture(t, "tv_season.json"))
		case r.URL.Path == "/configuration":
			w.configs.Add(1)
			io.WriteString(rw, `{"images":{"secure_base_url":"`+cdn.URL+`/t/p/",
				"poster_sizes":["w500","w780","original"],"backdrop_sizes":["w1280","original"],
				"still_sizes":["w185","w300","original"]}}`)
		default:
			http.NotFound(rw, r)
		}
	}))
	t.Cleanup(api.Close)

	database, err := db.Open(config.Config{DBDriver: "sqlite", DBDSN: ":memory:"})
	if err != nil {
		t.Fatal(err)
	}
	t.Cleanup(func() { database.Close() })
	if err := db.Migrate(context.Background(), database); err != nil {
		t.Fatal(err)
	}
	w.store = catalog.NewStore(database)
	w.lib = catalog.Library{Name: "Films", Kind: catalog.KindMovies, RootPath: t.TempDir()}
	if err := w.store.CreateLibrary(context.Background(), &w.lib); err != nil {
		t.Fatal(err)
	}

	provider := tmdb.New(tmdb.Config{APIKey: secrets.New(key), BaseURL: api.URL})
	w.svc = metadata.NewService(w.store, []metadata.Provider{provider}, metadata.Config{
		DataDir: w.dataDir,
		Logger:  slog.New(slog.NewTextHandler(io.Discard, nil)),
	})
	return w
}

func (w *world) movie(title string, year int) catalog.Movie {
	w.t.Helper()
	m := catalog.Movie{LibraryID: w.lib.ID, Title: title, SortTitle: strings.ToLower(title), Year: year}
	if err := w.store.CreateMovie(context.Background(), &m); err != nil {
		w.t.Fatal(err)
	}
	return m
}

func (w *world) get(id string) catalog.Movie {
	w.t.Helper()
	m, err := w.store.GetMovie(context.Background(), id)
	if err != nil {
		w.t.Fatal(err)
	}
	return m
}

func TestRefreshEndToEnd(t *testing.T) {
	ctx := context.Background()
	w := newWorld(t, apiKey)
	// The scanner would have named it from the filename.
	m := w.movie("the matrix", 1999)

	out, err := w.svc.RefreshMovie(ctx, m.ID)
	if err != nil || out != metadata.OutcomeMatched {
		t.Fatalf("RefreshMovie = %v, %v; want matched", out, err)
	}

	got := w.get(m.ID)
	checks := map[string][2]any{
		"Title":          {got.Title, "The Matrix"},
		"SortTitle":      {got.SortTitle, "matrix"},
		"Year":           {got.Year, 1999},
		"MatchStatus":    {got.MatchStatus, catalog.MatchMatched},
		"Overview":       {got.Overview, "A hacker learns the truth."},
		"Tagline":        {got.Tagline, "Welcome to the Real World."},
		"ContentRating":  {got.ContentRating, "R"},
		"RuntimeS":       {got.RuntimeS, 136 * 60},
		"ReleaseDate":    {got.ReleaseDate, "1999-03-30"},
		"OriginalLang":   {got.OriginalLanguage, "en"},
		"Status":         {got.Status, "Released"},
		"CollectionName": {got.CollectionName, "The Matrix Collection"},
		"Genres":         {strings.Join(got.Genres, ","), "Action,Science Fiction"},
		"Keywords":       {strings.Join(got.Keywords, ","), "artificial intelligence,dystopia"},
		"Companies":      {strings.Join(got.ProductionCompanies, ","), "Village Roadshow Pictures,Warner Bros. Pictures"},
		"Languages":      {strings.Join(got.SpokenLanguages, ","), "English,French"},
	}
	for name, c := range checks {
		if c[0] != c[1] {
			t.Errorf("%s = %v, want %v", name, c[0], c[1])
		}
	}
	if got.MetadataUpdatedAt.IsZero() {
		t.Error("MetadataUpdatedAt not set")
	}
	var ratings []struct {
		Source string
		Value  float64
		Votes  int
	}
	if err := json.Unmarshal(got.Ratings, &ratings); err != nil || len(ratings) != 1 ||
		ratings[0].Source != "tmdb" || ratings[0].Value != 8.2 || ratings[0].Votes != 25000 {
		t.Errorf("Ratings = %s, %v", got.Ratings, err)
	}

	ids, err := w.store.ExternalIDs(ctx, catalog.OwnerMovie, m.ID)
	if err != nil || ids["tmdb"] != "603" || ids["imdb"] != "tt0133093" || ids["wikidata"] != "Q83495" {
		t.Errorf("ExternalIDs = %v, %v", ids, err)
	}
	if owner, err := w.store.FindByExternalID(ctx, catalog.OwnerMovie, "imdb", "tt0133093"); err != nil || owner != m.ID {
		t.Errorf("FindByExternalID = %q, %v", owner, err)
	}
	raw, fetched, err := w.store.ProviderData(ctx, m.ID, "tmdb")
	if err != nil || string(raw) != string(w.movieJS) || fetched.IsZero() {
		t.Errorf("provider data stored wrongly: %d bytes, %v", len(raw), err)
	}

	// Posters and backdrops: best candidate downloaded under the data dir.
	imgs, err := w.store.ListImages(ctx, catalog.OwnerMovie, m.ID)
	if err != nil || len(imgs) != 2 {
		t.Fatalf("ListImages = %+v, %v", imgs, err)
	}
	want := map[string]string{
		catalog.ImagePoster:   "/t/p/w780/p_en_high.jpg",
		catalog.ImageBackdrop: "/t/p/w1280/bd_null_high.jpg",
	}
	for _, img := range imgs {
		if filepath.IsAbs(img.FilePath) || !strings.HasPrefix(img.FilePath, "images/"+m.ID+"/") {
			t.Errorf("%s FilePath = %q, want a relative path under images/%s/", img.Kind, img.FilePath, m.ID)
		}
		body, err := os.ReadFile(filepath.Join(w.dataDir, filepath.FromSlash(img.FilePath)))
		if err != nil || string(body) != "JPEGDATA:"+want[img.Kind] {
			t.Errorf("%s file = %q, %v; want the %s image", img.Kind, body, err, want[img.Kind])
		}
		if !strings.HasSuffix(img.SourceURL, want[img.Kind]) {
			t.Errorf("%s SourceURL = %q", img.Kind, img.SourceURL)
		}
	}
	if strings.Contains(strings.Join([]string{got.Overview, string(got.Ratings)}, ""), apiKey) {
		t.Error("the API key leaked into stored metadata")
	}

	// A second refresh uses the stored id (no search) and downloads nothing.
	searches, downloads := w.searches.Load(), w.images.Load()
	if out, err := w.svc.RefreshMovie(ctx, m.ID); err != nil || out != metadata.OutcomeMatched {
		t.Fatalf("second RefreshMovie = %v, %v", out, err)
	}
	if w.searches.Load() != searches {
		t.Error("second refresh searched again instead of using the stored id")
	}
	if w.images.Load() != downloads {
		t.Error("second refresh downloaded the images again")
	}
	if w.configs.Load() != 1 {
		t.Errorf("/configuration fetched %d times, want 1", w.configs.Load())
	}
}

func TestRefreshRespectsLockedFieldsAndManualMatches(t *testing.T) {
	ctx := context.Background()
	w := newWorld(t, apiKey)
	m := w.movie("The Matrix", 1999)

	// The admin edits the overview and locks it.
	if err := w.store.ApplyMovieMetadata(ctx, m.ID, catalog.MovieUpdate{
		Title: "The Matrix", SortTitle: "matrix", Year: 1999, Overview: "My own overview",
	}); err != nil {
		t.Fatal(err)
	}
	if err := w.store.SetLockedFields(ctx, m.ID, []string{"overview"}); err != nil {
		t.Fatal(err)
	}
	if _, err := w.svc.RefreshMovie(ctx, m.ID); err != nil {
		t.Fatal(err)
	}
	got := w.get(m.ID)
	if got.Overview != "My own overview" {
		t.Errorf("a locked overview was overwritten: %q", got.Overview)
	}
	if got.Tagline != "Welcome to the Real World." {
		t.Errorf("unlocked tagline = %q, want it refreshed", got.Tagline)
	}

	// A manual match is left alone and costs no requests.
	if err := w.store.SetMatchStatus(ctx, m.ID, catalog.MatchManual); err != nil {
		t.Fatal(err)
	}
	calls := w.searches.Load() + w.details.Load()
	if out, err := w.svc.RefreshMovie(ctx, m.ID); err != nil || out != metadata.OutcomeSkipped {
		t.Errorf("manual movie: %v, %v; want skipped", out, err)
	}
	if w.searches.Load()+w.details.Load() != calls {
		t.Error("a manual movie caused provider requests")
	}
}

func TestRefreshLeavesUnmatchedMoviesUntouched(t *testing.T) {
	ctx := context.Background()
	w := newWorld(t, apiKey)
	m := w.movie("Totally Unknown Film", 2001) // the fake search only knows The Matrix

	out, err := w.svc.RefreshMovie(ctx, m.ID)
	if err != nil || out != metadata.OutcomeUnmatched {
		t.Fatalf("RefreshMovie = %v, %v; want unmatched", out, err)
	}
	got := w.get(m.ID)
	if got.MatchStatus != catalog.MatchUnmatched || got.Overview != "" || !got.MetadataUpdatedAt.IsZero() {
		t.Errorf("an unmatched movie was modified: %+v", got)
	}
	if ids, _ := w.store.ExternalIDs(ctx, catalog.OwnerMovie, m.ID); len(ids) != 0 {
		t.Errorf("external ids written for an unmatched movie: %v", ids)
	}
	if w.details.Load() != 0 || w.images.Load() != 0 {
		t.Error("an unmatched movie fetched details or images")
	}
}

func TestRefreshWithoutAPIKeySkipsSilently(t *testing.T) {
	ctx := context.Background()
	w := newWorld(t, "") // no key configured
	m := w.movie("The Matrix", 1999)

	out, err := w.svc.RefreshMovie(ctx, m.ID)
	if err != nil || out != metadata.OutcomeSkipped {
		t.Fatalf("RefreshMovie = %v, %v; want skipped without error", out, err)
	}
	if n := w.searches.Load() + w.details.Load() + w.configs.Load(); n != 0 {
		t.Errorf("%d requests were made without an API key", n)
	}
	if got := w.get(m.ID); got.MatchStatus != catalog.MatchUnmatched || got.Overview != "" {
		t.Errorf("movie modified without a key: %+v", got)
	}
}

func TestRefreshWithWrongAPIKeyFailsWithoutLeakingIt(t *testing.T) {
	ctx := context.Background()
	w := newWorld(t, "wrong-key-value")
	m := w.movie("The Matrix", 1999)

	_, err := w.svc.RefreshMovie(ctx, m.ID)
	if err == nil {
		t.Fatal("a rejected key produced no error")
	}
	if strings.Contains(err.Error(), "wrong-key-value") {
		t.Errorf("the API key appears in the error: %v", err)
	}
	if got := w.get(m.ID); got.MatchStatus != catalog.MatchUnmatched || got.Overview != "" {
		t.Errorf("movie modified after a failed refresh: %+v", got)
	}
}

func TestRefreshLibraryEndToEnd(t *testing.T) {
	ctx := context.Background()
	w := newWorld(t, apiKey)
	w.movie("The Matrix", 1999)
	w.movie("Totally Unknown Film", 2001)
	manual := w.movie("Hand Edited", 2010)
	if err := w.store.SetMatchStatus(ctx, manual.ID, catalog.MatchManual); err != nil {
		t.Fatal(err)
	}

	var last metadata.Progress
	res, err := w.svc.RefreshLibrary(ctx, w.lib.ID, func(p metadata.Progress) { last = p })
	if err != nil {
		t.Fatal(err)
	}
	if res.Matched != 1 || res.Unmatched != 1 || res.Skipped != 1 || res.Failed != 0 {
		t.Errorf("Result = %+v", res)
	}
	if last.Done != 3 || last.Total != 3 {
		t.Errorf("final progress = %+v", last)
	}
}
