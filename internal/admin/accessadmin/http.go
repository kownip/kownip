// Package accessadmin serves the administrator's role and library access
// endpoints.
package accessadmin

import (
	"context"
	"errors"
	"log/slog"
	"net/http"
	"time"

	"github.com/kownip/moss/internal/accounts/access"
	"github.com/kownip/moss/internal/platform/api"
)

// Handler serves /api/v1/admin/roles and the per-user and per-library grants.
type Handler struct {
	access *access.Service
	log    *slog.Logger
}

// New returns a Handler over svc. log may be nil.
func New(svc *access.Service, log *slog.Logger) *Handler { return &Handler{access: svc, log: log} }

// Routes registers the endpoints on r.
func (h *Handler) Routes(r api.Router) {
	r.Handle("GET /api/v1/admin/roles", api.Handle(h.listRoles, h.log))
	r.Handle("POST /api/v1/admin/roles", api.Handle(h.createRole, h.log))
	r.Handle("PATCH /api/v1/admin/roles/{id}", api.Handle(h.renameRole, h.log))
	r.Handle("DELETE /api/v1/admin/roles/{id}", api.Handle(h.deleteRole, h.log))
	r.Handle("GET /api/v1/admin/users/{id}/roles", api.Handle(h.getUserRoles, h.log))
	r.Handle("PUT /api/v1/admin/users/{id}/roles", api.Handle(h.putUserRoles, h.log))
	r.Handle("GET /api/v1/admin/libraries/{id}/access", api.Handle(h.getLibraryAccess, h.log))
	r.Handle("PUT /api/v1/admin/libraries/{id}/access", api.Handle(h.putLibraryAccess, h.log))
}

// roleBody is the wire shape of a role. MemberCount and LibraryIDs are the
// users holding it and the libraries granted to it.
type roleBody struct {
	ID          string    `json:"id"`
	Name        string    `json:"name"`
	CreatedAt   time.Time `json:"created_at"`
	MemberCount int       `json:"member_count"`
	LibraryIDs  []string  `json:"library_ids"`
}

// bodies returns the wire shape of roles, with their member counts and
// library grants read in one pass over the grants.
func (h *Handler) bodies(ctx context.Context, roles []access.Role) ([]roleBody, error) {
	grants, err := h.access.AllGrants(ctx)
	if err != nil {
		return nil, err
	}
	out := make([]roleBody, 0, len(roles))
	for _, r := range roles {
		out = append(out, roleBody{
			ID: r.ID, Name: r.Name, CreatedAt: r.CreatedAt,
			MemberCount: len(grants.RoleMembers[r.ID]), LibraryIDs: orEmpty(grants.RoleLibraries[r.ID]),
		})
	}
	return out, nil
}

// orEmpty turns a nil list into an empty one, so the JSON is [] not null.
func orEmpty(ids []string) []string {
	if ids == nil {
		return []string{}
	}
	return ids
}

type nameRequest struct {
	Name string `json:"name"`
}

func (h *Handler) listRoles(w http.ResponseWriter, r *http.Request) error {
	roles, err := h.access.ListRoles(r.Context())
	if err != nil {
		return err
	}
	items, err := h.bodies(r.Context(), roles)
	if err != nil {
		return err
	}
	api.WriteJSON(w, http.StatusOK, map[string]any{"items": items})
	return nil
}

func (h *Handler) createRole(w http.ResponseWriter, r *http.Request) error {
	var req nameRequest
	if err := api.DecodeJSON(w, r, &req); err != nil {
		return err
	}
	role, err := h.access.CreateRole(r.Context(), req.Name)
	if err != nil {
		return mapError(err)
	}
	return h.writeRole(w, r, role, http.StatusCreated)
}

func (h *Handler) renameRole(w http.ResponseWriter, r *http.Request) error {
	var req nameRequest
	if err := api.DecodeJSON(w, r, &req); err != nil {
		return err
	}
	role, err := h.access.RenameRole(r.Context(), r.PathValue("id"), req.Name)
	if err != nil {
		return mapError(err)
	}
	return h.writeRole(w, r, role, http.StatusOK)
}

// writeRole answers with one role in its wire shape.
func (h *Handler) writeRole(w http.ResponseWriter, r *http.Request, role access.Role, status int) error {
	out, err := h.bodies(r.Context(), []access.Role{role})
	if err != nil {
		return err
	}
	api.WriteJSON(w, status, out[0])
	return nil
}

func (h *Handler) deleteRole(w http.ResponseWriter, r *http.Request) error {
	if err := h.access.DeleteRole(r.Context(), r.PathValue("id")); err != nil {
		return mapError(err)
	}
	w.WriteHeader(http.StatusNoContent)
	return nil
}

type userRolesBody struct {
	RoleIDs []string `json:"role_ids"`
}

func (h *Handler) getUserRoles(w http.ResponseWriter, r *http.Request) error {
	ids, err := h.access.UserRoles(r.Context(), r.PathValue("id"))
	if err != nil {
		return mapError(err)
	}
	api.WriteJSON(w, http.StatusOK, userRolesBody{RoleIDs: ids})
	return nil
}

func (h *Handler) putUserRoles(w http.ResponseWriter, r *http.Request) error {
	var req userRolesBody
	if err := api.DecodeJSON(w, r, &req); err != nil {
		return err
	}
	if req.RoleIDs == nil {
		return missing("role_ids")
	}
	if err := h.access.SetUserRoles(r.Context(), r.PathValue("id"), req.RoleIDs); err != nil {
		return mapError(err)
	}
	return h.getUserRoles(w, r)
}

type libraryAccessBody struct {
	RoleIDs []string `json:"role_ids"`
	UserIDs []string `json:"user_ids"`
}

func (h *Handler) getLibraryAccess(w http.ResponseWriter, r *http.Request) error {
	roles, users, err := h.access.LibraryAccess(r.Context(), r.PathValue("id"))
	if err != nil {
		return mapError(err)
	}
	api.WriteJSON(w, http.StatusOK, libraryAccessBody{RoleIDs: roles, UserIDs: users})
	return nil
}

func (h *Handler) putLibraryAccess(w http.ResponseWriter, r *http.Request) error {
	var req libraryAccessBody
	if err := api.DecodeJSON(w, r, &req); err != nil {
		return err
	}
	if req.RoleIDs == nil {
		return missing("role_ids")
	}
	if req.UserIDs == nil {
		return missing("user_ids")
	}
	if err := h.access.SetLibraryAccess(r.Context(), r.PathValue("id"), req.RoleIDs, req.UserIDs); err != nil {
		return mapError(err)
	}
	return h.getLibraryAccess(w, r)
}

// missing rejects a replace request that omits a list, so a typo cannot wipe
// the existing grants.
func missing(field string) error {
	return api.BadRequest("invalid_access", "%s is required", field).WithDetails(map[string]string{"field": field})
}

// mapError turns an access error into its API error; anything else passes through.
func mapError(err error) error {
	switch {
	case errors.Is(err, access.ErrNotFound):
		return api.NotFound("not found")
	case errors.Is(err, access.ErrNameTaken):
		return api.Conflict("role_name_taken", "that role name is already in use")
	case errors.Is(err, access.ErrInvalidName):
		return api.BadRequest("invalid_role", "%s", err.Error()).WithDetails(map[string]string{"field": "name"})
	}
	return err
}
