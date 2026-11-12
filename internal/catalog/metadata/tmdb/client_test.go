package tmdb

import (
	"context"
	"encoding/json"
	"errors"
	"net/http"
	"net/http/httptest"
	"os"
	"reflect"
	"strings"
	"sync"
	"sync/atomic"
	"testing"
	"time"

	"github.com/kownip/moss/internal/catalog/metadata"
	"github.com/kownip/moss/internal/platform/secrets"
)

const testKey = "0123456789abcdef0123456789abcdef"

func fixture(t *testing.T, name string) []byte {
	t.Helper()
	b, err := os.ReadFile("testdata/" + name)
	if err != nil {
		t.Fatal(err)
	}
	return b
}

// fake serves the fixtures and records every request.
type fake struct {
	t    *testing.T
	srv  *httptest.Server
	mu   sync.Mutex
	reqs []*http.Request
	// override, if set, handles a request first; returning true means handled.
	override func(w http.ResponseWriter, r *http.Request) bool
}

func newFake(t *testing.T) *fake {
	f := &fake{t: t}
	movie, search, cfg := fixture(t, "movie.json"), fixture(t, "search.json"), fixture(t, "configuration.json")
	tv, tvSearch, tvSeason := fixture(t, "tv.json"), fixture(t, "tv_search.json"), fixture(t, "tv_season.json")
	collection := fixture(t, "collection.json")
	f.srv = httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		f.mu.Lock()
		f.reqs = append(f.reqs, r)
		ov := f.override
		f.mu.Unlock()
		if ov != nil && ov(w, r) {
			return
		}
		switch r.URL.Path {
		case "/search/movie":
			w.Write(search)
		case "/movie/603":
			w.Write(movie)
		case "/search/tv":
			w.Write(tvSearch)
		case "/tv/1399":
			w.Write(tv)
		case "/tv/1399/season/1":
			w.Write(tvSeason)
		case "/collection/2344":
			w.Write(collection)
		case "/configuration":
			w.Write(cfg)
		default:
			http.NotFound(w, r)
		}
	}))
	t.Cleanup(f.srv.Close)
	return f
}

func (f *fake) client(cfg Config) *Client {
	cfg.BaseURL = f.srv.URL
	c := New(cfg)
	c.backoff = time.Millisecond
	return c
}

func (f *fake) count(path string) int {
	f.mu.Lock()
	defer f.mu.Unlock()
	n := 0
	for _, r := range f.reqs {
		if r.URL.Path == path {
			n++
		}
	}
	return n
}

func (f *fake) last() *http.Request {
	f.mu.Lock()
	defer f.mu.Unlock()
	return f.reqs[len(f.reqs)-1]
}

func keyed() Config { return Config{APIKey: secrets.New(testKey)} }

func TestName(t *testing.T) {
	if got := New(Config{}).Name(); got != "tmdb" {
		t.Fatalf("Name = %q", got)
	}
}

func TestSearchMovie(t *testing.T) {
	tests := []struct {
		name     string
		q        metadata.Query
		wantYear string
	}{
		{"with year", metadata.Query{Title: "The Matrix", Year: 1999}, "1999"},
		{"without year", metadata.Query{Title: "The Matrix"}, ""},
	}
	for _, tt := range tests {
		t.Run(tt.name, func(t *testing.T) {
			f := newFake(t)
			got, err := f.client(keyed()).SearchMovie(context.Background(), tt.q)
			if err != nil {
				t.Fatal(err)
			}
			want := []metadata.Candidate{
				{ExternalID: "603", Title: "The Matrix", Year: 1999, Popularity: 85.5, OriginalTitle: "The Matrix", Date: "1999-03-30"},
				{ExternalID: "624860", Title: "The Matrix Resurrections", Year: 0, Popularity: 60.1, OriginalTitle: "The Matrix Resurrections"},
			}
			if !reflect.DeepEqual(got, want) {
				t.Fatalf("got %+v, want %+v", got, want)
			}
			q := f.last().URL.Query()
			if q.Get("query") != "The Matrix" || q.Get("language") != "en-US" {
				t.Errorf("query = %v", q)
			}
			if _, has := q["year"]; has != (tt.wantYear != "") || q.Get("year") != tt.wantYear {
				t.Errorf("year = %q (present=%v), want %q", q.Get("year"), has, tt.wantYear)
			}
		})
	}
}

func TestSearchMovieEmpty(t *testing.T) {
	f := newFake(t)
	f.override = func(w http.ResponseWriter, r *http.Request) bool {
		w.Write([]byte(`{"page":1,"results":[],"total_results":0}`))
		return true
	}
	got, err := f.client(keyed()).SearchMovie(context.Background(), metadata.Query{Title: "zzz"})
	if err != nil || len(got) != 0 {
		t.Fatalf("got %v, %v", got, err)
	}
}

func TestMovieMapping(t *testing.T) {
	f := newFake(t)
	got, err := f.client(keyed()).Movie(context.Background(), "603")
	if err != nil {
		t.Fatal(err)
	}
	raw := got.Raw
	if string(raw) != string(fixture(t, "movie.json")) {
		t.Error("Raw differs from the response body")
	}
	got.Raw, got.Posters, got.Backdrops = nil, nil, nil
	want := &metadata.MovieInfo{
		Provider:            "tmdb",
		ExternalID:          "603",
		OtherIDs:            map[string]string{"imdb": "tt0133093", "wikidata": "Q83495"},
		Title:               "The Matrix",
		OriginalTitle:       "The Matrix",
		OriginalLanguage:    "en",
		Year:                1999,
		ReleaseDate:         "1999-03-30",
		RuntimeS:            136 * 60,
		Status:              "Released",
		Overview:            "A hacker learns the truth.",
		Tagline:             "Welcome to the Real World.",
		Homepage:            "https://www.warnerbros.com/movies/matrix",
		ContentRating:       "R",
		Ratings:             []metadata.Rating{{Source: "tmdb", Value: 8.2, Votes: 25000}},
		Genres:              []string{"Action", "Science Fiction"},
		Keywords:            []string{"artificial intelligence", "dystopia"},
		ProductionCompanies: []string{"Village Roadshow Pictures", "Warner Bros. Pictures"},
		ProductionCountries: []string{"United States of America"},
		SpokenLanguages:     []string{"English", "French"},
		CollectionName:      "The Matrix Collection",
		Collection: &metadata.CollectionRef{Provider: "tmdb", ProviderID: "2344", Name: "The Matrix Collection",
			Overview: "Neo and the rebels fight the machines."},
	}
	if !reflect.DeepEqual(got, want) {
		t.Errorf("got  %+v\nwant %+v", got, want)
	}

	q := f.reqs[0].URL.Query()
	if q.Get("append_to_response") != "release_dates,keywords,images,external_ids,alternative_titles,translations,credits" ||
		q.Get("include_image_language") != "en,null" || q.Get("language") != "en-US" {
		t.Errorf("movie query = %v", q)
	}
}

func TestCertification(t *testing.T) {
	tests := []struct {
		region, want string
	}{
		{"", "R"}, // default US: theatrical R beats DVD NR and the empty premiere
		{"DE", "16"},
		{"de", "16"}, // case-insensitive
		{"FR", ""},   // region present, certification empty
		{"JP", ""},   // region absent
	}
	for _, tt := range tests {
		t.Run(tt.region+"->"+tt.want, func(t *testing.T) {
			f := newFake(t)
			cfg := keyed()
			cfg.Region = tt.region
			got, err := f.client(cfg).Movie(context.Background(), "603")
			if err != nil {
				t.Fatal(err)
			}
			if got.ContentRating != tt.want {
				t.Errorf("ContentRating = %q, want %q", got.ContentRating, tt.want)
			}
		})
	}
}

func TestImages(t *testing.T) {
	f := newFake(t)
	got, err := f.client(keyed()).Movie(context.Background(), "603")
	if err != nil {
		t.Fatal(err)
	}
	const base = "https://image.tmdb.org/t/p/"
	wantPosters := []metadata.ImageRef{
		{URL: base + "w780/p_en_high.jpg", Width: 1000, Height: 1500, Language: "en"},
		{URL: base + "w780/p_en_low.jpg", Width: 2000, Height: 3000, Language: "en"},
		{URL: base + "w780/p_null.jpg", Width: 2000, Height: 3000},
		{URL: base + "w780/p_de.jpg", Width: 1500, Height: 2250, Language: "de"},
	}
	wantBackdrops := []metadata.ImageRef{
		{URL: base + "original/bd_null_high.jpg", Width: 1920, Height: 1080},
		{URL: base + "original/bd_null_low.jpg", Width: 1920, Height: 1080},
		{URL: base + "original/bd_fr.jpg", Width: 1920, Height: 1080, Language: "fr"},
	}
	if !reflect.DeepEqual(got.Posters, wantPosters) {
		t.Errorf("posters = %+v", got.Posters)
	}
	if !reflect.DeepEqual(got.Backdrops, wantBackdrops) {
		t.Errorf("backdrops = %+v", got.Backdrops)
	}
}

func TestImageLanguagePreference(t *testing.T) {
	en, fr := "en", "fr"
	images := []tmdbImage{
		{FilePath: "english.jpg", Lang: &en, VoteAverage: 9},
		{FilePath: "textless.jpg", VoteAverage: 5},
		{FilePath: "french.jpg", Lang: &fr, VoteAverage: 10},
	}
	for _, tc := range []struct {
		name          string
		textlessFirst bool
		want          []string
	}{
		{"backdrop", true, []string{"textless.jpg", "english.jpg", "french.jpg"}},
		{"poster", false, []string{"english.jpg", "textless.jpg", "french.jpg"}},
	} {
		t.Run(tc.name, func(t *testing.T) {
			got := imageRefs(images, "https://example.test", "original", "en", tc.textlessFirst)
			for i, name := range tc.want {
				if got[i].URL != "https://example.test/original/"+name {
					t.Errorf("image %d = %q, want %q", i, got[i].URL, name)
				}
			}
		})
	}
}

func TestTitleLogos(t *testing.T) {
	for _, tc := range []struct{ name, path, fixture string }{
		{"movie", "/movie/603", "movie.json"},
		{"series", "/tv/1399", "tv.json"},
	} {
		t.Run(tc.name, func(t *testing.T) {
			f := newFake(t)
			var data map[string]any
			if err := json.Unmarshal(fixture(t, tc.fixture), &data); err != nil {
				t.Fatal(err)
			}
			data["images"].(map[string]any)["logos"] = []any{
				map[string]any{"file_path": "/other.png", "iso_639_1": nil, "vote_average": 9},
				map[string]any{"file_path": "/title.svg", "iso_639_1": "en", "vote_average": 2},
			}
			f.override = func(w http.ResponseWriter, r *http.Request) bool {
				if r.URL.Path != tc.path {
					return false
				}
				if err := json.NewEncoder(w).Encode(data); err != nil {
					t.Error(err)
				}
				return true
			}
			var logos []metadata.ImageRef
			if tc.name == "movie" {
				info, err := f.client(keyed()).Movie(context.Background(), "603")
				if err != nil {
					t.Fatal(err)
				}
				logos = info.Logos
			} else {
				info, err := f.client(keyed()).Series(context.Background(), "1399")
				if err != nil {
					t.Fatal(err)
				}
				logos = info.Logos
			}
			if len(logos) != 2 || logos[0].URL != "https://image.tmdb.org/t/p/original/title.png" {
				t.Fatalf("logos = %+v", logos)
			}
		})
	}
}

func TestImageSizeFallback(t *testing.T) {
	f := newFake(t)
	f.override = func(w http.ResponseWriter, r *http.Request) bool {
		if r.URL.Path != "/configuration" {
			return false
		}
		w.Write([]byte(`{"images":{"secure_base_url":"https://img.example/p/","poster_sizes":["w92","original"],"backdrop_sizes":["w300"]}}`))
		return true
	}
	got, err := f.client(keyed()).Movie(context.Background(), "603")
	if err != nil {
		t.Fatal(err)
	}
	if u := got.Posters[0].URL; u != "https://img.example/p/original/p_en_high.jpg" {
		t.Errorf("poster url = %s", u)
	}
	if u := got.Backdrops[0].URL; u != "https://img.example/p/original/bd_null_high.jpg" {
		t.Errorf("backdrop url = %s", u)
	}
}

func TestConfigurationFetchedOnce(t *testing.T) {
	f := newFake(t)
	c := f.client(keyed())
	var wg sync.WaitGroup
	for range 8 {
		wg.Add(1)
		go func() {
			defer wg.Done()
			if _, err := c.Movie(context.Background(), "603"); err != nil {
				t.Error(err)
			}
		}()
	}
	wg.Wait()
	if n := f.count("/configuration"); n != 1 {
		t.Fatalf("configuration fetched %d times, want 1", n)
	}
	if n := f.count("/movie/603"); n != 8 {
		t.Fatalf("movie fetched %d times, want 8", n)
	}
}

func TestMovieNotFound(t *testing.T) {
	f := newFake(t)
	c := f.client(keyed())
	if _, err := c.Movie(context.Background(), "999"); !errors.Is(err, metadata.ErrNotFound) {
		t.Fatalf("err = %v, want ErrNotFound", err)
	}
	if _, err := c.Movie(context.Background(), "../configuration"); !errors.Is(err, metadata.ErrNotFound) {
		t.Fatalf("bad id: err = %v, want ErrNotFound", err)
	}
	if n := f.count("/configuration"); n != 0 {
		t.Fatalf("bad id reached the server")
	}
}

func TestNotConfigured(t *testing.T) {
	f := newFake(t)
	c := f.client(Config{})
	if _, err := c.SearchMovie(context.Background(), metadata.Query{Title: "x"}); !errors.Is(err, metadata.ErrNotConfigured) {
		t.Errorf("SearchMovie err = %v", err)
	}
	if _, err := c.Movie(context.Background(), "603"); !errors.Is(err, metadata.ErrNotConfigured) {
		t.Errorf("Movie err = %v", err)
	}
	if len(f.reqs) != 0 {
		t.Errorf("server saw %d requests, want 0", len(f.reqs))
	}
}

func TestUnauthorizedDoesNotLeakKey(t *testing.T) {
	for _, status := range []int{http.StatusUnauthorized, http.StatusForbidden} {
		f := newFake(t)
		f.override = func(w http.ResponseWriter, r *http.Request) bool {
			http.Error(w, `{"status_message":"Invalid API key: "}`, status)
			return true
		}
		_, err := f.client(keyed()).Movie(context.Background(), "603")
		if err == nil || strings.Contains(err.Error(), testKey) {
			t.Fatalf("status %d: err = %v", status, err)
		}
		if !strings.Contains(err.Error(), "rejected") {
			t.Errorf("status %d: unclear error %q", status, err)
		}
	}
}

func TestTransportErrorDoesNotLeakKey(t *testing.T) {
	f := newFake(t)
	c := f.client(keyed())
	f.srv.Close() // connection refused; *url.Error would normally embed the URL
	_, err := c.SearchMovie(context.Background(), metadata.Query{Title: "x"})
	if err == nil {
		t.Fatal("expected error")
	}
	if strings.Contains(err.Error(), testKey) || strings.Contains(err.Error(), "api_key") {
		t.Fatalf("error leaks the key: %v", err)
	}

	// A bad base URL fails in NewRequest, which also embeds the URL.
	c = New(Config{APIKey: secrets.New(testKey), BaseURL: "http://bad host\x7f"})
	_, err = c.SearchMovie(context.Background(), metadata.Query{Title: "x"})
	if err == nil || strings.Contains(err.Error(), testKey) {
		t.Fatalf("bad URL error = %v", err)
	}
}

func TestRetryAfter429(t *testing.T) {
	f := newFake(t)
	var n atomic.Int32
	f.override = func(w http.ResponseWriter, r *http.Request) bool {
		if r.URL.Path == "/search/movie" && n.Add(1) <= 2 {
			w.Header().Set("Retry-After", "0")
			w.WriteHeader(http.StatusTooManyRequests)
			return true
		}
		return false
	}
	got, err := f.client(keyed()).SearchMovie(context.Background(), metadata.Query{Title: "x"})
	if err != nil || len(got) != 2 {
		t.Fatalf("got %v, %v", got, err)
	}
	if n.Load() != 3 {
		t.Errorf("requests = %d, want 3", n.Load())
	}
}

func TestRetry429GivesUp(t *testing.T) {
	f := newFake(t)
	f.override = func(w http.ResponseWriter, r *http.Request) bool {
		w.Header().Set("Retry-After", "0")
		w.WriteHeader(http.StatusTooManyRequests)
		return true
	}
	_, err := f.client(keyed()).SearchMovie(context.Background(), metadata.Query{Title: "x"})
	if err == nil {
		t.Fatal("expected error")
	}
	if n := f.count("/search/movie"); n != 1+max429Retries {
		t.Errorf("requests = %d, want %d", n, 1+max429Retries)
	}
}

func TestRetry5xx(t *testing.T) {
	f := newFake(t)
	var n atomic.Int32
	f.override = func(w http.ResponseWriter, r *http.Request) bool {
		if r.URL.Path == "/search/movie" && n.Add(1) == 1 {
			w.WriteHeader(http.StatusBadGateway)
			return true
		}
		return false
	}
	if _, err := f.client(keyed()).SearchMovie(context.Background(), metadata.Query{Title: "x"}); err != nil {
		t.Fatal(err)
	}
	if n.Load() != 2 {
		t.Errorf("requests = %d, want 2", n.Load())
	}
}

func TestRetry5xxGivesUp(t *testing.T) {
	f := newFake(t)
	f.override = func(w http.ResponseWriter, r *http.Request) bool {
		w.WriteHeader(http.StatusInternalServerError)
		return true
	}
	if _, err := f.client(keyed()).SearchMovie(context.Background(), metadata.Query{Title: "x"}); err == nil {
		t.Fatal("expected error")
	}
	if n := f.count("/search/movie"); n != 1+max5xxRetries {
		t.Errorf("requests = %d, want %d", n, 1+max5xxRetries)
	}
}

func TestOther4xxNotRetried(t *testing.T) {
	f := newFake(t)
	f.override = func(w http.ResponseWriter, r *http.Request) bool {
		w.WriteHeader(http.StatusUnprocessableEntity)
		return true
	}
	if _, err := f.client(keyed()).SearchMovie(context.Background(), metadata.Query{Title: "x"}); err == nil {
		t.Fatal("expected error")
	}
	if n := f.count("/search/movie"); n != 1 {
		t.Errorf("requests = %d, want 1", n)
	}
}

func TestContextCancelDuringRetryAfter(t *testing.T) {
	f := newFake(t)
	f.override = func(w http.ResponseWriter, r *http.Request) bool {
		w.Header().Set("Retry-After", "5")
		w.WriteHeader(http.StatusTooManyRequests)
		return true
	}
	ctx, cancel := context.WithTimeout(context.Background(), 50*time.Millisecond)
	defer cancel()
	start := time.Now()
	_, err := f.client(keyed()).SearchMovie(ctx, metadata.Query{Title: "x"})
	if !errors.Is(err, context.DeadlineExceeded) {
		t.Fatalf("err = %v, want deadline exceeded", err)
	}
	if time.Since(start) > 2*time.Second {
		t.Errorf("waited %v despite cancellation", time.Since(start))
	}
}

func TestRetryAfterParsing(t *testing.T) {
	tests := []struct {
		in   string
		want time.Duration
	}{
		{"2", 2 * time.Second},
		{"0", 0},
		{"120", maxRetryAfter},
		{"", time.Second},
		{"junk", time.Second},
		{"-5", 0},
	}
	for _, tt := range tests {
		if got := retryAfter(tt.in); got != tt.want {
			t.Errorf("retryAfter(%q) = %v, want %v", tt.in, got, tt.want)
		}
	}
}

func TestAuthStyles(t *testing.T) {
	const jwt = "eyJhbGciOiJIUzI1NiJ9.eyJhdWQiOiJ4In0.c2ln"
	tests := []struct {
		name       string
		key        string
		wantHeader string
		wantQuery  string
	}{
		{"v3 key in query", testKey, "", testKey},
		{"v4 token as bearer", jwt, "Bearer " + jwt, ""},
	}
	for _, tt := range tests {
		t.Run(tt.name, func(t *testing.T) {
			f := newFake(t)
			c := f.client(Config{APIKey: secrets.New(tt.key)})
			if _, err := c.Movie(context.Background(), "603"); err != nil {
				t.Fatal(err)
			}
			for _, r := range f.reqs { // includes /configuration
				if got := r.Header.Get("Authorization"); got != tt.wantHeader {
					t.Errorf("%s: Authorization = %q, want %q", r.URL.Path, got, tt.wantHeader)
				}
				if got := r.URL.Query().Get("api_key"); got != tt.wantQuery {
					t.Errorf("%s: api_key = %q, want %q", r.URL.Path, got, tt.wantQuery)
				}
				if got := r.Header.Get("User-Agent"); got != "moss" {
					t.Errorf("User-Agent = %q", got)
				}
			}
		})
	}
}

// Optional: MOSS_TEST_TMDB_KEY=<key> go test -run Live ./internal/catalog/metadata/tmdb/
func TestLiveSearch(t *testing.T) {
	key := os.Getenv("MOSS_TEST_TMDB_KEY")
	if key == "" {
		t.Skip("MOSS_TEST_TMDB_KEY not set")
	}
	c := New(Config{APIKey: secrets.New(key)})
	got, err := c.SearchMovie(context.Background(), metadata.Query{Title: "The Matrix", Year: 1999})
	if err != nil {
		t.Fatal(err)
	}
	if len(got) == 0 || got[0].ExternalID != "603" {
		t.Fatalf("unexpected results: %+v", got)
	}
	mi, err := c.Movie(context.Background(), got[0].ExternalID)
	if err != nil {
		t.Fatal(err)
	}
	if mi.Title != "The Matrix" || mi.Year != 1999 || len(mi.Posters) == 0 {
		t.Errorf("unexpected movie: %+v", mi)
	}
}

// A movie's collection gets its overview from the collection endpoint. The
// answer is cached per client, so a second movie of the same film series does
// not ask again.
func TestCollectionOverviewIsCachedPerClient(t *testing.T) {
	f := newFake(t)
	c := f.client(keyed())
	for range 2 {
		if _, err := c.Movie(context.Background(), "603"); err != nil {
			t.Fatal(err)
		}
	}
	if n := f.count("/collection/2344"); n != 1 {
		t.Errorf("collection requests = %d, want 1", n)
	}
}

// The overview is optional: when the collection endpoint fails, the movie
// still maps, with the overview left empty.
func TestCollectionOverviewFailureDoesNotFailTheMovie(t *testing.T) {
	f := newFake(t)
	f.override = func(w http.ResponseWriter, r *http.Request) bool {
		if r.URL.Path == "/collection/2344" {
			http.Error(w, "boom", http.StatusNotFound)
			return true
		}
		return false
	}
	got, err := f.client(keyed()).Movie(context.Background(), "603")
	if err != nil {
		t.Fatalf("Movie: %v", err)
	}
	if got.Collection == nil || got.Collection.ProviderID != "2344" || got.Collection.Overview != "" {
		t.Errorf("collection = %+v, want the ref with no overview", got.Collection)
	}
}
