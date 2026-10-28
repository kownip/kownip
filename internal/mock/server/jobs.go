package server

import (
	"net/http"
	"net/url"
	"strconv"
	"time"

	"github.com/kownip/moss/internal/mock/fixtures"
	"github.com/kownip/moss/internal/platform/api"
)

const (
	defaultLogLimit = 100
	maxLogLimit     = 500
)

func (s *Server) listJobs(w http.ResponseWriter, _ *http.Request) error {
	s.mu.RLock()
	defer s.mu.RUnlock()
	items := append([]fixtures.Job(nil), s.state.Jobs...)
	// Newest first, as the real runner reports.
	for i, j := 0, len(items)-1; i < j; i, j = i+1, j-1 {
		items[i], items[j] = items[j], items[i]
	}
	api.WriteJSON(w, http.StatusOK, map[string]any{"items": nonNil(items)})
	return nil
}

func (s *Server) getJob(w http.ResponseWriter, r *http.Request) error {
	s.mu.RLock()
	defer s.mu.RUnlock()
	job := s.findJob(r.PathValue("id"))
	if job == nil {
		return api.NotFound("job not found")
	}
	api.WriteJSON(w, http.StatusOK, *job)
	return nil
}

func (s *Server) cancelJob(w http.ResponseWriter, r *http.Request) error {
	s.mu.Lock()
	defer s.mu.Unlock()
	job := s.findJob(r.PathValue("id"))
	if job == nil {
		return api.NotFound("job not found")
	}
	snapshot := *job
	if !isActive(job.State) {
		return api.Conflict("not_running", "job is not queued, running or paused").WithDetails(snapshot)
	}
	now := time.Now().UTC()
	job.State = fixtures.StateCanceled
	job.FinishedAt = &now
	api.WriteJSON(w, http.StatusAccepted, snapshot)
	return nil
}

func (s *Server) pauseJob(w http.ResponseWriter, r *http.Request) error {
	s.mu.Lock()
	defer s.mu.Unlock()
	job := s.findJob(r.PathValue("id"))
	if job == nil {
		return api.NotFound("job not found")
	}
	snapshot := *job
	if job.State != fixtures.StateQueued && job.State != fixtures.StateRunning {
		return api.Conflict("not_running", "job is not queued or running").WithDetails(snapshot)
	}
	job.State = fixtures.StatePaused
	api.WriteJSON(w, http.StatusAccepted, snapshot)
	return nil
}

func (s *Server) resumeJob(w http.ResponseWriter, r *http.Request) error {
	s.mu.Lock()
	defer s.mu.Unlock()
	job := s.findJob(r.PathValue("id"))
	if job == nil {
		return api.NotFound("job not found")
	}
	snapshot := *job
	if job.State != fixtures.StatePaused {
		return api.Conflict("not_paused", "job is not paused").WithDetails(snapshot)
	}
	job.State = fixtures.StateQueued
	api.WriteJSON(w, http.StatusAccepted, snapshot)
	return nil
}

func (s *Server) getJobLogs(w http.ResponseWriter, r *http.Request) error {
	query, err := url.ParseQuery(r.URL.RawQuery)
	if err != nil {
		return api.BadRequest("invalid_query_string", "the query string is malformed")
	}
	after := int64(0)
	if raw := query.Get("after"); raw != "" {
		n, convErr := strconv.ParseInt(raw, 10, 64)
		if convErr != nil || n < 0 {
			return api.BadRequest("invalid_after", "after must be a non-negative integer")
		}
		after = n
	}
	limit := defaultLogLimit
	if raw := query.Get("limit"); raw != "" {
		n, convErr := strconv.Atoi(raw)
		if convErr != nil || n < 1 || n > maxLogLimit {
			return api.BadRequest("invalid_limit", "limit must be between 1 and %d", maxLogLimit)
		}
		limit = n
	}
	s.mu.RLock()
	defer s.mu.RUnlock()
	job := s.findJob(r.PathValue("id"))
	if job == nil {
		return api.NotFound("job not found")
	}
	entries := logEntries(job)
	out := make([]fixtures.JobLogEntry, 0, limit)
	next := after
	for _, entry := range entries {
		if entry.Seq <= after {
			continue
		}
		if len(out) >= limit {
			break
		}
		out = append(out, entry)
		next = entry.Seq
	}
	api.WriteJSON(w, http.StatusOK, fixtures.JobLogs{Items: out, Next: next, Dropped: 0})
	return nil
}

// logEntries synthesises a short log for a job. The mock keeps no ring; the
// lines are stable for a given job so polling clients see a consistent story.
func logEntries(job *fixtures.Job) []fixtures.JobLogEntry {
	base := job.CreatedAt
	if job.StartedAt != nil {
		base = *job.StartedAt
	}
	lines := []struct {
		level   string
		message string
	}{
		{"info", "job accepted"},
		{"info", "work started"},
	}
	switch job.State {
	case fixtures.StatePaused:
		lines = append(lines, struct{ level, message string }{"info", "job paused"})
	case fixtures.StateCanceled:
		lines = append(lines, struct{ level, message string }{"info", "job canceled"})
	case fixtures.StateCompleted:
		lines = append(lines, struct{ level, message string }{"info", "job completed"})
	case fixtures.StateFailed:
		lines = append(lines, struct{ level, message string }{"error", "job failed"})
	}
	out := make([]fixtures.JobLogEntry, 0, len(lines))
	for i, line := range lines {
		out = append(out, fixtures.JobLogEntry{
			Seq:     int64(i + 1),
			Time:    base.Add(time.Duration(i) * time.Second),
			Level:   line.level,
			Message: line.message,
		})
	}
	return out
}

func (s *Server) findJob(id string) *fixtures.Job {
	for i := range s.state.Jobs {
		if s.state.Jobs[i].ID == id {
			return &s.state.Jobs[i]
		}
	}
	return nil
}

func isActive(state string) bool {
	return state == fixtures.StateQueued || state == fixtures.StateRunning || state == fixtures.StatePaused
}
