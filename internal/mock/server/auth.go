package server

import (
	"net/http"
	"strings"
	"time"

	"github.com/kownip/moss/internal/platform/api"
)

// mockToken is the fixed session token the mock accepts.
const mockToken = "mock-token"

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
	if req.Username == "" || req.Password == "" {
		return api.Errorf(http.StatusUnauthorized, "invalid_credentials", "invalid username or password")
	}
	expiresAt := time.Now().UTC().Add(720 * time.Hour)
	http.SetCookie(w, &http.Cookie{
		Name:     mockSessionCookie,
		Value:    mockToken,
		Path:     "/",
		HttpOnly: true,
		SameSite: http.SameSiteLaxMode,
		Expires:  expiresAt,
	})
	api.WriteJSON(w, http.StatusOK, mockLoginResponse{
		Token:     mockToken,
		ExpiresAt: expiresAt,
		User:      mockUserBody,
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
	if !mockSignedIn(r) {
		return api.Errorf(http.StatusUnauthorized, "unauthenticated", "sign in required")
	}
	api.WriteJSON(w, http.StatusOK, mockUserBody)
	return nil
}

// mockSignedIn reports whether the request carries the fixed mock token as a
// bearer token or as the session cookie.
func mockSignedIn(r *http.Request) bool {
	if header := r.Header.Get("Authorization"); header != "" {
		scheme, rest, _ := strings.Cut(header, " ")
		if strings.EqualFold(scheme, "Bearer") {
			return strings.TrimSpace(rest) == mockToken
		}
	}
	cookie, err := r.Cookie(mockSessionCookie)
	return err == nil && cookie.Value == mockToken
}

// mockSetupCode is the fixed setup code the mock accepts.
const mockSetupCode = "mock-setup"

type mockSetupRequest struct {
	SetupCode   string `json:"setup_code"`
	Username    string `json:"username"`
	DisplayName string `json:"display_name"`
	Password    string `json:"password"`
}

// setupState always reports that setup is needed, so a client can exercise its
// setup page against the mock.
func (s *Server) setupState(w http.ResponseWriter, _ *http.Request) error {
	api.WriteJSON(w, http.StatusOK, map[string]bool{"needs_setup": true})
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
	if req.Username == "" || req.Password == "" {
		return api.BadRequest("invalid_username", "username and password are required")
	}
	user := mockUserBody
	user.Username = req.Username
	if req.DisplayName != "" {
		user.DisplayName = req.DisplayName
	}
	expiresAt := time.Now().UTC().Add(720 * time.Hour)
	http.SetCookie(w, &http.Cookie{
		Name:     mockSessionCookie,
		Value:    mockToken,
		Path:     "/",
		HttpOnly: true,
		SameSite: http.SameSiteLaxMode,
		Expires:  expiresAt,
	})
	api.WriteJSON(w, http.StatusOK, mockLoginResponse{Token: mockToken, ExpiresAt: expiresAt, User: user})
	return nil
}
