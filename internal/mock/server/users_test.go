package server_test

import (
	"encoding/json"
	"net/http"
	"net/http/httptest"
	"testing"
)

func asUser(t *testing.T, srv http.Handler, token, method, path string) (*httptest.ResponseRecorder, map[string]any) {
	t.Helper()
	req := httptest.NewRequest(method, path, nil)
	req.Header.Set("Authorization", "Bearer "+token)
	rec := httptest.NewRecorder()
	srv.ServeHTTP(rec, req)
	var decoded map[string]any
	if rec.Body.Len() > 0 {
		_ = json.Unmarshal(rec.Body.Bytes(), &decoded)
	}
	return rec, decoded
}

func login(t *testing.T, srv http.Handler, username string) string {
	t.Helper()
	rec, body := do(t, srv, "POST", "/api/v1/auth/login", `{"username":"`+username+`","password":"correct horse battery"}`)
	if rec.Code != http.StatusOK {
		t.Fatalf("login %s = %d: %s", username, rec.Code, rec.Body.String())
	}
	return body["token"].(string)
}

func TestMockSeededUsers(t *testing.T) {
	srv, _ := newServer(t)
	rec, body := do(t, srv, "GET", "/api/v1/admin/users", "")
	if rec.Code != http.StatusOK {
		t.Fatalf("list users = %d", rec.Code)
	}
	if items, _ := body["items"].([]any); len(items) != 5 {
		t.Fatalf("seeded users = %d, want 5", len(items))
	}
	rec, body = do(t, srv, "GET", "/api/v1/admin/roles", "")
	if items, _ := body["items"].([]any); rec.Code != http.StatusOK || len(items) != 2 {
		t.Fatalf("roles = %d %v", rec.Code, body)
	}
}

func TestMockLoginFollowsFixtureUsers(t *testing.T) {
	srv, _ := newServer(t)
	for _, name := range []string{"nobody", "dave"} {
		rec, _ := do(t, srv, "POST", "/api/v1/auth/login", `{"username":"`+name+`","password":"correct horse battery"}`)
		if rec.Code != http.StatusUnauthorized {
			t.Errorf("login %s = %d, want 401", name, rec.Code)
		}
	}
	token := login(t, srv, "bob")
	rec, body := asUser(t, srv, token, "GET", "/api/v1/auth/me")
	if rec.Code != http.StatusOK || body["username"] != "bob" {
		t.Fatalf("me = %d %v", rec.Code, body)
	}
}

func TestMockViewerSeesOnlyGrantedLibraries(t *testing.T) {
	srv, state := newServer(t)
	all := len(state.Libraries)
	_, body := asUser(t, srv, "mock-token", "GET", "/api/v1/libraries")
	if items, _ := body["items"].([]any); len(items) != all {
		t.Fatalf("alice sees %d libraries, want %d", len(items), all)
	}
	_, body = asUser(t, srv, login(t, srv, "carol"), "GET", "/api/v1/libraries")
	items, _ := body["items"].([]any)
	if len(items) != 1 {
		t.Fatalf("carol sees %d libraries, want 1", len(items))
	}
	visible := items[0].(map[string]any)["id"]
	for _, lib := range state.Libraries {
		rec, _ := asUser(t, srv, login(t, srv, "carol"), "GET", "/api/v1/libraries/"+lib.ID)
		want := http.StatusNotFound
		if lib.ID == visible {
			want = http.StatusOK
		}
		if rec.Code != want {
			t.Errorf("carol GET library %s = %d, want %d", lib.ID, rec.Code, want)
		}
	}
}

func TestMockUserWritesAndLastAdmin(t *testing.T) {
	srv, _ := newServer(t)
	rec, body := do(t, srv, "POST", "/api/v1/admin/users", `{"username":"frank","password":"correct horse battery"}`)
	if rec.Code != http.StatusCreated {
		t.Fatalf("create = %d: %s", rec.Code, rec.Body.String())
	}
	id := body["id"].(string)
	if rec, _ = do(t, srv, "POST", "/api/v1/admin/users", `{"username":"frank","password":"correct horse battery"}`); rec.Code != http.StatusConflict {
		t.Errorf("duplicate = %d, want 409", rec.Code)
	}
	if rec, body = do(t, srv, "PATCH", "/api/v1/admin/users/"+id, `{"disabled":true}`); rec.Code != http.StatusOK || body["disabled"] != true {
		t.Errorf("patch = %d %v", rec.Code, body)
	}
	rec, body = do(t, srv, "PATCH", "/api/v1/admin/users/mock-user", `{"is_admin":false}`)
	errBody, _ := body["error"].(map[string]any)
	if rec.Code != http.StatusConflict || errBody["code"] != "last_admin" {
		t.Errorf("demote last admin = %d %v", rec.Code, body)
	}
}
