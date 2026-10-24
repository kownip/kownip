package dashboard

import (
	"context"
	"encoding/json"
	"errors"
	"net/http"
	"net/http/httptest"
	"testing"
	"time"

	"github.com/kownip/moss/internal/catalog"
	"github.com/kownip/moss/internal/platform/jobs"
)

func sources() Sources {
	return Sources{
		Ping: func(context.Context) error { return nil },
		Libraries: func(context.Context) ([]catalog.Library, error) {
			return []catalog.Library{{ID: "l1", Name: "Films", Kind: catalog.KindMovies, StorageType: "local", RootPath: "/films"}}, nil
		},
		Jobs: func() []jobs.Job {
			return []jobs.Job{
				{ID: "j3", State: jobs.StateRunning},
				{ID: "j2", State: jobs.StateSucceeded},
				{ID: "j1", State: jobs.StateRunning},
			}
		},
		Activity: func(limit int) ([]any, int64) { return nil, 4 },
	}
}

func get(t *testing.T, src Sources, query string) (int, map[string]any) {
	t.Helper()
	h := New(src, nil)
	h.now = func() time.Time { return time.Date(2026, 10, 23, 12, 0, 0, 0, time.UTC) }
	mux := http.NewServeMux()
	h.Routes(routerFunc(mux.Handle))
	rec := httptest.NewRecorder()
	mux.ServeHTTP(rec, httptest.NewRequest("GET", "/api/v1/admin/dashboard"+query, nil))
	var body map[string]any
	if err := json.Unmarshal(rec.Body.Bytes(), &body); err != nil {
		t.Fatalf("body %q: %v", rec.Body.String(), err)
	}
	return rec.Code, body
}

type routerFunc func(string, http.Handler)

func (f routerFunc) Handle(p string, h http.Handler) { f(p, h) }

func TestDashboard(t *testing.T) {
	status, body := get(t, sources(), "?jobs=2")
	if status != 200 {
		t.Fatalf("status = %d %v", status, body)
	}
	if body["health"].(map[string]any)["status"] != "ok" {
		t.Errorf("health = %v", body["health"])
	}
	if len(body["unavailable"].([]any)) != 0 {
		t.Errorf("unavailable = %v", body["unavailable"])
	}
	if len(body["libraries"].([]any)) != 1 {
		t.Errorf("libraries = %v", body["libraries"])
	}
	j := body["jobs"].(map[string]any)
	if j["running"].(float64) != 2 || len(j["recent"].([]any)) != 2 {
		t.Errorf("jobs = %v", j)
	}
	a := body["activity"].(map[string]any)
	if a["dropped"].(float64) != 4 || len(a["recent"].([]any)) != 0 {
		t.Errorf("activity = %v", a)
	}
}

func TestDashboardPartialFailure(t *testing.T) {
	src := sources()
	src.Ping = func(context.Context) error { return errors.New("down") }
	src.Libraries = func(context.Context) ([]catalog.Library, error) { return nil, errors.New("boom") }
	status, body := get(t, src, "")
	if status != 200 {
		t.Fatalf("status = %d %v", status, body)
	}
	if body["health"].(map[string]any)["status"] != "unhealthy" {
		t.Errorf("health = %v", body["health"])
	}
	if u := body["unavailable"].([]any); len(u) != 1 || u[0] != "libraries" {
		t.Errorf("unavailable = %v", u)
	}
	if _, ok := body["libraries"]; ok {
		t.Error("libraries present although unavailable")
	}
	if _, ok := body["jobs"]; !ok {
		t.Error("jobs missing")
	}
}

func TestDashboardBadCounts(t *testing.T) {
	for _, q := range []string{"?jobs=-1", "?jobs=51", "?activity=x"} {
		status, body := get(t, sources(), q)
		if status != 400 || body["error"].(map[string]any)["code"] != "invalid_limit" {
			t.Errorf("%s = %d %v", q, status, body)
		}
	}
}
