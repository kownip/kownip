package server_test

import (
	"net/http"
	"testing"
)

func TestMockPreferencesSaveReadClear(t *testing.T) {
	srv, _ := newServer(t)
	const path = "/api/v1/me/preferences/subtitle-style"

	if rec, _ := do(t, srv, "GET", path, ""); rec.Code != http.StatusNotFound {
		t.Fatalf("GET before save = %d", rec.Code)
	}
	rec, body := do(t, srv, "PUT", path, `{"value":{"version":1,"preset":"cinema"}}`)
	if rec.Code != http.StatusOK || body["key"] != "subtitle-style" {
		t.Fatalf("PUT = %d %s", rec.Code, rec.Body.String())
	}
	if rec, body := do(t, srv, "GET", path, ""); rec.Code != http.StatusOK || body["value"] == nil {
		t.Fatalf("GET after save = %d %s", rec.Code, rec.Body.String())
	}
	if rec, _ := do(t, srv, "PUT", path, `{"value":{"preset":"cinema"}}`); rec.Code != http.StatusBadRequest {
		t.Errorf("PUT without a version = %d, want 400", rec.Code)
	}
	if rec, _ := do(t, srv, "GET", "/api/v1/me/preferences/nope", ""); rec.Code != http.StatusNotFound {
		t.Errorf("unknown key = %d, want 404", rec.Code)
	}
	if rec, _ := do(t, srv, "DELETE", path, ""); rec.Code != http.StatusNoContent {
		t.Errorf("DELETE = %d", rec.Code)
	}
	if rec, _ := do(t, srv, "GET", path, ""); rec.Code != http.StatusNotFound {
		t.Errorf("GET after DELETE = %d", rec.Code)
	}
}
