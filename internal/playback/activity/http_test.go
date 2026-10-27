package activity

import (
	"encoding/json"
	"errors"
	"fmt"
	"io"
	"net/http"
	"net/http/httptest"
	"strings"
	"testing"
	"time"

	"github.com/kownip/moss/internal/platform/api"
	"github.com/kownip/moss/internal/vodengine"
)

func newTestServer(r *Recorder) *httptest.Server {
	mux := api.NewMux()
	r.Routes(mux)
	return httptest.NewServer(mux)
}

func getActivity(t *testing.T, ts *httptest.Server, query string) (int, map[string]any, string) {
	t.Helper()
	resp, err := http.Get(ts.URL + "/api/v1/activity" + query)
	if err != nil {
		t.Fatal(err)
	}
	defer resp.Body.Close()
	raw, err := io.ReadAll(resp.Body)
	if err != nil {
		t.Fatal(err)
	}
	var body map[string]any
	if err := json.Unmarshal(raw, &body); err != nil {
		t.Fatalf("response is not JSON: %v: %s", err, raw)
	}
	return resp.StatusCode, body, string(raw)
}

func TestEmptyActivityIsAnArray(t *testing.T) {
	r := New(nil, Options{Now: time.Now})
	defer r.Close()
	ts := newTestServer(r)
	defer ts.Close()

	status, body, raw := getActivity(t, ts, "")
	if status != http.StatusOK {
		t.Fatalf("status = %d, want 200", status)
	}
	items, ok := body["items"].([]any)
	if !ok || len(items) != 0 {
		t.Fatalf("items = %v, want an empty array", body["items"])
	}
	if !strings.Contains(raw, `"items":[]`) {
		t.Errorf("empty items is not []: %s", raw)
	}
	if body["dropped"] != float64(0) {
		t.Errorf("dropped = %v, want 0", body["dropped"])
	}
}

func TestActivityLimits(t *testing.T) {
	r := New(nil, Options{Now: time.Now})
	hooks := r.Hooks()
	for i := 0; i < 60; i++ {
		hooks.OnRequest(vodengine.RequestEvent{ID: fmt.Sprintf("file-%d", i), Kind: "segment", Status: 200})
	}
	if err := r.Close(); err != nil {
		t.Fatal(err)
	}
	ts := newTestServer(r)
	defer ts.Close()

	for _, tc := range []struct {
		query string
		want  int
	}{
		{"", defaultLimit},
		{"?limit=1", 1},
		{"?limit=5", 5},
		{"?limit=256", 60},
	} {
		status, body, raw := getActivity(t, ts, tc.query)
		items, ok := body["items"].([]any)
		if status != http.StatusOK || !ok {
			t.Fatalf("%q = %d %s", tc.query, status, raw)
		}
		if len(items) != tc.want {
			t.Errorf("%q returned %d items, want %d", tc.query, len(items), tc.want)
		}
		if first, _ := items[0].(map[string]any); first["file_id"] != "file-59" {
			t.Errorf("%q newest item = %v, want file-59", tc.query, items[0])
		}
	}

	for _, tc := range []struct {
		query string
		code  string
	}{
		{"?limit=0", "invalid_limit"},
		{"?limit=-1", "invalid_limit"},
		{"?limit=257", "invalid_limit"},
		{"?limit=abc", "invalid_limit"},
		{"?limit=%zz", "invalid_query_string"},
	} {
		status, body, raw := getActivity(t, ts, tc.query)
		errBody, _ := body["error"].(map[string]any)
		if status != http.StatusBadRequest || errBody["code"] != tc.code {
			t.Errorf("%q = %d %s, want 400 %s", tc.query, status, raw, tc.code)
		}
	}
}

func TestEventJSONShape(t *testing.T) {
	at := time.Date(2026, 10, 23, 12, 0, 0, 123_000_000, time.UTC)
	r := New(nil, Options{Now: func() time.Time { return at }})
	hooks := r.Hooks()
	hooks.OnRequest(vodengine.RequestEvent{
		ID:       "file-1",
		Kind:     "segment",
		Segment:  3,
		Status:   http.StatusPartialContent,
		Bytes:    1234,
		Range:    true,
		Duration: 5 * time.Millisecond,
	})
	hooks.OnLoad(vodengine.LoadEvent{
		ID:        "file-1",
		Source:    "parse",
		BytesRead: 99_000,
		Duration:  7 * time.Millisecond,
		Err:       errors.New("parse failed"),
	})
	if err := r.Close(); err != nil {
		t.Fatal(err)
	}
	ts := newTestServer(r)
	defer ts.Close()

	status, body, raw := getActivity(t, ts, "")
	if status != http.StatusOK {
		t.Fatalf("status = %d: %s", status, raw)
	}
	items, _ := body["items"].([]any)
	if len(items) != 2 {
		t.Fatalf("items = %v", items)
	}

	load, _ := items[0].(map[string]any)
	if load["type"] != "load" || load["file_id"] != "file-1" || load["source"] != "parse" ||
		load["duration_ms"] != float64(7) || load["bytes_read"] != float64(99_000) ||
		load["error"] != "parse failed" || load["time"] != "2026-10-23T12:00:00.123Z" {
		t.Errorf("load event = %v", load)
	}
	if _, has := load["kind"]; has {
		t.Errorf("load event carries request fields: %v", load)
	}

	request, _ := items[1].(map[string]any)
	if request["type"] != "request" || request["file_id"] != "file-1" || request["kind"] != "segment" ||
		request["segment"] != float64(3) || request["status"] != float64(206) ||
		request["bytes"] != float64(1234) || request["range"] != true ||
		request["duration_ms"] != float64(5) || request["time"] != "2026-10-23T12:00:00.123Z" {
		t.Errorf("request event = %v", request)
	}
	if _, has := request["error"]; has {
		t.Errorf("a successful request carries an error: %v", request)
	}
	if _, err := time.Parse(timeFormat, request["time"].(string)); err != nil {
		t.Errorf("time is not RFC3339 with milliseconds: %v", err)
	}
}

func TestTranscodeEventShape(t *testing.T) {
	at := time.Date(2026, 10, 23, 12, 0, 0, 123_000_000, time.UTC)
	r := New(nil, Options{Now: func() time.Time { return at }})
	hooks := r.Hooks()
	hooks.OnTranscode(vodengine.TranscodeEvent{
		Kind:         "start",
		ID:           "file-1",
		Stream:       "9f3a",
		RunID:        7,
		Spec:         vodengine.TranscodeSpec{VideoCodec: "h264", MaxHeight: 720, MaxBitrateBPS: 4_000_000},
		StartSegment: 1,
		Segments:     3,
		Reason:       "idle",
		Duration:     8 * time.Millisecond,
		Running:      2,
	})
	if err := r.Close(); err != nil {
		t.Fatal(err)
	}
	ts := newTestServer(r)
	defer ts.Close()

	status, body, raw := getActivity(t, ts, "")
	if status != http.StatusOK {
		t.Fatalf("status = %d: %s", status, raw)
	}
	items, _ := body["items"].([]any)
	if len(items) != 1 {
		t.Fatalf("items = %v", items)
	}
	event, _ := items[0].(map[string]any)
	want := map[string]any{
		"type": "transcode", "file_id": "file-1", "transcode_kind": "start",
		"stream": "9f3a", "run_id": float64(7), "reason": "idle",
		"start_segment": float64(1), "segments": float64(3), "running": float64(2),
		"codec": "h264", "max_height": float64(720), "max_bitrate_bps": float64(4_000_000),
		"duration_ms": float64(8), "time": "2026-10-23T12:00:00.123Z",
	}
	for key, value := range want {
		if event[key] != value {
			t.Errorf("event[%q] = %v, want %v", key, event[key], value)
		}
	}
	if _, has := event["kind"]; has {
		t.Errorf("a transcode event carries request kind: %v", event)
	}
}
