package server

import (
	"encoding/base64"
	"encoding/json"
	"errors"
	"net/http"
	"net/url"
	"sort"
	"strconv"
	"strings"
	"unicode/utf8"

	"github.com/kownip/moss/internal/mock/fixtures"
	"github.com/kownip/moss/internal/platform/api"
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
		return s.listSeriesTitles(w, r)
	default:
		return s.listMovieTitles(w, r)
	}
}

func (s *Server) listMovieTitles(w http.ResponseWriter, r *http.Request) error {
	limit, offset, search, err := parsePage(r)
	if err != nil {
		return err
	}
	libraryID := r.PathValue("id")
	s.mu.RLock()
	defer s.mu.RUnlock()
	if s.state.LibraryByID[libraryID] == nil || !s.canSeeLocked(r, libraryID) {
		return api.NotFound("library not found")
	}
	rows := make([]fixtures.Movie, 0, len(s.state.Movies))
	for _, m := range s.state.Movies {
		if m.LibraryID == libraryID && matches(m.Title, search) {
			rows = append(rows, m)
		}
	}
	sort.SliceStable(rows, func(i, j int) bool { return strings.ToLower(rows[i].Title) < strings.ToLower(rows[j].Title) })
	page, next := paginate(rows, offset, limit)
	items := make([]fixtures.MovieListItem, 0, len(page))
	for i := range page {
		m := &page[i]
		items = append(items, fixtures.MovieListItem{
			Kind:          "movie",
			ID:            m.ID,
			Title:         m.Title,
			Year:          m.Year,
			RuntimeS:      m.RuntimeS,
			ContentRating: m.ContentRating,
			Genres:        nonNil(m.Genres),
			PosterURL:     "/images/movies/" + m.ID + "/poster",
			Playable:      len(m.Files) > 0,
			AddedAt:       m.AddedAt,
		})
	}
	api.WriteJSON(w, http.StatusOK, map[string]any{"items": items, "next_cursor": next})
	return nil
}

func (s *Server) listSeriesTitles(w http.ResponseWriter, r *http.Request) error {
	limit, offset, search, err := parsePage(r)
	if err != nil {
		return err
	}
	libraryID := r.PathValue("id")
	s.mu.RLock()
	defer s.mu.RUnlock()
	if s.state.LibraryByID[libraryID] == nil || !s.canSeeLocked(r, libraryID) {
		return api.NotFound("library not found")
	}
	rows := make([]fixtures.Series, 0, len(s.state.Series))
	for _, ser := range s.state.Series {
		if ser.LibraryID == libraryID && matches(ser.Title, search) {
			rows = append(rows, ser)
		}
	}
	sort.SliceStable(rows, func(i, j int) bool { return strings.ToLower(rows[i].Title) < strings.ToLower(rows[j].Title) })
	page, next := paginate(rows, offset, limit)
	items := make([]fixtures.SeriesListItem, 0, len(page))
	for i := range page {
		ser := &page[i]
		items = append(items, fixtures.SeriesListItem{
			Kind:          "series",
			ID:            ser.ID,
			Title:         ser.Title,
			Year:          ser.Year,
			ContentRating: ser.ContentRating,
			Genres:        nonNil(ser.Genres),
			PosterURL:     "/images/series/" + ser.ID + "/poster",
			Playable:      true,
			AddedAt:       ser.AddedAt,
		})
	}
	api.WriteJSON(w, http.StatusOK, map[string]any{"items": items, "next_cursor": next})
	return nil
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
