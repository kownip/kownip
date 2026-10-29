package settings

import (
	"context"
	"encoding/json"
	"errors"
	"log/slog"
	"testing"
	"time"

	"github.com/kownip/moss/internal/platform/api"
	"github.com/kownip/moss/internal/platform/config"
)

type fakeStore struct {
	values  map[string]string
	allErr  error
	applied int
}

func newFakeStore(values map[string]string) *fakeStore {
	if values == nil {
		values = map[string]string{}
	}
	return &fakeStore{values: values}
}

func (s *fakeStore) All(context.Context) (map[string]string, error) {
	if s.allErr != nil {
		return nil, s.allErr
	}
	out := make(map[string]string, len(s.values))
	for k, v := range s.values {
		out[k] = v
	}
	return out, nil
}

func (s *fakeStore) Apply(_ context.Context, set map[string]string, remove []string) error {
	s.applied++
	for k, v := range set {
		s.values[k] = v
	}
	for _, k := range remove {
		delete(s.values, k)
	}
	return nil
}

type fakeApplier struct {
	jobConcurrency int
	jobLogEntries  int
	logLevel       slog.Level
	maxStreams     int
	maxConcurrent  int
	ttl            time.Duration
	applied        []string
}

func (a *fakeApplier) SetJobConcurrency(n int) {
	a.jobConcurrency = n
	a.applied = append(a.applied, "MOSS_JOB_CONCURRENCY")
}
func (a *fakeApplier) SetJobLogEntries(n int) {
	a.jobLogEntries = n
	a.applied = append(a.applied, "MOSS_JOB_LOG_ENTRIES")
}
func (a *fakeApplier) SetLogLevel(level slog.Level) {
	a.logLevel = level
	a.applied = append(a.applied, "MOSS_LOG_LEVEL")
}
func (a *fakeApplier) SetTranscodeMaxStreams(n int) {
	a.maxStreams = n
	a.applied = append(a.applied, "MOSS_TRANSCODE_MAX_STREAMS")
}
func (a *fakeApplier) SetTranscodeMaxConcurrent(n int) {
	a.maxConcurrent = n
	a.applied = append(a.applied, "MOSS_TRANSCODE_MAX_CONCURRENT")
}
func (a *fakeApplier) SetPlaybackLinkTTL(ttl time.Duration) {
	a.ttl = ttl
	a.applied = append(a.applied, "MOSS_PLAYBACK_LINK_TTL")
}

func testConfig() config.Config {
	return config.Config{
		HTTPAddr:        "127.0.0.1:8080",
		DataDir:         "data",
		DBDriver:        "sqlite",
		DBDSN:           "data/moss.db",
		LogLevel:        "info",
		JobConcurrency:  2,
		JobLogEntries:   500,
		PlaybackLinkTTL: 6 * time.Hour,
	}
}

func rawJSON(t *testing.T, v any) json.RawMessage {
	t.Helper()
	raw, err := json.Marshal(v)
	if err != nil {
		t.Fatal(err)
	}
	return raw
}

func wantAPIError(t *testing.T, err error, status int, code string) *api.Error {
	t.Helper()
	var apiErr *api.Error
	if !errors.As(err, &apiErr) {
		t.Fatalf("error = %v, want *api.Error", err)
	}
	if apiErr.Status != status || apiErr.Code != code {
		t.Fatalf("error = %d %s, want %d %s", apiErr.Status, apiErr.Code, status, code)
	}
	return apiErr
}

func TestPatchAppliesEveryWritableKey(t *testing.T) {
	store := newFakeStore(nil)
	applier := &fakeApplier{}
	svc := NewService(testConfig(), store, applier, Options{})

	resolved, err := svc.Patch(context.Background(), map[string]json.RawMessage{
		"MOSS_JOB_CONCURRENCY":          rawJSON(t, 3),
		"MOSS_JOB_LOG_ENTRIES":          rawJSON(t, 100),
		"MOSS_LOG_LEVEL":                rawJSON(t, "debug"),
		"MOSS_TRANSCODE_MAX_STREAMS":    rawJSON(t, 4),
		"MOSS_TRANSCODE_MAX_CONCURRENT": rawJSON(t, 5),
		"MOSS_PLAYBACK_LINK_TTL":        rawJSON(t, "30m"),
	})
	if err != nil {
		t.Fatal(err)
	}

	if applier.jobConcurrency != 3 || applier.jobLogEntries != 100 {
		t.Errorf("job apply = %+v", applier)
	}
	if applier.logLevel != slog.LevelDebug {
		t.Errorf("log level = %v, want debug", applier.logLevel)
	}
	if applier.maxStreams != 4 || applier.maxConcurrent != 5 {
		t.Errorf("transcode apply = %+v", applier)
	}
	if applier.ttl != 30*time.Minute {
		t.Errorf("ttl = %v, want 30m", applier.ttl)
	}
	if len(applier.applied) != 6 {
		t.Errorf("applied %v, want all six keys", applier.applied)
	}

	for _, r := range resolved {
		switch r.Key {
		case "MOSS_JOB_CONCURRENCY":
			if r.Source != config.SourceStored || r.Value.Integer != 3 {
				t.Errorf("concurrency = %+v", r)
			}
		case "MOSS_PLAYBACK_LINK_TTL":
			if r.Source != config.SourceStored || r.Value.String != "30m0s" {
				t.Errorf("ttl = %+v", r)
			}
		}
	}
}

func TestPatchNullResetsToEnvOrDefault(t *testing.T) {
	store := newFakeStore(map[string]string{"MOSS_LOG_LEVEL": "debug"})
	applier := &fakeApplier{}
	svc := NewService(testConfig(), store, applier, Options{})

	resolved, err := svc.Patch(context.Background(), map[string]json.RawMessage{
		"MOSS_LOG_LEVEL": json.RawMessage("null"),
	})
	if err != nil {
		t.Fatal(err)
	}
	if _, ok := store.values["MOSS_LOG_LEVEL"]; ok {
		t.Error("reset left the stored value behind")
	}
	if applier.logLevel != slog.LevelInfo {
		t.Errorf("applied level = %v, want info", applier.logLevel)
	}
	for _, r := range resolved {
		if r.Key == "MOSS_LOG_LEVEL" && (r.Source != config.SourceDefault || r.Value.String != "info") {
			t.Errorf("log level = %+v, want default info", r)
		}
	}
}

func TestPatchRejectsUnknownAndReadOnlyKeys(t *testing.T) {
	for _, key := range []string{"MOSS_BOGUS", "MOSS_FFMPEG_PATH", "MOSS_SIGNING_KEY"} {
		t.Run(key, func(t *testing.T) {
			store := newFakeStore(nil)
			applier := &fakeApplier{}
			svc := NewService(testConfig(), store, applier, Options{})

			_, err := svc.Patch(context.Background(), map[string]json.RawMessage{
				key: rawJSON(t, "x"),
			})
			apiErr := wantAPIError(t, err, 400, "invalid_setting")
			details, _ := apiErr.Details.(map[string]any)
			if details["key"] != key {
				t.Errorf("details = %v, want key %s", apiErr.Details, key)
			}
			if store.applied != 0 || len(applier.applied) != 0 {
				t.Error("a rejected patch changed something")
			}
		})
	}
}

func TestPatchRejectsBadValues(t *testing.T) {
	tests := []struct {
		name string
		key  string
		raw  json.RawMessage
	}{
		{name: "concurrency zero", key: "MOSS_JOB_CONCURRENCY", raw: rawJSONNoT(0)},
		{name: "concurrency string", key: "MOSS_JOB_CONCURRENCY", raw: rawJSONNoT("three")},
		{name: "log level", key: "MOSS_LOG_LEVEL", raw: rawJSONNoT("verbose")},
		{name: "duration", key: "MOSS_PLAYBACK_LINK_TTL", raw: rawJSONNoT("long")},
		{name: "streams negative", key: "MOSS_TRANSCODE_MAX_STREAMS", raw: rawJSONNoT(-1)},
		{name: "streams float", key: "MOSS_TRANSCODE_MAX_STREAMS", raw: rawJSONNoT(1.5)},
	}
	for _, tt := range tests {
		t.Run(tt.name, func(t *testing.T) {
			store := newFakeStore(nil)
			svc := NewService(testConfig(), store, nil, Options{})
			_, err := svc.Patch(context.Background(), map[string]json.RawMessage{tt.key: tt.raw})
			apiErr := wantAPIError(t, err, 400, "invalid_value")
			details, _ := apiErr.Details.(map[string]any)
			if details["key"] != tt.key || details["reason"] == "" {
				t.Errorf("details = %v", apiErr.Details)
			}
			if store.applied != 0 {
				t.Error("a rejected value reached the store")
			}
		})
	}
}

func TestPatchIsAllOrNothing(t *testing.T) {
	store := newFakeStore(map[string]string{"MOSS_JOB_CONCURRENCY": "2"})
	applier := &fakeApplier{}
	svc := NewService(testConfig(), store, applier, Options{})

	_, err := svc.Patch(context.Background(), map[string]json.RawMessage{
		"MOSS_JOB_CONCURRENCY": rawJSON(t, 5),
		"MOSS_LOG_LEVEL":       rawJSON(t, "verbose"),
	})
	wantAPIError(t, err, 400, "invalid_value")
	if store.values["MOSS_JOB_CONCURRENCY"] != "2" {
		t.Errorf("valid part of a rejected patch was stored: %v", store.values)
	}
	if len(applier.applied) != 0 {
		t.Errorf("valid part of a rejected patch was applied: %v", applier.applied)
	}
}

func TestPatchRejectsEmptyObject(t *testing.T) {
	svc := NewService(testConfig(), newFakeStore(nil), nil, Options{})
	_, err := svc.Patch(context.Background(), map[string]json.RawMessage{})
	wantAPIError(t, err, 400, "invalid_setting")
}

// rawJSONNoT marshals a value that the test already knows is JSON-safe.
func rawJSONNoT(v any) json.RawMessage {
	raw, err := json.Marshal(v)
	if err != nil {
		panic(err)
	}
	return raw
}
