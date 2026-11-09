package server_test

import (
	"net/http"
	"testing"

	"github.com/kownip/moss/internal/platform/config"
)

// configItems fetches the settings screen.
func configItems(t *testing.T, srv http.Handler) []any {
	t.Helper()
	rec, body := do(t, srv, "GET", "/api/v1/admin/config", "")
	if rec.Code != http.StatusOK {
		t.Fatalf("GET config = %d: %s", rec.Code, rec.Body.String())
	}
	items, ok := body["items"].([]any)
	if !ok {
		t.Fatalf("config has no items: %v", body)
	}
	return items
}

// settingByKey finds one row of the settings screen.
func settingByKey(t *testing.T, srv http.Handler, key string) map[string]any {
	t.Helper()
	for _, raw := range configItems(t, srv) {
		item := raw.(map[string]any)
		if item["key"] == key {
			return item
		}
	}
	t.Fatalf("setting %s is missing", key)
	return nil
}

func TestConfigListsEverySettingInRegistryOrder(t *testing.T) {
	srv, _ := newServer(t)
	registry := config.Settings()
	items := configItems(t, srv)
	if len(items) != len(registry) {
		t.Fatalf("config has %d items, want %d", len(items), len(registry))
	}
	for i, want := range registry {
		item := items[i].(map[string]any)
		if item["key"] != want.Key {
			t.Fatalf("item %d is %v, want %s", i, item["key"], want.Key)
		}
		if item["type"] != string(want.Type) {
			t.Errorf("%s: type = %v, want %s", want.Key, item["type"], want.Type)
		}
		if item["writable"] != want.Writable {
			t.Errorf("%s: writable = %v, want %v", want.Key, item["writable"], want.Writable)
		}
		if item["restart_required"] != false {
			t.Errorf("%s: restart_required = %v", want.Key, item["restart_required"])
		}
		if item["description"] != want.Description {
			t.Errorf("%s: description = %v", want.Key, item["description"])
		}
		if _, ok := item["source"].(string); !ok {
			t.Errorf("%s: missing source", want.Key)
		}

		if want.Type == config.TypeSecret {
			if _, ok := item["value"]; ok {
				t.Errorf("%s: secret carries a value: %v", want.Key, item["value"])
			}
			if _, ok := item["set"].(bool); !ok {
				t.Errorf("%s: missing set", want.Key)
			}
			continue
		}
		if _, ok := item["value"]; !ok {
			t.Errorf("%s: missing value", want.Key)
		}
		if want.HasDefault {
			if _, ok := item["default"]; !ok {
				t.Errorf("%s: missing default", want.Key)
			}
		}
		if want.Type == config.TypeInteger {
			if _, ok := item["minimum"].(float64); !ok {
				t.Errorf("%s: missing minimum", want.Key)
			}
		}
		if want.Type == config.TypeEnum {
			options, ok := item["options"].([]any)
			if !ok || len(options) != len(want.Options) {
				t.Errorf("%s: options = %v, want %v", want.Key, item["options"], want.Options)
			}
		}
	}

	signingKey := settingByKey(t, srv, "MOSS_SIGNING_KEY")
	if signingKey["set"] != true || signingKey["source"] != "env" {
		t.Errorf("MOSS_SIGNING_KEY = %v, want set from env", signingKey)
	}
	tmdb := settingByKey(t, srv, "MOSS_TMDB_API_KEY")
	if tmdb["set"] != false {
		t.Errorf("MOSS_TMDB_API_KEY = %v, want unset", tmdb)
	}
	concurrency := settingByKey(t, srv, "MOSS_TRANSCODE_MAX_CONCURRENT")
	if concurrency["value"] != float64(2) || concurrency["source"] != "env" {
		t.Errorf("MOSS_TRANSCODE_MAX_CONCURRENT = %v, want 2 from env", concurrency)
	}
	streams := settingByKey(t, srv, "MOSS_TRANSCODE_MAX_STREAMS")
	if streams["value"] != float64(4) || streams["source"] != "env" {
		t.Errorf("MOSS_TRANSCODE_MAX_STREAMS = %v, want 4 from env", streams)
	}
}

// TestNewLibraryFollowsScanIntervalSetting checks that a create request without
// scan_interval_s takes MOSS_LIBRARY_SCAN_INTERVAL, and that an explicit value
// still wins.
func TestNewLibraryFollowsScanIntervalSetting(t *testing.T) {
	srv, _ := newServer(t)

	create := func(root, body string) float64 {
		t.Helper()
		rec, got := do(t, srv, "POST", "/api/v1/libraries", body)
		if rec.Code != http.StatusCreated {
			t.Fatalf("create %s = %d: %s", root, rec.Code, rec.Body.String())
		}
		return got["scan_interval_s"].(float64)
	}

	if got := create("/mock/manual", `{"name":"A","kind":"movies","root_path":"/mock/manual"}`); got != 0 {
		t.Errorf("default scan_interval_s = %v, want 0 (manual)", got)
	}

	rec, _ := do(t, srv, "PATCH", "/api/v1/admin/config", `{"MOSS_LIBRARY_SCAN_INTERVAL":"1h"}`)
	if rec.Code != http.StatusOK {
		t.Fatalf("PATCH config = %d: %s", rec.Code, rec.Body.String())
	}
	if got := create("/mock/hourly", `{"name":"B","kind":"movies","root_path":"/mock/hourly"}`); got != 3600 {
		t.Errorf("scan_interval_s after 1h setting = %v, want 3600", got)
	}
	if got := create("/mock/explicit", `{"name":"C","kind":"movies","root_path":"/mock/explicit","scan_interval_s":900}`); got != 900 {
		t.Errorf("explicit scan_interval_s = %v, want 900", got)
	}
}

func TestPatchConfigStoresAndResets(t *testing.T) {
	srv, _ := newServer(t)

	rec, _ := do(t, srv, "PATCH", "/api/v1/admin/config",
		`{"MOSS_TRANSCODE_MAX_CONCURRENT":5,"MOSS_LOG_LEVEL":"debug","MOSS_PLAYBACK_LINK_TTL":"30m"}`)
	if rec.Code != http.StatusOK {
		t.Fatalf("PATCH config = %d: %s", rec.Code, rec.Body.String())
	}
	for key, want := range map[string]any{
		"MOSS_TRANSCODE_MAX_CONCURRENT": float64(5),
		"MOSS_LOG_LEVEL":                "debug",
		"MOSS_PLAYBACK_LINK_TTL":        "30m0s",
	} {
		item := settingByKey(t, srv, key)
		if item["value"] != want || item["source"] != "stored" {
			t.Errorf("%s = %v (source %v), want %v from stored", key, item["value"], item["source"], want)
		}
	}

	// A null removes the stored value and the setting falls back to its own
	// layer: the default for the transcode limit, the mock's environment for the
	// stream cap.
	rec, _ = do(t, srv, "PATCH", "/api/v1/admin/config",
		`{"MOSS_TRANSCODE_MAX_CONCURRENT":null,"MOSS_LOG_LEVEL":null,"MOSS_PLAYBACK_LINK_TTL":null}`)
	if rec.Code != http.StatusOK {
		t.Fatalf("PATCH reset = %d: %s", rec.Code, rec.Body.String())
	}
	concurrency := settingByKey(t, srv, "MOSS_TRANSCODE_MAX_CONCURRENT")
	if concurrency["value"] != float64(2) || concurrency["source"] != "env" {
		t.Errorf("reset MOSS_TRANSCODE_MAX_CONCURRENT = %v (source %v)", concurrency["value"], concurrency["source"])
	}
	logLevel := settingByKey(t, srv, "MOSS_LOG_LEVEL")
	if logLevel["value"] != "info" || logLevel["source"] != "default" {
		t.Errorf("reset MOSS_LOG_LEVEL = %v (source %v)", logLevel["value"], logLevel["source"])
	}
	ttl := settingByKey(t, srv, "MOSS_PLAYBACK_LINK_TTL")
	if ttl["value"] != "6h0m0s" || ttl["source"] != "default" {
		t.Errorf("reset MOSS_PLAYBACK_LINK_TTL = %v (source %v)", ttl["value"], ttl["source"])
	}

	rec, _ = do(t, srv, "PATCH", "/api/v1/admin/config", `{"MOSS_TRANSCODE_MAX_STREAMS":8}`)
	if rec.Code != http.StatusOK {
		t.Fatalf("PATCH streams = %d: %s", rec.Code, rec.Body.String())
	}
	if item := settingByKey(t, srv, "MOSS_TRANSCODE_MAX_STREAMS"); item["value"] != float64(8) {
		t.Errorf("MOSS_TRANSCODE_MAX_STREAMS = %v, want 8", item["value"])
	}
	do(t, srv, "PATCH", "/api/v1/admin/config", `{"MOSS_TRANSCODE_MAX_STREAMS":null}`)
	streams := settingByKey(t, srv, "MOSS_TRANSCODE_MAX_STREAMS")
	if streams["value"] != float64(4) || streams["source"] != "env" {
		t.Errorf("reset MOSS_TRANSCODE_MAX_STREAMS = %v (source %v), want 4 from env",
			streams["value"], streams["source"])
	}
}

func TestPatchConfigRejectsAndChangesNothing(t *testing.T) {
	tests := []struct {
		name   string
		body   string
		code   string
		detail string
	}{
		{"unknown key", `{"MOSS_NOPE":"x"}`, "invalid_setting", "key"},
		{"non-writable key", `{"MOSS_DATA_DIR":"/tmp"}`, "invalid_setting", "key"},
		{"empty patch", `{}`, "invalid_setting", "keys"},
		{"bad enum value", `{"MOSS_LOG_LEVEL":"loud"}`, "invalid_value", "reason"},
		{"wrong type", `{"MOSS_TRANSCODE_MAX_CONCURRENT":"two"}`, "invalid_value", "reason"},
		{"below minimum", `{"MOSS_TRANSCODE_MAX_CONCURRENT":-1}`, "invalid_value", "reason"},
		{"bad duration", `{"MOSS_PLAYBACK_LINK_TTL":"soon"}`, "invalid_value", "reason"},
		{"relative work dir", `{"MOSS_TRANSCODE_WORK_DIR":"cache"}`, "invalid_value", "reason"},
		{"empty work dir", `{"MOSS_TRANSCODE_WORK_DIR":""}`, "invalid_value", "reason"},
	}
	for _, tc := range tests {
		t.Run(tc.name, func(t *testing.T) {
			srv, _ := newServer(t)
			rec, body := do(t, srv, "PATCH", "/api/v1/admin/config", tc.body)
			if rec.Code != http.StatusBadRequest {
				t.Fatalf("PATCH %s = %d: %s", tc.body, rec.Code, rec.Body.String())
			}
			errBody, _ := body["error"].(map[string]any)
			if errBody["code"] != tc.code {
				t.Fatalf("error = %v, want code %s", body, tc.code)
			}
			details, _ := errBody["details"].(map[string]any)
			if _, ok := details[tc.detail]; !ok {
				t.Fatalf("error details = %v, want %s", details, tc.detail)
			}
		})
	}

	// One bad value rejects the whole patch.
	srv, _ := newServer(t)
	rec, _ := do(t, srv, "PATCH", "/api/v1/admin/config",
		`{"MOSS_TRANSCODE_MAX_CONCURRENT":9,"MOSS_LOG_LEVEL":"loud"}`)
	if rec.Code != http.StatusBadRequest {
		t.Fatalf("all-or-nothing PATCH = %d: %s", rec.Code, rec.Body.String())
	}
	concurrency := settingByKey(t, srv, "MOSS_TRANSCODE_MAX_CONCURRENT")
	if concurrency["value"] != float64(2) || concurrency["source"] != "env" {
		t.Errorf("rejected patch changed MOSS_TRANSCODE_MAX_CONCURRENT: %v", concurrency)
	}
}

func TestResetControlRestoresConfig(t *testing.T) {
	srv, _ := newServer(t)
	do(t, srv, "PATCH", "/api/v1/admin/config", `{"MOSS_TRANSCODE_MAX_CONCURRENT":7}`)
	if item := settingByKey(t, srv, "MOSS_TRANSCODE_MAX_CONCURRENT"); item["value"] != float64(7) {
		t.Fatalf("MOSS_TRANSCODE_MAX_CONCURRENT = %v, want 7", item["value"])
	}
	if rec, _ := do(t, srv, "POST", "/__mock/reset", ""); rec.Code != http.StatusOK {
		t.Fatalf("reset = %d: %s", rec.Code, rec.Body.String())
	}
	if item := settingByKey(t, srv, "MOSS_TRANSCODE_MAX_CONCURRENT"); item["value"] != float64(2) {
		t.Errorf("after reset MOSS_TRANSCODE_MAX_CONCURRENT = %v, want 2", item["value"])
	}
}

func TestPatchWorkDirValidatesLikeTheService(t *testing.T) {
	srv, _ := newServer(t)
	rec, _ := do(t, srv, "POST", "/api/v1/libraries",
		`{"name":"Films","kind":"movies","root_path":"/mock/films","scan_interval_s":0}`)
	if rec.Code != http.StatusCreated {
		t.Fatalf("create library = %d: %s", rec.Code, rec.Body.String())
	}

	rejected := []string{"/mock/films", "/mock/films/cache", "/mock/films/../films/cache"}
	for _, path := range rejected {
		rec, body := do(t, srv, "PATCH", "/api/v1/admin/config",
			`{"MOSS_TRANSCODE_WORK_DIR":"`+path+`"}`)
		if rec.Code != http.StatusBadRequest {
			t.Fatalf("PATCH %s = %d: %s", path, rec.Code, rec.Body.String())
		}
		errBody, _ := body["error"].(map[string]any)
		if errBody["code"] != "invalid_value" {
			t.Errorf("PATCH %s: code = %v, want invalid_value", path, errBody["code"])
		}
	}

	rec, _ = do(t, srv, "PATCH", "/api/v1/admin/config", `{"MOSS_TRANSCODE_WORK_DIR":"/mock/cache/../transcode"}`)
	if rec.Code != http.StatusOK {
		t.Fatalf("PATCH valid dir = %d: %s", rec.Code, rec.Body.String())
	}
	item := settingByKey(t, srv, "MOSS_TRANSCODE_WORK_DIR")
	if item["value"] != "/mock/transcode" || item["source"] != "stored" {
		t.Errorf("work dir = %v (source %v), want the cleaned path stored", item["value"], item["source"])
	}
	if item["restart_required"] != true {
		t.Errorf("restart_required = %v, want true", item["restart_required"])
	}

	do(t, srv, "PATCH", "/api/v1/admin/config", `{"MOSS_TRANSCODE_WORK_DIR":null}`)
	item = settingByKey(t, srv, "MOSS_TRANSCODE_WORK_DIR")
	if item["source"] != "default" || item["restart_required"] != false {
		t.Errorf("after reset: source = %v, restart_required = %v", item["source"], item["restart_required"])
	}
}
