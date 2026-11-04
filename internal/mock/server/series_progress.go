package server

import (
	"net/http"
	"sort"

	"github.com/kownip/moss/internal/mock/fixtures"
	"github.com/kownip/moss/internal/platform/api"
)

// seriesProgressItem mirrors one entry of GET /api/v1/series/{id}/progress.
type seriesProgressItem struct {
	EpisodeID  string `json:"episode_id"`
	PositionMS int64  `json:"position_ms"`
	DurationMS int64  `json:"duration_ms"`
	Watched    bool   `json:"watched"`
}

type seriesProgressBody struct {
	Items         []seriesProgressItem `json:"items"`
	NextEpisodeID string               `json:"next_episode_id,omitempty"`
}

// getSeriesProgress mirrors GET /api/v1/series/{id}/progress with the same
// rules as the real server: season then episode order, progress only where
// stored, and the first unwatched episode after the last watched one.
func (s *Server) getSeriesProgress(w http.ResponseWriter, r *http.Request) error {
	s.mu.RLock()
	defer s.mu.RUnlock()
	ser := s.state.SeriesByID[r.PathValue("id")]
	if ser == nil || !s.canSeeLocked(r, ser.LibraryID) {
		return api.NotFound("series %q not found", r.PathValue("id"))
	}
	seasons := append([]fixtures.Season(nil), ser.Seasons...)
	sort.Slice(seasons, func(i, j int) bool { return seasons[i].Number < seasons[j].Number })

	var order []string
	for _, season := range seasons {
		for _, ep := range s.state.EpisodesOfSeason(season.ID) {
			order = append(order, ep.ID)
		}
	}

	body := seriesProgressBody{Items: []seriesProgressItem{}}
	for _, id := range order {
		p, ok := s.state.Progress[id]
		if !ok {
			continue
		}
		body.Items = append(body.Items, seriesProgressItem{
			EpisodeID: id, PositionMS: p.PositionMS, DurationMS: p.DurationMS, Watched: p.Watched,
		})
	}
	body.NextEpisodeID = nextUnwatched(order, func(id string) bool { return s.state.Progress[id].Watched })
	api.WriteJSON(w, http.StatusOK, body)
	return nil
}

// nextUnwatched is the mock copy of the progress package's rule: the first
// unwatched episode after the last watched one, else the first unwatched one.
func nextUnwatched(order []string, watched func(string) bool) string {
	last := -1
	for i, id := range order {
		if watched(id) {
			last = i
		}
	}
	for _, id := range order[last+1:] {
		if !watched(id) {
			return id
		}
	}
	for _, id := range order {
		if !watched(id) {
			return id
		}
	}
	return ""
}
