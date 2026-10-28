package server

import (
	"net/http"
	"net/url"
	"strconv"
	"time"

	"github.com/kownip/moss/internal/mock/fixtures"
	"github.com/kownip/moss/internal/platform/api"
)

func (s *Server) dashboard(w http.ResponseWriter, r *http.Request) error {
	query, err := url.ParseQuery(r.URL.RawQuery)
	if err != nil {
		return api.BadRequest("invalid_query_string", "the query string is malformed")
	}
	jobCount, err := parseCount(query, "jobs")
	if err != nil {
		return err
	}
	activityCount, err := parseCount(query, "activity")
	if err != nil {
		return err
	}

	s.mu.RLock()
	defer s.mu.RUnlock()
	now := time.Now().UTC()

	libraries := make([]fixtures.Library, 0, len(s.state.Libraries))
	counts := make([]map[string]any, 0, len(s.state.Libraries))
	roots := make([]map[string]any, 0, len(s.state.Libraries))
	for i := range s.state.Libraries {
		lib := s.state.Libraries[i]
		libraries = append(libraries, lib)
		c := s.state.CountsFor(lib.ID)
		entry := map[string]any{
			"library_id": lib.ID,
			"movies":     0, "series": 0, "seasons": 0, "episodes": 0,
			"files": c.Files, "unprobed": c.Unprobed, "unmatched": c.Unmatched,
		}
		if c.Movies != nil {
			entry["movies"] = *c.Movies
		}
		if c.Series != nil {
			entry["series"] = *c.Series
		}
		if c.Seasons != nil {
			entry["seasons"] = *c.Seasons
		}
		if c.Episodes != nil {
			entry["episodes"] = *c.Episodes
		}
		if lib.SizeBytes != nil {
			entry["size_bytes"] = *lib.SizeBytes
		}
		counts = append(counts, entry)
		roots = append(roots, map[string]any{"library_id": lib.ID, "readable": true})
	}

	jobs := append([]fixtures.Job(nil), s.state.Jobs...)
	for i, j := 0, len(jobs)-1; i < j; i, j = i+1, j-1 {
		jobs[i], jobs[j] = jobs[j], jobs[i]
	}
	running, paused, queued := 0, 0, 0
	for _, job := range s.state.Jobs {
		switch job.State {
		case fixtures.StateRunning:
			running++
		case fixtures.StatePaused:
			paused++
		case fixtures.StateQueued:
			queued++
		}
	}
	if len(jobs) > jobCount {
		jobs = jobs[:jobCount]
	}

	activity := append([]fixtures.ActivityEvent(nil), s.state.Activity...)
	for i, j := 0, len(activity)-1; i < j; i, j = i+1, j-1 {
		activity[i], activity[j] = activity[j], activity[i]
	}
	if len(activity) > activityCount {
		activity = activity[:activityCount]
	}

	uptime := int64(now.Sub(s.startedAt).Seconds())
	if uptime < 0 {
		uptime = 0
	}
	body := map[string]any{
		"generated_at": now,
		"unavailable":  []string{},
		"health":       map[string]any{"status": "ok"},
		"server": map[string]any{
			"version":      "mock",
			"spec_version": SpecVersion,
			"uptime_s":     uptime,
			"started_at":   s.startedAt.UTC(),
		},
		"libraries":      libraries,
		"library_counts": counts,
		"jobs": map[string]any{
			"running": running,
			"paused":  paused,
			"queued":  queued,
			"recent":  nonNil(jobs),
		},
		"activity": map[string]any{
			"dropped": 0,
			"recent":  nonNil(activity),
		},
		"resources": map[string]any{
			"memory":        map[string]any{"alloc_bytes": 32 << 20, "sys_bytes": 64 << 20},
			"data_dir":      map[string]any{"free_bytes": 100 << 30, "total_bytes": 500 << 30},
			"library_roots": roots,
		},
		"metadata_providers": []map[string]any{
			{"name": "tmdb", "configured": true},
		},
		"streams": map[string]any{"active": 0},
	}
	api.WriteJSON(w, http.StatusOK, body)
	return nil
}

func parseCount(q url.Values, name string) (int, error) {
	raw := q.Get(name)
	if raw == "" {
		return 10, nil
	}
	n, err := strconv.Atoi(raw)
	if err != nil || n < 0 || n > 50 {
		return 0, api.BadRequest("invalid_limit", "%s must be between 0 and 50", name)
	}
	return n, nil
}
