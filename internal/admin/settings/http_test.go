package settings

import (
	"encoding/json"
	"net/http"
	"net/http/httptest"
	"strings"
	"testing"

	"github.com/kownip/moss/internal/platform/api"
	"github.com/kownip/moss/internal/platform/secrets"
)

func newTestHandler(t *testing.T) (*Handler, *fakeStore, *fakeApplier) {
	t.Helper()
	cfg := testConfig()
	cfg.SigningKey = secrets.New("secret")
	store := newFakeStore(nil)
	applier := &fakeApplier{}
	return New(NewService(cfg, store, applier, Options{}), nil), store, applier
}

func configResponse(t *testing.T, body []byte, status int) []map[string]any {
	t.Helper()
	if status != http.StatusOK {
		t.Fatalf("status = %d: %s", status, body)
	}
	var resp struct {
		Items []map[string]any `json:"items"`
	}
	if err := json.Unmarshal(body, &resp); err != nil {
		t.Fatalf("decode %s: %v", body, err)
	}
	return resp.Items
}

func findSetting(items []map[string]any, key string) map[string]any {
	for _, item := range items {
		if item["key"] == key {
			return item
		}
	}
	return nil
}

func TestGetConfigListsEverySetting(t *testing.T) {
	h, _, _ := newTestHandler(t)
	rec := httptest.NewRecorder()
	req := httptest.NewRequest("GET", "/api/v1/admin/config", nil)
	api.Handle(h.get, nil).ServeHTTP(rec, req)

	items := configResponse(t, rec.Body.Bytes(), rec.Code)
	// 34 settings before the scheduler, plus its five (lane sizes and aging),
	// plus the six retention and TMDB limiter settings, plus the five hardware
	// encoding settings.
	if len(items) != 50 {
		t.Fatalf("got %d settings, want 50", len(items))
	}
	for _, key := range []string{
		"MOSS_TASK_WORKERS", "MOSS_TASK_DISK_SLOTS", "MOSS_TASK_CPU_SLOTS", "MOSS_TASK_TMDB_SLOTS", "MOSS_TASK_AGE_AFTER",
		"MOSS_JOB_KEEP", "MOSS_JOB_MAX_AGE", "MOSS_JOB_LOG_MAX_AGE",
		"MOSS_TMDB_RATE", "MOSS_TMDB_BURST", "MOSS_TMDB_TASK_SHARE",
	} {
		item := findSetting(items, key)
		if item == nil {
			t.Errorf("%s missing", key)
			continue
		}
		if item["writable"] != true || item["restart_required"] != false || item["page"] != "jobs" && item["page"] != "metadata" {
			t.Errorf("%s = %v, want writable, live, on the jobs or metadata page", key, item)
		}
	}

	maxStreams := findSetting(items, "MOSS_TRANSCODE_MAX_STREAMS")
	if maxStreams == nil {
		t.Fatal("MOSS_TRANSCODE_MAX_STREAMS missing")
	}
	if maxStreams["value"] != float64(0) || maxStreams["source"] != "default" ||
		maxStreams["writable"] != true || maxStreams["restart_required"] != false ||
		maxStreams["minimum"] != float64(0) || maxStreams["type"] != "integer" {
		t.Errorf("max streams = %v", maxStreams)
	}

	logLevel := findSetting(items, "MOSS_LOG_LEVEL")
	if options, _ := logLevel["options"].([]any); len(options) != 4 {
		t.Errorf("log level options = %v", logLevel["options"])
	}

	// An empty path is a real value, not an omitted one.
	ffmpeg := findSetting(items, "MOSS_FFMPEG_PATH")
	if value, ok := ffmpeg["value"]; !ok || value != "" {
		t.Errorf("ffmpeg path = %v", ffmpeg)
	}

	// A secret reports only whether it is set.
	signing := findSetting(items, "MOSS_SIGNING_KEY")
	if signing == nil {
		t.Fatal("MOSS_SIGNING_KEY missing")
	}
	if _, ok := signing["value"]; ok {
		t.Errorf("secret carries a value: %v", signing)
	}
	if signing["set"] != true || signing["writable"] != false {
		t.Errorf("signing key = %v", signing)
	}
	if _, ok := signing["minimum"]; ok {
		t.Errorf("secret carries a minimum: %v", signing)
	}

	tmdb := findSetting(items, "MOSS_TMDB_API_KEY")
	if _, ok := tmdb["value"]; ok || tmdb["set"] != false {
		t.Errorf("unset secret = %v", tmdb)
	}
}

func TestPatchConfigFromNonLoopbackIsForbidden(t *testing.T) {
	h, store, applier := newTestHandler(t)
	rec := httptest.NewRecorder()
	req := httptest.NewRequest("PATCH", "/api/v1/admin/config",
		strings.NewReader(`{"MOSS_TRANSCODE_MAX_STREAMS":3}`))
	req.RemoteAddr = "203.0.113.9:1234"
	api.Handle(h.patch, nil).ServeHTTP(rec, req)

	if rec.Code != http.StatusForbidden {
		t.Fatalf("status = %d: %s", rec.Code, rec.Body)
	}
	var body struct {
		Error struct {
			Code string `json:"code"`
		} `json:"error"`
	}
	if err := json.Unmarshal(rec.Body.Bytes(), &body); err != nil {
		t.Fatal(err)
	}
	if body.Error.Code != "loopback_only" {
		t.Errorf("code = %q, want loopback_only", body.Error.Code)
	}
	if store.applied != 0 || len(applier.applied) != 0 {
		t.Error("a rejected peer changed something")
	}
}

func TestGetConfigFromNonLoopbackIsOpen(t *testing.T) {
	h, _, _ := newTestHandler(t)
	rec := httptest.NewRecorder()
	req := httptest.NewRequest("GET", "/api/v1/admin/config", nil)
	req.RemoteAddr = "203.0.113.9:1234"
	api.Handle(h.get, nil).ServeHTTP(rec, req)
	if rec.Code != http.StatusOK {
		t.Errorf("status = %d, want 200", rec.Code)
	}
}

func TestPatchConfigFromLoopbackApplies(t *testing.T) {
	h, store, applier := newTestHandler(t)
	rec := httptest.NewRecorder()
	req := httptest.NewRequest("PATCH", "/api/v1/admin/config",
		strings.NewReader(`{"MOSS_TRANSCODE_MAX_STREAMS":4,"MOSS_LOG_LEVEL":null}`))
	req.RemoteAddr = "127.0.0.1:5555"
	api.Handle(h.patch, nil).ServeHTTP(rec, req)

	items := configResponse(t, rec.Body.Bytes(), rec.Code)
	if got := findSetting(items, "MOSS_TRANSCODE_MAX_STREAMS"); got["value"] != float64(4) || got["source"] != "stored" {
		t.Errorf("max streams after patch = %v", got)
	}
	if store.values["MOSS_TRANSCODE_MAX_STREAMS"] != "4" {
		t.Errorf("store = %v", store.values)
	}
	if applier.maxStreams != 4 {
		t.Errorf("live max streams = %d, want 4", applier.maxStreams)
	}
}

func TestPatchConfigRejectsInvalidJSON(t *testing.T) {
	h, _, _ := newTestHandler(t)
	rec := httptest.NewRecorder()
	req := httptest.NewRequest("PATCH", "/api/v1/admin/config", strings.NewReader(`{"MOSS_TRANSCODE_MAX_STREAMS":`))
	req.RemoteAddr = "127.0.0.1:5555"
	api.Handle(h.patch, nil).ServeHTTP(rec, req)
	if rec.Code != http.StatusBadRequest {
		t.Fatalf("status = %d: %s", rec.Code, rec.Body)
	}
}
