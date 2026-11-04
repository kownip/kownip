package server

import (
	"encoding/base64"
	"net/http"
	"net/url"
	"regexp"
	"slices"
	"sort"
	"strconv"
	"time"
	"unicode/utf8"

	"github.com/kownip/moss/internal/mock/fixtures"
	"github.com/kownip/moss/internal/platform/api"
)

var mockUsername = regexp.MustCompile(`^[a-z0-9._-]{3,32}$`)

// userView is the wire shape of a user in the admin API: the account plus its
// sign-in time and direct grants.
type userView struct {
	fixtures.User
	LastSeenAt *time.Time `json:"last_seen_at"`
	RoleIDs    []string   `json:"role_ids"`
	LibraryIDs []string   `json:"library_ids"`
}

// userViewLocked builds the wire shape of u. Callers hold s.mu.
func (s *Server) userViewLocked(u fixtures.User) userView {
	v := userView{User: u, RoleIDs: sortedUnique(s.state.UserRoles[u.ID]), LibraryIDs: []string{}}
	for _, lib := range s.state.Libraries {
		if slices.Contains(s.state.LibraryUsers[lib.ID], u.ID) {
			v.LibraryIDs = append(v.LibraryIDs, lib.ID)
		}
	}
	sort.Strings(v.LibraryIDs)
	if at, ok := s.state.LastSeen[u.ID]; ok {
		v.LastSeenAt = &at
	}
	return v
}

func invalidUser(field, message string) error {
	return api.BadRequest("invalid_user", "%s", message).WithDetails(map[string]string{"field": field})
}

func checkPassword(p string) error {
	if utf8.RuneCountInString(p) < 12 {
		return invalidUser("password", "password must be at least 12 characters")
	}
	return nil
}

func checkDisplayName(n string) error {
	if utf8.RuneCountInString(n) < 1 || utf8.RuneCountInString(n) > 100 {
		return invalidUser("display_name", "display name must be 1-100 characters")
	}
	return nil
}

// enabledAdmins counts the administrators that can sign in. Callers hold s.mu.
func (s *Server) enabledAdmins() int {
	n := 0
	for _, u := range s.state.Users {
		if u.IsAdmin && !u.Disabled {
			n++
		}
	}
	return n
}

func (s *Server) listUsers(w http.ResponseWriter, r *http.Request) error {
	query, err := url.ParseQuery(r.URL.RawQuery)
	if err != nil {
		return api.BadRequest("invalid_query_string", "the query string is malformed")
	}
	limit := 50
	if raw := query.Get("limit"); raw != "" {
		n, err := strconv.Atoi(raw)
		if err != nil || n < 1 || n > 200 {
			return api.BadRequest("invalid_limit", "limit must be between 1 and 200")
		}
		limit = n
	}
	after := ""
	if raw := query.Get("cursor"); raw != "" {
		decoded, err := base64.RawURLEncoding.DecodeString(raw)
		if err != nil {
			return api.BadRequest("invalid_cursor", "cursor is malformed")
		}
		after = string(decoded)
	}

	s.mu.RLock()
	users := append([]fixtures.User(nil), s.state.Users...)
	sort.Slice(users, func(i, j int) bool { return users[i].Username < users[j].Username })
	page := users[:0:0]
	for _, u := range users {
		if u.Username > after {
			page = append(page, u)
		}
	}
	var next *string
	if len(page) > limit {
		page = page[:limit]
		c := base64.RawURLEncoding.EncodeToString([]byte(page[limit-1].Username))
		next = &c
	}
	items := make([]userView, 0, len(page))
	for _, u := range page {
		items = append(items, s.userViewLocked(u))
	}
	s.mu.RUnlock()
	api.WriteJSON(w, http.StatusOK, map[string]any{"items": items, "next_cursor": next})
	return nil
}

func (s *Server) createUser(w http.ResponseWriter, r *http.Request) error {
	var req struct {
		Username    string `json:"username"`
		DisplayName string `json:"display_name"`
		Password    string `json:"password"`
		IsAdmin     bool   `json:"is_admin"`
	}
	if err := api.DecodeJSON(w, r, &req); err != nil {
		return err
	}
	if !mockUsername.MatchString(req.Username) {
		return invalidUser("username", "username must be 3-32 characters of a-z, 0-9, dot, underscore or dash")
	}
	if err := checkPassword(req.Password); err != nil {
		return err
	}
	if req.DisplayName == "" {
		req.DisplayName = req.Username
	}
	if err := checkDisplayName(req.DisplayName); err != nil {
		return err
	}
	s.mu.Lock()
	defer s.mu.Unlock()
	if _, taken := s.state.UserByName(req.Username); taken {
		return api.Conflict("username_taken", "that username is already in use")
	}
	now := time.Now().UTC()
	u := fixtures.User{
		ID: fixtures.NewID(), Username: req.Username, DisplayName: req.DisplayName,
		IsAdmin: req.IsAdmin, CreatedAt: now, UpdatedAt: now,
	}
	s.state.Users = append(s.state.Users, u)
	api.WriteJSON(w, http.StatusCreated, s.userViewLocked(u))
	return nil
}

func (s *Server) getUser(w http.ResponseWriter, r *http.Request) error {
	s.mu.RLock()
	defer s.mu.RUnlock()
	u, ok := s.state.UserByID(r.PathValue("id"))
	if !ok {
		return api.NotFound("no such user")
	}
	api.WriteJSON(w, http.StatusOK, s.userViewLocked(*u))
	return nil
}

// patchUser applies the change to the stored user. Like the real server it
// refuses to leave no enabled administrator.
func (s *Server) patchUser(w http.ResponseWriter, r *http.Request) error {
	var req struct {
		DisplayName *string `json:"display_name"`
		IsAdmin     *bool   `json:"is_admin"`
		Disabled    *bool   `json:"disabled"`
		Password    *string `json:"password"`
	}
	if err := api.DecodeJSON(w, r, &req); err != nil {
		return err
	}
	if req.DisplayName != nil {
		if err := checkDisplayName(*req.DisplayName); err != nil {
			return err
		}
	}
	if req.Password != nil {
		if err := checkPassword(*req.Password); err != nil {
			return err
		}
	}
	s.mu.Lock()
	defer s.mu.Unlock()
	u, ok := s.state.UserByID(r.PathValue("id"))
	if !ok {
		return api.NotFound("no such user")
	}
	next := *u
	if req.DisplayName != nil {
		next.DisplayName = *req.DisplayName
	}
	if req.IsAdmin != nil {
		next.IsAdmin = *req.IsAdmin
	}
	if req.Disabled != nil {
		next.Disabled = *req.Disabled
	}
	wasAdmin, willBeAdmin := u.IsAdmin && !u.Disabled, next.IsAdmin && !next.Disabled
	if wasAdmin && !willBeAdmin && s.enabledAdmins() == 1 {
		return api.Conflict("last_admin", "this would leave no enabled administrator")
	}
	next.UpdatedAt = time.Now().UTC()
	*u = next
	api.WriteJSON(w, http.StatusOK, s.userViewLocked(next))
	return nil
}

func (s *Server) changePassword(w http.ResponseWriter, r *http.Request) error {
	var req struct {
		CurrentPassword string `json:"current_password"`
		NewPassword     string `json:"new_password"`
	}
	if err := api.DecodeJSON(w, r, &req); err != nil {
		return err
	}
	if _, ok := s.viewer(r); !ok {
		return api.Errorf(http.StatusUnauthorized, "unauthenticated", "sign in required")
	}
	if req.CurrentPassword == "" {
		return api.Errorf(http.StatusUnauthorized, "invalid_credentials", "the current password is wrong")
	}
	if utf8.RuneCountInString(req.NewPassword) < 12 {
		return api.BadRequest("invalid_password", "password must be at least 12 characters")
	}
	w.WriteHeader(http.StatusNoContent)
	return nil
}
