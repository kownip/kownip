package server

import (
	"net/http"
	"regexp"
	"slices"
	"sort"
	"time"

	"github.com/kownip/moss/internal/mock/fixtures"
	"github.com/kownip/moss/internal/platform/api"
)

var mockRoleName = regexp.MustCompile(`^[a-z0-9._-]{1,32}$`)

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

func remove(in []string, id string) []string {
	out := in[:0:0]
	for _, v := range in {
		if v != id {
			out = append(out, v)
		}
	}
	return out
}

func missingList(field string) error {
	return api.BadRequest("invalid_access", "%s is required", field).WithDetails(map[string]string{"field": field})
}

// nameTakenLocked reports whether a role other than except has that name.
func (s *Server) nameTakenLocked(name, except string) bool {
	for _, r := range s.state.Roles {
		if r.Name == name && r.ID != except {
			return true
		}
	}
	return false
}

// roleView is the wire shape of a role: the role plus its member count and
// the libraries granted to it.
type roleView struct {
	fixtures.Role
	MemberCount int      `json:"member_count"`
	LibraryIDs  []string `json:"library_ids"`
}

// roleViewLocked builds the wire shape of role. Callers hold s.mu.
func (s *Server) roleViewLocked(role fixtures.Role) roleView {
	v := roleView{Role: role, LibraryIDs: []string{}}
	for _, u := range s.state.Users {
		if slices.Contains(s.state.UserRoles[u.ID], role.ID) {
			v.MemberCount++
		}
	}
	for _, lib := range s.state.Libraries {
		if slices.Contains(s.state.LibraryRoles[lib.ID], role.ID) {
			v.LibraryIDs = append(v.LibraryIDs, lib.ID)
		}
	}
	sort.Strings(v.LibraryIDs)
	return v
}

func (s *Server) listRoles(w http.ResponseWriter, _ *http.Request) error {
	s.mu.RLock()
	items := make([]roleView, 0, len(s.state.Roles))
	for _, role := range s.state.Roles {
		items = append(items, s.roleViewLocked(role))
	}
	s.mu.RUnlock()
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
	s.mu.Lock()
	defer s.mu.Unlock()
	if s.nameTakenLocked(req.Name, "") {
		return api.Conflict("role_name_taken", "that role name is already in use")
	}
	role := fixtures.Role{ID: fixtures.NewID(), Name: req.Name, CreatedAt: time.Now().UTC()}
	s.state.Roles = append(s.state.Roles, role)
	api.WriteJSON(w, http.StatusCreated, s.roleViewLocked(role))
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
	s.mu.Lock()
	defer s.mu.Unlock()
	role, ok := s.state.RoleByID(r.PathValue("id"))
	if !ok {
		return api.NotFound("not found")
	}
	if s.nameTakenLocked(req.Name, role.ID) {
		return api.Conflict("role_name_taken", "that role name is already in use")
	}
	role.Name = req.Name
	api.WriteJSON(w, http.StatusOK, s.roleViewLocked(*role))
	return nil
}

func (s *Server) deleteRole(w http.ResponseWriter, r *http.Request) error {
	id := r.PathValue("id")
	s.mu.Lock()
	defer s.mu.Unlock()
	if _, ok := s.state.RoleByID(id); !ok {
		return api.NotFound("not found")
	}
	kept := s.state.Roles[:0]
	for _, role := range s.state.Roles {
		if role.ID != id {
			kept = append(kept, role)
		}
	}
	s.state.Roles = kept
	for k, v := range s.state.UserRoles {
		s.state.UserRoles[k] = remove(v, id)
	}
	for k, v := range s.state.LibraryRoles {
		s.state.LibraryRoles[k] = remove(v, id)
	}
	w.WriteHeader(http.StatusNoContent)
	return nil
}

func (s *Server) getUserRoles(w http.ResponseWriter, r *http.Request) error {
	id := r.PathValue("id")
	s.mu.RLock()
	defer s.mu.RUnlock()
	if _, ok := s.state.UserByID(id); !ok {
		return api.NotFound("not found")
	}
	api.WriteJSON(w, http.StatusOK, map[string]any{"role_ids": sortedUnique(s.state.UserRoles[id])})
	return nil
}

// knownRolesLocked reports whether every id is a role.
func (s *Server) knownRolesLocked(ids []string) bool {
	for _, id := range ids {
		if _, ok := s.state.RoleByID(id); !ok {
			return false
		}
	}
	return true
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
	s.mu.Lock()
	defer s.mu.Unlock()
	if _, ok := s.state.UserByID(id); !ok || !s.knownRolesLocked(req.RoleIDs) {
		return api.NotFound("not found")
	}
	s.state.UserRoles[id] = sortedUnique(req.RoleIDs)
	api.WriteJSON(w, http.StatusOK, map[string]any{"role_ids": s.state.UserRoles[id]})
	return nil
}

func (s *Server) getLibraryAccess(w http.ResponseWriter, r *http.Request) error {
	id := r.PathValue("id")
	s.mu.RLock()
	defer s.mu.RUnlock()
	if s.state.LibraryByID[id] == nil {
		return api.NotFound("not found")
	}
	api.WriteJSON(w, http.StatusOK, map[string]any{
		"role_ids": sortedUnique(s.state.LibraryRoles[id]), "user_ids": sortedUnique(s.state.LibraryUsers[id]),
	})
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
	s.mu.Lock()
	defer s.mu.Unlock()
	if s.state.LibraryByID[id] == nil || !s.knownRolesLocked(req.RoleIDs) {
		return api.NotFound("not found")
	}
	for _, u := range req.UserIDs {
		if _, ok := s.state.UserByID(u); !ok {
			return api.NotFound("not found")
		}
	}
	s.state.LibraryRoles[id] = sortedUnique(req.RoleIDs)
	s.state.LibraryUsers[id] = sortedUnique(req.UserIDs)
	api.WriteJSON(w, http.StatusOK, map[string]any{"role_ids": s.state.LibraryRoles[id], "user_ids": s.state.LibraryUsers[id]})
	return nil
}

// viewer is the signed-in user of the request, when it carries a mock token of
// an enabled user. The mock does not require sign-in, so a request without
// one has no viewer and is not filtered.
func (s *Server) viewer(r *http.Request) (fixtures.User, bool) {
	token := mockRequestToken(r)
	if token == "" {
		return fixtures.User{}, false
	}
	s.mu.RLock()
	defer s.mu.RUnlock()
	for _, u := range s.state.Users {
		if mockTokenFor(u) == token && !u.Disabled {
			return u, true
		}
	}
	return fixtures.User{}, false
}

// canSeeLocked reports whether the request may see libraryID: anyone without a
// viewer does; otherwise the viewer's grants decide. Callers hold s.mu.
func (s *Server) canSeeLocked(r *http.Request, libraryID string) bool {
	token := mockRequestToken(r)
	if token == "" {
		return true
	}
	for _, u := range s.state.Users {
		if mockTokenFor(u) == token && !u.Disabled {
			return s.state.CanSee(u.ID, libraryID)
		}
	}
	return true
}

// hiddenLocked reports whether the item exists but is in a library the
// request may not see, so the caller can answer as if it did not exist.
func (s *Server) hiddenLocked(r *http.Request, itemID string) bool {
	lib, ok := s.state.LibraryOfItem(itemID)
	return ok && !s.canSeeLocked(r, lib)
}
