package browse

import (
	"bytes"
	"context"
	"encoding/base64"
	"encoding/json"
	"io"
	"log/slog"
	"net/http"
	"net/http/httptest"
	"net/url"
	"os"
	"path/filepath"
	"sort"
	"strings"
	"testing"
	"time"

	"github.com/kownip/moss/internal/catalog"
	"github.com/kownip/moss/internal/platform/api"
	"github.com/kownip/moss/internal/platform/db/dbtest"
)

func newTestStore(t *testing.T) *catalog.Store {
	t.Helper()
	database := dbtest.Open(t)
	return catalog.NewStore(database)
}

type env struct {
	t       *testing.T
	store   *catalog.Store
	dataDir string
	ts      *httptest.Server
}

func newEnv(t *testing.T) *env { return newEnvAt(t, t.TempDir()) }

func newEnvAt(t *testing.T, dataDir string) *env {
	t.Helper()
	store := newTestStore(t)
	mux := api.NewMux()
	New(store, dataDir, slog.New(slog.NewTextHandler(io.Discard, nil))).Routes(mux)
	ts := httptest.NewServer(mux)
	t.Cleanup(ts.Close)
	return &env{t: t, store: store, dataDir: dataDir, ts: ts}
}

func (e *env) library() catalog.Library {
	e.t.Helper()
	l := catalog.Library{Name: "Films", Kind: catalog.KindMovies, RootPath: "/secret/library/root"}
	if err := e.store.CreateLibrary(context.Background(), &l); err != nil {
		e.t.Fatal(err)
	}
	return l
}

func (e *env) movie(lib catalog.Library, title string) catalog.Movie {
	e.t.Helper()
	m := catalog.Movie{LibraryID: lib.ID, Title: title, SortTitle: title}
	if err := e.store.CreateMovie(context.Background(), &m); err != nil {
		e.t.Fatal(err)
	}
	return m
}

func (e *env) file(lib catalog.Library, m catalog.Movie, rel string) catalog.VideoFile {
	e.t.Helper()
	f := catalog.VideoFile{
		OwnerKind: catalog.OwnerMovie, OwnerID: m.ID, LibraryID: lib.ID, RelPath: rel,
		Size: 100, MTime: time.UnixMilli(1000), Version: "v1",
	}
	if err := e.store.SaveVideoFile(context.Background(), &f, nil); err != nil {
		e.t.Fatal(err)
	}
	return f
}

// setImage records an image; rel is used verbatim so tests can supply unsafe
// paths.
func (e *env) setImage(movieID, kind, rel string) catalog.Image {
	e.t.Helper()
	ctx := context.Background()
	if err := e.store.ReplaceImages(ctx, catalog.OwnerMovie, movieID, kind, []catalog.Image{{FilePath: rel}}); err != nil {
		e.t.Fatal(err)
	}
	images, err := e.store.ListImages(ctx, catalog.OwnerMovie, movieID)
	if err != nil {
		e.t.Fatal(err)
	}
	for _, img := range images {
		if img.Kind == kind {
			return img
		}
	}
	e.t.Fatalf("no %s image recorded", kind)
	return catalog.Image{}
}

func (e *env) writeFile(rel string, content []byte) {
	e.t.Helper()
	p := filepath.Join(e.dataDir, filepath.FromSlash(rel))
	if err := os.MkdirAll(filepath.Dir(p), 0o755); err != nil {
		e.t.Fatal(err)
	}
	if err := os.WriteFile(p, content, 0o644); err != nil {
		e.t.Fatal(err)
	}
}

func request(t *testing.T, method, target string, header map[string]string) (*http.Response, []byte) {
	t.Helper()
	req, err := http.NewRequest(method, target, nil)
	if err != nil {
		t.Fatal(err)
	}
	for k, v := range header {
		req.Header.Set(k, v)
	}
	resp, err := http.DefaultClient.Do(req)
	if err != nil {
		t.Fatal(err)
	}
	defer resp.Body.Close()
	body, err := io.ReadAll(resp.Body)
	if err != nil {
		t.Fatal(err)
	}
	return resp, body
}

func errorCode(t *testing.T, raw []byte) string {
	t.Helper()
	var body struct {
		Error struct {
			Code string `json:"code"`
		} `json:"error"`
	}
	if err := json.Unmarshal(raw, &body); err != nil {
		t.Fatalf("error body is not JSON: %v: %s", err, raw)
	}
	return body.Error.Code
}

type listItemBody struct {
	ID            string    `json:"id"`
	Title         string    `json:"title"`
	Year          int       `json:"year"`
	RuntimeS      int       `json:"runtime_s"`
	ContentRating string    `json:"content_rating"`
	Genres        []string  `json:"genres"`
	PosterURL     string    `json:"poster_url"`
	Playable      bool      `json:"playable"`
	AddedAt       time.Time `json:"added_at"`
}

type listBody struct {
	Items      []listItemBody `json:"items"`
	NextCursor *string        `json:"next_cursor"`
}

func (e *env) list(libraryID string, params url.Values) (int, listBody, []byte) {
	e.t.Helper()
	target := e.ts.URL + "/api/v1/libraries/" + libraryID + "/titles"
	if len(params) > 0 {
		target += "?" + params.Encode()
	}
	resp, raw := request(e.t, http.MethodGet, target, nil)
	var body listBody
	if len(raw) > 0 {
		if err := json.Unmarshal(raw, &body); err != nil {
			e.t.Fatalf("list response is not JSON: %v: %s", err, raw)
		}
	}
	return resp.StatusCode, body, raw
}

func TestListMoviesPagination(t *testing.T) {
	e := newEnv(t)
	lib := e.library()

	type key struct{ sortTitle, id, title string }
	var keys []key
	titles := []string{
		`Le "Fabuleux" Destin d'Amélie`,
		`Le "Fabuleux" Destin d'Amélie`,
		"Alien", "Arrival", "Brazil", "Dune", "Up", "Zodiac",
	}
	for i, title := range titles {
		m := e.movie(lib, title)
		e.file(lib, m, "film-"+string(rune('a'+i))+".mkv")
		keys = append(keys, key{m.SortTitle, m.ID, m.Title})
	}
	sort.Slice(keys, func(i, j int) bool {
		if keys[i].sortTitle != keys[j].sortTitle {
			return keys[i].sortTitle < keys[j].sortTitle
		}
		return keys[i].id < keys[j].id
	})

	var got []string
	cursor := ""
	for pages := 0; ; pages++ {
		if pages > len(titles) {
			t.Fatal("pagination did not terminate")
		}
		params := url.Values{"limit": {"2"}}
		if cursor != "" {
			params.Set("cursor", cursor)
		}
		status, body, raw := e.list(lib.ID, params)
		if status != http.StatusOK {
			t.Fatalf("page %d = %d %s", pages, status, raw)
		}
		for _, item := range body.Items {
			got = append(got, item.Title)
			if item.Genres == nil {
				t.Errorf("genres is null: %s", raw)
			}
		}
		if body.NextCursor == nil {
			break
		}
		cursor = *body.NextCursor
	}
	var want []string
	for _, k := range keys {
		want = append(want, k.title)
	}
	if len(got) != len(want) {
		t.Fatalf("titles = %d, want %d", len(got), len(want))
	}
	for i := range want {
		if got[i] != want[i] {
			t.Fatalf("position %d = %q, want %q", i, got[i], want[i])
		}
	}
}

func TestListMoviesItemShape(t *testing.T) {
	e := newEnv(t)
	lib := e.library()

	full := catalog.Movie{
		LibraryID: lib.ID, Title: "Dune", SortTitle: "dune", Year: 2021, RuntimeS: 9300,
		ContentRating: "PG-13", Genres: []string{"Science Fiction"},
	}
	if err := e.store.CreateMovie(context.Background(), &full); err != nil {
		t.Fatal(err)
	}
	f := e.file(lib, full, "dune.mkv")
	f.ProbedAt = time.UnixMilli(2000)
	if err := e.store.SaveVideoFile(context.Background(), &f, nil); err != nil {
		t.Fatal(err)
	}
	if err := e.store.ReplaceImages(context.Background(), catalog.OwnerMovie, full.ID, catalog.ImagePoster,
		[]catalog.Image{{FilePath: "images/dune/poster.jpg"}}); err != nil {
		t.Fatal(err)
	}
	sparse := e.movie(lib, "Sparse") // no year, runtime, rating, genres or poster
	e.file(lib, sparse, "sparse.mkv")

	status, body, raw := e.list(lib.ID, url.Values{})
	if status != http.StatusOK || len(body.Items) != 2 {
		t.Fatalf("list = %d %s", status, raw)
	}
	items := map[string]listItemBody{}
	for _, item := range body.Items {
		items[item.Title] = item
	}
	got := items["Dune"]
	wantPoster := "/images/movies/" + full.ID + "/poster"
	if got.ID != full.ID || got.Year != 2021 || got.RuntimeS != 9300 || got.ContentRating != "PG-13" ||
		!got.Playable || got.PosterURL != wantPoster || len(got.Genres) != 1 || got.AddedAt.IsZero() {
		t.Errorf("full item = %+v", got)
	}

	// Absent values are omitted, not sent as zeros.
	var rawItems struct {
		Items []map[string]json.RawMessage `json:"items"`
	}
	if err := json.Unmarshal(raw, &rawItems); err != nil {
		t.Fatal(err)
	}
	for _, item := range rawItems.Items {
		var title string
		json.Unmarshal(item["title"], &title)
		if title != "Sparse" {
			continue
		}
		for _, key := range []string{"year", "runtime_s", "content_rating", "poster_url"} {
			if _, ok := item[key]; ok {
				t.Errorf("sparse item sends %q: %s", key, item[key])
			}
		}
		if string(item["genres"]) != "[]" {
			t.Errorf("sparse genres = %s, want []", item["genres"])
		}
		if string(item["playable"]) != "false" {
			t.Errorf("sparse playable = %s, want false", item["playable"])
		}
	}
}

func TestListMoviesLimit(t *testing.T) {
	e := newEnv(t)
	lib := e.library()
	m := e.movie(lib, "Only")
	e.file(lib, m, "only.mkv")

	tests := []struct {
		limit  string
		status int
		code   string
	}{
		{"", 200, ""},
		{"1", 200, ""},
		{"200", 200, ""},
		{"0", 400, "invalid_limit"},
		{"-1", 400, "invalid_limit"},
		{"201", 400, "invalid_limit"},
		{"abc", 400, "invalid_limit"},
	}
	for _, tc := range tests {
		t.Run("limit="+tc.limit, func(t *testing.T) {
			params := url.Values{}
			if tc.limit != "" {
				params.Set("limit", tc.limit)
			}
			status, _, raw := e.list(lib.ID, params)
			if status != tc.status {
				t.Fatalf("limit %q = %d %s, want %d", tc.limit, status, raw, tc.status)
			}
			if tc.code != "" && errorCode(t, raw) != tc.code {
				t.Errorf("limit %q code = %q, want %q", tc.limit, errorCode(t, raw), tc.code)
			}
		})
	}
}

func TestListMoviesInvalidCursor(t *testing.T) {
	e := newEnv(t)
	lib := e.library()
	encode := func(s string) string { return base64.RawURLEncoding.EncodeToString([]byte(s)) }
	for _, cursor := range []string{
		"%%%",
		encode("not json"),
		encode(`[1,2]`),
		encode(`{"sort_title":1}`),
	} {
		t.Run(cursor, func(t *testing.T) {
			status, _, raw := e.list(lib.ID, url.Values{"cursor": {cursor}})
			if status != http.StatusBadRequest || errorCode(t, raw) != "invalid_cursor" {
				t.Errorf("cursor %q = %d %s", cursor, status, raw)
			}
		})
	}
}

func TestListMoviesSearch(t *testing.T) {
	e := newEnv(t)
	lib := e.library()
	for _, title := range []string{"The Dark Knight", "Arrival", "100% Wolf", "1000 Places"} {
		m := e.movie(lib, title)
		e.file(lib, m, m.ID+".mkv")
	}

	tests := []struct {
		query string
		want  []string
	}{
		{"dark", []string{"The Dark Knight"}},
		{"DARK", []string{"The Dark Knight"}},
		{"100%", []string{"100% Wolf"}},
		{"arr", []string{"Arrival"}},
		{"nothing", nil},
	}
	for _, tc := range tests {
		t.Run(tc.query, func(t *testing.T) {
			status, body, raw := e.list(lib.ID, url.Values{"q": {tc.query}})
			if status != http.StatusOK {
				t.Fatalf("= %d %s", status, raw)
			}
			var got []string
			for _, item := range body.Items {
				got = append(got, item.Title)
			}
			sort.Strings(got)
			sort.Strings(tc.want)
			if strings.Join(got, ",") != strings.Join(tc.want, ",") {
				t.Errorf("q=%q = %v, want %v", tc.query, got, tc.want)
			}
		})
	}

	if status, _, raw := e.list(lib.ID, url.Values{"q": {strings.Repeat("x", 201)}}); status != 400 || errorCode(t, raw) != "invalid_query" {
		t.Errorf("over-long q = %d %s", status, raw)
	}
	if status, _, _ := e.list(lib.ID, url.Values{"q": {strings.Repeat("x", 200)}}); status != 200 {
		t.Errorf("200-character q = %d, want 200", status)
	}
}

func TestListMoviesEmptyAndUnknownLibrary(t *testing.T) {
	e := newEnv(t)
	lib := e.library()

	status, body, raw := e.list(lib.ID, url.Values{})
	if status != http.StatusOK || len(body.Items) != 0 || body.NextCursor != nil {
		t.Fatalf("empty library = %d %s", status, raw)
	}
	if !bytes.Contains(raw, []byte(`"items":[]`)) || !bytes.Contains(raw, []byte(`"next_cursor":null`)) {
		t.Errorf("empty library body = %s", raw)
	}

	status, _, raw = e.list("no-such-library", url.Values{})
	if status != http.StatusNotFound || errorCode(t, raw) != "not_found" {
		t.Errorf("unknown library = %d %s", status, raw)
	}
}

type ratingBody struct {
	Source string  `json:"source"`
	Value  float64 `json:"value"`
	Votes  int     `json:"votes"`
}

type trackBody struct {
	Type     string `json:"type"`
	Number   int    `json:"number"`
	Codec    string `json:"codec"`
	Language string `json:"language"`
	Title    string `json:"title"`
	Default  bool   `json:"default"`
	Forced   bool   `json:"forced"`
	Channels int    `json:"channels"`
	Width    int    `json:"width"`
	Height   int    `json:"height"`
}

type fileBody struct {
	ID         string      `json:"id"`
	Edition    string      `json:"edition"`
	Container  string      `json:"container"`
	DurationMS int64       `json:"duration_ms"`
	Size       int64       `json:"size"`
	Playable   bool        `json:"playable"`
	Tracks     []trackBody `json:"tracks"`
}

type movieBody struct {
	ID                  string            `json:"id"`
	LibraryID           string            `json:"library_id"`
	Title               string            `json:"title"`
	OriginalTitle       string            `json:"original_title"`
	OriginalLanguage    string            `json:"original_language"`
	Year                int               `json:"year"`
	ReleaseDate         string            `json:"release_date"`
	RuntimeS            int               `json:"runtime_s"`
	Status              string            `json:"status"`
	Overview            string            `json:"overview"`
	Tagline             string            `json:"tagline"`
	Homepage            string            `json:"homepage"`
	ContentRating       string            `json:"content_rating"`
	Adult               bool              `json:"adult"`
	Ratings             []ratingBody      `json:"ratings"`
	Genres              []string          `json:"genres"`
	Keywords            []string          `json:"keywords"`
	ProductionCompanies []string          `json:"production_companies"`
	ProductionCountries []string          `json:"production_countries"`
	SpokenLanguages     []string          `json:"spoken_languages"`
	CollectionName      string            `json:"collection_name"`
	MatchStatus         string            `json:"match_status"`
	ExternalIDs         map[string]string `json:"external_ids"`
	PosterURL           string            `json:"poster_url"`
	BackdropURL         string            `json:"backdrop_url"`
	LogoURL             string            `json:"logo_url"`
	AddedAt             time.Time         `json:"added_at"`
	MetadataUpdatedAt   time.Time         `json:"metadata_updated_at"`
	Files               []fileBody        `json:"files"`
}

func TestMovieDetail(t *testing.T) {
	e := newEnv(t)
	ctx := context.Background()
	lib := e.library()
	m := catalog.Movie{
		LibraryID: lib.ID, Title: "Dune", SortTitle: "dune", Year: 2021,
		OriginalTitle: "Dune: Part One", OriginalLanguage: "en", ReleaseDate: "2021-10-22",
		RuntimeS: 9300, Status: "Released", Overview: "Spice.", Tagline: "Long live the fighters.",
		Homepage: "https://example.com/dune", ContentRating: "PG-13", Adult: true,
		Ratings:             json.RawMessage(`[{"source":"tmdb","value":8.1,"votes":1234}]`),
		Genres:              []string{"Science Fiction"},
		Keywords:            []string{"spice"},
		ProductionCompanies: []string{"Legendary"},
		ProductionCountries: []string{"US"},
		SpokenLanguages:     []string{"en"},
		CollectionName:      "Dune Collection",
		MetadataUpdatedAt:   time.UnixMilli(1_700_000_000_000),
	}
	if err := e.store.CreateMovie(ctx, &m); err != nil {
		t.Fatal(err)
	}
	if err := e.store.SetMatchStatus(ctx, m.ID, catalog.MatchManual); err != nil {
		t.Fatal(err)
	}
	if err := e.store.SetExternalID(ctx, catalog.OwnerMovie, m.ID, "tmdb", "438631"); err != nil {
		t.Fatal(err)
	}
	if err := e.store.SetExternalID(ctx, catalog.OwnerMovie, m.ID, "imdb", "tt1160419"); err != nil {
		t.Fatal(err)
	}

	e.writeFile("images/"+m.ID+"/poster.jpg", []byte("poster"))
	e.writeFile("images/"+m.ID+"/backdrop.png", []byte("backdrop"))
	e.setImage(m.ID, catalog.ImagePoster, "images/"+m.ID+"/poster.jpg")
	e.setImage(m.ID, catalog.ImageBackdrop, "images/"+m.ID+"/backdrop.png")
	e.writeFile("images/"+m.ID+"/logo.png", []byte("logo"))
	e.setImage(m.ID, catalog.ImageLogo, "images/"+m.ID+"/logo.png")

	live := catalog.VideoFile{
		OwnerKind: catalog.OwnerMovie, OwnerID: m.ID, LibraryID: lib.ID,
		RelPath: "secret/dune-4k.mkv", Size: 12345, MTime: time.UnixMilli(1000), Version: "v1",
		Edition: "4K", Container: "matroska", DurationMS: 9_000_000, ProbedAt: time.UnixMilli(2000),
	}
	tracks := []catalog.Track{
		{Type: "video", Number: 1, Codec: "hevc", Default: true, Width: 3840, Height: 2160},
		{Type: "audio", Number: 2, Codec: "eac3", Language: "eng", Title: "Surround", Channels: 6},
	}
	if err := e.store.SaveVideoFile(ctx, &live, tracks); err != nil {
		t.Fatal(err)
	}
	old := catalog.VideoFile{
		OwnerKind: catalog.OwnerMovie, OwnerID: m.ID, LibraryID: lib.ID,
		RelPath: "secret/dune-1080p.mkv", Size: 999, MTime: time.UnixMilli(1000), Version: "v1",
	}
	if err := e.store.SaveVideoFile(ctx, &old, nil); err != nil {
		t.Fatal(err)
	}
	if err := e.store.MarkFileRemoved(ctx, old.ID, time.UnixMilli(3000)); err != nil {
		t.Fatal(err)
	}

	resp, raw := request(t, http.MethodGet, e.ts.URL+"/api/v1/movies/"+m.ID, nil)
	if resp.StatusCode != http.StatusOK {
		t.Fatalf("detail = %d %s", resp.StatusCode, raw)
	}
	var got movieBody
	if err := json.Unmarshal(raw, &got); err != nil {
		t.Fatalf("detail is not JSON: %v: %s", err, raw)
	}

	if got.ID != m.ID || got.LibraryID != lib.ID || got.Title != "Dune" || got.OriginalTitle != "Dune: Part One" ||
		got.OriginalLanguage != "en" || got.Year != 2021 || got.ReleaseDate != "2021-10-22" || got.RuntimeS != 9300 ||
		got.Status != "Released" || got.Overview != "Spice." || got.Tagline != "Long live the fighters." ||
		got.Homepage != "https://example.com/dune" || got.ContentRating != "PG-13" || !got.Adult ||
		got.CollectionName != "Dune Collection" || got.MatchStatus != catalog.MatchManual {
		t.Errorf("detail fields = %+v", got)
	}
	if len(got.Ratings) != 1 || got.Ratings[0] != (ratingBody{"tmdb", 8.1, 1234}) {
		t.Errorf("ratings = %+v", got.Ratings)
	}
	if len(got.Genres) != 1 || len(got.Keywords) != 1 || len(got.ProductionCompanies) != 1 ||
		len(got.ProductionCountries) != 1 || len(got.SpokenLanguages) != 1 {
		t.Errorf("lists = %+v", got)
	}
	if got.ExternalIDs["tmdb"] != "438631" || got.ExternalIDs["imdb"] != "tt1160419" || len(got.ExternalIDs) != 2 {
		t.Errorf("external ids = %v", got.ExternalIDs)
	}
	if got.PosterURL != "/images/movies/"+m.ID+"/poster" || got.BackdropURL != "/images/movies/"+m.ID+"/backdrop" {
		t.Errorf("image urls = %q %q", got.PosterURL, got.BackdropURL)
	}
	if got.LogoURL != "/images/movies/"+m.ID+"/logo" {
		t.Errorf("logo url = %q", got.LogoURL)
	}
	if response, body := request(t, http.MethodGet, e.ts.URL+got.LogoURL, nil); response.StatusCode != http.StatusOK || string(body) != "logo" {
		t.Errorf("logo = %d %q", response.StatusCode, body)
	}
	if got.AddedAt.IsZero() || !got.MetadataUpdatedAt.Equal(time.UnixMilli(1_700_000_000_000)) {
		t.Errorf("timestamps = %v %v", got.AddedAt, got.MetadataUpdatedAt)
	}
	if len(got.Files) != 1 {
		t.Fatalf("files = %+v, want the live file only", got.Files)
	}
	f := got.Files[0]
	if f.ID != live.ID || f.Edition != "4K" || f.Container != "matroska" ||
		f.DurationMS != 9_000_000 || f.Size != 12345 || !f.Playable {
		t.Errorf("file = %+v", f)
	}
	if len(f.Tracks) != 2 {
		t.Fatalf("tracks = %+v", f.Tracks)
	}
	byType := map[string]trackBody{}
	for _, tr := range f.Tracks {
		byType[tr.Type] = tr
	}
	if v := byType["video"]; v.Number != 1 || v.Codec != "hevc" || !v.Default || v.Width != 3840 || v.Height != 2160 {
		t.Errorf("video track = %+v", v)
	}
	if a := byType["audio"]; a.Number != 2 || a.Codec != "eac3" || a.Language != "eng" ||
		a.Title != "Surround" || a.Channels != 6 || a.Default || a.Forced {
		t.Errorf("audio track = %+v", a)
	}

	// Every documented field is present; lists are [] and no path leaks.
	var fields map[string]json.RawMessage
	if err := json.Unmarshal(raw, &fields); err != nil {
		t.Fatal(err)
	}
	for _, key := range []string{
		"id", "library_id", "title", "original_title", "original_language", "year", "release_date",
		"runtime_s", "status", "overview", "tagline", "homepage", "content_rating", "adult", "ratings",
		"genres", "keywords", "production_companies", "production_countries", "spoken_languages",
		"collection_name", "match_status", "external_ids", "poster_url", "backdrop_url", "added_at",
		"metadata_updated_at", "files",
	} {
		if _, ok := fields[key]; !ok {
			t.Errorf("detail is missing %q", key)
		}
	}
	for _, key := range []string{"ratings", "genres", "keywords", "production_companies",
		"production_countries", "spoken_languages", "files"} {
		if string(fields[key]) == "null" {
			t.Errorf("%s is null", key)
		}
	}
	text := string(raw)
	for _, leak := range []string{"rel_path", "secret/dune", lib.RootPath, `"version"`, `"media_info"`, `"mtime`} {
		if strings.Contains(text, leak) {
			t.Errorf("detail leaks %q: %s", leak, text)
		}
	}
	// Boolean track flags are always present, even when false.
	var rawFiles struct {
		Files []struct {
			Tracks []map[string]json.RawMessage `json:"tracks"`
		} `json:"files"`
	}
	if err := json.Unmarshal(raw, &rawFiles); err != nil {
		t.Fatal(err)
	}
	for _, tr := range rawFiles.Files[0].Tracks {
		for _, key := range []string{"type", "number", "default", "forced"} {
			if _, ok := tr[key]; !ok {
				t.Errorf("track is missing %q: %v", key, tr)
			}
		}
	}
}

func TestMovieDetailEmptyListsAndOmittedFields(t *testing.T) {
	e := newEnv(t)
	lib := e.library()
	m := e.movie(lib, "Bare")

	resp, raw := request(t, http.MethodGet, e.ts.URL+"/api/v1/movies/"+m.ID, nil)
	if resp.StatusCode != http.StatusOK {
		t.Fatalf("detail = %d %s", resp.StatusCode, raw)
	}
	text := string(raw)
	for _, list := range []string{"ratings", "genres", "keywords", "production_companies",
		"production_countries", "spoken_languages", "files"} {
		if !strings.Contains(text, `"`+list+`":[]`) {
			t.Errorf("%s is not []: %s", list, text)
		}
	}
	if !strings.Contains(text, `"external_ids":{}`) {
		t.Errorf("external_ids is not {}: %s", text)
	}
	for _, omitted := range []string{"poster_url", "backdrop_url", "metadata_updated_at"} {
		if strings.Contains(text, `"`+omitted+`"`) {
			t.Errorf("%s is present: %s", omitted, text)
		}
	}
}

func TestMovieDetailNotFound(t *testing.T) {
	e := newEnv(t)
	resp, raw := request(t, http.MethodGet, e.ts.URL+"/api/v1/movies/no-such-movie", nil)
	if resp.StatusCode != http.StatusNotFound || errorCode(t, raw) != "not_found" {
		t.Errorf("unknown movie = %d %s", resp.StatusCode, raw)
	}
}

func TestServeImage(t *testing.T) {
	base := t.TempDir()
	// Nested so ../../outside.jpg resolves next to this directory.
	dataDir := filepath.Join(base, "x", "data")
	e := newEnvAt(t, dataDir)
	outside := filepath.Join(base, "outside.jpg")
	if err := os.WriteFile(outside, []byte("outside"), 0o644); err != nil {
		t.Fatal(err)
	}

	t.Run("bytes and headers", func(t *testing.T) {
		lib := e.library()
		m := e.movie(lib, "Poster")
		e.writeFile("images/"+m.ID+"/poster.jpg", []byte("poster bytes"))
		img := e.setImage(m.ID, catalog.ImagePoster, "images/"+m.ID+"/poster.jpg")
		target := e.ts.URL + "/images/movies/" + m.ID + "/poster"

		resp, body := request(t, http.MethodGet, target, nil)
		if resp.StatusCode != http.StatusOK || string(body) != "poster bytes" {
			t.Fatalf("GET poster = %d %q", resp.StatusCode, body)
		}
		if got := resp.Header.Get("Content-Type"); got != "image/jpeg" {
			t.Errorf("Content-Type = %q", got)
		}
		if got, want := resp.Header.Get("ETag"), `"`+img.ID+`"`; got != want {
			t.Errorf("ETag = %q, want %q", got, want)
		}
		if got := resp.Header.Get("Cache-Control"); got != "private, no-cache" {
			t.Errorf("Cache-Control = %q", got)
		}

		resp, body = request(t, http.MethodGet, target, map[string]string{"If-None-Match": resp.Header.Get("ETag")})
		if resp.StatusCode != http.StatusNotModified || len(body) != 0 {
			t.Errorf("conditional GET = %d %q, want 304 with no body", resp.StatusCode, body)
		}

		resp, body = request(t, http.MethodHead, target, nil)
		if resp.StatusCode != http.StatusOK || len(body) != 0 {
			t.Errorf("HEAD = %d %q, want 200 with no body", resp.StatusCode, body)
		}
	})

	t.Run("content types", func(t *testing.T) {
		lib := e.library()
		for ext, want := range map[string]string{
			".jpg": "image/jpeg", ".jpeg": "image/jpeg", ".png": "image/png", ".webp": "image/webp",
		} {
			m := e.movie(lib, "Type "+ext)
			rel := "images/" + m.ID + "/poster" + ext
			e.writeFile(rel, []byte("bytes"))
			e.setImage(m.ID, catalog.ImagePoster, rel)
			resp, _ := request(t, http.MethodGet, e.ts.URL+"/images/movies/"+m.ID+"/poster", nil)
			if resp.StatusCode != http.StatusOK || resp.Header.Get("Content-Type") != want {
				t.Errorf("%s = %d %q, want %s", ext, resp.StatusCode, resp.Header.Get("Content-Type"), want)
			}
		}
	})

	t.Run("absent backdrop", func(t *testing.T) {
		lib := e.library()
		m := e.movie(lib, "No Backdrop")
		resp, raw := request(t, http.MethodGet, e.ts.URL+"/images/movies/"+m.ID+"/backdrop", nil)
		if resp.StatusCode != http.StatusNotFound || errorCode(t, raw) != "not_found" {
			t.Errorf("absent backdrop = %d %s", resp.StatusCode, raw)
		}
	})

	t.Run("unsafe and missing paths", func(t *testing.T) {
		lib := e.library()

		// ../../outside.jpg exists, but is outside the data directory.
		m := e.movie(lib, "Relative Escape")
		e.setImage(m.ID, catalog.ImagePoster, "../../outside.jpg")
		if resp, raw := request(t, http.MethodGet, e.ts.URL+"/images/movies/"+m.ID+"/poster", nil); resp.StatusCode != 404 {
			t.Errorf("relative escape = %d %s", resp.StatusCode, raw)
		}

		// An absolute path is not local either, even when the file exists.
		m = e.movie(lib, "Absolute Escape")
		absolute, err := filepath.Abs(outside)
		if err != nil {
			t.Fatal(err)
		}
		e.setImage(m.ID, catalog.ImagePoster, absolute)
		if resp, raw := request(t, http.MethodGet, e.ts.URL+"/images/movies/"+m.ID+"/poster", nil); resp.StatusCode != 404 {
			t.Errorf("absolute escape = %d %s", resp.StatusCode, raw)
		}

		// The record exists but the file does not.
		m = e.movie(lib, "Missing File")
		e.setImage(m.ID, catalog.ImagePoster, "images/"+m.ID+"/poster.jpg")
		if resp, raw := request(t, http.MethodGet, e.ts.URL+"/images/movies/"+m.ID+"/poster", nil); resp.StatusCode != 404 {
			t.Errorf("missing file = %d %s", resp.StatusCode, raw)
		}

		// An unsupported extension is refused even when the file exists.
		m = e.movie(lib, "Unsupported")
		e.writeFile("images/"+m.ID+"/poster.gif", []byte("gif"))
		e.setImage(m.ID, catalog.ImagePoster, "images/"+m.ID+"/poster.gif")
		if resp, raw := request(t, http.MethodGet, e.ts.URL+"/images/movies/"+m.ID+"/poster", nil); resp.StatusCode != 404 {
			t.Errorf("unsupported extension = %d %s", resp.StatusCode, raw)
		}
	})
}

// A raw, malformed query string must be refused, not ignored (Go's
// URL.Query() would drop it and serve the unfiltered first page).
func TestListMoviesMalformedQueryString(t *testing.T) {
	e := newEnv(t)
	lib := e.library()
	e.file(lib, e.movie(lib, "Dune"), "Dune.mkv")
	for _, rawQuery := range []string{"cursor=%%%", "limit=1&q=%zz", "q=%"} {
		t.Run(rawQuery, func(t *testing.T) {
			resp, raw := request(t, "GET", e.ts.URL+"/api/v1/libraries/"+lib.ID+"/titles?"+rawQuery, nil)
			if resp.StatusCode != http.StatusBadRequest || errorCode(t, raw) != "invalid_query_string" {
				t.Errorf("?%s = %d %s", rawQuery, resp.StatusCode, raw)
			}
		})
	}
}
