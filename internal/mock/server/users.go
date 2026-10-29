package server

import (
	"net/http"
	"time"

	"github.com/kownip/moss/internal/platform/api"
)

// mockAdminUser is the shape of /api/v1/admin/users items.
type mockAdminUser struct {
	ID          string    `json:"id"`
	Username    string    `json:"username"`
	DisplayName string    `json:"display_name"`
	IsAdmin     bool      `json:"is_admin"`
	Disabled    bool      `json:"disabled"`
	CreatedAt   time.Time `json:"created_at"`
	UpdatedAt   time.Time `json:"updated_at"`
}

var mockUsersEpoch = time.Date(2026, 1, 1, 0, 0, 0, 0, time.UTC)

// mockUsers are the fixed accounts. Writes are echoed, never stored.
func mockUsers() []mockAdminUser {
	return []mockAdminUser{
		{ID: "mock-user", Username: "alice", DisplayName: "Alice", IsAdmin: true, CreatedAt: mockUsersEpoch, UpdatedAt: mockUsersEpoch},
		{ID: "mock-user-2", Username: "bob", DisplayName: "Bob", CreatedAt: mockUsersEpoch, UpdatedAt: mockUsersEpoch},
	}
}

func mockUserByID(id string) (mockAdminUser, bool) {
	for _, u := range mockUsers() {
		if u.ID == id {
			return u, true
		}
	}
	return mockAdminUser{}, false
}

func invalidUser(field, message string) error {
	return api.BadRequest("invalid_user", "%s", message).WithDetails(map[string]string{"field": field})
}

func (s *Server) listUsers(w http.ResponseWriter, _ *http.Request) error {
	api.WriteJSON(w, http.StatusOK, map[string]any{"items": mockUsers(), "next_cursor": nil})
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
	if len(req.Username) < 3 {
		return invalidUser("username", "username must be at least 3 characters")
	}
	if len(req.Password) < 12 {
		return invalidUser("password", "password must be at least 12 characters")
	}
	for _, u := range mockUsers() {
		if u.Username == req.Username {
			return api.Conflict("username_taken", "that username is already in use")
		}
	}
	if req.DisplayName == "" {
		req.DisplayName = req.Username
	}
	now := time.Now().UTC()
	api.WriteJSON(w, http.StatusCreated, mockAdminUser{
		ID: "mock-user-new", Username: req.Username, DisplayName: req.DisplayName,
		IsAdmin: req.IsAdmin, CreatedAt: now, UpdatedAt: now,
	})
	return nil
}

func (s *Server) getUser(w http.ResponseWriter, r *http.Request) error {
	u, ok := mockUserByID(r.PathValue("id"))
	if !ok {
		return api.NotFound("no such user")
	}
	api.WriteJSON(w, http.StatusOK, u)
	return nil
}

// patchUser echoes the merged user. Demoting or disabling alice, the only
// administrator, answers last_admin so a client can exercise that path.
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
	u, ok := mockUserByID(r.PathValue("id"))
	if !ok {
		return api.NotFound("no such user")
	}
	if req.DisplayName != nil {
		if *req.DisplayName == "" {
			return invalidUser("display_name", "display name must not be empty")
		}
		u.DisplayName = *req.DisplayName
	}
	if req.Password != nil && len(*req.Password) < 12 {
		return invalidUser("password", "password must be at least 12 characters")
	}
	if req.IsAdmin != nil {
		u.IsAdmin = *req.IsAdmin
	}
	if req.Disabled != nil {
		u.Disabled = *req.Disabled
	}
	if r.PathValue("id") == "mock-user" && (!u.IsAdmin || u.Disabled) {
		return api.Conflict("last_admin", "this would leave no enabled administrator")
	}
	u.UpdatedAt = time.Now().UTC()
	api.WriteJSON(w, http.StatusOK, u)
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
	if !mockSignedIn(r) {
		return api.Errorf(http.StatusUnauthorized, "unauthenticated", "sign in required")
	}
	if req.CurrentPassword == "" {
		return api.Errorf(http.StatusUnauthorized, "invalid_credentials", "the current password is wrong")
	}
	if len(req.NewPassword) < 12 {
		return api.BadRequest("invalid_password", "password must be at least 12 characters")
	}
	w.WriteHeader(http.StatusNoContent)
	return nil
}
