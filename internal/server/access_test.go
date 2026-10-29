package server

import (
	"context"
	"net/http"
	"testing"
)

func (e *env) userID(username string) string {
	e.t.Helper()
	u, err := e.app.Users.ByUsername(context.Background(), username)
	if err != nil {
		e.t.Fatal(err)
	}
	return u.ID
}

func (e *env) newRole(name string) string {
	e.t.Helper()
	status, body, _ := e.call("POST", "/api/v1/admin/roles", obj{"name": name})
	if status != http.StatusCreated {
		e.t.Fatalf("create role %s = %d %v", name, status, body)
	}
	return str(body, "id")
}

func (e *env) allowed(username, library string) bool {
	e.t.Helper()
	ok, err := e.app.Access.Allowed(context.Background(), e.userID(username), library)
	if err != nil {
		e.t.Fatal(err)
	}
	return ok
}

func strs(o obj, key string) []string {
	var out []string
	for _, v := range o[key].([]any) {
		out = append(out, v.(string))
	}
	return out
}

func TestRoleCRUD(t *testing.T) {
	e := newEnv(t, &fakeEngine{})
	id := e.newRole("family")

	if status, body, _ := e.call("POST", "/api/v1/admin/roles", obj{"name": "family"}); status != http.StatusConflict || str(body, "error", "code") != "role_name_taken" {
		t.Fatalf("duplicate = %d %v", status, body)
	}
	status, body, _ := e.call("POST", "/api/v1/admin/roles", obj{"name": "Not Valid"})
	if status != http.StatusBadRequest || str(body, "error", "code") != "invalid_role" {
		t.Fatalf("bad name = %d %v", status, body)
	}
	other := e.newRole("guests")
	if status, body, _ := e.call("PATCH", "/api/v1/admin/roles/"+other, obj{"name": "family"}); status != http.StatusConflict {
		t.Fatalf("rename onto taken = %d %v", status, body)
	}
	// Renaming to its own name is not a clash.
	if status, _, _ := e.call("PATCH", "/api/v1/admin/roles/"+id, obj{"name": "family"}); status != http.StatusOK {
		t.Fatalf("rename to self = %d", status)
	}
	if status, body, _ := e.call("PATCH", "/api/v1/admin/roles/"+id, obj{"name": "kin"}); status != http.StatusOK || str(body, "name") != "kin" {
		t.Fatalf("rename = %d %v", status, body)
	}
	if status, _, _ := e.call("PATCH", "/api/v1/admin/roles/nope", obj{"name": "x"}); status != http.StatusNotFound {
		t.Fatalf("rename missing = %d", status)
	}
	_, list, _ := e.call("GET", "/api/v1/admin/roles", nil)
	if items := list["items"].([]any); len(items) != 2 || items[0].(map[string]any)["name"] != "guests" {
		t.Fatalf("list = %v", list)
	}
	if status, _, _ := e.call("DELETE", "/api/v1/admin/roles/"+id, nil); status != http.StatusNoContent {
		t.Fatalf("delete = %d", status)
	}
	if status, _, _ := e.call("DELETE", "/api/v1/admin/roles/"+id, nil); status != http.StatusNotFound {
		t.Fatalf("delete again = %d", status)
	}
}

func TestAccessRoutesAreAdminOnly(t *testing.T) {
	e := newEnv(t, &fakeEngine{})
	plain := e.signIn("plain", false)
	for _, route := range [][2]string{
		{"GET", "/api/v1/admin/roles"}, {"POST", "/api/v1/admin/roles"},
		{"GET", "/api/v1/admin/users/x/roles"}, {"GET", "/api/v1/admin/libraries/x/access"},
	} {
		if status, _, _ := e.callWith(plain, route[0], route[1], obj{}); status != http.StatusForbidden {
			t.Errorf("%v as non-admin = %d", route, status)
		}
	}
}

func TestUserRolesReplaceSemantics(t *testing.T) {
	e := newEnv(t, &fakeEngine{})
	e.signIn("carol", false)
	uid := e.userID("carol")
	a, b := e.newRole("a"), e.newRole("b")
	path := "/api/v1/admin/users/" + uid + "/roles"

	status, body, _ := e.call("PUT", path, obj{"role_ids": []string{a, b, a}})
	if status != http.StatusOK || len(strs(body, "role_ids")) != 2 {
		t.Fatalf("put = %d %v", status, body)
	}
	_, body, _ = e.call("PUT", path, obj{"role_ids": []string{b}})
	if got := strs(body, "role_ids"); len(got) != 1 || got[0] != b {
		t.Fatalf("replace = %v", got)
	}
	// An unknown role fails the whole request and leaves the set alone.
	if status, _, _ := e.call("PUT", path, obj{"role_ids": []string{a, "ghost"}}); status != http.StatusNotFound {
		t.Fatalf("unknown role = %d", status)
	}
	_, body, _ = e.call("GET", path, nil)
	if got := strs(body, "role_ids"); len(got) != 1 || got[0] != b {
		t.Fatalf("after failed put = %v", got)
	}
	if status, _, _ := e.call("PUT", "/api/v1/admin/users/ghost/roles", obj{"role_ids": []string{}}); status != http.StatusNotFound {
		t.Fatalf("unknown user = %d", status)
	}
	if status, body, _ := e.call("PUT", path, obj{}); status != http.StatusBadRequest || str(body, "error", "code") != "invalid_access" {
		t.Fatalf("missing list = %d %v", status, body)
	}
	_, body, _ = e.call("PUT", path, obj{"role_ids": []string{}})
	if got := strs(body, "role_ids"); len(got) != 0 {
		t.Fatalf("clear = %v", got)
	}
}

func TestLibraryAccessAndAllowed(t *testing.T) {
	e := newEnv(t, &fakeEngine{})
	lib1, _ := e.newLibrary("a.mkv")
	lib2, _ := e.newLibrary("b.mkv")
	e.signIn("nobody", false)
	e.signIn("carol", false)
	e.signIn("dave", false)
	carol, dave := e.userID("carol"), e.userID("dave")
	r1, r2 := e.newRole("r1"), e.newRole("r2")

	// Default deny, admin implicit.
	if e.allowed("nobody", lib1) || e.allowed("carol", lib1) {
		t.Fatal("a user with no roles or grants sees a library")
	}
	if !e.allowed("admin", lib1) || !e.allowed("admin", lib2) {
		t.Fatal("admin should see every library")
	}

	put := func(lib string, roles, users []string) {
		t.Helper()
		if status, body, _ := e.call("PUT", "/api/v1/admin/libraries/"+lib+"/access", obj{"role_ids": roles, "user_ids": users}); status != http.StatusOK {
			t.Fatalf("put access = %d %v", status, body)
		}
	}
	e.call("PUT", "/api/v1/admin/users/"+carol+"/roles", obj{"role_ids": []string{r1, r2}})
	put(lib1, []string{r1}, []string{})
	put(lib2, []string{r2}, []string{})

	// A user with two roles sees the union.
	got, _ := e.app.Access.Libraries(context.Background(), carol)
	if len(got) != 2 {
		t.Fatalf("union = %v", got)
	}
	// A direct grant adds access beyond roles.
	if e.allowed("dave", lib1) {
		t.Fatal("dave should not see lib1 yet")
	}
	put(lib1, []string{r1}, []string{dave})
	if !e.allowed("dave", lib1) || e.allowed("dave", lib2) {
		t.Fatal("direct grant should add only lib1")
	}
	// Removing a role membership takes its libraries away.
	e.call("PUT", "/api/v1/admin/users/"+carol+"/roles", obj{"role_ids": []string{r2}})
	if e.allowed("carol", lib1) || !e.allowed("carol", lib2) {
		t.Fatal("carol should now see only lib2")
	}

	// Replace semantics and unknown ids change nothing.
	if status, _, _ := e.call("PUT", "/api/v1/admin/libraries/"+lib1+"/access", obj{"role_ids": []string{"ghost"}, "user_ids": []string{}}); status != http.StatusNotFound {
		t.Fatalf("unknown role = %d", status)
	}
	if status, _, _ := e.call("PUT", "/api/v1/admin/libraries/"+lib1+"/access", obj{"role_ids": []string{}, "user_ids": []string{"ghost"}}); status != http.StatusNotFound {
		t.Fatalf("unknown user = %d", status)
	}
	if status, _, _ := e.call("PUT", "/api/v1/admin/libraries/ghost/access", obj{"role_ids": []string{}, "user_ids": []string{}}); status != http.StatusNotFound {
		t.Fatalf("unknown library = %d", status)
	}
	_, body, _ := e.call("GET", "/api/v1/admin/libraries/"+lib1+"/access", nil)
	if roles, users := strs(body, "role_ids"), strs(body, "user_ids"); len(roles) != 1 || len(users) != 1 {
		t.Fatalf("after failed puts = %v", body)
	}
	if status, _, _ := e.call("PUT", "/api/v1/admin/libraries/"+lib1+"/access", obj{"role_ids": []string{}}); status != http.StatusBadRequest {
		t.Fatalf("missing user_ids = %d", status)
	}
	put(lib1, []string{}, []string{})
	if e.allowed("dave", lib1) {
		t.Fatal("clearing should revoke")
	}

	// A disabled user sees nothing.
	put(lib1, []string{}, []string{dave})
	e.call("PATCH", "/api/v1/admin/users/"+dave, obj{"disabled": true})
	if e.allowed("dave", lib1) {
		t.Fatal("disabled user should see nothing")
	}
}

func TestDeletingALibraryRemovesItsGrants(t *testing.T) {
	e := newEnv(t, &fakeEngine{})
	lib, _ := e.newLibrary("a.mkv")
	e.signIn("carol", false)
	role := e.newRole("r")
	e.call("PUT", "/api/v1/admin/libraries/"+lib+"/access", obj{"role_ids": []string{role}, "user_ids": []string{e.userID("carol")}})

	if status, _, _ := e.call("DELETE", "/api/v1/libraries/"+lib, nil); status != http.StatusNoContent && status != http.StatusOK && status != http.StatusAccepted {
		t.Fatalf("delete library = %d", status)
	}
	var n int
	if err := e.app.DB.QueryRow("SELECT COUNT(*) FROM access_grants").Scan(&n); err != nil || n != 0 {
		t.Fatalf("grants left = %d, %v", n, err)
	}
}

func TestDeletingARoleCleansUp(t *testing.T) {
	e := newEnv(t, &fakeEngine{})
	lib, _ := e.newLibrary("a.mkv")
	e.signIn("carol", false)
	role := e.newRole("r")
	e.call("PUT", "/api/v1/admin/users/"+e.userID("carol")+"/roles", obj{"role_ids": []string{role}})
	e.call("PUT", "/api/v1/admin/libraries/"+lib+"/access", obj{"role_ids": []string{role}, "user_ids": []string{}})
	if !e.allowed("carol", lib) {
		t.Fatal("role grant should allow")
	}
	if status, _, _ := e.call("DELETE", "/api/v1/admin/roles/"+role, nil); status != http.StatusNoContent {
		t.Fatalf("delete role = %d", status)
	}
	for _, table := range []string{"user_roles", "access_grants"} {
		var n int
		if err := e.app.DB.QueryRow("SELECT COUNT(*) FROM " + table).Scan(&n); err != nil || n != 0 {
			t.Errorf("%s rows left = %d, %v", table, n, err)
		}
	}
	if e.allowed("carol", lib) {
		t.Fatal("deleted role should not allow")
	}
}
