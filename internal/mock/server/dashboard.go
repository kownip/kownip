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
	view := s.view
	unavailable := append([]string(nil), view.unavailable...)
	if unavailable == nil {
		unavailable = []string{}
	}
	omitted := func(section string) bool {
		for _, name := range unavailable {
			if name == section {
				return true
			}
		}
		return false
	}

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

	jobs := s.allJobsSince(s.stateSince)
	running, paused, queued := 0, 0, 0
	for _, job := range jobs {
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

	free, total := int64(100<<30), int64(500<<30)
	if view.diskFree != nil {
		free = *view.diskFree
	}
	if view.diskTotal != nil {
		total = *view.diskTotal
	}
	providers := view.providers
	if providers == nil {
		providers = []providerStatus{{name: "tmdb", configured: true}}
	}
	providerList := make([]map[string]any, 0, len(providers))
	for _, p := range providers {
		entry := map[string]any{"name": p.name, "configured": p.configured}
		if p.lastError != "" {
			entry["last_error"] = p.lastError
		}
		providerList = append(providerList, entry)
	}

	uptime := int64(now.Sub(s.startedAt).Seconds())
	if uptime < 0 {
		uptime = 0
	}
	body := map[string]any{
		"generated_at": now,
		"unavailable":  unavailable,
		"health":       map[string]any{"status": "ok"},
		"server": map[string]any{
			"name":         "",
			"version":      "mock",
			"spec_version": SpecVersion,
			"uptime_s":     uptime,
			"started_at":   s.startedAt.UTC(),
		},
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
	}
	if !omitted("libraries") {
		body["libraries"] = libraries
	}
	if !omitted("library_counts") {
		body["library_counts"] = counts
	}
	if !omitted("resources") {
		body["resources"] = map[string]any{
			"memory":        map[string]any{"alloc_bytes": 32 << 20, "sys_bytes": 64 << 20},
			"data_dir":      map[string]any{"free_bytes": free, "total_bytes": total},
			"library_roots": roots,
		}
	}
	if !omitted("metadata_providers") {
		body["metadata_providers"] = providerList
	}
	if !omitted("streams") {
		body["streams"] = mockStreams(view.streams, time.Now().UTC())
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
