package libraries

import (
	"bytes"
	"context"
	"encoding/json"
	"fmt"
	"io"
	"log/slog"
	"net/http"
	"net/http/httptest"
	"strings"
	"testing"

	"github.com/kownip/moss/internal/catalog"
	"github.com/kownip/moss/internal/platform/api"
	"github.com/kownip/moss/internal/platform/db/dbtest"
)

func newTestServer(t *testing.T) (*catalog.Store, *httptest.Server) {
	t.Helper()
	database := dbtest.Open(t)
	store := catalog.NewStore(database)
	mux := api.NewMux()
	New(store, slog.New(slog.NewTextHandler(io.Discard, nil))).Routes(mux)
	ts := httptest.NewServer(mux)
	t.Cleanup(ts.Close)
	return store, ts
}

func newLibrary(t *testing.T, store *catalog.Store, interval int) catalog.Library {
	t.Helper()
	lib := catalog.Library{Name: "Films", Kind: catalog.KindMovies, RootPath: "/media/films", ScanIntervalS: interval}
	if err := store.CreateLibrary(context.Background(), &lib); err != nil {
		t.Fatal(err)
	}
	return lib
}

type rawBody []byte

func callJSON(t *testing.T, ts *httptest.Server, method, path string, body any) (int, map[string]any) {
	t.Helper()
	var (
		reader io.Reader
		err    error
	)
	if body != nil {
		var raw []byte
		switch b := body.(type) {
		case rawBody:
			raw = b
		default:
			raw, err = json.Marshal(body)
			if err != nil {
				t.Fatal(err)
			}
		}
		reader = bytes.NewReader(raw)
	}
	req, err := http.NewRequest(method, ts.URL+path, reader)
	if err != nil {
		t.Fatal(err)
	}
	req.Header.Set("Content-Type", "application/json")
	resp, err := http.DefaultClient.Do(req)
	if err != nil {
		t.Fatal(err)
	}
	defer resp.Body.Close()
	var out map[string]any
	if err := json.NewDecoder(resp.Body).Decode(&out); err != nil {
		t.Fatalf("decode response: %v", err)
	}
	return resp.StatusCode, out
}

func patchErrorCode(body map[string]any) string {
	e, _ := body["error"].(map[string]any)
	code, _ := e["code"].(string)
	return code
}

func TestPatchLibraryFields(t *testing.T) {
	cases := []struct {
		name         string
		body         map[string]any
		wantName     string
		wantInterval int
	}{
		{"name only", map[string]any{"name": " Cinema "}, "Cinema", 3600},
		{"interval only", map[string]any{"scan_interval_s": 7200}, "Films", 7200},
		{"both", map[string]any{"name": " Cinema ", "scan_interval_s": 0}, "Cinema", 0},
	}
	for _, tc := range cases {
		t.Run(tc.name, func(t *testing.T) {
			store, ts := newTestServer(t)
			lib := newLibrary(t, store, 3600)

			status, body := callJSON(t, ts, "PATCH", "/api/v1/libraries/"+lib.ID, tc.body)
			if status != http.StatusOK {
				t.Fatalf("PATCH = %d %v", status, body)
			}
			if body["id"] != lib.ID || body["name"] != tc.wantName ||
				int(body["scan_interval_s"].(float64)) != tc.wantInterval ||
				body["root_path"] != lib.RootPath || body["kind"] != lib.Kind {
				t.Errorf("PATCH body = %v", body)
			}

			stored, err := store.GetLibrary(context.Background(), lib.ID)
			if err != nil {
				t.Fatal(err)
			}
			if stored.Name != tc.wantName || stored.ScanIntervalS != tc.wantInterval {
				t.Errorf("stored library = %+v", stored)
			}
		})
	}
}

func TestPatchLibraryRejectsInvalidInput(t *testing.T) {
	store, ts := newTestServer(t)
	lib := newLibrary(t, store, 3600)

	cases := []struct {
		name     string
		body     any
		wantCode string
	}{
		{"empty patch", map[string]any{}, "empty_patch"},
		{"unknown field root_path", map[string]any{"root_path": "/x"}, "invalid_json"},
		{"unknown field kind", map[string]any{"kind": "movies"}, "invalid_json"},
		{"invalid json", rawBody(`{`), "invalid_json"},
		{"empty name", map[string]any{"name": "   "}, "invalid_name"},
		{"long name", map[string]any{"name": strings.Repeat("n", maxNameLen+1)}, "invalid_name"},
		{"negative interval", map[string]any{"scan_interval_s": -1}, "invalid_scan_interval"},
		{"too short interval", map[string]any{"scan_interval_s": 59}, "invalid_scan_interval"},
		{"too long interval", map[string]any{"scan_interval_s": 31536001}, "invalid_scan_interval"},
	}
	for _, tc := range cases {
		t.Run(tc.name, func(t *testing.T) {
			status, body := callJSON(t, ts, "PATCH", "/api/v1/libraries/"+lib.ID, tc.body)
			if status != http.StatusBadRequest || patchErrorCode(body) != tc.wantCode {
				t.Errorf("PATCH = %d %v, want 400 %s", status, body, tc.wantCode)
			}
		})
	}

	status, body := callJSON(t, ts, "PATCH", "/api/v1/libraries/missing", map[string]any{"name": "X"})
	if status != http.StatusNotFound || patchErrorCode(body) != "not_found" {
		t.Errorf("unknown library = %d %v, want 404 not_found", status, body)
	}

	stored, err := store.GetLibrary(context.Background(), lib.ID)
	if err != nil {
		t.Fatal(err)
	}
	if stored.Name != "Films" || stored.ScanIntervalS != 3600 {
		t.Errorf("rejected patches changed the library: %+v", stored)
	}
}

func TestCreateLibraryScanInterval(t *testing.T) {
	cases := []struct {
		interval int
		status   int
		code     string
	}{
		{0, http.StatusCreated, ""},
		{60, http.StatusCreated, ""},
		{31536000, http.StatusCreated, ""},
		{-1, http.StatusBadRequest, "invalid_scan_interval"},
		{59, http.StatusBadRequest, "invalid_scan_interval"},
		{31536001, http.StatusBadRequest, "invalid_scan_interval"},
	}
	for _, tc := range cases {
		t.Run(fmt.Sprintf("interval %d", tc.interval), func(t *testing.T) {
			store, ts := newTestServer(t)
			root := t.TempDir()
			status, body := callJSON(t, ts, "POST", "/api/v1/libraries", map[string]any{
				"name": "Films", "kind": "movies", "root_path": root, "scan_interval_s": tc.interval,
			})
			if status != tc.status {
				t.Fatalf("POST = %d %v, want %d", status, body, tc.status)
			}
			if tc.code != "" {
				if patchErrorCode(body) != tc.code {
					t.Errorf("POST = %v, want %s", body, tc.code)
				}
				return
			}
			if int(body["scan_interval_s"].(float64)) != tc.interval {
				t.Errorf("response interval = %v, want %d", body["scan_interval_s"], tc.interval)
			}
			libs, err := store.ListLibraries(context.Background())
			if err != nil || len(libs) != 1 || libs[0].ScanIntervalS != tc.interval {
				t.Errorf("stored libraries = %+v, %v", libs, err)
			}
		})
	}
}

func TestCreateLibraryDefaultScanInterval(t *testing.T) {
	database := dbtest.Open(t)
	store := catalog.NewStore(database)
	mux := api.NewMux()
	New(store, slog.New(slog.NewTextHandler(io.Discard, nil))).
		WithDefaultScanInterval(func() int { return 3600 }).Routes(mux)
	ts := httptest.NewServer(mux)
	t.Cleanup(ts.Close)

	// Omitted takes the default; an explicit 0 still means manual scans.
	status, body := callJSON(t, ts, "POST", "/api/v1/libraries", map[string]any{
		"name": "Films", "kind": "movies", "root_path": t.TempDir(),
	})
	if status != http.StatusCreated || int(body["scan_interval_s"].(float64)) != 3600 {
		t.Fatalf("omitted = %d %v, want the 3600 default", status, body)
	}
	status, body = callJSON(t, ts, "POST", "/api/v1/libraries", map[string]any{
		"name": "Shows", "kind": "shows", "root_path": t.TempDir(), "scan_interval_s": 0,
	})
	if status != http.StatusCreated || int(body["scan_interval_s"].(float64)) != 0 {
		t.Fatalf("explicit 0 = %d %v, want manual", status, body)
	}
}

func TestPatchLibraryAutoMetadataSwitch(t *testing.T) {
	store, ts := newTestServer(t)
	lib := newLibrary(t, store, 3600)

	status, body := callJSON(t, ts, "GET", "/api/v1/libraries/"+lib.ID, nil)
	if status != http.StatusOK || body["auto_metadata"] != true {
		t.Fatalf("a new library = %d %v, want auto_metadata true", status, body)
	}
	status, body = callJSON(t, ts, "PATCH", "/api/v1/libraries/"+lib.ID, map[string]any{"auto_metadata": false})
	if status != http.StatusOK || body["auto_metadata"] != false || body["name"] != "Films" || body["scan_interval_s"] != float64(3600) {
		t.Fatalf("PATCH off = %d %v", status, body)
	}
	stored, err := store.GetLibrary(context.Background(), lib.ID)
	if err != nil || stored.AutoMetadata {
		t.Fatalf("stored = %+v, %v; want the switch off", stored, err)
	}
	status, body = callJSON(t, ts, "PATCH", "/api/v1/libraries/"+lib.ID, map[string]any{"auto_metadata": true, "name": "Cinema"})
	if status != http.StatusOK || body["auto_metadata"] != true || body["name"] != "Cinema" {
		t.Fatalf("PATCH on = %d %v", status, body)
	}
	status, body = callJSON(t, ts, "PATCH", "/api/v1/libraries/"+lib.ID, map[string]any{"auto_metadata": "yes"})
	if status != http.StatusBadRequest || patchErrorCode(body) != "invalid_json" {
		t.Errorf("a non-boolean switch = %d %v, want 400 invalid_json", status, body)
	}
}
