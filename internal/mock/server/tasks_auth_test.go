package server_test

import (
	"net/http"
	"testing"
)

func TestMockSchedulerRoutesNeedAnAdministrator(t *testing.T) {
	srv, _ := newServer(t)
	viewer := login(t, srv, "carol")
	routes := []struct{ method, path string }{
		{"GET", "/api/v1/jobs"},
		{"GET", "/api/v1/jobs/x"},
		{"GET", "/api/v1/jobs/x/logs"},
		{"GET", "/api/v1/jobs/x/tasks"},
		{"POST", "/api/v1/jobs/x/cancel"},
		{"POST", "/api/v1/jobs/x/pause"},
		{"POST", "/api/v1/jobs/x/resume"},
		{"POST", "/api/v1/jobs/x/promote"},
		{"GET", "/api/v1/tasks/x"},
		{"POST", "/api/v1/tasks/x/retry"},
		{"GET", "/api/v1/admin/queue"},
		{"GET", "/api/v1/admin/queue/logs/stream"},
		{"POST", "/api/v1/admin/search/reindex"},
		{"POST", "/api/v1/libraries/x/scan"},
		{"GET", "/api/v1/libraries/x/scan"},
		{"POST", "/api/v1/libraries/x/metadata/refresh"},
		{"GET", "/api/v1/libraries/x/metadata/refresh"},
		{"POST", "/api/v1/metadata/x/refresh"},
		{"GET", "/api/v1/libraries/x/files"},
	}
	for _, route := range routes {
		t.Run(route.method+" "+route.path, func(t *testing.T) {
			for _, principal := range []struct {
				name, token, code string
				status            int
			}{
				{"anonymous", "", "unauthenticated", http.StatusUnauthorized},
				{"viewer", viewer, "forbidden", http.StatusForbidden},
			} {
				t.Run(principal.name, func(t *testing.T) {
					rec, body := asUser(t, srv, principal.token, route.method, route.path)
					problem, _ := body["error"].(map[string]any)
					if rec.Code != principal.status || problem["code"] != principal.code {
						t.Errorf("%s %s as %s = %d %v, want %d %s", route.method, route.path, principal.name, rec.Code, body, principal.status, principal.code)
					}
				})
			}
		})
	}
}
