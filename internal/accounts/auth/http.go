package auth

import (
	"errors"
	"log/slog"
	"math"
	"net/http"
	"strconv"
	"strings"
	"time"

	"github.com/kownip/moss/internal/accounts/users"
	"github.com/kownip/moss/internal/platform/api"
	"github.com/kownip/moss/internal/platform/identity"
)

// CookieName is the session cookie the web client carries.
const CookieName = "moss_session"

// Handler serves the sign-in endpoints and resolves sessions for the rest of
// the API.
type Handler struct {
	svc *Service
	log *slog.Logger
}

// NewHandler returns a Handler over svc. log may be nil.
func NewHandler(svc *Service, log *slog.Logger) *Handler {
	return &Handler{svc: svc, log: log}
}

// Routes registers the sign-in endpoints on r.
func (h *Handler) Routes(r api.Router) {
	r.Handle("POST /api/v1/auth/login", api.Handle(h.login, h.log))
	r.Handle("POST /api/v1/auth/logout", api.Handle(h.logout, h.log))
	r.Handle("GET /api/v1/auth/me", api.Handle(h.me, h.log))
	r.Handle("POST /api/v1/auth/password", api.Handle(h.password, h.log))
	r.Handle("GET /api/v1/auth/setup", api.Handle(h.setupState, h.log))
	r.Handle("POST /api/v1/auth/setup", api.Handle(h.setup, h.log))
}

type setupRequest struct {
	SetupCode   string `json:"setup_code"`
	Username    string `json:"username"`
	DisplayName string `json:"display_name"`
	Password    string `json:"password"`
}

type passwordRequest struct {
	CurrentPassword string `json:"current_password"`
	NewPassword     string `json:"new_password"`
}

// password changes the caller's own password. Other sessions end; this one
// stays.
func (h *Handler) password(w http.ResponseWriter, r *http.Request) error {
	var req passwordRequest
	if err := api.DecodeJSON(w, r, &req); err != nil {
		return err
	}
	token, _ := tokenFrom(r)
	err := h.svc.ChangePassword(r.Context(), token, req.CurrentPassword, req.NewPassword)
	var tooMany *TooManyAttemptsError
	switch {
	case errors.As(err, &tooMany):
		w.Header().Set("Retry-After", strconv.Itoa(int(math.Ceil(tooMany.RetryAfter.Seconds()))))
		return api.Errorf(http.StatusTooManyRequests, "too_many_attempts", "too many failed attempts; try again later")
	case errors.Is(err, users.ErrNotFound):
		return api.Errorf(http.StatusUnauthorized, "unauthenticated", "sign in required")
	case errors.Is(err, users.ErrInvalidCredentials):
		return api.Errorf(http.StatusUnauthorized, "invalid_credentials", "the current password is wrong")
	case errors.Is(err, users.ErrInvalidPassword):
		return api.BadRequest("invalid_password", "%s", err.Error())
	case err != nil:
		return err
	}
	w.WriteHeader(http.StatusNoContent)
	return nil
}

func (h *Handler) setupState(w http.ResponseWriter, r *http.Request) error {
	needs, err := h.svc.NeedsSetup(r.Context())
	if err != nil {
		return err
	}
	api.WriteJSON(w, http.StatusOK, map[string]bool{"needs_setup": needs})
	return nil
}

func (h *Handler) setup(w http.ResponseWriter, r *http.Request) error {
	var req setupRequest
	if err := api.DecodeJSON(w, r, &req); err != nil {
		return err
	}
	result, err := h.svc.Setup(r.Context(), req.SetupCode, req.Username, req.DisplayName, req.Password)
	switch {
	case errors.Is(err, ErrAlreadySetUp):
		return api.Conflict("already_set_up", "an administrator already exists")
	case errors.Is(err, ErrInvalidSetupCode):
		return api.Errorf(http.StatusForbidden, "invalid_setup_code", "the setup code is wrong")
	case errors.Is(err, users.ErrInvalidUsername):
		return api.BadRequest("invalid_username", "%s", err.Error())
	case errors.Is(err, users.ErrInvalidPassword):
		return api.BadRequest("invalid_password", "%s", err.Error())
	case err != nil:
		return err
	}
	setSessionCookie(w, h.svc.cfg.CookieSecure, result.Token, result.ExpiresAt)
	api.WriteJSON(w, http.StatusOK, loginResponse{
		Token:     result.Token,
		ExpiresAt: result.ExpiresAt,
		User:      userFrom(result.User),
	})
	return nil
}

type loginRequest struct {
	Username string `json:"username"`
	Password string `json:"password"`
}

type userBody struct {
	ID          string `json:"id"`
	Username    string `json:"username"`
	DisplayName string `json:"display_name"`
	IsAdmin     bool   `json:"is_admin"`
}

func userFrom(u users.User) userBody {
	return userBody{ID: u.ID, Username: u.Username, DisplayName: u.DisplayName, IsAdmin: u.IsAdmin}
}

type loginResponse struct {
	Token     string    `json:"token"`
	ExpiresAt time.Time `json:"expires_at"`
	User      userBody  `json:"user"`
}

func (h *Handler) login(w http.ResponseWriter, r *http.Request) error {
	var req loginRequest
	if err := api.DecodeJSON(w, r, &req); err != nil {
		return err
	}
	result, err := h.svc.Login(r.Context(), req.Username, req.Password)
	if err != nil {
		var tooMany *TooManyAttemptsError
		if errors.As(err, &tooMany) {
			w.Header().Set("Retry-After", strconv.Itoa(int(math.Ceil(tooMany.RetryAfter.Seconds()))))
			return api.Errorf(http.StatusTooManyRequests, "too_many_attempts",
				"too many failed sign-in attempts; try again later")
		}
		if errors.Is(err, users.ErrInvalidCredentials) {
			return api.Errorf(http.StatusUnauthorized, "invalid_credentials", "invalid username or password")
		}
		return err
	}
	setSessionCookie(w, h.svc.cfg.CookieSecure, result.Token, result.ExpiresAt)
	api.WriteJSON(w, http.StatusOK, loginResponse{
		Token:     result.Token,
		ExpiresAt: result.ExpiresAt,
		User:      userFrom(result.User),
	})
	return nil
}

func (h *Handler) logout(w http.ResponseWriter, r *http.Request) error {
	if token, _ := tokenFrom(r); token != "" {
		if err := h.svc.Logout(r.Context(), token); err != nil && !errors.Is(err, users.ErrNotFound) {
			return err
		}
	}
	clearSessionCookie(w, h.svc.cfg.CookieSecure)
	w.WriteHeader(http.StatusNoContent)
	return nil
}

func (h *Handler) me(w http.ResponseWriter, r *http.Request) error {
	user, ok := identity.UserFrom(r.Context())
	if !ok {
		return api.Errorf(http.StatusUnauthorized, "unauthenticated", "sign in required")
	}
	api.WriteJSON(w, http.StatusOK, userBody{
		ID:          user.ID,
		Username:    user.Username,
		DisplayName: user.DisplayName,
		IsAdmin:     user.IsAdmin,
	})
	return nil
}

// Authenticate resolves the request's token to an identity and stores it in
// the context. A missing, unknown, revoked, expired or disabled session is not
// an error: the request continues without an identity and a route decides
// whether that is allowed. A store failure answers 500.
func (h *Handler) Authenticate(next http.Handler) http.Handler {
	return http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		token, fromCookie := tokenFrom(r)
		if token == "" {
			next.ServeHTTP(w, r)
			return
		}
		auth, err := h.svc.Authenticate(r.Context(), token)
		if err != nil {
			if !errors.Is(err, users.ErrNotFound) {
				// A failing store is not "signed out": answer 500 so a client
				// does not drop a session that is still good.
				api.WriteError(w, h.log, err)
				return
			}
			next.ServeHTTP(w, r)
			return
		}
		if auth.Renewed && fromCookie {
			setSessionCookie(w, h.svc.cfg.CookieSecure, token, auth.Session.ExpiresAt)
		}
		ctx := identity.WithUser(r.Context(), identity.User{
			ID:          auth.User.ID,
			Username:    auth.User.Username,
			DisplayName: auth.User.DisplayName,
			IsAdmin:     auth.User.IsAdmin,
		})
		// The mux records the matched pattern on the request it serves; copy it
		// back so the metrics and access log outside this handler see it.
		inner := r.WithContext(ctx)
		defer func() { r.Pattern = inner.Pattern }()
		next.ServeHTTP(w, inner)
	})
}

// tokenFrom returns the token the request carries. A Bearer header wins over
// the cookie; a malformed Bearer header is not retried against the cookie.
func tokenFrom(r *http.Request) (token string, fromCookie bool) {
	if header := r.Header.Get("Authorization"); header != "" {
		scheme, rest, _ := strings.Cut(header, " ")
		if strings.EqualFold(scheme, "Bearer") {
			return strings.TrimSpace(rest), false
		}
	}
	if cookie, err := r.Cookie(CookieName); err == nil && cookie.Value != "" {
		return cookie.Value, true
	}
	return "", false
}

// setSessionCookie sends the session cookie before a handler writes its body.
func setSessionCookie(w http.ResponseWriter, secure bool, token string, expiresAt time.Time) {
	http.SetCookie(w, &http.Cookie{
		Name:     CookieName,
		Value:    token,
		Path:     "/",
		HttpOnly: true,
		SameSite: http.SameSiteLaxMode,
		Secure:   secure,
		Expires:  expiresAt,
		MaxAge:   maxAge(expiresAt),
	})
}

// clearSessionCookie expires the session cookie.
func clearSessionCookie(w http.ResponseWriter, secure bool) {
	http.SetCookie(w, &http.Cookie{
		Name:     CookieName,
		Value:    "",
		Path:     "/",
		HttpOnly: true,
		SameSite: http.SameSiteLaxMode,
		Secure:   secure,
		MaxAge:   -1,
	})
}

// maxAge returns the whole seconds until expiresAt, never below one.
func maxAge(expiresAt time.Time) int {
	seconds := int(time.Until(expiresAt).Seconds())
	if seconds < 1 {
		return 1
	}
	return seconds
}
