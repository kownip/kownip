package server

import (
	"net/http"
	"strings"
	"testing"
)

func TestUserAdminEndpoints(t *testing.T) {
	e := newEnv(t, &fakeEngine{})

	status, body, _ := e.call("POST", "/api/v1/admin/users", obj{
		"username": "bob", "display_name": "Bob", "password": "correct horse battery",
	})
	if status != http.StatusCreated || str(body, "username") != "bob" {
		t.Fatalf("create = %d %v", status, body)
	}
	if _, leaked := body["password"]; leaked || strings.Contains(body["id"].(string), "$") {
		t.Fatalf("response leaks credentials: %v", body)
	}
	id := str(body, "id")

	if status, body, _ := e.call("POST", "/api/v1/admin/users", obj{
		"username": "bob", "password": "correct horse battery",
	}); status != http.StatusConflict || str(body, "error", "code") != "username_taken" {
		t.Fatalf("duplicate = %d %v", status, body)
	}
	status, body, _ = e.call("POST", "/api/v1/admin/users", obj{"username": "Bad Name", "password": "correct horse battery"})
	if status != http.StatusBadRequest || str(body, "error", "code") != "invalid_user" || str(body, "error", "details", "field") != "username" {
		t.Fatalf("bad username = %d %v", status, body)
	}

	status, body, _ = e.call("PATCH", "/api/v1/admin/users/"+id, obj{"display_name": "Robert", "is_admin": true})
	if status != http.StatusOK || str(body, "display_name") != "Robert" || body["is_admin"] != true {
		t.Fatalf("patch = %d %v", status, body)
	}
	if status, _, _ := e.call("GET", "/api/v1/admin/users/nope", nil); status != http.StatusNotFound {
		t.Fatalf("missing = %d", status)
	}

	// Pagination: admin, bob.
	status, body, _ = e.call("GET", "/api/v1/admin/users?limit=1", nil)
	items, _ := body["items"].([]any)
	cursor := str(body, "next_cursor")
	if status != http.StatusOK || len(items) != 1 || cursor == "" {
		t.Fatalf("page 1 = %d %v", status, body)
	}
	status, body, _ = e.call("GET", "/api/v1/admin/users?limit=1&cursor="+cursor, nil)
	items, _ = body["items"].([]any)
	if status != http.StatusOK || len(items) != 1 || items[0].(map[string]any)["username"] != "bob" {
		t.Fatalf("page 2 = %d %v", status, body)
	}
	if status, _, _ := e.call("GET", "/api/v1/admin/users?cursor=!!", nil); status != http.StatusBadRequest {
		t.Fatalf("bad cursor = %d", status)
	}
}

func TestUserAdminIsAdminOnly(t *testing.T) {
	e := newEnv(t, &fakeEngine{})
	plain := e.signIn("plain", false)
	status, body, _ := e.callWith(plain, "GET", "/api/v1/admin/users", nil)
	if status != http.StatusForbidden || str(body, "error", "code") != "forbidden" {
		t.Fatalf("non-admin = %d %v", status, body)
	}
	if status, _, _ := e.callWith("", "GET", "/api/v1/admin/users", nil); status != http.StatusUnauthorized {
		t.Fatalf("anonymous = %d", status)
	}
}

func TestLastAdminAndSessionRevocation(t *testing.T) {
	e := newEnv(t, &fakeEngine{})
	var adminID string
	_, list, _ := e.call("GET", "/api/v1/admin/users", nil)
	adminID = str(list["items"].([]any)[0].(map[string]any), "id")

	for _, patch := range []obj{{"is_admin": false}, {"disabled": true}} {
		status, body, _ := e.call("PATCH", "/api/v1/admin/users/"+adminID, patch)
		if status != http.StatusConflict || str(body, "error", "code") != "last_admin" {
			t.Fatalf("patch %v = %d %v", patch, status, body)
		}
	}

	victim := e.signIn("victim", false)
	_, body, _ := e.call("GET", "/api/v1/admin/users?limit=200", nil)
	var victimID string
	for _, it := range body["items"].([]any) {
		if m := it.(map[string]any); m["username"] == "victim" {
			victimID = m["id"].(string)
		}
	}
	if status, _, _ := e.callWith(victim, "GET", "/api/v1/auth/me", nil); status != http.StatusOK {
		t.Fatalf("victim me = %d", status)
	}
	if status, _, _ := e.call("PATCH", "/api/v1/admin/users/"+victimID, obj{"disabled": true}); status != http.StatusOK {
		t.Fatalf("disable = %d", status)
	}
	if status, _, _ := e.callWith(victim, "GET", "/api/v1/auth/me", nil); status != http.StatusUnauthorized {
		t.Fatalf("disabled user still signed in: %d", status)
	}
}

func TestSelfServicePasswordChange(t *testing.T) {
	e := newEnv(t, &fakeEngine{})
	current := e.signIn("carol", false)
	other := e.signIn2("carol")

	status, body, _ := e.callWith(current, "POST", "/api/v1/auth/password", obj{
		"current_password": "wrong password here", "new_password": "a fresh long password",
	})
	if status != http.StatusUnauthorized || str(body, "error", "code") != "invalid_credentials" {
		t.Fatalf("wrong current = %d %v", status, body)
	}
	if status, _, _ := e.callWith(current, "POST", "/api/v1/auth/password", obj{
		"current_password": "correct horse battery", "new_password": "short",
	}); status != http.StatusBadRequest {
		t.Fatalf("short new = %d", status)
	}
	if status, _, _ := e.callWith(current, "POST", "/api/v1/auth/password", obj{
		"current_password": "correct horse battery", "new_password": "a fresh long password",
	}); status != http.StatusNoContent {
		t.Fatalf("change = %d", status)
	}
	if status, _, _ := e.callWith(current, "GET", "/api/v1/auth/me", nil); status != http.StatusOK {
		t.Fatalf("current session after change = %d", status)
	}
	if status, _, _ := e.callWith(other, "GET", "/api/v1/auth/me", nil); status != http.StatusUnauthorized {
		t.Fatalf("other session after change = %d", status)
	}
	if status, _, _ := e.callWith("", "POST", "/api/v1/auth/password", obj{}); status != http.StatusUnauthorized {
		t.Fatalf("anonymous change = %d", status)
	}
}
