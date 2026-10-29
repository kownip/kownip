package server_test

import (
	"net/http"
	"net/http/httptest"
	"strings"
	"testing"
)

func TestMockLogin(t *testing.T) {
	srv, _ := newServer(t)
	rec, body := do(t, srv, "POST", "/api/v1/auth/login", `{"username":"alice","password":"correct horse battery"}`)
	if rec.Code != http.StatusOK {
		t.Fatalf("login = %d: %s", rec.Code, rec.Body.String())
	}
	if token, _ := body["token"].(string); token == "" {
		t.Fatalf("login has no token: %v", body)
	}
	cookie := findCookie(t, rec, "moss_session")
	if cookie == nil || cookie.Value == "" || !cookie.HttpOnly || cookie.SameSite != http.SameSiteLaxMode {
		t.Errorf("session cookie = %+v", cookie)
	}
}

func TestMockLoginRejectsEmptyPassword(t *testing.T) {
	srv, _ := newServer(t)
	rec, body := do(t, srv, "POST", "/api/v1/auth/login", `{"username":"alice","password":""}`)
	if rec.Code != http.StatusUnauthorized {
		t.Fatalf("login = %d, want 401", rec.Code)
	}
	errBody, _ := body["error"].(map[string]any)
	if errBody["code"] != "invalid_credentials" {
		t.Errorf("error = %v", body)
	}
}

func TestMockMe(t *testing.T) {
	srv, _ := newServer(t)
	rec, body := do(t, srv, "GET", "/api/v1/auth/me", "")
	if rec.Code != http.StatusUnauthorized {
		t.Fatalf("me without credentials = %d, want 401", rec.Code)
	}
	errBody, _ := body["error"].(map[string]any)
	if errBody["code"] != "unauthenticated" {
		t.Errorf("error = %v", body)
	}

	req := httptest.NewRequest("GET", "/api/v1/auth/me", nil)
	req.Header.Set("Authorization", "Bearer mock-token")
	rec = httptest.NewRecorder()
	srv.ServeHTTP(rec, req)
	if rec.Code != http.StatusOK {
		t.Fatalf("me with bearer = %d: %s", rec.Code, rec.Body.String())
	}
	if !strings.Contains(rec.Body.String(), `"username":"alice"`) {
		t.Errorf("me = %s", rec.Body.String())
	}
}

func TestMockLogout(t *testing.T) {
	srv, _ := newServer(t)
	rec, _ := do(t, srv, "POST", "/api/v1/auth/logout", "")
	if rec.Code != http.StatusNoContent {
		t.Fatalf("logout = %d, want 204", rec.Code)
	}
	cookie := findCookie(t, rec, "moss_session")
	if cookie == nil || cookie.MaxAge >= 0 {
		t.Errorf("logout cookie = %+v, want a cleared one", cookie)
	}
}

// findCookie returns the named cookie of a Set-Cookie header, if any.
func findCookie(t *testing.T, rec *httptest.ResponseRecorder, name string) *http.Cookie {
	t.Helper()
	for _, cookie := range rec.Result().Cookies() {
		if cookie.Name == name {
			return cookie
		}
	}
	return nil
}

func TestMockSetupNotNeededWithUsers(t *testing.T) {
	srv, _ := newServer(t)
	_, body := do(t, srv, "GET", "/api/v1/auth/setup", "")
	if body["needs_setup"] != false {
		t.Errorf("setup state = %v, want needs_setup false", body)
	}
	rec, _ := do(t, srv, "POST", "/api/v1/auth/setup",
		`{"setup_code":"mock-setup","username":"root","display_name":"Root","password":"correct horse battery"}`)
	if rec.Code != http.StatusConflict {
		t.Errorf("setup with users = %d, want 409", rec.Code)
	}
}

func TestMockSetup(t *testing.T) {
	srv, _ := newServer(t)
	if err := srv.SetScenario("first-run"); err != nil {
		t.Fatal(err)
	}
	rec, body := do(t, srv, "GET", "/api/v1/auth/setup", "")
	if rec.Code != http.StatusOK || body["needs_setup"] != true {
		t.Fatalf("setup state = %d %v", rec.Code, body)
	}
	rec, body = do(t, srv, "POST", "/api/v1/auth/setup", `{"setup_code":"wrong","username":"root","password":"x"}`)
	if rec.Code != http.StatusForbidden {
		t.Fatalf("wrong code = %d", rec.Code)
	}
	if errBody, _ := body["error"].(map[string]any); errBody["code"] != "invalid_setup_code" {
		t.Errorf("error = %v", body)
	}
	rec, body = do(t, srv, "POST", "/api/v1/auth/setup",
		`{"setup_code":"mock-setup","username":"root","display_name":"Root","password":"correct horse battery"}`)
	if rec.Code != http.StatusOK || body["token"] != "mock-token" {
		t.Fatalf("setup = %d %v", rec.Code, body)
	}
	if _, body = do(t, srv, "GET", "/api/v1/auth/setup", ""); body["needs_setup"] != false {
		t.Errorf("setup state after setup = %v", body)
	}
}
