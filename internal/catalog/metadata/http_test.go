package metadata

import (
	"encoding/json"
	"net/http"
	"net/http/httptest"
	"testing"

	"github.com/kownip/moss/internal/platform/api"
)

func TestStartMetadataRefreshResponseIncludesCreatedAt(t *testing.T) {
	f := newManagerFixture(t, nil, 1)
	mux := api.NewMux()
	f.m.Routes(mux)

	rec := httptest.NewRecorder()
	req := httptest.NewRequest(http.MethodPost, "/api/v1/libraries/lib1/metadata/refresh", nil)
	mux.ServeHTTP(rec, req)
	if rec.Code != http.StatusAccepted {
		t.Fatalf("status = %d, want 202: %s", rec.Code, rec.Body)
	}

	var body map[string]any
	if err := json.Unmarshal(rec.Body.Bytes(), &body); err != nil {
		t.Fatal(err)
	}
	if body["created_at"] == nil || body["created_at"] == "" {
		t.Errorf("202 body has no created_at: %s", rec.Body)
	}
	if _, ok := body["started_at"]; !ok {
		t.Errorf("202 body has no started_at for an immediately started refresh: %s", rec.Body)
	}
}
