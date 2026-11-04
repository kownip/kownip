package server

import (
	"context"
	"net/http"
	"testing"
)

// userItem finds username in the admin user list.
func userItem(t *testing.T, e *env, username string) obj {
	t.Helper()
	_, body, _ := e.call("GET", "/api/v1/admin/users?limit=200", nil)
	for _, item := range body["items"].([]any) {
		if m := item.(map[string]any); m["username"] == username {
			return m
		}
	}
	t.Fatalf("user %s not in list", username)
	return nil
}

func TestUserAdminSummaries(t *testing.T) {
	e := newEnv(t, &fakeEngine{})
	lib, _ := e.newLibrary("a.mkv")
	e.signIn("carol", false)
	// erin exists but has never signed in, so no session and no last_seen_at.
	if _, err := e.app.Users.Create(context.Background(), "erin", "", "correct horse battery", false); err != nil {
		t.Fatal(err)
	}
	carol, erin := e.userID("carol"), e.userID("erin")
	role := e.newRole("kids")
	e.call("PUT", "/api/v1/admin/users/"+carol+"/roles", obj{"role_ids": []string{role}})
	e.call("PUT", "/api/v1/admin/libraries/"+lib+"/access", obj{"role_ids": []string{role}, "user_ids": []string{erin}})

	carolItem := userItem(t, e, "carol")
	if carolItem["last_seen_at"] == nil {
		t.Errorf("carol signed in but last_seen_at is null: %v", carolItem)
	}
	if got := strs(carolItem, "role_ids"); len(got) != 1 || got[0] != role {
		t.Errorf("carol role_ids = %v", got)
	}
	if got := strs(carolItem, "library_ids"); len(got) != 0 {
		t.Errorf("carol library_ids = %v, want none: the library reaches her through the role", got)
	}

	erinItem := userItem(t, e, "erin")
	if erinItem["last_seen_at"] != nil {
		t.Errorf("erin never signed in but last_seen_at = %v", erinItem["last_seen_at"])
	}
	if got := strs(erinItem, "role_ids"); len(got) != 0 {
		t.Errorf("erin role_ids = %v, want []", got)
	}
	if got := strs(erinItem, "library_ids"); len(got) != 1 || got[0] != lib {
		t.Errorf("erin library_ids = %v, want the direct grant", got)
	}

	// The single-user read carries the same summary.
	_, body, _ := e.call("GET", "/api/v1/admin/users/"+erin, nil)
	if got := strs(body, "library_ids"); len(got) != 1 {
		t.Errorf("get erin library_ids = %v", got)
	}
}

func TestRoleSummaries(t *testing.T) {
	e := newEnv(t, &fakeEngine{})
	lib, _ := e.newLibrary("a.mkv")
	e.signIn("carol", false)
	e.signIn("dave", false)
	role := e.newRole("kids")
	e.call("PUT", "/api/v1/admin/users/"+e.userID("carol")+"/roles", obj{"role_ids": []string{role}})
	e.call("PUT", "/api/v1/admin/users/"+e.userID("dave")+"/roles", obj{"role_ids": []string{role}})
	e.call("PUT", "/api/v1/admin/libraries/"+lib+"/access", obj{"role_ids": []string{role}, "user_ids": []string{}})

	_, body, _ := e.call("GET", "/api/v1/admin/roles", nil)
	var found obj
	for _, item := range body["items"].([]any) {
		if m := item.(map[string]any); m["id"] == role {
			found = m
		}
	}
	if found == nil {
		t.Fatalf("role not listed: %v", body)
	}
	if n, _ := found["member_count"].(float64); n != 2 {
		t.Errorf("member_count = %v, want 2", found["member_count"])
	}
	if got := strs(found, "library_ids"); len(got) != 1 || got[0] != lib {
		t.Errorf("library_ids = %v, want %s", got, lib)
	}

	status, created, _ := e.call("POST", "/api/v1/admin/roles", obj{"name": "guests"})
	if status != http.StatusCreated || created["member_count"].(float64) != 0 || created["library_ids"] == nil {
		t.Errorf("create role = %d %v", status, created)
	}
}
