package activity

import (
	"net/http"
	"net/url"
	"strconv"

	"github.com/kownip/moss/internal/platform/api"
)

const (
	defaultLimit = 50
	maxLimit     = ringSize
)

// Routes registers the activity endpoint.
func (r *Recorder) Routes(router api.Router) {
	router.Handle("GET /api/v1/activity", api.Handle(r.handleActivity, r.log))
}

type activityResponse struct {
	Items   []Event `json:"items"`
	Dropped int64   `json:"dropped"`
}

func (r *Recorder) handleActivity(w http.ResponseWriter, req *http.Request) error {
	// Parse the query ourselves so a malformed one is a 400 instead of
	// silently falling back to the default.
	query, err := url.ParseQuery(req.URL.RawQuery)
	if err != nil {
		return api.BadRequest("invalid_query_string", "the query string is malformed")
	}
	limit, err := parseLimit(query.Get("limit"))
	if err != nil {
		return err
	}
	items, dropped := r.snapshot(limit)
	api.WriteJSON(w, http.StatusOK, activityResponse{Items: items, Dropped: dropped})
	return nil
}

func parseLimit(raw string) (int, error) {
	if raw == "" {
		return defaultLimit, nil
	}
	n, err := strconv.Atoi(raw)
	if err != nil || n < 1 || n > maxLimit {
		return 0, api.BadRequest("invalid_limit", "limit must be between 1 and %d", maxLimit)
	}
	return n, nil
}
