package server

import (
	"encoding/base64"
	"encoding/json"
	"errors"
	"net/http"
	"net/url"
	"slices"
	"sort"
	"strconv"
	"strings"
	"time"
	"unicode/utf8"

	"github.com/kownip/moss/internal/mock/fixtures"
	"github.com/kownip/moss/internal/platform/api"
	"github.com/kownip/moss/internal/platform/languagecode"
)

const (
	defaultLimit = 50
	maxLimit     = 200
	maxQueryLen  = 200
)

type cursor struct {
	Offset int `json:"offset"`
}

func encodeCursor(offset int) string {
	raw, _ := json.Marshal(cursor{Offset: offset}) // one int cannot fail
	return base64.RawURLEncoding.EncodeToString(raw)
}

func decodeCursor(raw string) (int, error) {
	decoded, err := base64.RawURLEncoding.DecodeString(raw)
	if err != nil {
		return 0, err
	}
	var c cursor
	if err := json.Unmarshal(decoded, &c); err != nil {
		return 0, err
	}
	if c.Offset < 0 {
		return 0, errors.New("cursor offset is negative")
	}
	return c.Offset, nil
}

func parsePage(r *http.Request) (limit int, offset int, search string, err error) {
	query, err := url.ParseQuery(r.URL.RawQuery)
	if err != nil {
		return 0, 0, "", api.BadRequest("invalid_query_string", "the query string is malformed")
	}
	limit = defaultLimit
	if raw := query.Get("limit"); raw != "" {
		n, convErr := strconv.Atoi(raw)
		if convErr != nil || n < 1 || n > maxLimit {
			return 0, 0, "", api.BadRequest("invalid_limit", "limit must be between 1 and %d", maxLimit)
		}
		limit = n
	}
	if raw := query.Get("cursor"); raw != "" {
		n, convErr := decodeCursor(raw)
		if convErr != nil {
			return 0, 0, "", api.BadRequest("invalid_cursor", "cursor is malformed")
		}
		offset = n
	}
	search = query.Get("q")
	if utf8.RuneCountInString(search) > maxQueryLen {
		return 0, 0, "", api.BadRequest("invalid_query", "q must be at most %d characters", maxQueryLen)
	}
	return limit, offset, search, nil
}

// titleFilter is the filter of one mock title list: a kind, the libraries (nil
// for all the caller may see), a title search and the flat AND filters.
type titleFilter struct {
	kind       string // "", "movie" or "series"
	libraries  []string
	search     string
	tag        string
	genre      string
	year       int
	collection string
}

// mockListing is a movie or series row of a title list, with its sort keys.
type mockListing struct {
	id, library, title, release string
	added                       time.Time
	rating                      float64 // -1 when the title has none
	item                        any
}

// listTitles lists a library's movies or series, whichever its kind holds.
func (s *Server) listTitles(w http.ResponseWriter, r *http.Request) error {
	s.mu.RLock()
	lib := s.state.LibraryByID[r.PathValue("id")]
	hidden := lib != nil && !s.canSeeLocked(r, lib.ID)
	s.mu.RUnlock()
	switch {
	case lib == nil || hidden:
		return api.NotFound("library not found")
	case lib.Kind == "shows":
		return s.writeTitles(w, r, titleFilter{kind: "series", libraries: []string{lib.ID}}, "title")
	default:
		return s.writeTitles(w, r, titleFilter{kind: "movie", libraries: []string{lib.ID}}, "title")
	}
}

// listAllTitles lists the movies and series of every library the caller may
// see, narrowed by the title filters. Added first by default.
func (s *Server) listAllTitles(w http.ResponseWriter, r *http.Request) error {
	return s.listAllTitlesWith(w, r, "added_desc")
}

// listAllTitlesWith is listAllTitles in the given default sort.
func (s *Server) listAllTitlesWith(w http.ResponseWriter, r *http.Request, defaultSort string) error {
	query, err := url.ParseQuery(r.URL.RawQuery)
	if err != nil {
		return api.BadRequest("invalid_query_string", "the query string is malformed")
	}
	f := titleFilter{tag: query.Get("tag"), genre: query.Get("genre"), collection: query.Get("collection_id")}
	switch kind := query.Get("kind"); kind {
	case "", "movie", "series":
		f.kind = kind
	default:
		return api.BadRequest("invalid_kind", "kind must be movie or series")
	}
	if raw := query.Get("year"); raw != "" {
		year, convErr := strconv.Atoi(raw)
		if convErr != nil || year < 1 || year > 9999 {
			return api.BadRequest("invalid_year", "year must be a four-digit year")
		}
		f.year = year
	}
	if libs := query["library_id"]; len(libs) > 0 {
		f.libraries = libs
	}
	return s.writeTitles(w, r, f, defaultSort)
}

// writeTitles writes one page of the titles that match f, in the sort the
// request names (defaultSort when it names none).
func (s *Server) writeTitles(w http.ResponseWriter, r *http.Request, f titleFilter, defaultSort string) error {
	limit, offset, search, err := parsePage(r)
	if err != nil {
		return err
	}
	f.search = search
	sortName, err := parseTitleSort(r, defaultSort)
	if err != nil {
		return err
	}
	s.mu.RLock()
	rows := s.titleRowsLocked(r, f)
	s.mu.RUnlock()
	sort.SliceStable(rows, func(i, j int) bool { return listingBefore(sortName, rows[i], rows[j]) })
	page, next := paginate(rows, offset, limit)
	items := make([]any, 0, len(page))
	for _, l := range page {
		items = append(items, l.item)
	}
	api.WriteJSON(w, http.StatusOK, map[string]any{"items": items, "has_more": next != nil, "next_cursor": next})
	return nil
}

// titleRowsLocked returns the rows f selects that the caller may see. The
// caller holds s.mu.
func (s *Server) titleRowsLocked(r *http.Request, f titleFilter) []mockListing {
	if f.tag != "" {
		return nil // the mock keeps no tags
	}
	inLibraries := func(id string) bool { return f.libraries == nil || slices.Contains(f.libraries, id) }
	var rows []mockListing
	if f.kind != "series" {
		for _, m := range s.state.Movies {
			if !inLibraries(m.LibraryID) || !matches(m.Title, f.search) || !s.canSeeLocked(r, m.LibraryID) {
				continue
			}
			if f.year != 0 && m.Year != f.year || f.genre != "" && !slices.Contains(m.Genres, f.genre) {
				continue
			}
			if f.collection != "" && (m.CollectionID == nil || *m.CollectionID != f.collection) {
				continue
			}
			metadataID := mockMetadataID("movie", m.ID)
			rows = append(rows, mockListing{
				id: m.ID, library: m.LibraryID, title: m.Title, release: m.ReleaseDate,
				added: m.AddedAt, rating: mockRating(m.Ratings),
				item: fixtures.MovieListItem{
					Kind: "movie", ID: m.ID, MetadataID: &metadataID, LibraryID: m.LibraryID, Title: m.Title, Year: m.Year,
					RuntimeS: m.RuntimeS, ContentRating: m.ContentRating, Genres: nonNil(m.Genres),
					PosterURL: "/images/movies/" + m.ID + "/poster", Playable: len(m.Files) > 0, AddedAt: m.AddedAt,
				},
			})
		}
	}
	if f.kind != "movie" && f.collection == "" {
		for _, ser := range s.state.Series {
			if !inLibraries(ser.LibraryID) || !matches(ser.Title, f.search) || !s.canSeeLocked(r, ser.LibraryID) {
				continue
			}
			if f.year != 0 && ser.Year != f.year || f.genre != "" && !slices.Contains(ser.Genres, f.genre) {
				continue
			}
			metadataID := mockMetadataID("series", ser.ID)
			rows = append(rows, mockListing{
				id: ser.ID, library: ser.LibraryID, title: ser.Title, release: ser.FirstAirDate,
				added: ser.AddedAt, rating: mockRating(ser.Ratings),
				item: fixtures.SeriesListItem{
					Kind: "series", ID: ser.ID, MetadataID: &metadataID, LibraryID: ser.LibraryID, Title: ser.Title, Year: ser.Year,
					ContentRating: ser.ContentRating, Genres: nonNil(ser.Genres),
					PosterURL: "/images/series/" + ser.ID + "/poster", Playable: true, AddedAt: ser.AddedAt,
				},
			})
		}
	}
	return rows
}

// mockRating is the TMDB value when there is one, else the first value, else -1.
func mockRating(ratings []fixtures.Rating) float64 {
	for _, r := range ratings {
		if r.Source == "tmdb" {
			return r.Value
		}
	}
	if len(ratings) > 0 {
		return ratings[0].Value
	}
	return -1
}

// parseTitleSort reads the sort parameter of a title list.
func parseTitleSort(r *http.Request, defaultSort string) (string, error) {
	query, _ := url.ParseQuery(r.URL.RawQuery) // parsePage has rejected a malformed one
	raw := query.Get("sort")
	switch raw {
	case "":
		return defaultSort, nil
	case "added_desc", "release_desc", "rating_desc", "title":
		return raw, nil
	}
	return "", api.BadRequest("invalid_sort", "sort must be added_desc, release_desc, rating_desc or title")
}

// listingBefore orders two rows of a title list the way moss does: by the sort
// key in its direction, then by id in the same direction.
func listingBefore(sortName string, a, b mockListing) bool {
	switch sortName {
	case "title":
		if la, lb := strings.ToLower(a.title), strings.ToLower(b.title); la != lb {
			return la < lb
		}
		return a.id < b.id
	case "release_desc":
		if a.release != b.release {
			return a.release > b.release
		}
		return a.id > b.id
	case "rating_desc":
		if a.rating != b.rating {
			return a.rating > b.rating
		}
		return a.id > b.id
	}
	if !a.added.Equal(b.added) {
		return a.added.After(b.added)
	}
	return a.id > b.id
}

func (s *Server) getMovie(w http.ResponseWriter, r *http.Request) error {
	s.mu.RLock()
	defer s.mu.RUnlock()
	m := s.state.MovieByID[r.PathValue("id")]
	if m == nil || !s.canSeeLocked(r, m.LibraryID) {
		return api.NotFound("movie not found")
	}
	out := *m
	out.Genres, out.Keywords = nonNil(out.Genres), nonNil(out.Keywords)
	out.ProductionCompanies = nonNil(out.ProductionCompanies)
	out.ProductionCountries = nonNil(out.ProductionCountries)
	out.SpokenLanguages = nonNil(out.SpokenLanguages)
	out.Ratings = nonNil(out.Ratings)
	out.Files = nonNil(out.Files)
	out.PosterURL = "/images/movies/" + m.ID + "/poster"
	out.BackdropURL = "/images/movies/" + m.ID + "/backdrop"
	if out.ExternalIDs == nil {
		out.ExternalIDs = map[string]string{}
	}
	api.WriteJSON(w, http.StatusOK, out)
	return nil
}

func (s *Server) getSeries(w http.ResponseWriter, r *http.Request) error {
	s.mu.RLock()
	defer s.mu.RUnlock()
	ser := s.state.SeriesByID[r.PathValue("id")]
	if ser == nil || !s.canSeeLocked(r, ser.LibraryID) {
		return api.NotFound("series not found")
	}
	out := *ser
	out.Genres, out.Keywords = nonNil(out.Genres), nonNil(out.Keywords)
	out.ProductionCompanies = nonNil(out.ProductionCompanies)
	out.ProductionCountries = nonNil(out.ProductionCountries)
	out.SpokenLanguages = nonNil(out.SpokenLanguages)
	out.Networks, out.Ratings = nonNil(out.Networks), nonNil(out.Ratings)
	out.PosterURL = "/images/series/" + ser.ID + "/poster"
	out.BackdropURL = "/images/series/" + ser.ID + "/backdrop"
	if out.ExternalIDs == nil {
		out.ExternalIDs = map[string]string{}
	}
	out.Seasons = make([]fixtures.Season, len(ser.Seasons))
	for i, season := range ser.Seasons {
		season.PosterURL = "/images/seasons/" + season.ID + "/poster"
		out.Seasons[i] = season
	}
	api.WriteJSON(w, http.StatusOK, out)
	return nil
}

func (s *Server) listEpisodes(w http.ResponseWriter, r *http.Request) error {
	seasonID := r.PathValue("id")
	s.mu.RLock()
	defer s.mu.RUnlock()
	if s.state.SeasonByID[seasonID] == nil || s.hiddenLocked(r, seasonID) {
		return api.NotFound("season not found")
	}
	episodes := s.state.EpisodesOfSeason(seasonID)
	items := make([]fixtures.EpisodeListItem, 0, len(episodes))
	for _, ep := range episodes {
		items = append(items, fixtures.EpisodeListItem{
			ID:             ep.ID,
			SeasonID:       ep.SeasonID,
			SeriesID:       ep.SeriesID,
			Number:         ep.Number,
			AbsoluteNumber: ep.AbsoluteNumber,
			Title:          ep.Title,
			Overview:       ep.Overview,
			AirDate:        ep.AirDate,
			RuntimeS:       ep.RuntimeS,
			MatchStatus:    ep.MatchStatus,
			ThumbURL:       "/images/episodes/" + ep.ID + "/thumb",
			Playable:       len(ep.Files) > 0,
			Files:          nonNil(ep.Files),
			AddedAt:        ep.AddedAt,
		})
	}
	api.WriteJSON(w, http.StatusOK, map[string]any{"items": items})
	return nil
}

func (s *Server) getEpisode(w http.ResponseWriter, r *http.Request) error {
	s.mu.RLock()
	defer s.mu.RUnlock()
	ep := s.state.EpisodeByID[r.PathValue("id")]
	if ep == nil || !s.canSeeLocked(r, ep.LibraryID) {
		return api.NotFound("episode not found")
	}
	out := *ep
	out.Files = nonNil(out.Files)
	out.ThumbURL = "/images/episodes/" + ep.ID + "/thumb"
	if out.ExternalIDs == nil {
		out.ExternalIDs = map[string]string{}
	}
	api.WriteJSON(w, http.StatusOK, out)
	return nil
}

func paginate[T any](rows []T, offset, limit int) ([]T, *string) {
	if offset > len(rows) {
		offset = len(rows)
	}
	end := offset + limit
	if end > len(rows) {
		end = len(rows)
	}
	var next *string
	if end < len(rows) {
		encoded := encodeCursor(end)
		next = &encoded
	}
	return rows[offset:end], next
}

func matches(title, search string) bool {
	if search == "" {
		return true
	}
	return strings.Contains(strings.ToLower(title), strings.ToLower(search))
}

func nonNil[T any](values []T) []T {
	if values == nil {
		return []T{}
	}
	return values
}

// mockRowTemplate is a row the mock offers; it mirrors moss's row templates.
type mockRowTemplate struct{ id, title, sort string }

var mockRowTemplates = []mockRowTemplate{
	{id: "just_added", title: "Just added", sort: "added_desc"},
	{id: "top_rated", title: "Top rated", sort: "rating_desc"},
}

// listRows lists the rows the mock offers.
func (s *Server) listRows(w http.ResponseWriter, r *http.Request) error {
	items := make([]map[string]string, 0, len(mockRowTemplates))
	for _, t := range mockRowTemplates {
		items = append(items, map[string]string{"id": t.id, "title": t.title, "sort": t.sort})
	}
	api.WriteJSON(w, http.StatusOK, map[string]any{"items": items})
	return nil
}

// getRow writes one page of a mock row: its titles in its own sort, narrowed by
// the title filters.
func (s *Server) getRow(w http.ResponseWriter, r *http.Request) error {
	var tpl *mockRowTemplate
	for i := range mockRowTemplates {
		if mockRowTemplates[i].id == r.PathValue("id") {
			tpl = &mockRowTemplates[i]
		}
	}
	if tpl == nil {
		return api.NotFound("row not found")
	}
	query, err := url.ParseQuery(r.URL.RawQuery)
	if err != nil {
		return api.BadRequest("invalid_query_string", "the query string is malformed")
	}
	if query.Has("q") {
		return api.BadRequest("invalid_query", "q is only accepted on a library's titles")
	}
	if sortName := query.Get("sort"); sortName != "" && sortName != tpl.sort {
		return api.BadRequest("invalid_sort", "row %s is sorted by %s", tpl.id, tpl.sort)
	}
	return s.listAllTitlesWith(w, r, tpl.sort)
}

func (s *Server) seriesLanguages(w http.ResponseWriter, r *http.Request) error {
	s.mu.RLock()
	defer s.mu.RUnlock()
	id := r.PathValue("id")
	series := s.state.SeriesByID[id]
	if series == nil || !s.canSeeLocked(r, series.LibraryID) {
		return api.NotFound("series not found")
	}
	out := map[string][]string{"audio": {}, "subtitle": {}}
	seen := map[string]map[string]bool{"audio": {}, "subtitle": {}}
	for _, ep := range s.state.EpisodeByID {
		if ep.SeriesID != id {
			continue
		}
		for _, file := range ep.Files {
			if !file.Playable {
				continue
			}
			for _, track := range file.Tracks {
				set, ok := seen[track.Type]
				if !ok {
					continue
				}
				code := languagecode.Normalize(track.Language)
				if code != "" && !set[code] {
					set[code] = true
					out[track.Type] = append(out[track.Type], code)
				}
			}
		}
	}
	sort.Strings(out["audio"])
	sort.Strings(out["subtitle"])
	api.WriteJSON(w, http.StatusOK, out)
	return nil
}
