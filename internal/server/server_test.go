package server

import (
	"bytes"
	"context"
	"encoding/json"
	"io"
	"log/slog"
	"net/http"
	"net/http/httptest"
	"os"
	"path/filepath"
	"sort"
	"strings"
	"sync"
	"testing"
	"time"

	"github.com/kownip/moss/internal/app"
	"github.com/kownip/moss/internal/catalog"
	"github.com/kownip/moss/internal/platform/config"
	"github.com/kownip/moss/internal/platform/secrets"
	"github.com/kownip/moss/internal/vodengine"
)

// fakeEngine probes every id successfully, optionally waiting on gate, and
// serves a handler that echoes the path it was given.
type fakeEngine struct {
	vodengine.Engine
	gate chan struct{}
}

func (e *fakeEngine) Handler() http.Handler {
	return http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) { io.WriteString(w, "video:"+r.URL.Path) })
}

func (e *fakeEngine) Probe(ctx context.Context, id string) (*vodengine.MediaInfo, error) {
	if e.gate != nil {
		select {
		case <-e.gate:
		case <-ctx.Done():
			return nil, ctx.Err()
		}
	}
	return &vodengine.MediaInfo{ID: id, Container: "matroska", DurationMS: 60_000}, nil
}

func (e *fakeEngine) Invalidate(string) {}

type env struct {
	t     *testing.T
	token string // bearer token of the admin that call uses
	app   *app.App
	ts    *httptest.Server
	logs  *bytes.Buffer
	mu    sync.Mutex
}

func (e *env) Write(p []byte) (int, error) {
	e.mu.Lock()
	defer e.mu.Unlock()
	return e.logs.Write(p)
}

func newEnv(t *testing.T, engine vodengine.Engine) *env {
	return newEnvWith(t, engine, nil)
}

// newEnvWith is newEnv with the configuration adjusted by tweak first.
func newEnvWith(t *testing.T, engine vodengine.Engine, tweak func(*config.Config)) *env {
	t.Helper()
	e := &env{t: t, logs: &bytes.Buffer{}}
	dataDir := t.TempDir()
	cfg := config.Config{
		HTTPAddr: "127.0.0.1:0", DataDir: dataDir, DBDriver: "sqlite", DBDSN: ":memory:",
		LogLevel: "info", SigningKey: secrets.New("k"),
	}
	if tweak != nil {
		tweak(&cfg)
	}
	a, err := app.New(context.Background(), cfg, app.Deps{Engine: engine, Logger: slog.New(slog.NewTextHandler(e, nil))})
	if err != nil {
		t.Fatal(err)
	}
	t.Cleanup(func() { a.Close() })
	e.app = a
	e.ts = httptest.NewServer(New(a))
	t.Cleanup(e.ts.Close)
	e.token = e.signIn("admin", true)
	return e
}

// signIn creates a user and returns a bearer token for it.
func (e *env) signIn(username string, admin bool) string {
	e.t.Helper()
	ctx := context.Background()
	user, err := e.app.Users.Create(ctx, username, "", "correct horse battery", admin)
	if err != nil {
		e.t.Fatal(err)
	}
	session, err := e.app.Users.CreateSession(ctx, user.ID, time.Hour)
	if err != nil {
		e.t.Fatal(err)
	}
	return session.Token
}

// signIn2 opens another session for an existing user.
func (e *env) signIn2(username string) string {
	e.t.Helper()
	ctx := context.Background()
	user, err := e.app.Users.ByUsername(ctx, username)
	if err != nil {
		e.t.Fatal(err)
	}
	session, err := e.app.Users.CreateSession(ctx, user.ID, time.Hour)
	if err != nil {
		e.t.Fatal(err)
	}
	return session.Token
}

type obj = map[string]any

// call sends a request and decodes the JSON response (nil body for no payload).
// It signs in as the env's admin.
func (e *env) call(method, path string, body any) (int, obj, http.Header) {
	e.t.Helper()
	return e.callWith(e.token, method, path, body)
}

// callWith is call with the given bearer token; "" sends none.
func (e *env) callWith(token, method, path string, body any) (int, obj, http.Header) {
	e.t.Helper()
	var r io.Reader
	switch b := body.(type) {
	case nil:
	case string:
		r = strings.NewReader(b)
	default:
		raw, err := json.Marshal(b)
		if err != nil {
			e.t.Fatal(err)
		}
		r = bytes.NewReader(raw)
	}
	req, err := http.NewRequest(method, e.ts.URL+path, r)
	if err != nil {
		e.t.Fatal(err)
	}
	if token != "" {
		req.Header.Set("Authorization", "Bearer "+token)
	}
	resp, err := http.DefaultClient.Do(req)
	if err != nil {
		e.t.Fatal(err)
	}
	defer resp.Body.Close()
	raw, _ := io.ReadAll(resp.Body)
	var out obj
	if len(raw) > 0 {
		if err := json.Unmarshal(raw, &out); err != nil {
			e.t.Fatalf("%s %s: response is not a JSON object: %v: %s", method, path, err, raw)
		}
	}
	return resp.StatusCode, out, resp.Header
}

func str(o obj, path ...string) string {
	var cur any = o
	for _, p := range path {
		m, ok := cur.(obj)
		if !ok {
			return ""
		}
		cur = m[p]
	}
	s, _ := cur.(string)
	return s
}

func num(o obj, path ...string) float64 {
	var cur any = o
	for _, p := range path {
		m, ok := cur.(obj)
		if !ok {
			return -1
		}
		cur = m[p]
	}
	f, ok := cur.(float64)
	if !ok {
		return -1
	}
	return f
}

func (e *env) waitState(path, want string) obj {
	e.t.Helper()
	deadline := time.Now().Add(5 * time.Second)
	for {
		status, job, _ := e.call("GET", path, nil)
		if status == http.StatusOK && str(job, "state") == want {
			return job
		}
		if time.Now().After(deadline) {
			e.t.Fatalf("GET %s: state %q after 5s, want %q (status %d)", path, str(job, "state"), want, status)
		}
		time.Sleep(3 * time.Millisecond)
	}
}

func (e *env) newLibrary(files ...string) (string, string) {
	e.t.Helper()
	root := e.t.TempDir()
	for _, f := range files {
		path := filepath.Join(root, f)
		if err := os.MkdirAll(filepath.Dir(path), 0o755); err != nil {
			e.t.Fatal(err)
		}
		if err := os.WriteFile(path, []byte("video-"+f), 0o644); err != nil {
			e.t.Fatal(err)
		}
	}
	status, lib, _ := e.call("POST", "/api/v1/libraries", obj{"name": "Films", "kind": "movies", "root_path": root})
	if status != http.StatusCreated {
		e.t.Fatalf("create library = %d %v", status, lib)
	}
	return str(lib, "id"), root
}

func TestRoutes(t *testing.T) {
	e := newEnv(t, &fakeEngine{})
	want := []string{
		"/api/", "/video/",
		"GET /healthz", "GET /metrics", "GET /api/v1/server",
		"GET /openapi.json", "GET /openapi.yaml",
		"GET /api/v1/jobs", "GET /api/v1/jobs/{id}", "POST /api/v1/jobs/{id}/cancel",
		"GET /api/v1/jobs/{id}/logs", "POST /api/v1/jobs/{id}/pause", "POST /api/v1/jobs/{id}/resume",
		"GET /api/v1/libraries", "POST /api/v1/libraries", "POST /api/v1/libraries/import", "GET /api/v1/libraries/import/preview", "GET /api/v1/libraries/{id}",
		"GET /api/v1/titles", "GET /api/v1/rows", "GET /api/v1/rows/{id}",
		"GET /api/v1/me/shortcuts", "POST /api/v1/me/shortcuts",
		"PATCH /api/v1/me/shortcuts/{id}", "DELETE /api/v1/me/shortcuts/{id}",
		"GET /api/v1/libraries/{id}/titles", "GET /api/v1/libraries/{id}/collections", "GET /api/v1/collections",
		"GET /api/v1/collections/{id}", "GET /api/v1/movies/{id}",
		"GET /api/v1/series/{id}", "GET /api/v1/series/{id}/progress",
		"GET /api/v1/seasons/{id}/episodes", "GET /api/v1/episodes/{id}",
		"GET /api/v1/search", "POST /api/v1/admin/search/reindex", "GET /api/v1/search/online",
		"GET /api/v1/metadata/{id}", "GET /api/v1/admin/search", "GET /api/v1/me/settings",
		"POST /api/v1/items/{id}/playback",
		"PUT /api/v1/items/{id}/progress", "GET /api/v1/items/{id}/progress", "DELETE /api/v1/items/{id}/progress",
		"GET /api/v1/continue-watching",
		"GET /api/v1/me/preferences/{key}", "PUT /api/v1/me/preferences/{key}", "DELETE /api/v1/me/preferences/{key}",
		"POST /api/v1/auth/login", "POST /api/v1/auth/logout", "GET /api/v1/auth/me",
		"GET /api/v1/auth/setup", "POST /api/v1/auth/setup", "POST /api/v1/auth/password",
		"GET /api/v1/admin/users", "POST /api/v1/admin/users",
		"GET /api/v1/admin/roles", "POST /api/v1/admin/roles",
		"PATCH /api/v1/admin/roles/{id}", "DELETE /api/v1/admin/roles/{id}",
		"GET /api/v1/admin/users/{id}/roles", "PUT /api/v1/admin/users/{id}/roles",
		"GET /api/v1/admin/libraries/{id}/access", "PUT /api/v1/admin/libraries/{id}/access",
		"GET /api/v1/admin/users/{id}", "PATCH /api/v1/admin/users/{id}",
		"GET /api/v1/activity", "GET /api/v1/admin/dashboard",
		"GET /api/v1/admin/config", "PATCH /api/v1/admin/config",
		"GET /api/v1/admin/metrics",
		"GET /api/v1/admin/streams", "GET /api/v1/admin/fs",
		"DELETE /api/v1/libraries/{id}", "PATCH /api/v1/libraries/{id}",
		"GET /images/movies/{id}/poster", "GET /images/movies/{id}/backdrop",
		"GET /images/series/{id}/poster", "GET /images/series/{id}/backdrop",
		"GET /images/seasons/{id}/poster", "GET /images/episodes/{id}/thumb",
		"GET /api/v1/libraries/{id}/scan", "POST /api/v1/libraries/{id}/scan",
		"GET /api/v1/libraries/{id}/metadata/refresh", "POST /api/v1/libraries/{id}/metadata/refresh",
	}
	sort.Strings(want)
	got := New(e.app).Routes()
	if strings.Join(got, "\n") != strings.Join(want, "\n") {
		t.Errorf("route list changed.\n got:\n  %s\nwant:\n  %s", strings.Join(got, "\n  "), strings.Join(want, "\n  "))
	}
}

// Every route must sit under a reserved prefix, so the web UI can later claim
// everything else without a collision.
func TestRoutesStayInsideReservedPrefixes(t *testing.T) {
	e := newEnv(t, &fakeEngine{})
	for _, route := range New(e.app).Routes() {
		path := route
		if _, after, ok := strings.Cut(route, " "); ok {
			path = after
		}
		if !strings.HasPrefix(path, "/api/") && !strings.HasPrefix(path, "/video/") &&
			!strings.HasPrefix(path, "/images/") && path != "/healthz" && path != "/metrics" &&
			path != "/openapi.yaml" && path != "/openapi.json" {
			t.Errorf("route %q is outside /api/, /video/, /images/, /healthz, /metrics and the spec documents", route)
		}
	}
}

func TestHealth(t *testing.T) {
	e := newEnv(t, &fakeEngine{})
	if status, body, _ := e.call("GET", "/healthz", nil); status != 200 || str(body, "status") != "ok" {
		t.Errorf("healthz = %d %v", status, body)
	}
	e.app.DB.Close()
	if status, body, _ := e.call("GET", "/healthz", nil); status != 503 || str(body, "error", "code") != "unhealthy" {
		t.Errorf("healthz with a closed database = %d %v", status, body)
	}
}

func TestServerInfoNeedsNoSignIn(t *testing.T) {
	e := newEnv(t, &fakeEngine{})
	// Signed out, the server still answers: this is the public info the
	// client reads before it asks the user to sign in.
	status, body, _ := e.callWith("", "GET", "/api/v1/server", nil)
	if status != 200 {
		t.Fatalf("GET /api/v1/server signed out = %d %v", status, body)
	}
	if str(body, "name") != "" || str(body, "version") == "" || str(body, "spec_version") != SpecVersion {
		t.Errorf("body = %v, want an empty name, the build version and spec %s", body, SpecVersion)
	}
	if len(body) != 3 {
		t.Errorf("body has %d keys, want exactly name, version and spec_version: %v", len(body), body)
	}
}

func TestServerInfoNameFollowsSetting(t *testing.T) {
	e := newEnv(t, &fakeEngine{})
	if status, body, _ := e.call("PATCH", "/api/v1/admin/config", map[string]any{"MOSS_SERVER_NAME": "Living room"}); status != 200 {
		t.Fatalf("PATCH config = %d %v", status, body)
	}
	if _, body, _ := e.callWith("", "GET", "/api/v1/server", nil); str(body, "name") != "Living room" {
		t.Errorf("name = %v, want Living room", body["name"])
	}
	// The admin dashboard keeps its own copy of the name.
	if _, body, _ := e.call("GET", "/api/v1/admin/dashboard", nil); str(body, "server", "name") != "Living room" {
		t.Errorf("dashboard server.name = %v", body["server"])
	}
}

func TestActivityEndpoint(t *testing.T) {
	e := newEnv(t, &fakeEngine{})
	status, body, hdr := e.call("GET", "/api/v1/activity", nil)
	items, ok := body["items"].([]any)
	if status != http.StatusOK || !ok {
		t.Fatalf("activity = %d %v", status, body)
	}
	if hdr.Get("Content-Type") != "application/json" {
		t.Errorf("Content-Type = %q", hdr.Get("Content-Type"))
	}
	if len(items) != 0 || num(body, "dropped") != 0 {
		t.Errorf("fresh activity = %v", body)
	}
	if status, body, _ := e.call("GET", "/api/v1/activity?limit=0", nil); status != http.StatusBadRequest || str(body, "error", "code") != "invalid_limit" {
		t.Errorf("activity with limit=0 = %d %v", status, body)
	}
}

func TestUnknownAPIPathsAreJSON(t *testing.T) {
	e := newEnv(t, &fakeEngine{})
	for _, tc := range []struct{ method, path string }{
		{"GET", "/api/v1/nope"}, {"GET", "/api/"}, {"DELETE", "/api/v1/libraries"}, {"GET", "/api/v2/libraries"},
	} {
		status, body, hdr := e.call(tc.method, tc.path, nil)
		if status != 404 || str(body, "error", "code") != "not_found" || hdr.Get("Content-Type") != "application/json" {
			t.Errorf("%s %s = %d %v", tc.method, tc.path, status, body)
		}
	}
}

func TestVideoIsMountedWithoutItsPrefix(t *testing.T) {
	e := newEnv(t, &fakeEngine{})
	token := e.app.Signer.Issue("abc", time.Hour, time.Now())
	resp, err := http.Get(e.ts.URL + "/video/" + token + "/hls/abc/master.m3u8")
	if err != nil {
		t.Fatal(err)
	}
	defer resp.Body.Close()
	body, _ := io.ReadAll(resp.Body)
	if string(body) != "video:/hls/abc/master.m3u8" {
		t.Errorf("vod handler saw %q, want the path without /video and the token", body)
	}
}

// /video answers only to a valid signed token for the file in the path.
func TestVideoRequiresASignedLink(t *testing.T) {
	e := newEnv(t, &fakeEngine{})
	valid := e.app.Signer.Issue("abc", time.Hour, time.Now())
	expired := e.app.Signer.Issue("abc", time.Hour, time.Now().Add(-2*time.Hour))
	for _, tc := range []struct {
		name, path string
		want       int
	}{
		{"no token", "/video/", 404},
		{"unsigned path", "/video/hls/abc/master.m3u8", 401},
		{"garbage token", "/video/not-a-token/hls/abc/master.m3u8", 401},
		{"expired token", "/video/" + expired + "/hls/abc/master.m3u8", 401},
		{"token for another file", "/video/" + valid + "/hls/other/master.m3u8", 403},
		{"valid token", "/video/" + valid + "/hls/abc/master.m3u8", 200},
	} {
		t.Run(tc.name, func(t *testing.T) {
			resp, err := http.Get(e.ts.URL + tc.path)
			if err != nil {
				t.Fatal(err)
			}
			resp.Body.Close()
			if resp.StatusCode != tc.want {
				t.Errorf("GET %s = %d, want %d", tc.path, resp.StatusCode, tc.want)
			}
		})
	}
}

func TestCreateAndReadLibraries(t *testing.T) {
	e := newEnv(t, &fakeEngine{})
	root := t.TempDir()
	file := filepath.Join(root, "a-file")
	if err := os.WriteFile(file, nil, 0o644); err != nil {
		t.Fatal(err)
	}

	invalid := []struct {
		name     string
		body     any
		wantCode string
		status   int
	}{
		{"not json", `{`, "invalid_json", 400},
		{"unknown field", obj{"name": "x", "kind": "movies", "root_path": root, "colour": "red"}, "invalid_json", 400},
		{"empty name", obj{"name": "  ", "kind": "movies", "root_path": root}, "invalid_name", 400},
		{"long name", obj{"name": strings.Repeat("n", 201), "kind": "movies", "root_path": root}, "invalid_name", 400},
		{"missing kind", obj{"name": "x", "root_path": root}, "invalid_kind", 400},
		{"unknown kind", obj{"name": "x", "kind": "music", "root_path": root}, "invalid_kind", 400},
		{"scan interval", obj{"name": "x", "kind": "movies", "root_path": root, "scan_interval_s": 30}, "invalid_scan_interval", 400},
		{"relative path", obj{"name": "x", "kind": "movies", "root_path": "media/films"}, "invalid_root_path", 400},
		{"missing directory", obj{"name": "x", "kind": "movies", "root_path": filepath.Join(root, "nope")}, "invalid_root_path", 400},
		{"a file, not a directory", obj{"name": "x", "kind": "movies", "root_path": file}, "invalid_root_path", 400},
	}
	for _, tc := range invalid {
		t.Run(tc.name, func(t *testing.T) {
			status, body, _ := e.call("POST", "/api/v1/libraries", tc.body)
			if status != tc.status || str(body, "error", "code") != tc.wantCode {
				t.Errorf("= %d %v, want %d %s", status, body, tc.status, tc.wantCode)
			}
		})
	}
	if _, list, _ := e.call("GET", "/api/v1/libraries", nil); len(list["items"].([]any)) != 0 {
		t.Fatalf("a rejected request created a library: %v", list)
	}

	status, lib, hdr := e.call("POST", "/api/v1/libraries", obj{"name": " Films ", "kind": "movies", "root_path": root + "/"})
	id := str(lib, "id")
	if status != 201 || id == "" || hdr.Get("Location") != "/api/v1/libraries/"+id {
		t.Fatalf("create = %d %v %v", status, lib, hdr)
	}
	if str(lib, "name") != "Films" || str(lib, "kind") != "movies" || str(lib, "storage_type") != "local" ||
		str(lib, "root_path") != filepath.Clean(root) || str(lib, "created_at") == "" {
		t.Errorf("created library = %v", lib)
	}
	if _, has := lib["last_scan_at"]; has {
		t.Error("a never-scanned library reports last_scan_at")
	}

	if status, got, _ := e.call("GET", "/api/v1/libraries/"+id, nil); status != 200 || str(got, "id") != id {
		t.Errorf("get = %d %v", status, got)
	}
	if _, list, _ := e.call("GET", "/api/v1/libraries", nil); len(list["items"].([]any)) != 1 {
		t.Errorf("list = %v", list)
	}
	if status, body, _ := e.call("GET", "/api/v1/libraries/nope", nil); status != 404 || str(body, "error", "code") != "not_found" {
		t.Errorf("unknown library = %d %v", status, body)
	}

	// The same directory cannot be indexed twice, however it is spelled.
	for _, path := range []string{root, root + "/", filepath.Join(root, "sub", "..")} {
		status, body, _ := e.call("POST", "/api/v1/libraries", obj{"name": "Again", "kind": "movies", "root_path": path})
		if status != 409 || str(body, "error", "code") != "library_exists" ||
			str(body, "error", "details", "library_id") != id {
			t.Errorf("duplicate root %q = %d %v", path, status, body)
		}
	}
}

func TestScanThroughTheAPI(t *testing.T) {
	gate := make(chan struct{})
	e := newEnv(t, &fakeEngine{gate: gate})
	id, _ := e.newLibrary("Dune (2021).mkv", "Arrival (2016)/Arrival (2016).mkv")

	if status, body, _ := e.call("GET", "/api/v1/libraries/"+id+"/scan", nil); status != 404 || str(body, "error", "code") != "not_found" {
		t.Errorf("scan status before any scan = %d %v", status, body)
	}
	if status, _, _ := e.call("POST", "/api/v1/libraries/nope/scan", nil); status != 404 {
		t.Errorf("scan of an unknown library = %d, want 404", status)
	}

	status, job, hdr := e.call("POST", "/api/v1/libraries/"+id+"/scan", nil)
	jobID := str(job, "id")
	if status != 202 || jobID == "" || str(job, "state") != "running" || str(job, "library_id") != id ||
		hdr.Get("Location") != "/api/v1/libraries/"+id+"/scan" {
		t.Fatalf("start scan = %d %v %v", status, job, hdr)
	}

	// While probes are blocked: progress is visible, a second scan is refused
	// with the running job, and the generic job endpoints see it.
	deadline := time.Now().Add(5 * time.Second)
	for {
		_, cur, _ := e.call("GET", "/api/v1/libraries/"+id+"/scan", nil)
		if str(cur, "progress", "phase") == "probing" && num(cur, "progress", "to_probe") == 2 {
			break
		}
		if time.Now().After(deadline) {
			t.Fatalf("scan never reported probing progress: %v", cur)
		}
		time.Sleep(3 * time.Millisecond)
	}
	status, dup, _ := e.call("POST", "/api/v1/libraries/"+id+"/scan", nil)
	if status != 409 || str(dup, "error", "code") != "already_running" || str(dup, "error", "details", "id") != jobID {
		t.Errorf("second scan = %d %v", status, dup)
	}
	if _, jobs, _ := e.call("GET", "/api/v1/jobs", nil); len(jobs["items"].([]any)) != 1 {
		t.Errorf("jobs = %v", jobs)
	}

	close(gate)
	done := e.waitState("/api/v1/libraries/"+id+"/scan", "completed")
	if num(done, "result", "added") != 2 || num(done, "result", "found") != 2 ||
		num(done, "progress", "probed") != 2 || str(done, "finished_at") == "" {
		t.Errorf("finished scan = %v", done)
	}
	if status, j, _ := e.call("GET", "/api/v1/jobs/"+jobID, nil); status != 200 || str(j, "kind") != "scan" ||
		str(j, "key") != id || num(j, "result", "added") != 2 {
		t.Errorf("job = %d %v", status, j)
	}
	if status, body, _ := e.call("POST", "/api/v1/jobs/"+jobID+"/cancel", nil); status != 409 || str(body, "error", "code") != "not_running" {
		t.Errorf("cancel of a finished job = %d %v", status, body)
	}
	if status, _, _ := e.call("GET", "/api/v1/jobs/nope", nil); status != 404 {
		t.Errorf("unknown job = %d, want 404", status)
	}
	if _, lib, _ := e.call("GET", "/api/v1/libraries/"+id, nil); str(lib, "last_scan_at") == "" {
		t.Error("last_scan_at not set after a scan")
	}
}

func TestCancelAScanThroughTheAPI(t *testing.T) {
	e := newEnv(t, &fakeEngine{gate: make(chan struct{})}) // never released
	id, _ := e.newLibrary("Dune (2021).mkv")

	_, job, _ := e.call("POST", "/api/v1/libraries/"+id+"/scan", nil)
	jobID := str(job, "id")
	deadline := time.Now().Add(5 * time.Second)
	for {
		_, cur, _ := e.call("GET", "/api/v1/jobs/"+jobID, nil)
		if str(cur, "progress", "phase") == "probing" {
			break
		}
		if time.Now().After(deadline) {
			t.Fatal("scan never reached probing")
		}
		time.Sleep(3 * time.Millisecond)
	}
	if status, body, _ := e.call("POST", "/api/v1/jobs/"+jobID+"/cancel", nil); status != 202 || str(body, "id") != jobID {
		t.Fatalf("cancel = %d %v", status, body)
	}
	e.waitState("/api/v1/jobs/"+jobID, "canceled")
	// The library can be scanned again afterwards.
	if status, _, _ := e.call("POST", "/api/v1/libraries/"+id+"/scan", nil); status != 202 {
		t.Errorf("scan after cancel = %d, want 202", status)
	}
}

func TestQueuedScanBlocksDuplicatesAndLibraryDelete(t *testing.T) {
	gate := make(chan struct{})
	e := newEnv(t, &fakeEngine{gate: gate})
	e.app.Jobs.MaxRunningPerKind = 1
	firstID, _ := e.newLibrary("Dune (2021).mkv")
	secondID, _ := e.newLibrary("Arrival (2016).mkv")

	status, first, _ := e.call("POST", "/api/v1/libraries/"+firstID+"/scan", nil)
	if status != 202 || str(first, "state") != "running" {
		t.Fatalf("first scan = %d %v, want 202 running", status, first)
	}

	status, queued, _ := e.call("POST", "/api/v1/libraries/"+secondID+"/scan", nil)
	queuedID := str(queued, "id")
	if status != 202 || str(queued, "state") != "queued" || queuedID == "" {
		t.Fatalf("second scan = %d %v, want 202 queued", status, queued)
	}
	if _, ok := queued["started_at"]; ok {
		t.Errorf("queued scan JSON has started_at: %v", queued)
	}

	status, dup, _ := e.call("POST", "/api/v1/libraries/"+secondID+"/scan", nil)
	if status != 409 || str(dup, "error", "code") != "already_running" || str(dup, "error", "details", "id") != queuedID {
		t.Errorf("scan while queued = %d %v, want 409 already_running with the queued job", status, dup)
	}

	status, del, _ := e.call("DELETE", "/api/v1/libraries/"+secondID, nil)
	if status != 409 || str(del, "error", "code") != "library_busy" {
		t.Errorf("delete while queued = %d %v, want 409 library_busy", status, del)
	}

	if status, _, _ := e.call("POST", "/api/v1/jobs/"+queuedID+"/cancel", nil); status != 202 {
		t.Fatalf("cancel queued = %d, want 202", status)
	}
	_, canceled, _ := e.call("GET", "/api/v1/jobs/"+queuedID, nil)
	if str(canceled, "state") != "canceled" || canceled["finished_at"] == nil {
		t.Errorf("queued job after cancel = %v, want canceled with finished_at", canceled)
	}
	if _, ok := canceled["started_at"]; ok {
		t.Errorf("canceled queued job has started_at: %v", canceled)
	}

	close(gate)
	e.waitState("/api/v1/libraries/"+firstID+"/scan", "completed")
}

func TestPausedScanBlocksDuplicatesAndLibraryDelete(t *testing.T) {
	gate := make(chan struct{})
	e := newEnv(t, &fakeEngine{gate: gate})
	id, _ := e.newLibrary("Dune (2021).mkv")

	status, job, _ := e.call("POST", "/api/v1/libraries/"+id+"/scan", nil)
	jobID := str(job, "id")
	if status != 202 || str(job, "state") != "running" {
		t.Fatalf("scan = %d %v, want 202 running", status, job)
	}
	// Wait until the probe blocks, so the pause has to stop real work.
	deadline := time.Now().Add(5 * time.Second)
	for str(job, "progress", "phase") != "probing" {
		if time.Now().After(deadline) {
			t.Fatal("scan never reached probing")
		}
		time.Sleep(3 * time.Millisecond)
		_, job, _ = e.call("GET", "/api/v1/jobs/"+jobID, nil)
	}
	if status, body, _ := e.call("POST", "/api/v1/jobs/"+jobID+"/pause", nil); status != 202 || str(body, "id") != jobID {
		t.Fatalf("pause = %d %v", status, body)
	}
	paused := e.waitState("/api/v1/jobs/"+jobID, "paused")
	if paused["finished_at"] != nil {
		t.Errorf("paused scan has finished_at: %v", paused)
	}

	status, dup, _ := e.call("POST", "/api/v1/libraries/"+id+"/scan", nil)
	if status != 409 || str(dup, "error", "code") != "already_running" || str(dup, "error", "details", "id") != jobID {
		t.Errorf("scan while paused = %d %v, want 409 already_running with the paused job", status, dup)
	}
	status, del, _ := e.call("DELETE", "/api/v1/libraries/"+id, nil)
	if status != 409 || str(del, "error", "code") != "library_busy" {
		t.Errorf("delete while paused = %d %v, want 409 library_busy", status, del)
	}

	if status, _, _ := e.call("POST", "/api/v1/jobs/"+jobID+"/resume", nil); status != 202 {
		t.Fatalf("resume = %d, want 202", status)
	}
	close(gate)
	done := e.waitState("/api/v1/libraries/"+id+"/scan", "completed")
	if num(done, "result", "added") != 0 || num(done, "result", "updated") != 1 ||
		num(done, "progress", "probed") != 1 {
		t.Errorf("resumed scan = %v", done)
	}
}

func TestMetadataRefreshThroughTheAPI(t *testing.T) {
	e := newEnv(t, &fakeEngine{})
	id, _ := e.newLibrary("Dune (2021).mkv", "Arrival (2016).mkv")
	e.call("POST", "/api/v1/libraries/"+id+"/scan", nil)
	e.waitState("/api/v1/libraries/"+id+"/scan", "completed")

	if status, _, _ := e.call("GET", "/api/v1/libraries/"+id+"/metadata/refresh", nil); status != 404 {
		t.Errorf("refresh status before any refresh = %d, want 404", status)
	}
	status, job, hdr := e.call("POST", "/api/v1/libraries/"+id+"/metadata/refresh", nil)
	if status != 202 || str(job, "state") != "running" || hdr.Get("Location") != "/api/v1/libraries/"+id+"/metadata/refresh" {
		t.Fatalf("start refresh = %d %v %v", status, job, hdr)
	}
	// The app has no TMDB key, so every movie is skipped and nothing is requested.
	done := e.waitState("/api/v1/libraries/"+id+"/metadata/refresh", "completed")
	if num(done, "result", "skipped") != 2 || num(done, "result", "matched") != 0 || num(done, "progress", "total") != 2 {
		t.Errorf("finished refresh = %v", done)
	}

	// Scans and refreshes of one library are different job kinds.
	if _, jobs, _ := e.call("GET", "/api/v1/jobs", nil); len(jobs["items"].([]any)) != 2 {
		t.Errorf("jobs = %v, want the scan and the refresh", jobs)
	}

	shows := catalog.Library{Name: "Shows", Kind: catalog.KindShows, RootPath: t.TempDir()}
	if err := e.app.Store.CreateLibrary(context.Background(), &shows); err != nil {
		t.Fatal(err)
	}
	series := catalog.Series{LibraryID: shows.ID, Title: "Show", SortTitle: "Show", Year: 2000}
	if err := e.app.Store.CreateSeries(context.Background(), &series); err != nil {
		t.Fatal(err)
	}
	status, seriesJob, _ := e.call("POST", "/api/v1/libraries/"+shows.ID+"/metadata/refresh", nil)
	if status != 202 || str(seriesJob, "state") != "running" {
		t.Fatalf("start shows refresh = %d %v", status, seriesJob)
	}
	// The app has no TMDB key, so the series is skipped and nothing is requested.
	seriesDone := e.waitState("/api/v1/libraries/"+shows.ID+"/metadata/refresh", "completed")
	if num(seriesDone, "result", "skipped") != 1 || num(seriesDone, "result", "matched") != 0 || num(seriesDone, "progress", "total") != 1 {
		t.Errorf("finished shows refresh = %v", seriesDone)
	}
	if status, _, _ := e.call("POST", "/api/v1/libraries/nope/metadata/refresh", nil); status != 404 {
		t.Errorf("refresh of an unknown library = %d, want 404", status)
	}
}

func TestShuttingDownRefusesNewJobs(t *testing.T) {
	e := newEnv(t, &fakeEngine{})
	id, _ := e.newLibrary("Dune (2021).mkv")
	e.app.Jobs.Close()
	for _, path := range []string{"/scan", "/metadata/refresh"} {
		if status, body, _ := e.call("POST", "/api/v1/libraries/"+id+path, nil); status != 503 || str(body, "error", "code") != "shutting_down" {
			t.Errorf("POST %s after Jobs.Close = %d %v", path, status, body)
		}
	}
}

func TestInternalErrorsDoNotLeak(t *testing.T) {
	e := newEnv(t, &fakeEngine{})
	e.app.DB.Close() // every store call now fails with a driver error
	status, body, _ := e.call("GET", "/api/v1/libraries", nil)
	if status != 500 || str(body, "error", "code") != "internal" || str(body, "error", "message") != "internal error" {
		t.Errorf("= %d %v", status, body)
	}
	e.mu.Lock()
	logs := e.logs.String()
	e.mu.Unlock()
	if !strings.Contains(logs, "database is closed") {
		t.Errorf("the cause was not logged:\n%s", logs)
	}
}

func TestRecovererTurnsPanicsIntoJSON(t *testing.T) {
	var logs bytes.Buffer
	log := slog.New(slog.NewTextHandler(&logs, nil))
	h := recoverer(log, http.HandlerFunc(func(http.ResponseWriter, *http.Request) { panic("boom") }))

	rec := httptest.NewRecorder()
	h.ServeHTTP(rec, httptest.NewRequest("GET", "/api/v1/x", nil))
	if rec.Code != 500 || !strings.Contains(rec.Body.String(), `"internal"`) || strings.Contains(rec.Body.String(), "boom") {
		t.Errorf("= %d %s", rec.Code, rec.Body)
	}
	if !strings.Contains(logs.String(), "boom") {
		t.Errorf("the panic was not logged: %s", logs.String())
	}

	// net/http's own abort signal must pass through untouched.
	abort := recoverer(log, http.HandlerFunc(func(http.ResponseWriter, *http.Request) { panic(http.ErrAbortHandler) }))
	defer func() {
		if r := recover(); r != http.ErrAbortHandler {
			t.Errorf("recovered %v, want http.ErrAbortHandler re-panicked", r)
		}
	}()
	abort.ServeHTTP(httptest.NewRecorder(), httptest.NewRequest("GET", "/", nil))
}

func TestAccessLogCoversAPIRequestsOnly(t *testing.T) {
	e := newEnv(t, &fakeEngine{})
	e.call("GET", "/api/v1/libraries", nil)
	http.Get(e.ts.URL + "/video/hls/x/master.m3u8")
	e.mu.Lock()
	logs := e.logs.String()
	e.mu.Unlock()
	if !strings.Contains(logs, "path=/api/v1/libraries") || !strings.Contains(logs, "status=200") {
		t.Errorf("API request not logged:\n%s", logs)
	}
	if strings.Contains(logs, "/video/") {
		t.Errorf("a media request was logged:\n%s", logs)
	}
}

// TestServesARealFileEndToEnd drives the real engine over real HTTP: create a
// library through the API, scan it, then stream the scanned file from /video.
func TestServesARealFileEndToEnd(t *testing.T) {
	corpus := filepath.Join("..", "..", "..", "vod", "tests", "corpus", "files", "avc_aac.mp4")
	media, err := os.ReadFile(corpus)
	if err != nil {
		t.Skipf("corpus file missing (%v); generate it with: make -C ../vod/tests corpus", err)
	}

	dataDir, root := t.TempDir(), t.TempDir()
	if err := os.WriteFile(filepath.Join(root, "Tiny Film (2020).mp4"), media, 0o644); err != nil {
		t.Fatal(err)
	}
	a, err := app.New(context.Background(), config.Config{
		HTTPAddr: "127.0.0.1:0", DataDir: dataDir, DBDriver: "sqlite", DBDSN: filepath.Join(dataDir, "moss.db"),
		LogLevel: "info", SigningKey: secrets.New("k"),
	}, app.Deps{Logger: slog.New(slog.NewTextHandler(io.Discard, nil))}) // no Engine: the real vod engine
	if err != nil {
		t.Fatal(err)
	}
	t.Cleanup(func() { a.Close() })
	e := &env{t: t, app: a, logs: &bytes.Buffer{}}
	e.ts = httptest.NewServer(New(a))
	t.Cleanup(e.ts.Close)
	e.token = e.signIn("admin", true)

	status, lib, _ := e.call("POST", "/api/v1/libraries", obj{"name": "Films", "kind": "movies", "root_path": root})
	if status != 201 {
		t.Fatalf("create library = %d %v", status, lib)
	}
	id := str(lib, "id")
	e.call("POST", "/api/v1/libraries/"+id+"/scan", nil)
	done := e.waitState("/api/v1/libraries/"+id+"/scan", "completed")
	if num(done, "result", "added") != 1 || len(done["result"].(obj)["failed"].([]any)) != 0 {
		t.Fatalf("scan = %v", done)
	}

	files, err := a.Store.ListVideoFiles(context.Background(), id)
	if err != nil || len(files) != 1 {
		t.Fatalf("video files = %+v, %v", files, err)
	}
	movies, err := a.Store.ListMoviesPage(context.Background(), catalog.MovieQuery{LibraryID: id, Limit: 10})
	if err != nil || len(movies) != 1 {
		t.Fatalf("movies = %+v, %v", movies, err)
	}
	status, play, _ := e.call("POST", "/api/v1/items/"+movies[0].ID+"/playback", obj{
		"profile": obj{"protocols": []string{"hls"}, "packagers": []string{"fmp4", "mpegts"}},
	})
	if status != 200 {
		t.Fatalf("playback = %d %v", status, play)
	}
	playURL := str(play, "url")
	if !strings.HasPrefix(playURL, "/video/") || str(play, "file_id") != files[0].ID {
		t.Fatalf("playback response = %v", play)
	}
	resp, err := http.Get(e.ts.URL + playURL)
	if err != nil {
		t.Fatal(err)
	}
	defer resp.Body.Close()
	manifest, _ := io.ReadAll(resp.Body)
	if resp.StatusCode != 200 || !strings.HasPrefix(string(manifest), "#EXTM3U") {
		t.Errorf("GET %s = %d %.80q", playURL, resp.StatusCode, manifest)
	}
	// The same path without its token is refused.
	parts := strings.SplitN(playURL, "/", 4) // "", "video", token, rest
	bare, err := http.Get(e.ts.URL + "/video/" + parts[3])
	if err != nil {
		t.Fatal(err)
	}
	bare.Body.Close()
	if bare.StatusCode != 401 {
		t.Errorf("tokenless /video request = %d, want 401", bare.StatusCode)
	}
	// The playback is listed as a direct play, and the manifest bytes are
	// counted against its session.
	status, streams, _ := e.call("GET", "/api/v1/admin/streams", nil)
	if status != 200 || num(streams, "active") != 1 || num(streams, "transcodes") != 0 {
		t.Fatalf("streams = %d %v", status, streams)
	}
	first := streams["items"].([]any)[0].(obj)
	if str(first, "mode") != "remux" || str(first, "item", "kind") != "movie" || str(first, "item", "title") != "Tiny Film" {
		t.Errorf("first stream = %v", first)
	}
	admin, err := e.app.Users.ByUsername(context.Background(), "admin")
	if err != nil {
		t.Fatal(err)
	}
	if first["idle"] != false || str(first, "user", "id") != admin.ID || str(first, "user", "name") != "admin" {
		t.Errorf("first stream idle/user = %v", first)
	}
	views := a.Sessions.Snapshot(time.Now())
	if len(views) != 1 || views[0].Bytes < uint64(len(manifest)) || views[0].LastSeenAt.IsZero() {
		t.Errorf("session views = %+v, want one session with at least %d bytes", views, len(manifest))
	}
	// The path of the file on disk never appears in what a client can see.
	if strings.Contains(string(manifest), root) {
		t.Error("the manifest exposes the library path")
	}
}

// The wiring of the newer endpoints: patching and deleting a library, and the
// progress round trip with its cleanup on delete.
func TestLibraryPatchDeleteAndProgress(t *testing.T) {
	e := newEnv(t, &fakeEngine{})
	root := t.TempDir()
	status, lib, _ := e.call("POST", "/api/v1/libraries", obj{"name": "Films", "kind": "movies", "root_path": root})
	if status != 201 {
		t.Fatalf("create library = %d %v", status, lib)
	}
	id := str(lib, "id")

	status, patched, _ := e.call("PATCH", "/api/v1/libraries/"+id, obj{"name": "Movies", "scan_interval_s": 3600})
	if status != 200 || str(patched, "name") != "Movies" || num(patched, "scan_interval_s") != 3600 {
		t.Fatalf("patch = %d %v", status, patched)
	}

	movie := catalog.Movie{LibraryID: id, Title: "Dune", SortTitle: "Dune"}
	if err := e.app.Store.CreateMovie(context.Background(), &movie); err != nil {
		t.Fatal(err)
	}
	status, state, _ := e.call("PUT", "/api/v1/items/"+movie.ID+"/progress", obj{"position_ms": 60000, "duration_ms": 600000})
	if status != 200 || num(state, "position_ms") != 60000 {
		t.Fatalf("put progress = %d %v", status, state)
	}
	status, cont, _ := e.call("GET", "/api/v1/continue-watching", nil)
	if items, _ := cont["items"].([]any); status != 200 || len(items) != 1 {
		t.Fatalf("continue-watching = %d %v", status, cont)
	}

	if status, _, _ := e.call("DELETE", "/api/v1/libraries/"+id, nil); status != 204 {
		t.Fatalf("delete library = %d", status)
	}
	if status, _, _ := e.call("GET", "/api/v1/libraries/"+id, nil); status != 404 {
		t.Errorf("deleted library still readable: %d", status)
	}
	var left int
	if err := e.app.DB.QueryRow("SELECT COUNT(*) FROM watch_progress").Scan(&left); err != nil || left != 0 {
		t.Errorf("watch_progress rows after delete = %d, %v", left, err)
	}
}

// metricsText scrapes GET /metrics, checking its status and content type.
func (e *env) metricsText() string {
	e.t.Helper()
	resp, err := http.Get(e.ts.URL + "/metrics")
	if err != nil {
		e.t.Fatal(err)
	}
	defer resp.Body.Close()
	raw, _ := io.ReadAll(resp.Body)
	if resp.StatusCode != http.StatusOK || resp.Header.Get("Content-Type") != "text/plain; version=0.0.4; charset=utf-8" {
		e.t.Fatalf("GET /metrics = %d %q", resp.StatusCode, resp.Header.Get("Content-Type"))
	}
	return string(raw)
}

// waitForMetrics polls /metrics until every line is present, since some
// counters are recorded just after the response that reveals their effect.
func (e *env) waitForMetrics(lines ...string) string {
	e.t.Helper()
	deadline := time.Now().Add(5 * time.Second)
	for {
		out := e.metricsText()
		missing := ""
		for _, line := range lines {
			if !strings.Contains(out, line+"\n") {
				missing = line
				break
			}
		}
		if missing == "" {
			return out
		}
		if time.Now().After(deadline) {
			e.t.Fatalf("metrics never showed %q:\n%s", missing, out)
		}
		time.Sleep(3 * time.Millisecond)
	}
}

func TestMetricsEndpoint(t *testing.T) {
	e := newEnv(t, &fakeEngine{})
	e.call("GET", "/healthz", nil)
	e.call("GET", "/healthz", nil)
	e.call("GET", "/api/v1/libraries", nil)
	e.call("GET", "/api/v1/libraries/nope", nil)

	out := e.metricsText()
	for _, want := range []string{
		`moss_http_requests_total{method="GET",route="GET /healthz",code="200"} 2`,
		`moss_http_requests_total{method="GET",route="GET /api/v1/libraries",code="200"} 1`,
		`moss_http_requests_total{method="GET",route="GET /api/v1/libraries/{id}",code="404"} 1`,
		`moss_http_request_duration_seconds_count{route="GET /healthz"} 2`,
		`# TYPE moss_http_request_duration_seconds histogram`,
		// The scrape itself is in flight, so the gauge reads 1 here.
		`moss_http_requests_in_flight 1`,
	} {
		if !strings.Contains(out, want+"\n") {
			t.Errorf("missing %q in:\n%s", want, out)
		}
	}
	// Ids are never label values: the pattern is recorded, not the path.
	if strings.Contains(out, "libraries/nope") {
		t.Errorf("a raw path leaked into the exposition:\n%s", out)
	}
}

func TestFinishedScanIsCountedInMetrics(t *testing.T) {
	e := newEnv(t, &fakeEngine{})
	id, _ := e.newLibrary("Dune (2021).mkv", "Arrival (2016)/Arrival (2016).mkv")
	if status, _, _ := e.call("POST", "/api/v1/libraries/"+id+"/scan", nil); status != 202 {
		t.Fatalf("start scan = %d", status)
	}
	e.waitState("/api/v1/libraries/"+id+"/scan", "completed")

	e.waitForMetrics(
		`moss_jobs_total{kind="scan",state="completed"} 1`,
		`moss_scan_files_total{outcome="added"} 2`,
		`moss_scan_files_total{outcome="failed"} 0`,
		`moss_job_duration_seconds_count{kind="scan"} 1`,
	)
}

func TestConfigEndpoint(t *testing.T) {
	e := newEnv(t, &fakeEngine{})

	status, body, _ := e.call("GET", "/api/v1/admin/config", nil)
	if status != http.StatusOK {
		t.Fatalf("GET config = %d %v", status, body)
	}
	items, ok := body["items"].([]any)
	if !ok || len(items) == 0 {
		t.Fatalf("config items = %v", body["items"])
	}

	status, body, _ = e.call("PATCH", "/api/v1/admin/config", map[string]any{
		"MOSS_JOB_CONCURRENCY":   4,
		"MOSS_PLAYBACK_LINK_TTL": "1h",
	})
	if status != http.StatusOK {
		t.Fatalf("PATCH config = %d %v", status, body)
	}
	if got := e.app.Jobs.MaxRunningPerKind; got != 4 {
		t.Errorf("runner concurrency = %d, want 4 (live apply)", got)
	}
	if got := e.app.PlaybackLinkTTL(); got != time.Hour {
		t.Errorf("playback ttl = %v, want 1h (live apply)", got)
	}

	// null resets to the environment or default.
	status, body, _ = e.call("PATCH", "/api/v1/admin/config", map[string]any{
		"MOSS_JOB_CONCURRENCY":   nil,
		"MOSS_PLAYBACK_LINK_TTL": nil,
	})
	if status != http.StatusOK {
		t.Fatalf("PATCH reset = %d %v", status, body)
	}
	if got := e.app.Jobs.MaxRunningPerKind; got != config.DefaultJobConcurrency {
		t.Errorf("concurrency after reset = %d, want %d", got, config.DefaultJobConcurrency)
	}
	if got := e.app.PlaybackLinkTTL(); got != config.DefaultPlaybackLinkTTL {
		t.Errorf("ttl after reset = %v, want %v", got, config.DefaultPlaybackLinkTTL)
	}
}
