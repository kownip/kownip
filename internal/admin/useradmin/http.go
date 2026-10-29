// Package useradmin serves the administrator's user endpoints: list, create,
// read and update accounts.
package useradmin

import (
	"encoding/base64"
	"errors"
	"log/slog"
	"net/http"
	"net/url"
	"strconv"
	"time"

	"github.com/kownip/moss/internal/accounts/users"
	"github.com/kownip/moss/internal/platform/api"
)

const (
	defaultLimit = 50
	maxLimit     = 200
)

// Handler serves /api/v1/admin/users.
type Handler struct {
	users *users.Service
	log   *slog.Logger
}

// New returns a Handler over svc. log may be nil.
func New(svc *users.Service, log *slog.Logger) *Handler { return &Handler{users: svc, log: log} }

// Routes registers the user admin endpoints on r.
func (h *Handler) Routes(r api.Router) {
	r.Handle("GET /api/v1/admin/users", api.Handle(h.list, h.log))
	r.Handle("POST /api/v1/admin/users", api.Handle(h.create, h.log))
	r.Handle("GET /api/v1/admin/users/{id}", api.Handle(h.get, h.log))
	r.Handle("PATCH /api/v1/admin/users/{id}", api.Handle(h.patch, h.log))
}

// userBody is the wire shape of a user. It carries no credential data.
type userBody struct {
	ID          string    `json:"id"`
	Username    string    `json:"username"`
	DisplayName string    `json:"display_name"`
	IsAdmin     bool      `json:"is_admin"`
	Disabled    bool      `json:"disabled"`
	CreatedAt   time.Time `json:"created_at"`
	UpdatedAt   time.Time `json:"updated_at"`
}

func toBody(u users.User) userBody {
	return userBody{
		ID: u.ID, Username: u.Username, DisplayName: u.DisplayName, IsAdmin: u.IsAdmin,
		Disabled: u.Disabled, CreatedAt: u.CreatedAt, UpdatedAt: u.UpdatedAt,
	}
}

type listResponse struct {
	Items      []userBody `json:"items"`
	NextCursor *string    `json:"next_cursor"`
}

func (h *Handler) list(w http.ResponseWriter, r *http.Request) error {
	query, err := url.ParseQuery(r.URL.RawQuery)
	if err != nil {
		return api.BadRequest("invalid_query_string", "the query string is malformed")
	}
	limit := defaultLimit
	if raw := query.Get("limit"); raw != "" {
		n, err := strconv.Atoi(raw)
		if err != nil || n < 1 || n > maxLimit {
			return api.BadRequest("invalid_limit", "limit must be between 1 and %d", maxLimit)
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
	page, err := h.users.ListPage(r.Context(), after, limit+1)
	if err != nil {
		return err
	}
	resp := listResponse{Items: []userBody{}}
	if len(page) > limit {
		page = page[:limit]
		next := base64.RawURLEncoding.EncodeToString([]byte(page[limit-1].Username))
		resp.NextCursor = &next
	}
	for _, u := range page {
		resp.Items = append(resp.Items, toBody(u))
	}
	api.WriteJSON(w, http.StatusOK, resp)
	return nil
}

type createRequest struct {
	Username    string `json:"username"`
	DisplayName string `json:"display_name"`
	Password    string `json:"password"`
	IsAdmin     bool   `json:"is_admin"`
}

func (h *Handler) create(w http.ResponseWriter, r *http.Request) error {
	var req createRequest
	if err := api.DecodeJSON(w, r, &req); err != nil {
		return err
	}
	user, err := h.users.Create(r.Context(), req.Username, req.DisplayName, req.Password, req.IsAdmin)
	if err != nil {
		return mapError(err)
	}
	api.WriteJSON(w, http.StatusCreated, toBody(user))
	return nil
}

func (h *Handler) get(w http.ResponseWriter, r *http.Request) error {
	user, err := h.users.ByID(r.Context(), r.PathValue("id"))
	if err != nil {
		return mapError(err)
	}
	api.WriteJSON(w, http.StatusOK, toBody(user))
	return nil
}

type patchRequest struct {
	DisplayName *string `json:"display_name"`
	IsAdmin     *bool   `json:"is_admin"`
	Disabled    *bool   `json:"disabled"`
	Password    *string `json:"password"`
}

func (h *Handler) patch(w http.ResponseWriter, r *http.Request) error {
	var req patchRequest
	if err := api.DecodeJSON(w, r, &req); err != nil {
		return err
	}
	user, err := h.users.Update(r.Context(), r.PathValue("id"), users.Update{
		DisplayName: req.DisplayName, IsAdmin: req.IsAdmin, Disabled: req.Disabled, Password: req.Password,
	})
	if err != nil {
		return mapError(err)
	}
	api.WriteJSON(w, http.StatusOK, toBody(user))
	return nil
}

// mapError turns a users error into its API error; anything else passes through.
func mapError(err error) error {
	invalid := func(field string) error {
		return api.BadRequest("invalid_user", "%s", err.Error()).WithDetails(map[string]string{"field": field})
	}
	switch {
	case errors.Is(err, users.ErrNotFound):
		return api.NotFound("no such user")
	case errors.Is(err, users.ErrUsernameTaken):
		return api.Conflict("username_taken", "that username is already in use")
	case errors.Is(err, users.ErrLastAdmin):
		return api.Conflict("last_admin", "this would leave no enabled administrator")
	case errors.Is(err, users.ErrInvalidUsername):
		return invalid("username")
	case errors.Is(err, users.ErrInvalidPassword):
		return invalid("password")
	case errors.Is(err, users.ErrInvalidDisplayName):
		return invalid("display_name")
	}
	return err
}
