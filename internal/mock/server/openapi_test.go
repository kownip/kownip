package server_test

import (
	"net/http"
	"net/http/httptest"
	"strings"
	"testing"
)

// signedInAs logs a fixture user in and returns the bearer token.
func signedInAs(t *testing.T, srv http.Handler, username string) string {
	t.Helper()
	rec, body := do(t, srv, "POST", "/api/v1/auth/login", `{"username":"`+username+`","password":"correct horse battery"}`)
	if rec.Code != http.StatusOK {
		t.Fatalf("login %s = %d", username, rec.Code)
	}
	token, _ := body["token"].(string)
	return token
}

func TestMockSpecDocumentsAreAdminOnly(t *testing.T) {
	srv, state := newServer(t)
	var admin, member string
	for _, u := range state.Users {
		if u.Disabled {
			continue
		}
		if u.IsAdmin && admin == "" {
			admin = u.Username
		}
		if !u.IsAdmin && member == "" {
			member = u.Username
		}
	}
	if admin == "" || member == "" {
		t.Skip("fixtures lack an admin or a member")
	}
	for _, path := range []string{"/openapi.yaml", "/openapi.json"} {
		get := func(token string) *httptest.ResponseRecorder {
			req := httptest.NewRequest(http.MethodGet, path, nil)
			if token != "" {
				req.Header.Set("Authorization", "Bearer "+token)
			}
			rec := httptest.NewRecorder()
			srv.ServeHTTP(rec, req)
			return rec
		}
		if rec := get(""); rec.Code != http.StatusUnauthorized {
			t.Errorf("anonymous %s = %d, want 401", path, rec.Code)
		}
		if rec := get(signedInAs(t, srv, member)); rec.Code != http.StatusForbidden {
			t.Errorf("member %s = %d, want 403", path, rec.Code)
		}
		if rec := get(signedInAs(t, srv, admin)); rec.Code != http.StatusOK || !strings.Contains(rec.Body.String(), "0.35.0") {
			t.Errorf("admin %s = %d, want 200 with the spec", path, rec.Code)
		}
	}
}
