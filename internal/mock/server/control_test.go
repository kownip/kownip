package server_test

import (
	"net/http"
	"strings"
	"testing"
	"time"

	"github.com/kownip/moss/internal/mock/server"
)

func TestControlPageAndScenarioSwitch(t *testing.T) {
	srv, _ := newServer(t)

	rec, _ := do(t, srv, "GET", "/__mock/", "")
	if rec.Code != http.StatusOK || !strings.Contains(rec.Body.String(), "POST /__mock/scenario") {
		t.Fatalf("control page = %d %q", rec.Code, rec.Header().Get("Content-Type"))
	}

	rec, body := do(t, srv, "POST", "/__mock/scenario", `{"name":"many-streams"}`)
	if rec.Code != http.StatusOK || body["scenario"] != "many-streams" {
		t.Fatalf("set scenario = %d %v", rec.Code, body)
	}
	if got := srv.CurrentScenario(); got != "many-streams" {
		t.Fatalf("CurrentScenario = %q", got)
	}
	_, libs := do(t, srv, "GET", "/api/v1/libraries", "")
	if got := len(libs["items"].([]any)); got != 4 {
		t.Errorf("many-streams libraries = %d, want 4", got)
	}
	_, dash := do(t, srv, "GET", "/api/v1/admin/dashboard", "")
	if got := len(dash["libraries"].([]any)); got != 4 {
		t.Errorf("many-streams dashboard libraries = %d, want 4", got)
	}
	if got := number(dash["streams"].(map[string]any), "active"); got != 12 {
		t.Errorf("many-streams active streams = %d, want 12", got)
	}

	// Switching to healthy rebuilds the base fixture sizes.
	rec, _ = do(t, srv, "POST", "/__mock/scenario", `{"name":"healthy"}`)
	if rec.Code != http.StatusOK {
		t.Fatalf("switch back = %d", rec.Code)
	}
	_, libs = do(t, srv, "GET", "/api/v1/libraries", "")
	if got := len(libs["items"].([]any)); got != 3 {
		t.Errorf("healthy libraries = %d, want 3", got)
	}
}

func TestEmptyServerScenarioHasEmptyLists(t *testing.T) {
	srv, _ := newServer(t)
	rec, body := do(t, srv, "POST", "/__mock/scenario", `{"name":"empty-server"}`)
	if rec.Code != http.StatusOK {
		t.Fatalf("empty-server = %d %v", rec.Code, body)
	}

	_, libs := do(t, srv, "GET", "/api/v1/libraries", "")
	items, ok := libs["items"].([]any)
	if !ok || items == nil {
		t.Fatalf("libraries items is null or missing: %v", libs)
	}
	if len(items) != 0 {
		t.Errorf("empty-server libraries = %d, want 0", len(items))
	}
	_, jobs := do(t, srv, "GET", "/api/v1/jobs", "")
	if jobItems, ok := jobs["items"].([]any); !ok || jobItems == nil || len(jobItems) != 0 {
		t.Errorf("empty-server jobs = %v, want []", jobs)
	}
	_, dash := do(t, srv, "GET", "/api/v1/admin/dashboard", "")
	if dashItems, ok := dash["libraries"].([]any); !ok || dashItems == nil || len(dashItems) != 0 {
		t.Errorf("empty-server dashboard libraries = %v, want []", dash["libraries"])
	}
	unavailable := dash["unavailable"].([]any)
	if len(unavailable) != 1 || unavailable[0] != "metadata_providers" {
		t.Errorf("empty-server unavailable = %v", unavailable)
	}
	if _, ok := dash["metadata_providers"]; ok {
		t.Error("empty-server dashboard still has metadata_providers")
	}
}

func TestUnknownScenarioRejected(t *testing.T) {
	srv, _ := newServer(t)
	rec, body := do(t, srv, "POST", "/__mock/scenario", `{"name":"not-a-scenario"}`)
	if rec.Code != http.StatusBadRequest {
		t.Fatalf("unknown scenario = %d %v", rec.Code, body)
	}
	errBody := body["error"].(map[string]any)
	if errBody["code"] != "invalid_scenario" {
		t.Errorf("error code = %v", errBody["code"])
	}
	message, _ := errBody["message"].(string)
	if !strings.Contains(message, "healthy") || !strings.Contains(message, "empty-server") {
		t.Errorf("error does not list valid names: %q", message)
	}
	if err := srv.SetScenario("nope"); err == nil {
		t.Error("SetScenario accepted an unknown name")
	}
	if got := srv.CurrentScenario(); got != "healthy" {
		t.Errorf("scenario changed to %q after a rejected switch", got)
	}
}

func TestControlSpeedAndReset(t *testing.T) {
	srv, _ := newServer(t)
	rec, body := do(t, srv, "POST", "/__mock/speed", `{"speed":20}`)
	if rec.Code != http.StatusOK || body["speed"].(float64) != 20 || srv.Speed() != 20 {
		t.Fatalf("set speed = %d %v (speed %v)", rec.Code, body, srv.Speed())
	}
	for _, bad := range []string{`{"speed":0}`, `{"speed":-1}`, `{"speed":"fast"}`, `{}`} {
		rec, _ = do(t, srv, "POST", "/__mock/speed", bad)
		if rec.Code != http.StatusBadRequest {
			t.Errorf("speed %s = %d, want 400", bad, rec.Code)
		}
	}
	if srv.Speed() != 20 {
		t.Errorf("a rejected speed changed it to %v", srv.Speed())
	}

	// Change some state, then reset and expect the fixtures back.
	if rec, _ := do(t, srv, "POST", "/api/v1/libraries",
		`{"name":"Temp","kind":"movies","root_path":"/mock/temp"}`); rec.Code != http.StatusCreated {
		t.Fatalf("create library = %d", rec.Code)
	}
	rec, body = do(t, srv, "POST", "/__mock/reset", "")
	if rec.Code != http.StatusOK || body["scenario"] != "healthy" || body["speed"].(float64) != 20 {
		t.Fatalf("reset = %d %v", rec.Code, body)
	}
	_, libs := do(t, srv, "GET", "/api/v1/libraries", "")
	if got := len(libs["items"].([]any)); got != 3 {
		t.Errorf("libraries after reset = %d, want 3", got)
	}
}

func TestControlJobsOutcomes(t *testing.T) {
	srv, state := newServer(t)
	lib := moviesLibrary(t, state)
	do(t, srv, "POST", "/__mock/speed", `{"speed":1000}`)

	for _, tt := range []struct {
		outcome    string
		wantFailed bool
	}{
		{outcome: "ok", wantFailed: false},
		{outcome: "partial", wantFailed: true},
		{outcome: "all_failed", wantFailed: true},
	} {
		body := `{"kind":"scan","library_id":"` + lib.ID + `","outcome":"` + tt.outcome + `","duration_ms":50}`
		rec, job := do(t, srv, "POST", "/__mock/jobs", body)
		if rec.Code != http.StatusAccepted {
			t.Fatalf("%s job = %d: %s", tt.outcome, rec.Code, rec.Body.String())
		}
		done := waitJobState(t, srv, job["id"].(string), "completed")
		result := done["result"].(map[string]any)
		if result["outcome"] != tt.outcome {
			t.Errorf("%s result outcome = %v", tt.outcome, result["outcome"])
		}
		failed := result["failed"].([]any)
		if tt.wantFailed && len(failed) == 0 {
			t.Errorf("%s produced no failed entries", tt.outcome)
		}
		if !tt.wantFailed && len(failed) != 0 {
			t.Errorf("%s produced failed entries: %v", tt.outcome, failed)
		}
	}

	// Metadata jobs use the same endpoint and fail per item.
	_, libs := do(t, srv, "GET", "/api/v1/libraries", "")
	var showsID string
	for _, raw := range libs["items"].([]any) {
		if raw.(map[string]any)["kind"] == "shows" {
			showsID = raw.(map[string]any)["id"].(string)
		}
	}
	rec, job := do(t, srv, "POST", "/__mock/jobs",
		`{"kind":"metadata","library_id":"`+showsID+`","outcome":"all_failed","duration_ms":50}`)
	if rec.Code != http.StatusAccepted {
		t.Fatalf("metadata job = %d: %s", rec.Code, rec.Body.String())
	}
	done := waitJobState(t, srv, job["id"].(string), "completed")
	result := done["result"].(map[string]any)
	if result["failed"].(float64) == 0 || len(result["errors"].([]any)) == 0 {
		t.Errorf("all_failed metadata result = %v", result)
	}
}

func TestControlJobsValidation(t *testing.T) {
	srv, state := newServer(t)
	lib := moviesLibrary(t, state)
	for _, tt := range []struct {
		name string
		body string
		want int
	}{
		{"bad kind", `{"kind":"transcode","library_id":"` + lib.ID + `"}`, http.StatusBadRequest},
		{"bad outcome", `{"kind":"scan","library_id":"` + lib.ID + `","outcome":"nope"}`, http.StatusBadRequest},
		{"missing library", `{"kind":"scan"}`, http.StatusBadRequest},
		{"negative duration", `{"kind":"scan","library_id":"` + lib.ID + `","duration_ms":-1}`, http.StatusBadRequest},
		{"huge duration", `{"kind":"scan","library_id":"` + lib.ID + `","duration_ms":999999999}`, http.StatusBadRequest},
		{"unknown library", `{"kind":"scan","library_id":"missing"}`, http.StatusNotFound},
		{"bad json", `{"kind":`, http.StatusBadRequest},
	} {
		rec, _ := do(t, srv, "POST", "/__mock/jobs", tt.body)
		if rec.Code != tt.want {
			t.Errorf("%s = %d, want %d", tt.name, rec.Code, tt.want)
		}
	}
}

func TestScenarioJobScripts(t *testing.T) {
	srv, _ := newServer(t)
	srv.SetSpeed(1000)

	// scan-fails: a normal scan from the library endpoint ends all_failed.
	if err := srv.SetScenario("scan-fails"); err != nil {
		t.Fatal(err)
	}
	_, libs := do(t, srv, "GET", "/api/v1/libraries", "")
	var movieID, showsID string
	for _, raw := range libs["items"].([]any) {
		lib := raw.(map[string]any)
		switch lib["kind"] {
		case "movies":
			movieID = lib["id"].(string)
		case "shows":
			showsID = lib["id"].(string)
		}
	}
	job := startJob(t, srv, "/api/v1/libraries/"+movieID+"/scan")
	done := waitJobState(t, srv, job["id"].(string), "completed")
	result := done["result"].(map[string]any)
	if result["outcome"] != "all_failed" || len(result["failed"].([]any)) == 0 {
		t.Errorf("scan-fails result = %v", result)
	}

	// metadata-provider-down: a normal refresh fails per item and the
	// dashboard reports the failing provider.
	if err := srv.SetScenario("metadata-provider-down"); err != nil {
		t.Fatal(err)
	}
	_, libs = do(t, srv, "GET", "/api/v1/libraries", "")
	for _, raw := range libs["items"].([]any) {
		if raw.(map[string]any)["kind"] == "shows" {
			showsID = raw.(map[string]any)["id"].(string)
		}
	}
	job = startJob(t, srv, "/api/v1/libraries/"+showsID+"/metadata/refresh")
	done = waitJobState(t, srv, job["id"].(string), "completed")
	result = done["result"].(map[string]any)
	if result["failed"].(float64) == 0 || len(result["errors"].([]any)) == 0 {
		t.Errorf("metadata-provider-down result = %v", result)
	}
	_, dash := do(t, srv, "GET", "/api/v1/admin/dashboard", "")
	failing := 0
	for _, raw := range dash["metadata_providers"].([]any) {
		if raw.(map[string]any)["last_error"] != nil {
			failing++
		}
	}
	if failing == 0 {
		t.Errorf("metadata-provider-down dashboard = %v", dash["metadata_providers"])
	}
}

func TestSeededHistoryControlAnswersConflict(t *testing.T) {
	srv, state := newServer(t)
	for _, job := range state.Jobs {
		id := job.ID
		rec, body := do(t, srv, "POST", "/api/v1/jobs/"+id+"/cancel", "")
		if rec.Code != http.StatusConflict || body["error"].(map[string]any)["code"] != "not_running" {
			t.Errorf("cancel seeded job = %d %v", rec.Code, body)
		}
		rec, body = do(t, srv, "POST", "/api/v1/jobs/"+id+"/pause", "")
		if rec.Code != http.StatusConflict || body["error"].(map[string]any)["code"] != "not_running" {
			t.Errorf("pause seeded job = %d %v", rec.Code, body)
		}
		rec, body = do(t, srv, "POST", "/api/v1/jobs/"+id+"/resume", "")
		if rec.Code != http.StatusConflict || body["error"].(map[string]any)["code"] != "not_paused" {
			t.Errorf("resume seeded job = %d %v", rec.Code, body)
		}
	}
}

func TestScenarioSwitchCancelsLiveJobs(t *testing.T) {
	srv, state := newServer(t)
	lib := moviesLibrary(t, state)
	srv.SetSpeed(0.01) // keep the scan running long enough to be mid-run
	job := startJob(t, srv, "/api/v1/libraries/"+lib.ID+"/scan")
	id := job["id"].(string)

	if err := srv.SetScenario("empty-server"); err != nil {
		t.Fatal(err)
	}
	rec, _ := do(t, srv, "GET", "/api/v1/jobs/"+id, "")
	if rec.Code != http.StatusNotFound {
		t.Errorf("job from the old scenario = %d, want 404", rec.Code)
	}
	deadline := time.Now().Add(5 * time.Second)
	for {
		rec, body := do(t, srv, "GET", "/api/v1/jobs", "")
		if rec.Code == http.StatusOK && len(body["items"].([]any)) == 0 {
			break
		}
		if time.Now().After(deadline) {
			t.Fatalf("jobs after scenario switch = %v", body)
		}
		time.Sleep(5 * time.Millisecond)
	}
}

// TestScenarioNamesAreStable keeps the documented names and the flag help in
// sync with the registry.
func TestScenarioNamesAreStable(t *testing.T) {
	want := []string{
		"disk-nearly-full", "empty-server", "first-run", "healthy", "many-streams",
		"metadata-provider-down", "scan-fails", "slow-scan",
	}
	got := server.ScenarioNames()
	if len(got) != len(want) {
		t.Fatalf("ScenarioNames = %v, want %v", got, want)
	}
	for i := range want {
		if got[i] != want[i] {
			t.Errorf("ScenarioNames[%d] = %q, want %q", i, got[i], want[i])
		}
	}
}
