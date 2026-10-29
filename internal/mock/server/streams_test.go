package server_test

import (
	"net/http"
	"testing"
)

func TestMockStreamsFollowTheScenario(t *testing.T) {
	srv, _ := newServer(t)

	// The healthy scenario ships three sessions, one of each shape.
	_, body := do(t, srv, "GET", "/api/v1/admin/streams", "")
	items := body["items"].([]any)
	if number(body, "active") != 3 || number(body, "transcodes") != 1 || len(items) != 3 {
		t.Fatalf("healthy streams = %v", body)
	}
	var idle, transcode int
	for _, raw := range items {
		item := raw.(map[string]any)
		if item["idle"] == true {
			idle++
		}
		if item["mode"] == "transcode" && item["transcode_reason"] == "quality" {
			transcode++
		}
	}
	if idle != 1 || transcode != 1 {
		t.Errorf("want one idle and one transcode with reason, got idle=%d transcode=%d", idle, transcode)
	}

	// The dashboard section is the same body.
	_, dash := do(t, srv, "GET", "/api/v1/admin/dashboard", "")
	if number(dash["streams"].(map[string]any), "active") != 3 {
		t.Errorf("dashboard streams = %v", dash["streams"])
	}

	// The busy scenario lists as many sessions as it counts.
	rec, _ := do(t, srv, "POST", "/__mock/scenario", `{"name":"many-streams"}`)
	if rec.Code != http.StatusOK {
		t.Fatalf("switch scenario = %d", rec.Code)
	}
	_, busy := do(t, srv, "GET", "/api/v1/admin/streams", "")
	if number(busy, "active") != 12 || len(busy["items"].([]any)) != 12 || number(busy, "transcodes") != 4 {
		t.Errorf("many-streams = active %v, items %d, transcodes %v", busy["active"], len(busy["items"].([]any)), busy["transcodes"])
	}
}
