package server

import (
	"net/http"
	"strings"
	"time"

	"github.com/kownip/moss/internal/mock/fixtures"
	"github.com/kownip/moss/internal/platform/api"
)

// mockToken is the session token of the default administrator, alice. Every
// other fixture user signs in with "mock-token-<username>".
const mockToken = "mock-token"

// mockTokenFor returns the session token the mock issues to u.
func mockTokenFor(u fixtures.User) string {
	if u.ID == fixtures.AdminUserID {
		return mockToken
	}
	return mockToken + "-" + u.Username
}

func toMockUser(u fixtures.User) mockUser {
	return mockUser{ID: u.ID, Username: u.Username, DisplayName: u.DisplayName, IsAdmin: u.IsAdmin}
}

// mockSessionCookie is the cookie name the real server uses.
const mockSessionCookie = "moss_session"

type mockLoginRequest struct {
	Username string `json:"username"`
	Password string `json:"password"`
}

type mockUser struct {
	ID          string `json:"id"`
	Username    string `json:"username"`
	DisplayName string `json:"display_name"`
	IsAdmin     bool   `json:"is_admin"`
}

var mockUserBody = mockUser{
	ID:          "mock-user",
	Username:    "alice",
	DisplayName: "Alice",
	IsAdmin:     true,
}

type mockLoginResponse struct {
	Token     string    `json:"token"`
	ExpiresAt time.Time `json:"expires_at"`
	User      mockUser  `json:"user"`
}

func (s *Server) login(w http.ResponseWriter, r *http.Request) error {
	var req mockLoginRequest
	if err := api.DecodeJSON(w, r, &req); err != nil {
		return err
	}
	s.mu.RLock()
	u, found := s.state.UserByName(req.Username)
	var user fixtures.User
	if found {
		user = *u
	}
	s.mu.RUnlock()
	if !found || user.Disabled || req.Password == "" {
		return api.Errorf(http.StatusUnauthorized, "invalid_credentials", "invalid username or password")
	}
	token := mockTokenFor(user)
	expiresAt := time.Now().UTC().Add(720 * time.Hour)
	http.SetCookie(w, &http.Cookie{
		Name:     mockSessionCookie,
		Value:    token,
		Path:     "/",
		HttpOnly: true,
		SameSite: http.SameSiteLaxMode,
		Expires:  expiresAt,
	})
	api.WriteJSON(w, http.StatusOK, mockLoginResponse{
		Token:     token,
		ExpiresAt: expiresAt,
		User:      toMockUser(user),
	})
	return nil
}

func (s *Server) logout(w http.ResponseWriter, _ *http.Request) error {
	http.SetCookie(w, &http.Cookie{
		Name:     mockSessionCookie,
		Value:    "",
		Path:     "/",
		HttpOnly: true,
		SameSite: http.SameSiteLaxMode,
		MaxAge:   -1,
	})
	w.WriteHeader(http.StatusNoContent)
	return nil
}

func (s *Server) me(w http.ResponseWriter, r *http.Request) error {
	u, ok := s.viewer(r)
	if !ok {
		return api.Errorf(http.StatusUnauthorized, "unauthenticated", "sign in required")
	}
	api.WriteJSON(w, http.StatusOK, toMockUser(u))
	return nil
}

// mockRequestToken returns the bearer token or session cookie of the request,
// or "".
func mockRequestToken(r *http.Request) string {
	if header := r.Header.Get("Authorization"); header != "" {
		scheme, rest, _ := strings.Cut(header, " ")
		if strings.EqualFold(scheme, "Bearer") {
			return strings.TrimSpace(rest)
		}
	}
	if cookie, err := r.Cookie(mockSessionCookie); err == nil {
		return cookie.Value
	}
	return ""
}

// mockSetupCode is the fixed setup code the mock accepts.
const mockSetupCode = "mock-setup"

type mockSetupRequest struct {
	SetupCode   string `json:"setup_code"`
	Username    string `json:"username"`
	DisplayName string `json:"display_name"`
	Password    string `json:"password"`
}

// setupState reports that setup is needed while no user exists, as the real
// server does. The first-run scenario starts the mock without users.
func (s *Server) setupState(w http.ResponseWriter, _ *http.Request) error {
	s.mu.RLock()
	defer s.mu.RUnlock()
	api.WriteJSON(w, http.StatusOK, map[string]bool{"needs_setup": len(s.state.Users) == 0})
	return nil
}

func (s *Server) setup(w http.ResponseWriter, r *http.Request) error {
	var req mockSetupRequest
	if err := api.DecodeJSON(w, r, &req); err != nil {
		return err
	}
	if req.SetupCode != mockSetupCode {
		return api.Errorf(http.StatusForbidden, "invalid_setup_code", "the setup code is wrong")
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
	if len(s.state.Users) > 0 {
		s.mu.Unlock()
		return api.Conflict("already_set_up", "a user already exists")
	}
	now := time.Now().UTC()
	// The first user takes the default administrator's id, so mockToken is
	// theirs.
	user := fixtures.User{
		ID: fixtures.AdminUserID, Username: req.Username, DisplayName: req.DisplayName,
		IsAdmin: true, CreatedAt: now, UpdatedAt: now,
	}
	s.state.Users = append(s.state.Users, user)
	s.mu.Unlock()

	token := mockTokenFor(user)
	expiresAt := now.Add(720 * time.Hour)
	http.SetCookie(w, &http.Cookie{
		Name:     mockSessionCookie,
		Value:    token,
		Path:     "/",
		HttpOnly: true,
		SameSite: http.SameSiteLaxMode,
		Expires:  expiresAt,
	})
	api.WriteJSON(w, http.StatusOK, mockLoginResponse{Token: token, ExpiresAt: expiresAt, User: toMockUser(user)})
	return nil
}
