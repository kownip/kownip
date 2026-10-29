package server

import (
	"fmt"
	"net/http"
	"time"

	"github.com/kownip/moss/internal/platform/api"
)

// mockStreams is the streams body for n open sessions: deterministic, newest
// first, and cycling through the three shapes the streams section shows, a
// direct play, a transcode with its reason, and an idle direct play of an
// episode. Only the relative times depend on the clock.
func mockStreams(n int, now time.Time) map[string]any {
	items := []any{}
	for i := 0; i < n && i < 50; i++ {
		started := now.Add(-time.Duration(i+1) * 7 * time.Minute)
		item := map[string]any{
			"id": fmt.Sprintf("mock-session-%02d", i+1), "user": map[string]any{"id": "local", "name": "local"},
			"started_at": started, "last_seen_at": now.Add(-2 * time.Second), "idle": false,
		}
		switch i % 3 {
		case 0:
			item["item"] = map[string]any{"id": "mock-movie-alien", "kind": "movie", "title": "Alien", "year": 1979}
			item["mode"] = "remux"
		case 1:
			item["item"] = map[string]any{"id": "mock-movie-arrival", "kind": "movie", "title": "Arrival", "year": 2016}
			item["mode"] = "transcode"
			item["transcode_reason"] = "quality"
		default:
			item["item"] = map[string]any{
				"id": "mock-episode-pilot", "kind": "episode", "title": "Dulcinea",
				"series_title": "The Expanse", "season": 1, "episode": 1, "year": 2015,
			}
			item["mode"] = "remux"
			item["idle"] = true
			item["last_seen_at"] = now.Add(-2 * time.Minute)
		}
		items = append(items, item)
	}
	// Every third session, from the second, transcodes: (n+1)/3 of n.
	return map[string]any{"active": n, "transcodes": (n + 1) / 3, "items": items}
}

// getStreams serves GET /api/v1/admin/streams with the scenario's session count.
func (s *Server) getStreams(w http.ResponseWriter, r *http.Request) error {
	s.mu.RLock()
	n := s.view.streams
	s.mu.RUnlock()
	api.WriteJSON(w, http.StatusOK, mockStreams(n, time.Now().UTC()))
	return nil
}
