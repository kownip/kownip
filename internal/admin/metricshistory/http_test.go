package metricshistory

import (
	"encoding/json"
	"net/http"
	"net/http/httptest"
	"net/url"
	"testing"
	"time"

	"github.com/kownip/moss/internal/platform/api"
)

func TestParseQueryClampsAndRounds(t *testing.T) {
	tests := []struct {
		name   string
		query  string
		window time.Duration
		step   time.Duration
	}{
		{"defaults", "", time.Hour, 10 * time.Second},
		{"window above retention is cut", "window=48h", 24 * time.Hour, 10 * time.Second},
		{"window below step is raised", "window=5s&step=10s", 10 * time.Second, 10 * time.Second},
		{"window rounds down to whole steps", "window=95s&step=1m", time.Minute, time.Minute},
		{"coarse step keeps a whole window", "window=1h30m&step=5m", 90 * time.Minute, 5 * time.Minute},
		{"step alone", "step=30s", time.Hour, 30 * time.Second},
		{"step spelled as seconds", "step=60s", time.Hour, time.Minute},
	}
	for _, tt := range tests {
		t.Run(tt.name, func(t *testing.T) {
			values, err := url.ParseQuery(tt.query)
			if err != nil {
				t.Fatal(err)
			}
			got, err := ParseQuery(values)
			if err != nil {
				t.Fatalf("ParseQuery(%q): %v", tt.query, err)
			}
			if got.Window != tt.window || got.Step != tt.step {
				t.Errorf("ParseQuery(%q) = %+v, want window %v step %v", tt.query, got, tt.window, tt.step)
			}
		})
	}
}

func TestParseQueryRejectsBadValues(t *testing.T) {
	tests := []struct {
		name  string
		query string
		code  string
	}{
		{"step not offered", "step=20s", "invalid_step"},
		{"step too coarse", "step=1h", "invalid_step"},
		{"step not a duration", "step=fast", "invalid_step"},
		{"window not a duration", "window=abc", "invalid_window"},
		{"window zero", "window=0", "invalid_window"},
		{"window negative", "window=-1h", "invalid_window"},
	}
	for _, tt := range tests {
		t.Run(tt.name, func(t *testing.T) {
			values, _ := url.ParseQuery(tt.query)
			_, err := ParseQuery(values)
			apiErr, ok := err.(*api.Error)
			if !ok || apiErr.Status != http.StatusBadRequest || apiErr.Code != tt.code {
				t.Fatalf("ParseQuery(%q) = %v, want 400 %s", tt.query, err, tt.code)
			}
		})
	}
}

func newTestHandler(now time.Time) (*Handler, *Ring) {
	ring := NewRing()
	h := New(ring, nil)
	h.now = func() time.Time { return now }
	return h, ring
}

func serve(t *testing.T, h *Handler, target string) *httptest.ResponseRecorder {
	t.Helper()
	mux := api.NewMux()
	h.Routes(mux)
	rec := httptest.NewRecorder()
	mux.ServeHTTP(rec, httptest.NewRequest(http.MethodGet, target, nil))
	return rec
}

func TestHandlerServesSamplesWithNullGapAndOmittedOptionals(t *testing.T) {
	now := time.Date(2026, 10, 29, 12, 0, 0, 0, time.UTC).Truncate(Interval).Add(Interval)
	h, ring := newTestHandler(now)

	host := 40.0
	streams := 2
	// Six slots end at now. The third is missing; the last has host and streams.
	for i := 0; i < 6; i++ {
		when := now.Add(time.Duration(i-5) * Interval)
		if i == 2 {
			continue
		}
		s := Sample{Time: when, ProcessPct: float64(i), OutBytesPerS: 100}
		if i == 5 {
			s.HostPct = &host
			s.Streams = &streams
		}
		ring.Put(s)
	}

	rec := serve(t, h, "/api/v1/admin/metrics?window=1m")
	if rec.Code != http.StatusOK {
		t.Fatalf("status = %d, body %s", rec.Code, rec.Body.String())
	}

	var body struct {
		WindowS int64             `json:"window_s"`
		StepS   int64             `json:"step_s"`
		Samples []json.RawMessage `json:"samples"`
	}
	if err := json.Unmarshal(rec.Body.Bytes(), &body); err != nil {
		t.Fatalf("decode: %v", err)
	}
	if body.WindowS != 60 || body.StepS != 10 {
		t.Errorf("window_s %d step_s %d, want 60 and 10", body.WindowS, body.StepS)
	}
	if len(body.Samples) != 6 {
		t.Fatalf("samples = %d, want 6", len(body.Samples))
	}
	if string(body.Samples[2]) != "null" {
		t.Errorf("gap element = %s, want null", body.Samples[2])
	}

	var first map[string]any
	if err := json.Unmarshal(body.Samples[0], &first); err != nil {
		t.Fatalf("decode sample: %v", err)
	}
	cpu := first["cpu"].(map[string]any)
	if _, ok := cpu["host_pct"]; ok {
		t.Errorf("host_pct present without a reading: %v", cpu)
	}
	if _, ok := first["streams"]; ok {
		t.Errorf("streams present without a count: %v", first)
	}

	var last map[string]any
	if err := json.Unmarshal(body.Samples[5], &last); err != nil {
		t.Fatalf("decode last sample: %v", err)
	}
	if got := last["cpu"].(map[string]any)["host_pct"]; got != 40.0 {
		t.Errorf("last host_pct = %v, want 40", got)
	}
	if got := last["streams"]; got != 2.0 {
		t.Errorf("last streams = %v, want 2", got)
	}
}

func TestHandlerEmptyHistoryIsAllNulls(t *testing.T) {
	h, _ := newTestHandler(time.Date(2026, 10, 29, 12, 0, 0, 0, time.UTC))
	rec := serve(t, h, "/api/v1/admin/metrics?window=30s")
	if rec.Code != http.StatusOK {
		t.Fatalf("status = %d", rec.Code)
	}
	var body struct {
		Samples []any `json:"samples"`
	}
	if err := json.Unmarshal(rec.Body.Bytes(), &body); err != nil {
		t.Fatal(err)
	}
	if body.Samples == nil || len(body.Samples) != 3 {
		t.Fatalf("samples = %v, want three nulls", body.Samples)
	}
	for i, s := range body.Samples {
		if s != nil {
			t.Errorf("sample %d = %v, want null", i, s)
		}
	}
}

func TestHandlerBadStepIsAnAPIError(t *testing.T) {
	h, _ := newTestHandler(time.Now())
	rec := serve(t, h, "/api/v1/admin/metrics?step=7s")
	if rec.Code != http.StatusBadRequest {
		t.Fatalf("status = %d, want 400", rec.Code)
	}
	var body struct {
		Error struct {
			Code string `json:"code"`
		} `json:"error"`
	}
	if err := json.Unmarshal(rec.Body.Bytes(), &body); err != nil {
		t.Fatal(err)
	}
	if body.Error.Code != "invalid_step" {
		t.Errorf("code = %q, want invalid_step", body.Error.Code)
	}
}
