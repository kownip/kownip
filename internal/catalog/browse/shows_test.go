package browse

import (
	"bytes"
	"context"
	"encoding/base64"
	"encoding/json"
	"fmt"
	"net/http"
	"net/url"
	"os"
	"path/filepath"
	"reflect"
	"sort"
	"strings"
	"testing"
	"time"

	"github.com/kownip/moss/internal/catalog"
)

func (e *env) showsLibrary() catalog.Library {
	e.t.Helper()
	l := catalog.Library{Name: "Shows", Kind: catalog.KindShows, RootPath: "/secret/shows/root"}
	if err := e.store.CreateLibrary(context.Background(), &l); err != nil {
		e.t.Fatal(err)
	}
	return l
}

func (e *env) series(lib catalog.Library, title string) catalog.Series {
	e.t.Helper()
	ser := catalog.Series{LibraryID: lib.ID, Title: title, SortTitle: title}
	if err := e.store.CreateSeries(context.Background(), &ser); err != nil {
		e.t.Fatal(err)
	}
	return ser
}

func (e *env) season(ser catalog.Series, number int) catalog.Season {
	e.t.Helper()
	season := catalog.Season{SeriesID: ser.ID, Number: number}
	if err := e.store.CreateSeason(context.Background(), &season); err != nil {
		e.t.Fatal(err)
	}
	return season
}

func (e *env) episode(ser catalog.Series, season catalog.Season, number int, title string) catalog.Episode {
	e.t.Helper()
	ep := catalog.Episode{SeriesID: ser.ID, SeasonID: season.ID, Number: number, Title: title}
	if err := e.store.SaveEpisode(context.Background(), &ep); err != nil {
		e.t.Fatal(err)
	}
	return ep
}

// episodeFile records an episode file, optionally already probed.
func (e *env) episodeFile(lib catalog.Library, ep catalog.Episode, rel string, probed bool) catalog.VideoFile {
	e.t.Helper()
	ctx := context.Background()
	f := catalog.VideoFile{
		OwnerKind: catalog.OwnerEpisode, OwnerID: ep.ID, LibraryID: lib.ID, RelPath: rel,
		Size: 100, MTime: time.UnixMilli(1000), Version: "v1",
	}
	if err := e.store.SaveVideoFile(ctx, &f, nil); err != nil {
		e.t.Fatal(err)
	}
	if probed {
		f.ProbedAt = time.UnixMilli(2000)
		if err := e.store.SaveVideoFile(ctx, &f, nil); err != nil {
			e.t.Fatal(err)
		}
	}
	return f
}

// seriesWithFile creates a series with one season, one episode and one live
// file so that browse lists it.
func (e *env) seriesWithFile(lib catalog.Library, title string) catalog.Series {
	e.t.Helper()
	ser := e.series(lib, title)
	season := e.season(ser, 1)
	ep := e.episode(ser, season, 1, "Pilot")
	e.episodeFile(lib, ep, ser.ID+".mkv", true)
	return ser
}

// setOwnerImage records an image; rel is used verbatim so tests can supply
// unsafe paths.
func (e *env) setOwnerImage(ownerKind, ownerID, kind, rel string) catalog.Image {
	e.t.Helper()
	ctx := context.Background()
	if err := e.store.ReplaceImages(ctx, ownerKind, ownerID, kind, []catalog.Image{{FilePath: rel}}); err != nil {
		e.t.Fatal(err)
	}
	images, err := e.store.ListImages(ctx, ownerKind, ownerID)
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

type seriesListItemBody struct {
	ID            string    `json:"id"`
	Title         string    `json:"title"`
	Year          int       `json:"year"`
	ContentRating string    `json:"content_rating"`
	Genres        []string  `json:"genres"`
	PosterURL     string    `json:"poster_url"`
	Playable      bool      `json:"playable"`
	AddedAt       time.Time `json:"added_at"`
}

type seriesListBody struct {
	Items      []seriesListItemBody `json:"items"`
	NextCursor *string              `json:"next_cursor"`
}

func (e *env) listSeries(libraryID string, params url.Values) (int, seriesListBody, []byte) {
	e.t.Helper()
	target := e.ts.URL + "/api/v1/libraries/" + libraryID + "/titles"
	if len(params) > 0 {
		target += "?" + params.Encode()
	}
	resp, raw := request(e.t, http.MethodGet, target, nil)
	var body seriesListBody
	if len(raw) > 0 {
		if err := json.Unmarshal(raw, &body); err != nil {
			e.t.Fatalf("list response is not JSON: %v: %s", err, raw)
		}
	}
	return resp.StatusCode, body, raw
}

func TestListSeriesPagination(t *testing.T) {
	e := newEnv(t)
	lib := e.showsLibrary()

	type key struct{ sortTitle, id, title string }
	var keys []key
	titles := []string{"The Expanse", "The Expanse", "Andor", "Dark", "Severance", "Up", "Zodiac"}
	for _, title := range titles {
		ser := e.seriesWithFile(lib, title)
		keys = append(keys, key{ser.SortTitle, ser.ID, ser.Title})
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
		status, body, raw := e.listSeries(lib.ID, params)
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
	if len(got) != len(keys) {
		t.Fatalf("titles = %d, want %d", len(got), len(keys))
	}
	for i, k := range keys {
		if got[i] != k.title {
			t.Fatalf("position %d = %q, want %q", i, got[i], k.title)
		}
	}
}

func TestListSeriesItemShape(t *testing.T) {
	e := newEnv(t)
	lib := e.showsLibrary()

	full := catalog.Series{
		LibraryID: lib.ID, Title: "Dark", SortTitle: "dark", Year: 2017,
		ContentRating: "TV-MA", Genres: []string{"Drama"},
	}
	if err := e.store.CreateSeries(context.Background(), &full); err != nil {
		t.Fatal(err)
	}
	season := e.season(full, 1)
	ep := e.episode(full, season, 1, "Secrets")
	e.episodeFile(lib, ep, "dark.mkv", true)
	if err := e.store.ReplaceImages(context.Background(), catalog.OwnerSeries, full.ID, catalog.ImagePoster,
		[]catalog.Image{{FilePath: "images/dark/poster.jpg"}}); err != nil {
		t.Fatal(err)
	}
	sparse := e.series(lib, "Sparse") // no year, rating, genres or poster
	sparseSeason := e.season(sparse, 1)
	sparseEpisode := e.episode(sparse, sparseSeason, 1, "Pilot")
	e.episodeFile(lib, sparseEpisode, "sparse.mkv", false)

	status, body, raw := e.listSeries(lib.ID, url.Values{})
	if status != http.StatusOK || len(body.Items) != 2 {
		t.Fatalf("list = %d %s", status, raw)
	}
	items := map[string]seriesListItemBody{}
	for _, item := range body.Items {
		items[item.Title] = item
	}
	got := items["Dark"]
	wantPoster := "/images/series/" + full.ID + "/poster"
	if got.ID != full.ID || got.Year != 2017 || got.ContentRating != "TV-MA" ||
		!got.Playable || got.PosterURL != wantPoster || len(got.Genres) != 1 || got.AddedAt.IsZero() {
		t.Errorf("full item = %+v", got)
	}
	if _, ok := items[sparse.Title]; !ok {
		t.Errorf("sparse series missing from list")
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
		for _, key := range []string{"year", "content_rating", "poster_url"} {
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

func TestListSeriesLimit(t *testing.T) {
	e := newEnv(t)
	lib := e.showsLibrary()
	e.seriesWithFile(lib, "Only")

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
			status, _, raw := e.listSeries(lib.ID, params)
			if status != tc.status {
				t.Fatalf("limit %q = %d %s, want %d", tc.limit, status, raw, tc.status)
			}
			if tc.code != "" && errorCode(t, raw) != tc.code {
				t.Errorf("limit %q code = %q, want %q", tc.limit, errorCode(t, raw), tc.code)
			}
		})
	}
}

func TestListSeriesInvalidCursor(t *testing.T) {
	e := newEnv(t)
	lib := e.showsLibrary()
	encode := func(s string) string { return base64.RawURLEncoding.EncodeToString([]byte(s)) }
	for _, cursor := range []string{
		"%%%",
		encode("not json"),
		encode(`[1,2]`),
		encode(`{"sort_title":1}`),
	} {
		t.Run(cursor, func(t *testing.T) {
			status, _, raw := e.listSeries(lib.ID, url.Values{"cursor": {cursor}})
			if status != http.StatusBadRequest || errorCode(t, raw) != "invalid_cursor" {
				t.Errorf("cursor %q = %d %s", cursor, status, raw)
			}
		})
	}
}

func TestListSeriesSearch(t *testing.T) {
	e := newEnv(t)
	lib := e.showsLibrary()
	for _, title := range []string{"The Dark Knight", "Andor", "100% Wolf", "1000 Places"} {
		e.seriesWithFile(lib, title)
	}

	tests := []struct {
		query string
		want  []string
	}{
		{"dark", []string{"The Dark Knight"}},
		{"DARK", []string{"The Dark Knight"}},
		{"100%", []string{"100% Wolf"}},
		{"and", []string{"Andor"}},
		{"nothing", nil},
	}
	for _, tc := range tests {
		t.Run(tc.query, func(t *testing.T) {
			status, body, raw := e.listSeries(lib.ID, url.Values{"q": {tc.query}})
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

	if status, _, raw := e.listSeries(lib.ID, url.Values{"q": {strings.Repeat("x", 201)}}); status != 400 || errorCode(t, raw) != "invalid_query" {
		t.Errorf("over-long q = %d %s", status, raw)
	}
	if status, _, _ := e.listSeries(lib.ID, url.Values{"q": {strings.Repeat("x", 200)}}); status != 200 {
		t.Errorf("200-character q = %d, want 200", status)
	}
}

func TestListSeriesEmptyAndUnknownLibrary(t *testing.T) {
	e := newEnv(t)
	lib := e.showsLibrary()

	status, body, raw := e.listSeries(lib.ID, url.Values{})
	if status != http.StatusOK || len(body.Items) != 0 || body.NextCursor != nil {
		t.Fatalf("empty library = %d %s", status, raw)
	}
	if !bytes.Contains(raw, []byte(`"items":[]`)) || !bytes.Contains(raw, []byte(`"next_cursor":null`)) {
		t.Errorf("empty library body = %s", raw)
	}

	status, _, raw = e.listSeries("no-such-library", url.Values{})
	if status != http.StatusNotFound || errorCode(t, raw) != "not_found" {
		t.Errorf("unknown library = %d %s", status, raw)
	}
}

func TestListSeriesMalformedQueryString(t *testing.T) {
	e := newEnv(t)
	lib := e.showsLibrary()
	e.seriesWithFile(lib, "Dark")
	for _, rawQuery := range []string{"cursor=%%%", "limit=1&q=%zz", "q=%"} {
		t.Run(rawQuery, func(t *testing.T) {
			resp, raw := request(t, "GET", e.ts.URL+"/api/v1/libraries/"+lib.ID+"/titles?"+rawQuery, nil)
			if resp.StatusCode != http.StatusBadRequest || errorCode(t, raw) != "invalid_query_string" {
				t.Errorf("?%s = %d %s", rawQuery, resp.StatusCode, raw)
			}
		})
	}
}

type seasonBody struct {
	ID        string    `json:"id"`
	SeriesID  string    `json:"series_id"`
	Number    int       `json:"number"`
	Title     string    `json:"title"`
	Overview  string    `json:"overview"`
	AirDate   string    `json:"air_date"`
	PosterURL string    `json:"poster_url"`
	AddedAt   time.Time `json:"added_at"`
	UpdatedAt time.Time `json:"updated_at"`
}

type seriesBody struct {
	ID                  string            `json:"id"`
	LibraryID           string            `json:"library_id"`
	Title               string            `json:"title"`
	OriginalTitle       string            `json:"original_title"`
	OriginalLanguage    string            `json:"original_language"`
	Year                int               `json:"year"`
	FirstAirDate        string            `json:"first_air_date"`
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
	Networks            []string          `json:"networks"`
	MatchStatus         string            `json:"match_status"`
	ExternalIDs         map[string]string `json:"external_ids"`
	PosterURL           string            `json:"poster_url"`
	BackdropURL         string            `json:"backdrop_url"`
	LogoURL             string            `json:"logo_url"`
	AddedAt             time.Time         `json:"added_at"`
	MetadataUpdatedAt   time.Time         `json:"metadata_updated_at"`
	Seasons             []seasonBody      `json:"seasons"`
}

func TestSeriesDetail(t *testing.T) {
	e := newEnv(t)
	ctx := context.Background()
	lib := e.showsLibrary()
	ser := catalog.Series{
		LibraryID: lib.ID, Title: "Dark", SortTitle: "dark", Year: 2017,
		OriginalTitle: "Dark", OriginalLanguage: "de", FirstAirDate: "2017-12-01",
		Status: "Ended", Overview: "A missing child.", Tagline: "Everything is connected.",
		Homepage: "https://example.com/dark", ContentRating: "TV-MA", Adult: true,
		Ratings:             json.RawMessage(`[{"source":"tmdb","value":8.4,"votes":4321}]`),
		Genres:              []string{"Drama"},
		Keywords:            []string{"time travel"},
		ProductionCompanies: []string{"Netflix"},
		ProductionCountries: []string{"DE"},
		SpokenLanguages:     []string{"de"},
		Networks:            []string{"Netflix"},
		MetadataUpdatedAt:   time.UnixMilli(1_700_000_000_000),
	}
	if err := e.store.CreateSeries(ctx, &ser); err != nil {
		t.Fatal(err)
	}
	if err := e.store.SetSeriesMatchStatus(ctx, ser.ID, catalog.MatchManual); err != nil {
		t.Fatal(err)
	}
	if err := e.store.SetExternalID(ctx, catalog.OwnerSeries, ser.ID, "tmdb", "70523"); err != nil {
		t.Fatal(err)
	}
	// Created out of order to prove the detail sorts seasons by number.
	season2 := e.season(ser, 2)
	season1 := e.season(ser, 1)
	e.setOwnerImage(catalog.OwnerSeries, ser.ID, catalog.ImagePoster, "images/"+ser.ID+"/poster.jpg")
	e.setOwnerImage(catalog.OwnerSeries, ser.ID, catalog.ImageBackdrop, "images/"+ser.ID+"/backdrop.png")
	e.setOwnerImage(catalog.OwnerSeries, ser.ID, catalog.ImageLogo, "images/"+ser.ID+"/logo.png")
	e.setOwnerImage(catalog.OwnerSeason, season1.ID, catalog.ImagePoster, "images/"+season1.ID+"/poster.jpg")

	resp, raw := request(t, http.MethodGet, e.ts.URL+"/api/v1/series/"+ser.ID, nil)
	if resp.StatusCode != http.StatusOK {
		t.Fatalf("detail = %d %s", resp.StatusCode, raw)
	}
	var got seriesBody
	if err := json.Unmarshal(raw, &got); err != nil {
		t.Fatalf("detail is not JSON: %v: %s", err, raw)
	}
	if got.ID != ser.ID || got.LibraryID != lib.ID || got.Title != "Dark" || got.OriginalTitle != "Dark" ||
		got.OriginalLanguage != "de" || got.Year != 2017 || got.FirstAirDate != "2017-12-01" ||
		got.Status != "Ended" || got.Overview != "A missing child." || got.Tagline != "Everything is connected." ||
		got.Homepage != "https://example.com/dark" || got.ContentRating != "TV-MA" || !got.Adult ||
		got.MatchStatus != catalog.MatchManual {
		t.Errorf("detail fields = %+v", got)
	}
	if len(got.Ratings) != 1 || got.Ratings[0] != (ratingBody{"tmdb", 8.4, 4321}) {
		t.Errorf("ratings = %+v", got.Ratings)
	}
	if len(got.Networks) != 1 || got.Networks[0] != "Netflix" {
		t.Errorf("networks = %+v", got.Networks)
	}
	if got.ExternalIDs["tmdb"] != "70523" || len(got.ExternalIDs) != 1 {
		t.Errorf("external ids = %v", got.ExternalIDs)
	}
	if got.PosterURL != "/images/series/"+ser.ID+"/poster" || got.BackdropURL != "/images/series/"+ser.ID+"/backdrop" {
		t.Errorf("series image urls = %q %q", got.PosterURL, got.BackdropURL)
	}
	if got.LogoURL != "/images/series/"+ser.ID+"/logo" {
		t.Errorf("series logo url = %q", got.LogoURL)
	}
	if got.AddedAt.IsZero() || !got.MetadataUpdatedAt.Equal(time.UnixMilli(1_700_000_000_000)) {
		t.Errorf("timestamps = %v %v", got.AddedAt, got.MetadataUpdatedAt)
	}
	if len(got.Seasons) != 2 || got.Seasons[0].ID != season1.ID || got.Seasons[1].ID != season2.ID {
		t.Fatalf("seasons = %+v, want number order", got.Seasons)
	}
	if got.Seasons[0].Number != 1 || got.Seasons[0].SeriesID != ser.ID ||
		got.Seasons[0].PosterURL != "/images/seasons/"+season1.ID+"/poster" {
		t.Errorf("season 1 = %+v", got.Seasons[0])
	}
	if got.Seasons[1].PosterURL != "" {
		t.Errorf("season 2 poster = %q, want omitted", got.Seasons[1].PosterURL)
	}

	// Every documented field is present; lists are [] and no path leaks.
	var fields map[string]json.RawMessage
	if err := json.Unmarshal(raw, &fields); err != nil {
		t.Fatal(err)
	}
	for _, key := range []string{
		"id", "library_id", "title", "original_title", "original_language", "year", "first_air_date",
		"status", "overview", "tagline", "homepage", "content_rating", "adult", "ratings", "genres",
		"keywords", "production_companies", "production_countries", "spoken_languages", "networks",
		"match_status", "external_ids", "poster_url", "backdrop_url", "added_at", "metadata_updated_at",
		"seasons",
	} {
		if _, ok := fields[key]; !ok {
			t.Errorf("detail is missing %q", key)
		}
	}
	for _, key := range []string{"ratings", "genres", "keywords", "production_companies",
		"production_countries", "spoken_languages", "networks", "seasons"} {
		if string(fields[key]) == "null" {
			t.Errorf("%s is null", key)
		}
	}
	text := string(raw)
	for _, leak := range []string{"rel_path", "secret/shows", lib.RootPath, `"version"`, `"media_info"`, `"mtime`} {
		if strings.Contains(text, leak) {
			t.Errorf("detail leaks %q: %s", leak, text)
		}
	}
}

func TestSeriesDetailEmptyListsAndOmittedFields(t *testing.T) {
	e := newEnv(t)
	lib := e.showsLibrary()
	ser := e.series(lib, "Bare")

	resp, raw := request(t, http.MethodGet, e.ts.URL+"/api/v1/series/"+ser.ID, nil)
	if resp.StatusCode != http.StatusOK {
		t.Fatalf("detail = %d %s", resp.StatusCode, raw)
	}
	text := string(raw)
	for _, list := range []string{"ratings", "genres", "keywords", "production_companies",
		"production_countries", "spoken_languages", "networks", "seasons"} {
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

func TestSeriesDetailNotFound(t *testing.T) {
	e := newEnv(t)
	resp, raw := request(t, http.MethodGet, e.ts.URL+"/api/v1/series/no-such-series", nil)
	if resp.StatusCode != http.StatusNotFound || errorCode(t, raw) != "not_found" {
		t.Errorf("unknown series = %d %s", resp.StatusCode, raw)
	}
}

type episodeListItemBody struct {
	ID             string     `json:"id"`
	SeasonID       string     `json:"season_id"`
	SeriesID       string     `json:"series_id"`
	Number         int        `json:"number"`
	AbsoluteNumber int        `json:"absolute_number"`
	Title          string     `json:"title"`
	Overview       string     `json:"overview"`
	AirDate        string     `json:"air_date"`
	RuntimeS       int        `json:"runtime_s"`
	MatchStatus    string     `json:"match_status"`
	ThumbURL       string     `json:"thumb_url"`
	Playable       bool       `json:"playable"`
	AddedAt        time.Time  `json:"added_at"`
	Files          []fileBody `json:"files"`
}

type episodeListBody struct {
	Items []episodeListItemBody `json:"items"`
}

func (e *env) listEpisodes(seasonID string) (int, episodeListBody, []byte) {
	e.t.Helper()
	resp, raw := request(e.t, http.MethodGet, e.ts.URL+"/api/v1/seasons/"+seasonID+"/episodes", nil)
	var body episodeListBody
	if len(raw) > 0 {
		if err := json.Unmarshal(raw, &body); err != nil {
			e.t.Fatalf("episode list is not JSON: %v: %s", err, raw)
		}
	}
	return resp.StatusCode, body, raw
}

func TestSeasonEpisodes(t *testing.T) {
	e := newEnv(t)
	lib := e.showsLibrary()
	ser := e.series(lib, "Dark")
	season := e.season(ser, 1)
	// Created out of order to prove the list sorts by number.
	ep2 := e.episode(ser, season, 2, "Lies")
	ep2.AbsoluteNumber = 12
	ep2.Overview = "Old wounds."
	ep2.AirDate = "2017-12-08"
	ep2.RuntimeS = 3300
	if err := e.store.SaveEpisode(context.Background(), &ep2); err != nil {
		t.Fatal(err)
	}
	ep1 := e.episode(ser, season, 1, "Secrets")
	f := e.episodeFile(lib, ep1, "dark-s01e01.mkv", true)
	if err := e.store.SaveVideoFile(context.Background(), &f, []catalog.Track{{Type: "video", Number: 1, Codec: "hevc"}}); err != nil {
		t.Fatal(err)
	}
	e.setOwnerImage(catalog.OwnerEpisode, ep1.ID, catalog.ImageThumb, "images/"+ep1.ID+"/thumb.jpg")

	status, body, raw := e.listEpisodes(season.ID)
	if status != http.StatusOK || len(body.Items) != 2 {
		t.Fatalf("episodes = %d %s", status, raw)
	}
	if body.Items[0].ID != ep1.ID || body.Items[1].ID != ep2.ID {
		t.Fatalf("episodes = %+v, want number order", body.Items)
	}
	first := body.Items[0]
	if first.SeasonID != season.ID || first.SeriesID != ser.ID || first.Number != 1 || first.Title != "Secrets" ||
		!first.Playable || first.ThumbURL != "/images/episodes/"+ep1.ID+"/thumb" || first.AddedAt.IsZero() {
		t.Errorf("episode 1 = %+v", first)
	}
	if len(first.Files) != 1 || first.Files[0].ID != f.ID || len(first.Files[0].Tracks) != 1 || first.Files[0].Tracks[0].Codec != "hevc" {
		t.Errorf("episode files and tracks = %+v", first.Files)
	}
	if body.Items[1].Files == nil || len(body.Items[1].Files) != 0 {
		t.Errorf("episode without files = %+v", body.Items[1].Files)
	}
	second := body.Items[1]
	if second.Number != 2 || second.AbsoluteNumber != 12 || second.Title != "Lies" ||
		second.Overview != "Old wounds." || second.AirDate != "2017-12-08" || second.RuntimeS != 3300 ||
		second.Playable || second.ThumbURL != "" {
		t.Errorf("episode 2 = %+v", second)
	}
	if f.ID == "" {
		t.Fatal("episode file was not saved")
	}

	// Conditional requests must validate the complete episode response, including tracks.
	target := e.ts.URL + "/api/v1/seasons/" + season.ID + "/episodes"
	initial, _ := request(t, http.MethodGet, target, nil)
	etag := initial.Header.Get("ETag")
	if etag == "" {
		t.Fatal("season response has no ETag")
	}
	unchanged, unchangedBody := request(t, http.MethodGet, target, map[string]string{"If-None-Match": etag})
	if unchanged.StatusCode != http.StatusNotModified || len(unchangedBody) != 0 {
		t.Fatalf("unchanged season = %d %s", unchanged.StatusCode, unchangedBody)
	}
	if err := e.store.SaveVideoFile(context.Background(), &f, []catalog.Track{{Type: "video", Number: 1, Codec: "h264"}}); err != nil {
		t.Fatal(err)
	}
	changed, changedBody := request(t, http.MethodGet, target, map[string]string{"If-None-Match": etag})
	if changed.StatusCode != http.StatusOK || !bytes.Contains(changedBody, []byte(`"codec":"h264"`)) {
		t.Fatalf("changed season = %d %s", changed.StatusCode, changedBody)
	}

	// A season without episodes is an empty list, never null.
	emptySeason := e.season(ser, 2)
	status, empty, raw := e.listEpisodes(emptySeason.ID)
	if status != http.StatusOK || len(empty.Items) != 0 || !bytes.Contains(raw, []byte(`"items":[]`)) {
		t.Errorf("empty season = %d %s", status, raw)
	}

	status, _, raw = e.listEpisodes("no-such-season")
	if status != http.StatusNotFound || errorCode(t, raw) != "not_found" {
		t.Errorf("unknown season = %d %s", status, raw)
	}
}

type episodeBody struct {
	ID                string            `json:"id"`
	LibraryID         string            `json:"library_id"`
	SeasonID          string            `json:"season_id"`
	SeriesID          string            `json:"series_id"`
	Number            int               `json:"number"`
	AbsoluteNumber    int               `json:"absolute_number"`
	Title             string            `json:"title"`
	Overview          string            `json:"overview"`
	AirDate           string            `json:"air_date"`
	RuntimeS          int               `json:"runtime_s"`
	MatchStatus       string            `json:"match_status"`
	ExternalIDs       map[string]string `json:"external_ids"`
	ThumbURL          string            `json:"thumb_url"`
	AddedAt           time.Time         `json:"added_at"`
	MetadataUpdatedAt time.Time         `json:"metadata_updated_at"`
	Files             []fileBody        `json:"files"`
}

func TestEpisodeDetail(t *testing.T) {
	e := newEnv(t)
	ctx := context.Background()
	lib := e.showsLibrary()
	ser := e.series(lib, "Dark")
	season := e.season(ser, 1)
	ep := catalog.Episode{
		SeriesID: ser.ID, SeasonID: season.ID, Number: 1, AbsoluteNumber: 101,
		Title: "Secrets", Overview: "A child vanishes.", AirDate: "2017-12-01", RuntimeS: 3120,
		MetadataUpdatedAt: time.UnixMilli(1_700_000_000_000),
	}
	if err := e.store.SaveEpisode(ctx, &ep); err != nil {
		t.Fatal(err)
	}
	if err := e.store.SetEpisodeMatchStatus(ctx, ep.ID, catalog.MatchManual); err != nil {
		t.Fatal(err)
	}
	if err := e.store.SetExternalID(ctx, catalog.OwnerEpisode, ep.ID, "tmdb", "1234567"); err != nil {
		t.Fatal(err)
	}
	e.setOwnerImage(catalog.OwnerEpisode, ep.ID, catalog.ImageThumb, "images/"+ep.ID+"/thumb.jpg")

	live := catalog.VideoFile{
		OwnerKind: catalog.OwnerEpisode, OwnerID: ep.ID, LibraryID: lib.ID,
		RelPath: "secret/dark-s01e01-4k.mkv", Size: 12345, MTime: time.UnixMilli(1000), Version: "v1",
		Edition: "4K", Container: "matroska", DurationMS: 3_120_000, ProbedAt: time.UnixMilli(2000),
	}
	tracks := []catalog.Track{
		{Type: "video", Number: 1, Codec: "hevc", Default: true, Width: 3840, Height: 2160},
		{Type: "audio", Number: 2, Codec: "eac3", Language: "deu", Title: "Surround", Channels: 6},
	}
	if err := e.store.SaveVideoFile(ctx, &live, tracks); err != nil {
		t.Fatal(err)
	}
	old := catalog.VideoFile{
		OwnerKind: catalog.OwnerEpisode, OwnerID: ep.ID, LibraryID: lib.ID,
		RelPath: "secret/dark-s01e01-1080p.mkv", Size: 999, MTime: time.UnixMilli(1000), Version: "v1",
	}
	if err := e.store.SaveVideoFile(ctx, &old, nil); err != nil {
		t.Fatal(err)
	}
	if err := e.store.MarkFileRemoved(ctx, old.ID, time.UnixMilli(3000)); err != nil {
		t.Fatal(err)
	}

	resp, raw := request(t, http.MethodGet, e.ts.URL+"/api/v1/episodes/"+ep.ID, nil)
	if resp.StatusCode != http.StatusOK {
		t.Fatalf("detail = %d %s", resp.StatusCode, raw)
	}
	var got episodeBody
	if err := json.Unmarshal(raw, &got); err != nil {
		t.Fatalf("detail is not JSON: %v: %s", err, raw)
	}
	if got.ID != ep.ID || got.LibraryID != lib.ID || got.SeasonID != season.ID || got.SeriesID != ser.ID ||
		got.Number != 1 || got.AbsoluteNumber != 101 || got.Title != "Secrets" ||
		got.Overview != "A child vanishes." || got.AirDate != "2017-12-01" || got.RuntimeS != 3120 ||
		got.MatchStatus != catalog.MatchManual {
		t.Errorf("detail fields = %+v", got)
	}
	if got.ExternalIDs["tmdb"] != "1234567" || len(got.ExternalIDs) != 1 {
		t.Errorf("external ids = %v", got.ExternalIDs)
	}
	if got.ThumbURL != "/images/episodes/"+ep.ID+"/thumb" {
		t.Errorf("thumb = %q", got.ThumbURL)
	}
	if got.AddedAt.IsZero() || !got.MetadataUpdatedAt.Equal(time.UnixMilli(1_700_000_000_000)) {
		t.Errorf("timestamps = %v %v", got.AddedAt, got.MetadataUpdatedAt)
	}
	if len(got.Files) != 1 {
		t.Fatalf("files = %+v, want the live file only", got.Files)
	}
	f := got.Files[0]
	if f.ID != live.ID || f.Edition != "4K" || f.Container != "matroska" ||
		f.DurationMS != 3_120_000 || f.Size != 12345 || !f.Playable {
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
	if a := byType["audio"]; a.Number != 2 || a.Codec != "eac3" || a.Language != "deu" ||
		a.Title != "Surround" || a.Channels != 6 || a.Default || a.Forced {
		t.Errorf("audio track = %+v", a)
	}

	// Lists are [] and the library path never leaks.
	var fields map[string]json.RawMessage
	if err := json.Unmarshal(raw, &fields); err != nil {
		t.Fatal(err)
	}
	for _, key := range []string{
		"id", "library_id", "season_id", "series_id", "number", "absolute_number", "title", "overview",
		"air_date", "runtime_s", "match_status", "external_ids", "thumb_url", "added_at",
		"metadata_updated_at", "files",
	} {
		if _, ok := fields[key]; !ok {
			t.Errorf("detail is missing %q", key)
		}
	}
	for _, key := range []string{"external_ids", "files"} {
		if string(fields[key]) == "null" {
			t.Errorf("%s is null", key)
		}
	}
	text := string(raw)
	for _, leak := range []string{"rel_path", "secret/dark", lib.RootPath, `"version"`, `"media_info"`, `"mtime`} {
		if strings.Contains(text, leak) {
			t.Errorf("detail leaks %q: %s", leak, text)
		}
	}
}

func TestEpisodeDetailEmptyListsAndOmittedFields(t *testing.T) {
	e := newEnv(t)
	lib := e.showsLibrary()
	ser := e.series(lib, "Bare")
	season := e.season(ser, 1)
	ep := e.episode(ser, season, 1, "Pilot")

	resp, raw := request(t, http.MethodGet, e.ts.URL+"/api/v1/episodes/"+ep.ID, nil)
	if resp.StatusCode != http.StatusOK {
		t.Fatalf("detail = %d %s", resp.StatusCode, raw)
	}
	text := string(raw)
	if !strings.Contains(text, `"files":[]`) || !strings.Contains(text, `"external_ids":{}`) {
		t.Errorf("lists are not empty: %s", text)
	}
	for _, omitted := range []string{"thumb_url", "metadata_updated_at"} {
		if strings.Contains(text, `"`+omitted+`"`) {
			t.Errorf("%s is present: %s", omitted, text)
		}
	}
}

func TestEpisodeDetailNotFound(t *testing.T) {
	e := newEnv(t)
	resp, raw := request(t, http.MethodGet, e.ts.URL+"/api/v1/episodes/no-such-episode", nil)
	if resp.StatusCode != http.StatusNotFound || errorCode(t, raw) != "not_found" {
		t.Errorf("unknown episode = %d %s", resp.StatusCode, raw)
	}
}

func TestServeShowImages(t *testing.T) {
	base := t.TempDir()
	dataDir := filepath.Join(base, "x", "data")
	e := newEnvAt(t, dataDir)
	outside := filepath.Join(base, "outside.jpg")
	if err := os.WriteFile(outside, []byte("outside"), 0o644); err != nil {
		t.Fatal(err)
	}
	lib := e.showsLibrary()
	ser := e.series(lib, "Dark")
	season := e.season(ser, 1)
	ep := e.episode(ser, season, 1, "Secrets")

	type imageCase struct {
		name      string
		ownerKind string
		ownerID   string
		kind      string
		target    string
	}
	cases := []imageCase{
		{"series poster", catalog.OwnerSeries, ser.ID, catalog.ImagePoster, "/images/series/" + ser.ID + "/poster"},
		{"series backdrop", catalog.OwnerSeries, ser.ID, catalog.ImageBackdrop, "/images/series/" + ser.ID + "/backdrop"},
		{"series logo", catalog.OwnerSeries, ser.ID, catalog.ImageLogo, "/images/series/" + ser.ID + "/logo"},
		{"season poster", catalog.OwnerSeason, season.ID, catalog.ImagePoster, "/images/seasons/" + season.ID + "/poster"},
		{"episode thumb", catalog.OwnerEpisode, ep.ID, catalog.ImageThumb, "/images/episodes/" + ep.ID + "/thumb"},
	}
	for _, tc := range cases {
		t.Run(tc.name, func(t *testing.T) {
			rel := "images/" + tc.ownerKind + "s/" + tc.ownerID + ".jpg"
			e.writeFile(rel, []byte(tc.name+" bytes"))
			img := e.setOwnerImage(tc.ownerKind, tc.ownerID, tc.kind, rel)

			resp, body := request(t, http.MethodGet, e.ts.URL+tc.target, nil)
			if resp.StatusCode != http.StatusOK || string(body) != tc.name+" bytes" {
				t.Fatalf("GET %s = %d %q", tc.target, resp.StatusCode, body)
			}
			if got := resp.Header.Get("Content-Type"); got != "image/jpeg" {
				t.Errorf("Content-Type = %q", got)
			}
			if got, want := resp.Header.Get("ETag"), `"`+img.ID+`"`; got != want {
				t.Errorf("ETag = %q, want %q", got, want)
			}

			resp, body = request(t, http.MethodGet, e.ts.URL+tc.target, map[string]string{"If-None-Match": resp.Header.Get("ETag")})
			if resp.StatusCode != http.StatusNotModified || len(body) != 0 {
				t.Errorf("conditional GET = %d %q, want 304 with no body", resp.StatusCode, body)
			}
		})
	}

	t.Run("absent image", func(t *testing.T) {
		other := e.series(lib, "No Poster")
		resp, raw := request(t, http.MethodGet, e.ts.URL+"/images/series/"+other.ID+"/poster", nil)
		if resp.StatusCode != http.StatusNotFound || errorCode(t, raw) != "not_found" {
			t.Errorf("absent poster = %d %s", resp.StatusCode, raw)
		}
	})

	t.Run("unsafe and missing paths", func(t *testing.T) {
		e.setOwnerImage(catalog.OwnerSeries, ser.ID, catalog.ImageBackdrop, "../../outside.jpg")
		if resp, raw := request(t, http.MethodGet, e.ts.URL+"/images/series/"+ser.ID+"/backdrop", nil); resp.StatusCode != 404 {
			t.Errorf("relative escape = %d %s", resp.StatusCode, raw)
		}

		absolute, err := filepath.Abs(outside)
		if err != nil {
			t.Fatal(err)
		}
		e.setOwnerImage(catalog.OwnerSeason, season.ID, catalog.ImagePoster, absolute)
		if resp, raw := request(t, http.MethodGet, e.ts.URL+"/images/seasons/"+season.ID+"/poster", nil); resp.StatusCode != 404 {
			t.Errorf("absolute escape = %d %s", resp.StatusCode, raw)
		}

		e.setOwnerImage(catalog.OwnerEpisode, ep.ID, catalog.ImageThumb, "images/"+ep.ID+"/missing.jpg")
		if resp, raw := request(t, http.MethodGet, e.ts.URL+"/images/episodes/"+ep.ID+"/thumb", nil); resp.StatusCode != 404 {
			t.Errorf("missing file = %d %s", resp.StatusCode, raw)
		}
	})
}

func TestListTitlesFollowsLibraryKind(t *testing.T) {
	e := newEnv(t)
	movies := e.library()
	shows := e.showsLibrary()
	e.file(movies, e.movie(movies, "Heat"), "heat.mkv")
	e.seriesWithFile(shows, "Dark")

	for _, tc := range []struct {
		lib  catalog.Library
		kind string
		want string
	}{{movies, "movie", "Heat"}, {shows, "series", "Dark"}} {
		resp, raw := request(t, "GET", e.ts.URL+"/api/v1/libraries/"+tc.lib.ID+"/titles", nil)
		var body struct {
			Items []struct {
				Kind  string `json:"kind"`
				Title string `json:"title"`
			} `json:"items"`
		}
		if err := json.Unmarshal(raw, &body); err != nil {
			t.Fatal(err)
		}
		if resp.StatusCode != http.StatusOK || len(body.Items) != 1 || body.Items[0].Kind != tc.kind || body.Items[0].Title != tc.want {
			t.Errorf("%s library titles = %d %s", tc.kind, resp.StatusCode, raw)
		}
	}
}

func TestSeriesLanguages(t *testing.T) {
	e := newEnv(t)
	ctx := context.Background()
	lib := e.showsLibrary()
	series := e.series(lib, "Test")
	add := func(number int, language string, removed, probed bool) {
		season := e.season(series, number)
		ep := e.episode(series, season, 1, "Episode")
		f := e.episodeFile(lib, ep, fmt.Sprintf("%d.mkv", number), probed)
		tracks := []catalog.Track{{Type: "audio", Number: 1, Language: language}, {Type: "subtitle", Number: 1, Language: "eng"}, {Type: "subtitle", Number: 2, Language: "und"}}
		if err := e.store.SaveVideoFile(ctx, &f, tracks); err != nil {
			t.Fatal(err)
		}
		if removed {
			if err := e.store.MarkFileRemoved(ctx, f.ID, time.Now()); err != nil {
				t.Fatal(err)
			}
		}
	}
	add(1, "eng", false, true)
	add(2, "en", false, true)
	add(3, "jpn", false, true)
	add(4, "fra", true, true)
	add(5, "deu", false, false)
	resp, raw := request(t, http.MethodGet, e.ts.URL+"/api/v1/series/"+series.ID+"/languages", nil)
	if resp.StatusCode != http.StatusOK {
		t.Fatalf("status %d: %s", resp.StatusCode, raw)
	}
	var got struct {
		Audio    []string `json:"audio"`
		Subtitle []string `json:"subtitle"`
	}
	if err := json.Unmarshal(raw, &got); err != nil {
		t.Fatal(err)
	}
	if !reflect.DeepEqual(got.Audio, []string{"en", "ja"}) || !reflect.DeepEqual(got.Subtitle, []string{"en"}) {
		t.Fatalf("languages: %s", raw)
	}
	resp, _ = request(t, http.MethodGet, e.ts.URL+"/api/v1/series/missing/languages", nil)
	if resp.StatusCode != http.StatusNotFound {
		t.Fatalf("unknown status %d", resp.StatusCode)
	}
}
