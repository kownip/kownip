package server_test

import (
	"net/http"
	"strings"
	"testing"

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
func number(m map[string]any, key string) int {
	switch v := m[key].(type) {
	case float64:
		return int(v)
	case int:
		return v
	default:
		return 0
	}
}
