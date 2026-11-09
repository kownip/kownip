package server

import (
	"fmt"
	"net/http"
	"time"

	"github.com/kownip/moss/internal/admin/jobsapi"
	"github.com/kownip/moss/internal/catalog/metadata"
	"github.com/kownip/moss/internal/catalog/scan"
	"github.com/kownip/moss/internal/catalog/search"
	"github.com/kownip/moss/internal/platform/api"
	"github.com/kownip/moss/internal/platform/tasks"
)

// The /__mock/ endpoints are the mock's own control surface. They are not part
// of api/openapi.yaml and never live under /api/v1, so a UI under test cannot
// confuse them with the real contract.

type scenarioRequest struct {
	Name string `json:"name"`
}

func (s *Server) setScenarioControl(w http.ResponseWriter, r *http.Request) error {
	var req scenarioRequest
	if err := api.DecodeJSON(w, r, &req); err != nil {
		return err
	}
	if err := ValidateScenario(req.Name); err != nil {
		return api.BadRequest("invalid_scenario", "%s", err)
	}
	if err := s.SetScenario(req.Name); err != nil {
		return fmt.Errorf("mock: set scenario: %w", err)
	}
	api.WriteJSON(w, http.StatusOK, map[string]any{"scenario": s.CurrentScenario()})
	return nil
}

func (s *Server) resetControl(w http.ResponseWriter, _ *http.Request) error {
	s.Reset()
	api.WriteJSON(w, http.StatusOK, map[string]any{"scenario": s.CurrentScenario()})
	return nil
}

type startJobRequest struct {
	Kind      string `json:"kind"`
	LibraryID string `json:"library_id"`
	Priority  string `json:"priority"`
}

// startControlJob starts a job at any priority, which the real start routes
// cannot do (they always use requested). Like them it answers 202 with the job
// and whether it already existed and was raised.
func (s *Server) startControlJob(w http.ResponseWriter, r *http.Request) error {
	var req startJobRequest
	if err := api.DecodeJSON(w, r, &req); err != nil {
		return err
	}
	p := tasks.PriorityNormal
	if req.Priority != "" {
		var err error
		if p, err = tasks.ParsePriority(req.Priority); err != nil {
			return api.BadRequest("invalid_priority", "priority must be one of idle, background, normal, requested")
		}
	}
	be := s.backendNow()
	var (
		job      tasks.Job
		promoted bool
		err      error
	)
	switch req.Kind {
	case "scan", "metadata":
		libraryID := req.LibraryID
		if libraryID == "" {
			s.mu.RLock()
			if len(s.state.Libraries) > 0 {
				libraryID = s.state.Libraries[0].ID
			}
			s.mu.RUnlock()
		}
		if _, ok := be.library(libraryID); !ok {
			return api.NotFound("library not found")
		}
		if req.Kind == "scan" {
			job, promoted, err = be.startScan(r.Context(), libraryID, p, "", false)
		} else {
			job, promoted, err = be.startMetadata(r.Context(), libraryID, p, "")
		}
	case "reindex":
		job, promoted, err = be.startReindex(r.Context(), p, "")
	default:
		return api.BadRequest("invalid_kind", "kind must be scan, metadata or reindex")
	}
	if err != nil {
		return fmt.Errorf("mock: start job: %w", err)
	}
	out, err := be.jobs.Job(r.Context(), job)
	if err != nil {
		return err
	}
	w.Header().Set("Location", "/api/v1/jobs/"+job.ID)
	api.WriteJSON(w, http.StatusAccepted, struct {
		jobsapi.JobJSON
		Promoted bool `json:"promoted"`
	}{out, promoted})
	return nil
}

type failRequest struct {
	Kind   string `json:"kind"`
	Key    string `json:"key"`
	TaskID string `json:"task_id"`
	// Count is how many matching tasks fail: 0 means one, -1 every one.
	Count int `json:"count"`
	// Permanent is true when the task fails at once and for good; false makes it
	// fail an attempt, so the kind's retries and backoff apply. Default true.
	Permanent *bool  `json:"permanent"`
	Message   string `json:"message"`
	// Clear drops every rule instead of adding one.
	Clear bool `json:"clear"`
}

// failControl makes tasks fail: the next Count tasks that match kind, key or
// task id fail with Message, as a probe of a broken file or a provider error
// would. Failed tasks are retried with POST /api/v1/tasks/{id}/retry.
func (s *Server) failControl(w http.ResponseWriter, r *http.Request) error {
	var req failRequest
	if err := api.DecodeJSON(w, r, &req); err != nil {
		return err
	}
	be := s.backendNow()
	be.mu.Lock()
	defer be.mu.Unlock()
	if req.Clear {
		be.rules = nil
		api.WriteJSON(w, http.StatusOK, map[string]any{"rules": []failRule{}})
		return nil
	}
	switch req.Kind {
	case "", scan.KindWalk, scan.KindProbe, metadata.KindMovie, metadata.KindSeries, search.KindReindex:
	default:
		return api.BadRequest("invalid_kind", "kind must be one of %s, %s, %s, %s, %s or empty",
			scan.KindWalk, scan.KindProbe, metadata.KindMovie, metadata.KindSeries, search.KindReindex)
	}
	if req.Count < -1 {
		return api.BadRequest("invalid_count", "count must be -1 (every task), 0 or 1 (one task), or more")
	}
	rule := failRule{Kind: req.Kind, Key: req.Key, TaskID: req.TaskID, Remaining: req.Count, Permanent: req.Permanent == nil || *req.Permanent,
		Message: req.Message}
	if rule.Remaining == 0 {
		rule.Remaining = 1
	}
	if rule.Message == "" {
		rule.Message = "mock: failure injected with /__mock/fail"
	}
	be.rules = append(be.rules, rule)
	api.WriteJSON(w, http.StatusOK, map[string]any{"rules": append([]failRule(nil), be.rules...)})
	return nil
}

type paceRequest struct {
	WalkMS    *int `json:"walk_ms"`
	TaskMS    *int `json:"task_ms"`
	ReindexMS *int `json:"reindex_ms"`
}

// paceControl sets how long the fake work takes: a scan's walk, one probe or
// metadata task, and an index rebuild. It applies to work that starts later.
func (s *Server) paceControl(w http.ResponseWriter, r *http.Request) error {
	var req paceRequest
	if err := api.DecodeJSON(w, r, &req); err != nil {
		return err
	}
	if req.WalkMS == nil && req.TaskMS == nil && req.ReindexMS == nil {
		return api.BadRequest("empty_pace", "set walk_ms, task_ms or reindex_ms")
	}
	be := s.backendNow()
	be.mu.Lock()
	defer be.mu.Unlock()
	for _, f := range []struct {
		ms  *int
		set *time.Duration
	}{{req.WalkMS, &be.pace.walk}, {req.TaskMS, &be.pace.task}, {req.ReindexMS, &be.pace.reindex}} {
		if f.ms == nil {
			continue
		}
		if *f.ms < 0 {
			return api.BadRequest("invalid_pace", "durations must not be negative")
		}
		*f.set = time.Duration(*f.ms) * time.Millisecond
	}
	api.WriteJSON(w, http.StatusOK, map[string]any{
		"walk_ms": be.pace.walk.Milliseconds(), "task_ms": be.pace.task.Milliseconds(), "reindex_ms": be.pace.reindex.Milliseconds(),
	})
	return nil
}

const controlPage = `<!doctype html>
<html lang="en">
<head><meta charset="utf-8"><title>moss-mock controls</title></head>
<body>
<h1>moss-mock controls</h1>
<p>These endpoints are a development aid. They are not part of the API contract.</p>
<table>
<tr><th>Endpoint</th><th>Body</th></tr>
<tr><td><code>POST /__mock/scenario</code></td><td><code>{"name":"slow-scan"}</code></td></tr>
<tr><td><code>POST /__mock/reset</code></td><td>none</td></tr>
<tr><td><code>POST /__mock/jobs</code></td><td><code>{"kind":"scan","library_id":"…","priority":"background"}</code>
(kind scan, metadata or reindex; priority idle, background, normal or requested, default normal)</td></tr>
<tr><td><code>POST /__mock/fail</code></td><td><code>{"kind":"probe","count":1,"permanent":true,"message":"…"}</code>
(also key, task_id; count -1 fails every match; <code>{"clear":true}</code> drops the rules)</td></tr>
<tr><td><code>POST /__mock/pace</code></td><td><code>{"walk_ms":1500,"task_ms":400,"reindex_ms":3000}</code> (how long fake work takes)</td></tr>
</table>
<h2>curl examples</h2>
<pre>
curl -s localhost:8081/__mock/
curl -s -X POST localhost:8081/__mock/scenario -d '{"name":"slow-scan"}'
curl -s -X POST localhost:8081/__mock/reset
curl -s -X POST localhost:8081/__mock/jobs -d '{"kind":"scan","priority":"idle"}'
curl -s -X POST localhost:8081/__mock/fail -d '{"kind":"probe","count":3}'
curl -s -X POST localhost:8081/__mock/pace -d '{"task_ms":2000}'
curl -s localhost:8081/api/v1/admin/queue
curl -s localhost:8081/api/v1/libraries | jq -r '.items[0].id'
</pre>
<p>Scenarios: healthy, slow-scan, scan-fails, metadata-provider-down,
disk-nearly-full, many-streams, empty-server, first-run.</p>
</body>
</html>
`

func (s *Server) controlPage(w http.ResponseWriter, _ *http.Request) error {
	w.Header().Set("Content-Type", "text/html; charset=utf-8")
	w.WriteHeader(http.StatusOK)
	_, err := w.Write([]byte(controlPage))
	if err != nil {
		return fmt.Errorf("mock: write control page: %w", err)
	}
	return nil
}
