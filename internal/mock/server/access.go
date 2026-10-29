package server

import (
	"net/http"
	"regexp"
	"sort"
	"strconv"
	"sync"
	"time"

	"github.com/kownip/moss/internal/platform/api"
)

var mockRoleName = regexp.MustCompile(`^[a-z0-9._-]{1,32}$`)

type mockRole struct {
	ID        string    `json:"id"`
	Name      string    `json:"name"`
	CreatedAt time.Time `json:"created_at"`
}

// mockAccess is the in-memory roles and grants. The zero value is empty.
type mockAccess struct {
	mu        sync.Mutex
	next      int
	roles     map[string]mockRole
	userRoles map[string][]string
	libRoles  map[string][]string
	libUsers  map[string][]string
}

func (a *mockAccess) init() {
	if a.roles == nil {
		a.roles = map[string]mockRole{}
		a.userRoles = map[string][]string{}
		a.libRoles = map[string][]string{}
		a.libUsers = map[string][]string{}
	}
}

func (a *mockAccess) nameTaken(name, except string) bool {
	for _, r := range a.roles {
		if r.Name == name && r.ID != except {
			return true
		}
	}
	return false
}

func checkRoleName(name string) error {
	if !mockRoleName.MatchString(name) {
		return api.BadRequest("invalid_role", "role name must be 1-32 characters of a-z, 0-9, dot, underscore or dash").
			WithDetails(map[string]string{"field": "name"})
	}
	return nil
}

func sortedUnique(in []string) []string {
	seen := map[string]bool{}
	out := []string{}
	for _, v := range in {
		if !seen[v] {
			seen[v] = true
			out = append(out, v)
		}
	}
	sort.Strings(out)
	return out
}

func (s *Server) listRoles(w http.ResponseWriter, _ *http.Request) error {
	a := &s.access
	a.mu.Lock()
	defer a.mu.Unlock()
	a.init()
	items := make([]mockRole, 0, len(a.roles))
	for _, r := range a.roles {
		items = append(items, r)
	}
	sort.Slice(items, func(i, j int) bool { return items[i].Name < items[j].Name })
	api.WriteJSON(w, http.StatusOK, map[string]any{"items": items})
	return nil
}

func (s *Server) createRole(w http.ResponseWriter, r *http.Request) error {
	var req struct {
		Name string `json:"name"`
	}
	if err := api.DecodeJSON(w, r, &req); err != nil {
		return err
	}
	if err := checkRoleName(req.Name); err != nil {
		return err
	}
	a := &s.access
	a.mu.Lock()
	defer a.mu.Unlock()
	a.init()
	if a.nameTaken(req.Name, "") {
		return api.Conflict("role_name_taken", "that role name is already in use")
	}
	a.next++
	role := mockRole{ID: "mock-role-" + strconv.Itoa(a.next), Name: req.Name, CreatedAt: time.Now().UTC()}
	a.roles[role.ID] = role
	api.WriteJSON(w, http.StatusCreated, role)
	return nil
}

func (s *Server) renameRole(w http.ResponseWriter, r *http.Request) error {
	var req struct {
		Name string `json:"name"`
	}
	if err := api.DecodeJSON(w, r, &req); err != nil {
		return err
	}
	if err := checkRoleName(req.Name); err != nil {
		return err
	}
	a := &s.access
	a.mu.Lock()
	defer a.mu.Unlock()
	a.init()
	role, ok := a.roles[r.PathValue("id")]
	if !ok {
		return api.NotFound("not found")
	}
	if a.nameTaken(req.Name, role.ID) {
		return api.Conflict("role_name_taken", "that role name is already in use")
	}
	role.Name = req.Name
	a.roles[role.ID] = role
	api.WriteJSON(w, http.StatusOK, role)
	return nil
}

func remove(in []string, id string) []string {
	out := in[:0:0]
	for _, v := range in {
		if v != id {
			out = append(out, v)
		}
	}
	return out
}

func (s *Server) deleteRole(w http.ResponseWriter, r *http.Request) error {
	a := &s.access
	a.mu.Lock()
	defer a.mu.Unlock()
	a.init()
	id := r.PathValue("id")
	if _, ok := a.roles[id]; !ok {
		return api.NotFound("not found")
	}
	delete(a.roles, id)
	for k, v := range a.userRoles {
		a.userRoles[k] = remove(v, id)
	}
	for k, v := range a.libRoles {
		a.libRoles[k] = remove(v, id)
	}
	w.WriteHeader(http.StatusNoContent)
	return nil
}

func (s *Server) getUserRoles(w http.ResponseWriter, r *http.Request) error {
	if _, ok := mockUserByID(r.PathValue("id")); !ok {
		return api.NotFound("not found")
	}
	a := &s.access
	a.mu.Lock()
	defer a.mu.Unlock()
	a.init()
	api.WriteJSON(w, http.StatusOK, map[string]any{"role_ids": sortedUnique(a.userRoles[r.PathValue("id")])})
	return nil
}

// knownRoles reports whether every id is a role. Callers hold a.mu.
func (a *mockAccess) knownRoles(ids []string) bool {
	for _, id := range ids {
		if _, ok := a.roles[id]; !ok {
			return false
		}
	}
	return true
}

func missingList(field string) error {
	return api.BadRequest("invalid_access", "%s is required", field).WithDetails(map[string]string{"field": field})
}

func (s *Server) putUserRoles(w http.ResponseWriter, r *http.Request) error {
	var req struct {
		RoleIDs []string `json:"role_ids"`
	}
	if err := api.DecodeJSON(w, r, &req); err != nil {
		return err
	}
	if req.RoleIDs == nil {
		return missingList("role_ids")
	}
	id := r.PathValue("id")
	if _, ok := mockUserByID(id); !ok {
		return api.NotFound("not found")
	}
	a := &s.access
	a.mu.Lock()
	defer a.mu.Unlock()
	a.init()
	if !a.knownRoles(req.RoleIDs) {
		return api.NotFound("not found")
	}
	a.userRoles[id] = sortedUnique(req.RoleIDs)
	api.WriteJSON(w, http.StatusOK, map[string]any{"role_ids": a.userRoles[id]})
	return nil
}

func (s *Server) getLibraryAccess(w http.ResponseWriter, r *http.Request) error {
	s.mu.RLock()
	lib := s.state.LibraryByID[r.PathValue("id")]
	s.mu.RUnlock()
	if lib == nil {
		return api.NotFound("not found")
	}
	a := &s.access
	a.mu.Lock()
	defer a.mu.Unlock()
	a.init()
	id := r.PathValue("id")
	api.WriteJSON(w, http.StatusOK, map[string]any{"role_ids": sortedUnique(a.libRoles[id]), "user_ids": sortedUnique(a.libUsers[id])})
	return nil
}

func (s *Server) putLibraryAccess(w http.ResponseWriter, r *http.Request) error {
	var req struct {
		RoleIDs []string `json:"role_ids"`
		UserIDs []string `json:"user_ids"`
	}
	if err := api.DecodeJSON(w, r, &req); err != nil {
		return err
	}
	if req.RoleIDs == nil {
		return missingList("role_ids")
	}
	if req.UserIDs == nil {
		return missingList("user_ids")
	}
	id := r.PathValue("id")
	s.mu.RLock()
	lib := s.state.LibraryByID[id]
	s.mu.RUnlock()
	if lib == nil {
		return api.NotFound("not found")
	}
	for _, u := range req.UserIDs {
		if _, ok := mockUserByID(u); !ok {
			return api.NotFound("not found")
		}
	}
	a := &s.access
	a.mu.Lock()
	defer a.mu.Unlock()
	a.init()
	if !a.knownRoles(req.RoleIDs) {
		return api.NotFound("not found")
	}
	a.libRoles[id] = sortedUnique(req.RoleIDs)
	a.libUsers[id] = sortedUnique(req.UserIDs)
	api.WriteJSON(w, http.StatusOK, map[string]any{"role_ids": a.libRoles[id], "user_ids": a.libUsers[id]})
	return nil
}
