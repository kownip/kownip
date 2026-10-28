package server

import (
	"net/http"
	"net/url"
	"strconv"

	"github.com/kownip/moss/internal/mock/fixtures"
	"github.com/kownip/moss/internal/platform/api"
)

func (s *Server) listActivity(w http.ResponseWriter, r *http.Request) error {
	query, err := url.ParseQuery(r.URL.RawQuery)
	if err != nil {
		return api.BadRequest("invalid_query_string", "the query string is malformed")
	}
	limit := 50
	if raw := query.Get("limit"); raw != "" {
		n, convErr := strconv.Atoi(raw)
		if convErr != nil || n < 1 || n > 256 {
			return api.BadRequest("invalid_limit", "limit must be between 1 and 256")
		}
		limit = n
	}
	s.mu.RLock()
	defer s.mu.RUnlock()
	items := append([]fixtures.ActivityEvent(nil), s.state.Activity...)
	for i, j := 0, len(items)-1; i < j; i, j = i+1, j-1 {
		items[i], items[j] = items[j], items[i]
	}
	if len(items) > limit {
		items = items[:limit]
	}
	api.WriteJSON(w, http.StatusOK, map[string]any{"items": nonNil(items), "dropped": 0})
	return nil
}
