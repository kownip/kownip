package server_test

import (
	"bytes"
	"encoding/json"
	"net/http"
	"net/http/httptest"
	"strings"
	"testing"
	"time"

	"github.com/kownip/moss/internal/mock/fixtures"
	"github.com/kownip/moss/internal/mock/server"
)

func newServer(t *testing.T) (*server.Server, *fixtures.State) {
	t.Helper()
	state := fixtures.Generate(fixtures.Config{Seed: 7, Libraries: 3, ItemsPerLibrary: 6, Speed: 1})
	srv := server.New(state, nil)
	t.Cleanup(srv.Close)
	return srv, state
}

func do(t *testing.T, srv http.Handler, method, path, body string) (*httptest.ResponseRecorder, map[string]any) {
	t.Helper()
	var reader *strings.Reader
	if body == "" {
		reader = strings.NewReader("")
	} else {
		reader = strings.NewReader(body)
	}
	req := httptest.NewRequest(method, path, reader)
	if body != "" {
		req.Header.Set("Content-Type", "application/json")
	}
	rec := httptest.NewRecorder()
	srv.ServeHTTP(rec, req)
	var decoded map[string]any
	if strings.HasPrefix(rec.Header().Get("Content-Type"), "application/json") && rec.Body.Len() > 0 {
		if err := json.Unmarshal(rec.Body.Bytes(), &decoded); err != nil {
			t.Fatalf("%s %s: decode body: %v (body %q)", method, path, err, rec.Body.String())
		}
	}
	return rec, decoded
}

func TestHealthAndUnknownRoute(t *testing.T) {
	srv, _ := newServer(t)
	rec, body := do(t, srv, "GET", "/healthz", "")
	if rec.Code != http.StatusOK || body["status"] != "ok" {
		t.Fatalf("healthz = %d %v", rec.Code, body)
	}
	rec, body = do(t, srv, "GET", "/api/v1/nope", "")
	if rec.Code != http.StatusNotFound {
		t.Fatalf("unknown route = %d, want 404", rec.Code)
	}
	errBody, _ := body["error"].(map[string]any)
	if errBody["code"] != "not_found" {
		t.Fatalf("error = %v", body)
	}
}

func TestDashboardSections(t *testing.T) {
	srv, state := newServer(t)
	rec, body := do(t, srv, "GET", "/api/v1/admin/dashboard?jobs=2&activity=3", "")
	if rec.Code != http.StatusOK {
		t.Fatalf("dashboard = %d: %s", rec.Code, rec.Body.String())
	}
	for _, key := range []string{"generated_at", "unavailable", "health", "server", "libraries", "library_counts", "jobs", "activity", "resources", "metadata_providers", "streams"} {
		if _, ok := body[key]; !ok {
			t.Errorf("dashboard missing %q", key)
		}
	}
	if got := len(body["libraries"].([]any)); got != len(state.Libraries) {
		t.Errorf("libraries = %d, want %d", got, len(state.Libraries))
	}
	if got := len(body["jobs"].(map[string]any)["recent"].([]any)); got > 2 {
		t.Errorf("recent jobs = %d, want at most 2", got)
	}
}

func TestLibrariesAndCatalogBrowse(t *testing.T) {
	srv, state := newServer(t)
	rec, body := do(t, srv, "GET", "/api/v1/libraries", "")
	if rec.Code != http.StatusOK {
		t.Fatalf("libraries = %d", rec.Code)
	}
	libs, _ := body["items"].([]any)
	if len(libs) != len(state.Libraries) {
		t.Fatalf("items = %d", len(libs))
	}

	var movieLib, showLib map[string]any
	for _, raw := range libs {
		lib := raw.(map[string]any)
		if lib["kind"] == "movies" && movieLib == nil {
			movieLib = lib
		}
		if lib["kind"] == "shows" && showLib == nil {
			showLib = lib
		}
	}
	if movieLib == nil || showLib == nil {
		t.Fatalf("mock did not generate both kinds: %v", libs)
	}

	rec, body = do(t, srv, "GET", "/api/v1/libraries/"+movieLib["id"].(string)+"/titles?limit=2", "")
	if rec.Code != http.StatusOK {
		t.Fatalf("list movies = %d", rec.Code)
	}
	items := body["items"].([]any)
	if len(items) != 2 {
		t.Fatalf("movies page = %d, want 2", len(items))
	}
	next, _ := body["next_cursor"].(string)
	if next == "" {
		t.Fatal("next_cursor is empty on a truncated page")
	}
	movieID := items[0].(map[string]any)["id"].(string)
	rec, movie := do(t, srv, "GET", "/api/v1/movies/"+movieID, "")
	if rec.Code != http.StatusOK {
		t.Fatalf("get movie = %d", rec.Code)
	}
	for _, key := range []string{"library_id", "title", "original_title", "year", "files", "genres", "external_ids", "added_at"} {
		if _, ok := movie[key]; !ok {
			t.Errorf("movie missing %q", key)
		}
	}
	if files := movie["files"].([]any); len(files) == 0 {
		t.Error("movie has no files")
	}

	rec, body = do(t, srv, "GET", "/api/v1/libraries/"+showLib["id"].(string)+"/titles?limit=2", "")
	if rec.Code != http.StatusOK {
		t.Fatalf("list series = %d", rec.Code)
	}
	seriesID := body["items"].([]any)[0].(map[string]any)["id"].(string)
	rec, series := do(t, srv, "GET", "/api/v1/series/"+seriesID, "")
	if rec.Code != http.StatusOK {
		t.Fatalf("get series = %d", rec.Code)
	}
	seasons := series["seasons"].([]any)
	if len(seasons) == 0 {
		t.Fatal("series has no seasons")
	}
	seasonID := seasons[0].(map[string]any)["id"].(string)
	rec, body = do(t, srv, "GET", "/api/v1/seasons/"+seasonID+"/episodes", "")
	if rec.Code != http.StatusOK {
		t.Fatalf("list episodes = %d", rec.Code)
	}
	episodes := body["items"].([]any)
	if len(episodes) == 0 {
		t.Fatal("season has no episodes")
	}
	episodeID := episodes[0].(map[string]any)["id"].(string)
	rec, episode := do(t, srv, "GET", "/api/v1/episodes/"+episodeID, "")
	if rec.Code != http.StatusOK {
		t.Fatalf("get episode = %d", rec.Code)
	}
	if len(episode["files"].([]any)) == 0 {
		t.Error("episode has no files")
	}
}

func TestImagesAndMedia(t *testing.T) {
	srv, state := newServer(t)
	movieID := state.Movies[0].ID
	rec, _ := do(t, srv, "GET", "/images/movies/"+movieID+"/poster", "")
	if rec.Code != http.StatusOK || rec.Header().Get("Content-Type") != "image/png" {
		t.Fatalf("poster = %d %q", rec.Code, rec.Header().Get("Content-Type"))
	}
	if !bytes.HasPrefix(rec.Body.Bytes(), []byte("\x89PNG")) {
		t.Fatal("poster is not a PNG")
	}
	rec, _ = do(t, srv, "GET", "/images/movies/missing/poster", "")
	if rec.Code != http.StatusNotFound {
		t.Fatalf("missing poster = %d", rec.Code)
	}
	rec, _ = do(t, srv, "GET", "/video/mock-token/index.m3u8", "")
	if rec.Code != http.StatusOK || !strings.Contains(rec.Body.String(), "#EXTM3U") {
		t.Fatalf("manifest = %d %q", rec.Code, rec.Body.String())
	}
}

func TestPlaybackAndProgress(t *testing.T) {
	srv, state := newServer(t)
	movieID := state.Movies[0].ID
	body := `{"profile":{"protocols":["hls"],"packagers":["fmp4"],"video_codecs":["h264"],"audio_codecs":["aac"]}}`
	rec, playback := do(t, srv, "POST", "/api/v1/items/"+movieID+"/playback", body)
	if rec.Code != http.StatusOK {
		t.Fatalf("playback = %d: %s", rec.Code, rec.Body.String())
	}
	if !strings.HasPrefix(playback["url"].(string), "/video/") {
		t.Errorf("playback url = %v", playback["url"])
	}
	if playback["mode"] != "remux" {
		t.Errorf("mode = %v", playback["mode"])
	}
	if _, ok := playback["subtitle"]; !ok {
		t.Error("playback has no subtitle key")
	}

	rec, progress := do(t, srv, "PUT", "/api/v1/items/"+movieID+"/progress", `{"position_ms":1000,"duration_ms":10000}`)
	if rec.Code != http.StatusOK || progress["watched"] != false {
		t.Fatalf("put progress = %d %v", rec.Code, progress)
	}
	rec, got := do(t, srv, "GET", "/api/v1/items/"+movieID+"/progress", "")
	if rec.Code != http.StatusOK || got["position_ms"].(float64) != 1000 {
		t.Fatalf("get progress = %d %v", rec.Code, got)
	}
	rec, body2 := do(t, srv, "GET", "/api/v1/continue-watching", "")
	if rec.Code != http.StatusOK || len(body2["items"].([]any)) == 0 {
		t.Fatalf("continue watching = %d %v", rec.Code, body2)
	}
	rec, _ = do(t, srv, "DELETE", "/api/v1/items/"+movieID+"/progress", "")
	if rec.Code != http.StatusNoContent {
		t.Fatalf("delete progress = %d", rec.Code)
	}
	rec, errBody := do(t, srv, "GET", "/api/v1/items/"+movieID+"/progress", "")
	if rec.Code != http.StatusNotFound || errBody["error"].(map[string]any)["code"] != "no_progress" {
		t.Fatalf("get cleared progress = %d %v", rec.Code, errBody)
	}
}

func TestLibraryWritesAndJobConflicts(t *testing.T) {
	srv, _ := newServer(t)
	rec, created := do(t, srv, "POST", "/api/v1/libraries",
		`{"name":"New","kind":"movies","root_path":"/mock/new","scan_interval_s":0}`)
	if rec.Code != http.StatusCreated {
		t.Fatalf("create = %d: %s", rec.Code, rec.Body.String())
	}
	if rec.Header().Get("Location") == "" {
		t.Error("create has no Location")
	}
	id := created["id"].(string)

	rec, _ = do(t, srv, "POST", "/api/v1/libraries", `{"name":"Dup","kind":"movies","root_path":"/mock/new"}`)
	if rec.Code != http.StatusConflict {
		t.Fatalf("duplicate root = %d", rec.Code)
	}
	rec, _ = do(t, srv, "POST", "/api/v1/libraries", `{"name":"Bad","kind":"music","root_path":"/mock/x"}`)
	if rec.Code != http.StatusBadRequest {
		t.Fatalf("bad kind = %d", rec.Code)
	}

	rec, patched := do(t, srv, "PATCH", "/api/v1/libraries/"+id, `{"name":"Renamed","scan_interval_s":3600}`)
	if rec.Code != http.StatusOK || patched["name"] != "Renamed" {
		t.Fatalf("patch = %d %v", rec.Code, patched)
	}
	rec, _ = do(t, srv, "PATCH", "/api/v1/libraries/"+id, `{}`)
	if rec.Code != http.StatusBadRequest {
		t.Fatalf("empty patch = %d", rec.Code)
	}

	rec, job := do(t, srv, "POST", "/api/v1/libraries/"+id+"/scan", "")
	if rec.Code != http.StatusAccepted || job["state"] != "running" {
		t.Fatalf("scan = %d %v", rec.Code, job)
	}
	rec, errBody := do(t, srv, "POST", "/api/v1/libraries/"+id+"/scan", "")
	if rec.Code != http.StatusConflict || errBody["error"].(map[string]any)["code"] != "already_running" {
		t.Fatalf("second scan = %d %v", rec.Code, errBody)
	}
	rec, _ = do(t, srv, "DELETE", "/api/v1/libraries/"+id, "")
	if rec.Code != http.StatusConflict {
		t.Fatalf("delete busy library = %d", rec.Code)
	}

	jobID := job["id"].(string)
	rec, _ = do(t, srv, "POST", "/api/v1/jobs/"+jobID+"/cancel", "")
	if rec.Code != http.StatusAccepted {
		t.Fatalf("cancel = %d", rec.Code)
	}
	waitJobState(t, srv, jobID, "canceled")
	rec, logs := do(t, srv, "GET", "/api/v1/jobs/"+jobID+"/logs", "")
	if rec.Code != http.StatusOK || len(logs["items"].([]any)) == 0 {
		t.Fatalf("logs = %d %v", rec.Code, logs)
	}
	rec, _ = do(t, srv, "DELETE", "/api/v1/libraries/"+id, "")
	if rec.Code != http.StatusNoContent {
		t.Fatalf("delete library = %d", rec.Code)
	}
}

func TestJobPauseResume(t *testing.T) {
	srv, _ := newServer(t)
	rec, job := do(t, srv, "POST", "/api/v1/libraries/"+firstLibrary(t, srv)+"/metadata/refresh", "")
	if rec.Code != http.StatusAccepted {
		t.Fatalf("refresh = %d: %s", rec.Code, rec.Body.String())
	}
	id := job["id"].(string)
	rec, _ = do(t, srv, "POST", "/api/v1/jobs/"+id+"/pause", "")
	if rec.Code != http.StatusAccepted {
		t.Fatalf("pause = %d", rec.Code)
	}
	waitJobState(t, srv, id, "paused")
	rec, _ = do(t, srv, "POST", "/api/v1/jobs/"+id+"/pause", "")
	if rec.Code != http.StatusConflict {
		t.Fatalf("pause twice = %d", rec.Code)
	}
	rec, _ = do(t, srv, "POST", "/api/v1/jobs/"+id+"/resume", "")
	if rec.Code != http.StatusAccepted {
		t.Fatalf("resume = %d", rec.Code)
	}
	rec, _ = do(t, srv, "POST", "/api/v1/jobs/"+id+"/resume", "")
	if rec.Code != http.StatusConflict {
		t.Fatalf("resume twice = %d", rec.Code)
	}
}

func firstLibrary(t *testing.T, srv http.Handler) string {
	t.Helper()
	_, body := do(t, srv, "GET", "/api/v1/libraries", "")
	return body["items"].([]any)[0].(map[string]any)["id"].(string)
}

func TestFixturesDeterministicPerSeed(t *testing.T) {
	a := fixtures.Generate(fixtures.Config{Seed: 3, Libraries: 2, ItemsPerLibrary: 2, Speed: 1})
	b := fixtures.Generate(fixtures.Config{Seed: 3, Libraries: 2, ItemsPerLibrary: 2, Speed: 1})
	c := fixtures.Generate(fixtures.Config{Seed: 4, Libraries: 2, ItemsPerLibrary: 2, Speed: 1})
	if a.Movies[0].ID != b.Movies[0].ID || a.Movies[0].Title != b.Movies[0].Title {
		t.Error("same seed produced different fixtures")
	}
	if a.Movies[0].ID == c.Movies[0].ID || a.Movies[0].Title == c.Movies[0].Title {
		t.Error("different seeds produced identical fixtures")
	}
	if a.Libraries[0].Kind == a.Libraries[1].Kind {
		t.Error("libraries do not cover both kinds")
	}
	if time.Since(a.Movies[0].AddedAt) < 0 {
		t.Error("added_at is in the future")
	}
}

func TestPlaybackClientName(t *testing.T) {
	srv, state := newServer(t)
	movieID := state.Movies[0].ID
	profile := `"profile":{"protocols":["hls"],"packagers":["fmp4"],"video_codecs":["h264"],"audio_codecs":["aac"]}`
	for _, tc := range []struct {
		name, client, code string
		status             int
	}{
		{"named", `"client_name":"  Living room TV "`, "", http.StatusOK},
		{"blank", `"client_name":"   "`, "", http.StatusOK},
		{"sixty-four runes", `"client_name":"` + strings.Repeat("é", 64) + `"`, "", http.StatusOK},
		{"sixty-five runes", `"client_name":"` + strings.Repeat("x", 65) + `"`, "invalid_client_name", http.StatusBadRequest},
	} {
		t.Run(tc.name, func(t *testing.T) {
			body := `{` + tc.client + `,` + profile + `}`
			rec, got := do(t, srv, "POST", "/api/v1/items/"+movieID+"/playback", body)
			if rec.Code != tc.status {
				t.Fatalf("playback = %d: %s", rec.Code, rec.Body.String())
			}
			if tc.code != "" && got["error"].(map[string]any)["code"] != tc.code {
				t.Errorf("error = %v, want %s", got["error"], tc.code)
			}
		})
	}
}

func TestMockServerInfoNeedsNoSignIn(t *testing.T) {
	srv, _ := newServer(t)
	rec, body := do(t, srv, "GET", "/api/v1/server", "")
	if rec.Code != http.StatusOK {
		t.Fatalf("GET /api/v1/server = %d %s", rec.Code, rec.Body.String())
	}
	if body["spec_version"] != server.SpecVersion || body["name"] != "" || body["version"] == nil {
		t.Errorf("body = %v", body)
	}
	if len(body) != 3 {
		t.Errorf("body has %d keys, want name, version and spec_version: %v", len(body), body)
	}
}
