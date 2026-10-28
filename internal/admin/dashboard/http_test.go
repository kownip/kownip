package dashboard

import (
	"bytes"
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
			return []catalog.Library{
				{ID: "l1", Name: "Films", Kind: catalog.KindMovies, StorageType: "local", RootPath: "/films"},
				{ID: "l2", Name: "Shows", Kind: catalog.KindShows, StorageType: "local", RootPath: "/shows"},
			}, nil
		},
		LibraryCounts: func(context.Context) ([]catalog.LibraryCounts, error) {
			return []catalog.LibraryCounts{
				{LibraryID: "l1", Movies: 3, Files: 4, Unprobed: 1, Unmatched: 2, SizeBytes: 400},
				{LibraryID: "l2", Series: 2, Seasons: 5, Episodes: 10, Files: 9, Unmatched: 1, SizeBytes: 900},
			}, nil
		},
		Server: func() ServerInfo {
			return ServerInfo{
				Version:     "1.2.3",
				SpecVersion: "0.5.0",
				StartedAt:   time.Date(2026, 10, 23, 11, 0, 0, 0, time.UTC),
			}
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

func getRaw(t *testing.T, src Sources, query string) (int, []byte) {
	t.Helper()
	h := New(src, nil)
	h.now = func() time.Time { return time.Date(2026, 10, 23, 12, 0, 0, 0, time.UTC) }
	mux := http.NewServeMux()
	h.Routes(routerFunc(mux.Handle))
	rec := httptest.NewRecorder()
	mux.ServeHTTP(rec, httptest.NewRequest("GET", "/api/v1/admin/dashboard"+query, nil))
	return rec.Code, rec.Body.Bytes()
}

func get(t *testing.T, src Sources, query string) (int, map[string]any) {
	t.Helper()
	code, raw := getRaw(t, src, query)
	var body map[string]any
	if err := json.Unmarshal(raw, &body); err != nil {
		t.Fatalf("body %q: %v", raw, err)
	}
	return code, body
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
	if len(body["libraries"].([]any)) != 2 {
		t.Errorf("libraries = %v", body["libraries"])
	}
	libs := body["libraries"].([]any)
	film := libs[0].(map[string]any)
	filmCounts := film["counts"].(map[string]any)
	if filmCounts["movies"].(float64) != 3 || filmCounts["files"].(float64) != 4 ||
		filmCounts["unprobed"].(float64) != 1 || filmCounts["unmatched"].(float64) != 2 {
		t.Errorf("libraries[0].counts = %v", filmCounts)
	}
	if _, ok := filmCounts["series"]; ok {
		t.Errorf("movies library has series counts: %v", filmCounts)
	}
	if film["size_bytes"].(float64) != 400 {
		t.Errorf("libraries[0].size_bytes = %v", film["size_bytes"])
	}
	show := libs[1].(map[string]any)
	showCounts := show["counts"].(map[string]any)
	if showCounts["series"].(float64) != 2 || showCounts["seasons"].(float64) != 5 ||
		showCounts["episodes"].(float64) != 10 || showCounts["files"].(float64) != 9 {
		t.Errorf("libraries[1].counts = %v", showCounts)
	}
	if _, ok := showCounts["movies"]; ok {
		t.Errorf("shows library has movies counts: %v", showCounts)
	}
	j := body["jobs"].(map[string]any)
	if j["running"].(float64) != 2 || len(j["recent"].([]any)) != 2 {
		t.Errorf("jobs = %v", j)
	}
	a := body["activity"].(map[string]any)
	if a["dropped"].(float64) != 4 || len(a["recent"].([]any)) != 0 {
		t.Errorf("activity = %v", a)
	}
	counts := body["library_counts"].([]any)
	if len(counts) != 2 {
		t.Fatalf("library_counts = %v", counts)
	}
	c := counts[0].(map[string]any)
	if c["library_id"] != "l1" || c["movies"].(float64) != 3 || c["files"].(float64) != 4 ||
		c["unprobed"].(float64) != 1 || c["unmatched"].(float64) != 2 || c["size_bytes"].(float64) != 400 {
		t.Errorf("library_counts[0] = %v", c)
	}
	c = counts[1].(map[string]any)
	if c["library_id"] != "l2" || c["series"].(float64) != 2 || c["seasons"].(float64) != 5 ||
		c["episodes"].(float64) != 10 || c["size_bytes"].(float64) != 900 {
		t.Errorf("library_counts[1] = %v", c)
	}
	s := body["server"].(map[string]any)
	if s["version"] != "1.2.3" || s["spec_version"] != "0.5.0" ||
		s["uptime_s"].(float64) != 3600 || s["started_at"] != "2026-10-23T11:00:00Z" {
		t.Errorf("server = %v", s)
	}
}

func TestDashboardLibraryCountsFail(t *testing.T) {
	src := sources()
	src.LibraryCounts = func(context.Context) ([]catalog.LibraryCounts, error) {
		return nil, errors.New("boom")
	}
	status, body := get(t, src, "")
	if status != 200 {
		t.Fatalf("status = %d %v", status, body)
	}
	u := body["unavailable"].([]any)
	if len(u) != 1 || u[0] != "library_counts" {
		t.Errorf("unavailable = %v", u)
	}
	if _, ok := body["library_counts"]; ok {
		t.Error("library_counts present although unavailable")
	}
	for _, key := range []string{"libraries", "jobs", "activity", "server"} {
		if _, ok := body[key]; !ok {
			t.Errorf("%s missing", key)
		}
	}
}

func TestDashboardEmptyLibraryCounts(t *testing.T) {
	src := sources()
	src.LibraryCounts = func(context.Context) ([]catalog.LibraryCounts, error) { return nil, nil }
	status, raw := getRaw(t, src, "")
	if status != 200 {
		t.Fatalf("status = %d", status)
	}
	if !bytes.Contains(raw, []byte(`"library_counts":[]`)) {
		t.Errorf("empty library_counts is not []: %s", raw)
	}
}

func TestDashboardNilOptionalSources(t *testing.T) {
	src := sources()
	src.LibraryCounts = nil
	src.Server = nil
	status, body := get(t, src, "")
	if status != 200 {
		t.Fatalf("status = %d %v", status, body)
	}
	if _, ok := body["server"]; ok {
		t.Error("server present without a source")
	}
	if _, ok := body["library_counts"]; ok {
		t.Error("library_counts present without a source")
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
