package server

import (
	"errors"
	"fmt"
	"math"
	"net/http"
	"time"

	"github.com/kownip/moss/internal/platform/api"
	"github.com/kownip/moss/internal/platform/jobs"
)

// The /__mock/ endpoints are the mock's own control surface. They are not part
// of api/openapi.yaml and never live under /api/v1, so a UI under test cannot
// confuse them with the real contract.

type scenarioRequest struct {
	Name string `json:"name"`
}

type speedRequest struct {
	Speed float64 `json:"speed"`
}

type jobRequest struct {
	Kind       string  `json:"kind"`
	LibraryID  string  `json:"library_id"`
	Outcome    Outcome `json:"outcome"`
	DurationMS int64   `json:"duration_ms"`
	FailEvery  int     `json:"fail_every"`
}

// maxControlJobDurationMS caps a scripted job at six hours at speed 1.
const maxControlJobDurationMS = 6 * 60 * 60 * 1000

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

func (s *Server) setSpeedControl(w http.ResponseWriter, r *http.Request) error {
	var req speedRequest
	if err := api.DecodeJSON(w, r, &req); err != nil {
		return err
	}
	if req.Speed <= 0 || math.IsNaN(req.Speed) || math.IsInf(req.Speed, 0) || req.Speed > 1e6 {
		return api.BadRequest("invalid_speed", "speed must be greater than 0 and at most 1000000")
	}
	s.SetSpeed(req.Speed)
	api.WriteJSON(w, http.StatusOK, map[string]any{"speed": s.Speed()})
	return nil
}

func (s *Server) resetControl(w http.ResponseWriter, _ *http.Request) error {
	s.Reset()
	api.WriteJSON(w, http.StatusOK, map[string]any{
		"scenario": s.CurrentScenario(),
		"speed":    s.Speed(),
	})
	return nil
}

// startControlJob runs a one-off scripted job without changing the scenario's
// scripts, so a caller can provoke any outcome on demand.
func (s *Server) startControlJob(w http.ResponseWriter, r *http.Request) error {
	var req jobRequest
	if err := api.DecodeJSON(w, r, &req); err != nil {
		return err
	}
	if req.Kind != "scan" && req.Kind != "metadata" {
		return api.BadRequest("invalid_kind", `kind must be "scan" or "metadata"`)
	}
	switch req.Outcome {
	case "", OutcomeOK, OutcomePartial, OutcomeAllFailed:
	default:
		return api.BadRequest("invalid_outcome", `outcome must be "ok", "partial" or "all_failed"`)
	}
	if req.DurationMS < 0 || req.DurationMS > maxControlJobDurationMS {
		return api.BadRequest("invalid_duration_ms", "duration_ms must be between 0 and %d", maxControlJobDurationMS)
	}
	if req.FailEvery < 0 {
		return api.BadRequest("invalid_fail_every", "fail_every must not be negative")
	}
	if req.LibraryID == "" {
		return api.BadRequest("invalid_library_id", "library_id is required")
	}

	script := Script{
		Outcome:   req.Outcome,
		FailEvery: req.FailEvery,
	}
	if req.DurationMS > 0 {
		script.Duration = time.Duration(req.DurationMS) * time.Millisecond
	}

	s.mu.Lock()
	defer s.mu.Unlock()
	lib := s.state.LibraryByID[req.LibraryID]
	if lib == nil {
		return api.NotFound("library not found")
	}
	items := s.libraryItemsLocked(*lib)
	var fn jobs.Func
	if req.Kind == "scan" {
		fn = s.newScanJob(*lib, items, script)
	} else {
		fn = s.newMetadataJob(*lib, items, script)
	}
	job, err := s.runner.Start(req.Kind, lib.ID, fn)
	if errors.Is(err, jobs.ErrAlreadyRunning) {
		return api.Conflict("already_running", "a %s is already queued, running or paused for this library", req.Kind).
			WithDetails(jobSnapshot(job))
	}
	if err != nil {
		return fmt.Errorf("mock: start %s job: %w", req.Kind, err)
	}
	w.Header().Set("Location", "/api/v1/jobs/"+job.ID)
	api.WriteJSON(w, http.StatusAccepted, jobSnapshot(job))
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
<tr><td><code>POST /__mock/speed</code></td><td><code>{"speed":20}</code></td></tr>
<tr><td><code>POST /__mock/reset</code></td><td>none</td></tr>
<tr><td><code>POST /__mock/jobs</code></td><td><code>{"kind":"scan","library_id":"&lt;id&gt;","outcome":"partial","duration_ms":200}</code></td></tr>
</table>
<h2>curl examples</h2>
<pre>
curl -s localhost:8081/__mock/
curl -s -X POST localhost:8081/__mock/scenario -d '{"name":"slow-scan"}'
curl -s -X POST localhost:8081/__mock/speed -d '{"speed":20}'
curl -s -X POST localhost:8081/__mock/reset
curl -s localhost:8081/api/v1/libraries | jq -r '.items[0].id'
curl -s -X POST localhost:8081/__mock/jobs \
  -d '{"kind":"scan","library_id":"<id>","outcome":"all_failed","duration_ms":100}'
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
