package dashboard

import (
	"bytes"
	"context"
	"encoding/json"
	"errors"
	"net/http"
	"net/http/httptest"
	"os"
	"path/filepath"
	"testing"
	"time"

	"github.com/kownip/moss/internal/catalog"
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
		Jobs: func(_ context.Context, recent int) (JobsSummary, error) {
			all := []any{
				map[string]any{"id": "j4", "state": "queued"},
				map[string]any{"id": "j3", "state": "running"},
				map[string]any{"id": "j2", "state": "paused"},
				map[string]any{"id": "j1", "state": "running"},
			}
			return JobsSummary{Running: 2, Paused: 1, Queued: 1, Recent: all[:min(recent, len(all))]}, nil
		},
		Activity: func(limit int) ([]any, int64) { return nil, 4 },
		Resources: func(context.Context) (Resources, error) {
			return Resources{
				Memory:  &Memory{AllocBytes: 1000, SysBytes: 2000},
				DataDir: &DataDirSpace{FreeBytes: 3000, TotalBytes: 4000},
				LibraryRoots: []LibraryRoot{
					{LibraryID: "l1", Readable: true},
					{LibraryID: "l2", Readable: false},
				},
			}, nil
		},
		MetadataProviders: func() ([]MetadataProvider, error) {
			return []MetadataProvider{{Name: "tmdb", Configured: true}}, nil
		},
		Streams: func() (any, error) { return map[string]any{"active": 2}, nil },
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
	if j["running"].(float64) != 2 || j["queued"].(float64) != 1 || j["paused"].(float64) != 1 ||
		len(j["recent"].([]any)) != 2 {
		t.Errorf("jobs = %v", j)
	}
	a := body["activity"].(map[string]any)
	if a["dropped"].(float64) != 4 || len(a["recent"].([]any)) != 0 {
		t.Errorf("activity = %v", a)
	}
	res := body["resources"].(map[string]any)
	mem := res["memory"].(map[string]any)
	if mem["alloc_bytes"].(float64) != 1000 || mem["sys_bytes"].(float64) != 2000 {
		t.Errorf("resources.memory = %v", mem)
	}
	dataDir := res["data_dir"].(map[string]any)
	if dataDir["free_bytes"].(float64) != 3000 || dataDir["total_bytes"].(float64) != 4000 {
		t.Errorf("resources.data_dir = %v", dataDir)
	}
	roots := res["library_roots"].([]any)
	if len(roots) != 2 {
		t.Fatalf("resources.library_roots = %v", roots)
	}
	root := roots[0].(map[string]any)
	if root["library_id"] != "l1" || root["readable"] != true {
		t.Errorf("library_roots[0] = %v", root)
	}
	if root := roots[1].(map[string]any); root["library_id"] != "l2" || root["readable"] != false {
		t.Errorf("library_roots[1] = %v", root)
	}
	providers := body["metadata_providers"].([]any)
	if len(providers) != 1 {
		t.Fatalf("metadata_providers = %v", providers)
	}
	provider := providers[0].(map[string]any)
	if provider["name"] != "tmdb" || provider["configured"] != true {
		t.Errorf("metadata_providers[0] = %v", provider)
	}
	if _, ok := provider["last_success_at"]; ok {
		t.Errorf("metadata_providers[0] reports last_success_at: %v", provider)
	}
	if _, ok := provider["last_error"]; ok {
		t.Errorf("metadata_providers[0] reports last_error: %v", provider)
	}
	if active := body["streams"].(map[string]any)["active"].(float64); active != 2 {
		t.Errorf("streams.active = %v", active)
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
	src.Resources = nil
	src.MetadataProviders = nil
	src.Streams = nil
	status, body := get(t, src, "")
	if status != 200 {
		t.Fatalf("status = %d %v", status, body)
	}
	if _, ok := body["server"]; ok {
		t.Error("server present without a source")
	}
	for _, key := range []string{"library_counts", "resources", "metadata_providers", "streams"} {
		if _, ok := body[key]; ok {
			t.Errorf("%s present without a source", key)
		}
	}
	if u := body["unavailable"].([]any); len(u) != 0 {
		t.Errorf("unavailable = %v", u)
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
}

func TestDashboardBadCounts(t *testing.T) {
	for _, q := range []string{"?jobs=-1", "?jobs=51", "?activity=x"} {
		status, body := get(t, sources(), q)
		if status != 400 || body["error"].(map[string]any)["code"] != "invalid_limit" {
			t.Errorf("%s = %d %v", q, status, body)
		}
	}
}

func TestDashboardNewSectionsFail(t *testing.T) {
	src := sources()
	src.Resources = func(context.Context) (Resources, error) {
		return Resources{}, errors.New("boom")
	}
	src.MetadataProviders = func() ([]MetadataProvider, error) {
		return nil, errors.New("boom")
	}
	src.Streams = func() (any, error) { return nil, errors.New("boom") }

	status, body := get(t, src, "")
	if status != 200 {
		t.Fatalf("status = %d %v", status, body)
	}
	want := []any{"resources", "metadata_providers", "streams"}
	got := body["unavailable"].([]any)
	if len(got) != len(want) {
		t.Fatalf("unavailable = %v, want %v", got, want)
	}
	for i := range want {
		if got[i] != want[i] {
			t.Errorf("unavailable[%d] = %v, want %v", i, got[i], want[i])
		}
	}
	for _, key := range []string{"resources", "metadata_providers", "streams"} {
		if _, ok := body[key]; ok {
			t.Errorf("%s present although unavailable", key)
		}
	}
	for _, key := range []string{"libraries", "library_counts", "jobs", "activity", "server"} {
		if _, ok := body[key]; !ok {
			t.Errorf("%s missing", key)
		}
	}
}

func TestDashboardResourcesPartial(t *testing.T) {
	src := sources()
	src.Resources = func(context.Context) (Resources, error) { return Resources{}, nil }
	status, raw := getRaw(t, src, "")
	if status != 200 {
		t.Fatalf("status = %d", status)
	}
	if !bytes.Contains(raw, []byte(`"resources":{}`)) {
		t.Errorf("empty resources is not an empty object: %s", raw)
	}
}

func TestDashboardQueuedZeroIsSent(t *testing.T) {
	src := sources()
	src.Jobs = func(context.Context, int) (JobsSummary, error) {
		return JobsSummary{Running: 1}, nil
	}
	status, raw := getRaw(t, src, "")
	if status != 200 {
		t.Fatalf("status = %d", status)
	}
	for _, want := range []string{`"queued":0`, `"paused":0`, `"recent":[]`} {
		if !bytes.Contains(raw, []byte(want)) {
			t.Errorf("%s is not sent: %s", want, raw)
		}
	}
}

func TestDashboardJobsFailListsTheSectionUnavailable(t *testing.T) {
	src := sources()
	src.Jobs = func(context.Context, int) (JobsSummary, error) { return JobsSummary{}, errors.New("db down") }
	status, body := get(t, src, "")
	if status != 200 {
		t.Fatalf("status = %d %v", status, body)
	}
	if _, ok := body["jobs"]; ok {
		t.Error("jobs present although unavailable")
	}
	if un, _ := body["unavailable"].([]any); len(un) != 1 || un[0] != "jobs" {
		t.Errorf("unavailable = %v, want [jobs]", body["unavailable"])
	}
	if _, ok := body["libraries"]; !ok {
		t.Error("a failing jobs source took the other sections down")
	}
}

func TestDashboardWithoutJobsSourceOmitsTheSection(t *testing.T) {
	src := sources()
	src.Jobs = nil
	_, body := get(t, src, "")
	if _, ok := body["jobs"]; ok {
		t.Error("jobs present with no source")
	}
}

func TestResourcesSource(t *testing.T) {
	dataDir := t.TempDir()
	readable := t.TempDir()
	file := filepath.Join(dataDir, "not-a-directory")
	if err := os.WriteFile(file, []byte("x"), 0o644); err != nil {
		t.Fatal(err)
	}

	src := ResourcesSource(dataDir, func(context.Context) ([]catalog.Library, error) {
		return []catalog.Library{
			{ID: "l1", RootPath: readable},
			{ID: "l2", RootPath: filepath.Join(dataDir, "missing")},
			{ID: "l3", RootPath: file},
		}, nil
	})
	res, err := src(context.Background())
	if err != nil {
		t.Fatalf("ResourcesSource: %v", err)
	}
	if res.Memory == nil || res.Memory.SysBytes == 0 {
		t.Errorf("memory = %+v", res.Memory)
	}
	if res.DataDir == nil || res.DataDir.FreeBytes <= 0 || res.DataDir.TotalBytes <= 0 {
		t.Errorf("data_dir = %+v", res.DataDir)
	}
	if len(res.LibraryRoots) != 3 {
		t.Fatalf("library_roots = %+v", res.LibraryRoots)
	}
	want := []bool{true, false, false}
	for i, root := range res.LibraryRoots {
		if root.LibraryID != []string{"l1", "l2", "l3"}[i] || root.Readable != want[i] {
			t.Errorf("library_roots[%d] = %+v, want readable %v", i, root, want[i])
		}
	}
}

func TestResourcesSourceOmitsUnreadableParts(t *testing.T) {
	src := ResourcesSource("", func(context.Context) ([]catalog.Library, error) {
		return nil, errors.New("boom")
	})
	res, err := src(context.Background())
	if err != nil {
		t.Fatalf("ResourcesSource: %v", err)
	}
	if res.Memory == nil {
		t.Error("memory missing")
	}
	if res.DataDir != nil {
		t.Errorf("data_dir = %+v, want omitted", res.DataDir)
	}
	if res.LibraryRoots != nil {
		t.Errorf("library_roots = %+v, want omitted", res.LibraryRoots)
	}
}
