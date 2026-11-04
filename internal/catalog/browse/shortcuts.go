package browse

import (
	"encoding/json"
	"errors"
	"net/http"
	"net/url"
	"strconv"
	"strings"
	"unicode/utf8"

	"github.com/kownip/moss/internal/catalog"
	"github.com/kownip/moss/internal/platform/api"
	"github.com/kownip/moss/internal/platform/identity"
)

const (
	maxShortcuts    = 50 // per user
	maxShortcutName = 100
	maxPosition     = 10000
)

// shortcutFilter is a shortcut's filter: the title filter parameters as JSON.
// Its validation is parseTitleFilter's, so a shortcut filters exactly as a row
// does.
type shortcutFilter struct {
	Kind         string   `json:"kind"`
	LibraryIDs   []string `json:"library_id"`
	Tag          string   `json:"tag"`
	Genre        string   `json:"genre"`
	Year         int      `json:"year"`
	CollectionID string   `json:"collection_id"`
}

// shortcutJSON is a shortcut on the wire.
type shortcutJSON struct {
	ID       string         `json:"id"`
	Name     string         `json:"name"`
	Filter   shortcutFilter `json:"filter"`
	Pinned   bool           `json:"pinned"`
	Position int            `json:"position"`
}

// shortcutCreate is the body of POST /api/v1/me/shortcuts. Every field but the
// name is optional.
type shortcutCreate struct {
	Name     string          `json:"name"`
	Filter   *shortcutFilter `json:"filter"`
	Pinned   bool            `json:"pinned"`
	Position int             `json:"position"`
}

// shortcutPatch is the body of PATCH /api/v1/me/shortcuts/{id}. Only the fields
// sent change. id, when sent, must be the id in the path.
type shortcutPatch struct {
	ID       *string         `json:"id"`
	Name     *string         `json:"name"`
	Filter   *shortcutFilter `json:"filter"`
	Pinned   *bool           `json:"pinned"`
	Position *int            `json:"position"`
}

type shortcutListResponse struct {
	Items []shortcutJSON `json:"items"`
}

func (h *Handler) routeShortcuts(r api.Router) {
	r.Handle("GET /api/v1/me/shortcuts", api.Handle(h.listShortcuts, h.log))
	r.Handle("POST /api/v1/me/shortcuts", api.Handle(h.createShortcut, h.log))
	r.Handle("PATCH /api/v1/me/shortcuts/{id}", api.Handle(h.patchShortcut, h.log))
	r.Handle("DELETE /api/v1/me/shortcuts/{id}", api.Handle(h.deleteShortcut, h.log))
}

// signedInUser is the id of the user the request is for, or 401.
func signedInUser(r *http.Request) (string, error) {
	u, ok := identity.UserFrom(r.Context())
	if !ok {
		return "", api.Errorf(http.StatusUnauthorized, "unauthenticated", "sign in required")
	}
	return u.ID, nil
}

// checkShortcutFilter answers the error a filter gets, or nil. It runs the
// title filter parsing on the filter's parameters.
func checkShortcutFilter(f shortcutFilter) error {
	query := url.Values{}
	if f.Kind != "" {
		query.Set("kind", f.Kind)
	}
	for _, id := range f.LibraryIDs {
		query.Add("library_id", id)
	}
	query.Set("tag", f.Tag)
	query.Set("genre", f.Genre)
	if f.Year != 0 {
		query.Set("year", strconv.Itoa(f.Year))
	}
	query.Set("collection_id", f.CollectionID)
	_, err := parseTitleFilter(query)
	return err
}

// checkShortcut validates the parts of a shortcut a request sets, and trims the
// name. A nil argument is not set by the request, so it is not checked.
func checkShortcut(name *string, filter *shortcutFilter, position *int) error {
	if name != nil {
		trimmed := strings.TrimSpace(*name)
		if n := utf8.RuneCountInString(trimmed); n == 0 || n > maxShortcutName {
			return api.BadRequest("invalid_name", "name must be 1 to %d characters", maxShortcutName)
		}
		*name = trimmed
	}
	if filter != nil {
		if err := checkShortcutFilter(*filter); err != nil {
			return err
		}
	}
	if position != nil && (*position < 0 || *position > maxPosition) {
		return api.BadRequest("invalid_position", "position must be between 0 and %d", maxPosition)
	}
	return nil
}

// storedFilter is the JSON a shortcut's filter is stored as.
func storedFilter(f shortcutFilter) ([]byte, error) {
	if f.LibraryIDs == nil {
		f.LibraryIDs = []string{}
	}
	return json.Marshal(f)
}

func toShortcutJSON(sc catalog.Shortcut) (shortcutJSON, error) {
	var f shortcutFilter
	if err := json.Unmarshal(sc.Filter, &f); err != nil {
		return shortcutJSON{}, err
	}
	if f.LibraryIDs == nil {
		f.LibraryIDs = []string{}
	}
	return shortcutJSON{ID: sc.ID, Name: sc.Name, Filter: f, Pinned: sc.Pinned, Position: sc.Position}, nil
}

func (h *Handler) listShortcuts(w http.ResponseWriter, r *http.Request) error {
	userID, err := signedInUser(r)
	if err != nil {
		return err
	}
	rows, err := h.store.ListShortcuts(r.Context(), userID)
	if err != nil {
		return err
	}
	items := make([]shortcutJSON, 0, len(rows))
	for _, sc := range rows {
		item, err := toShortcutJSON(sc)
		if err != nil {
			return err
		}
		items = append(items, item)
	}
	api.WriteJSON(w, http.StatusOK, shortcutListResponse{Items: items})
	return nil
}

func (h *Handler) createShortcut(w http.ResponseWriter, r *http.Request) error {
	userID, err := signedInUser(r)
	if err != nil {
		return err
	}
	var body shortcutCreate
	if err := api.DecodeJSON(w, r, &body); err != nil {
		return err
	}
	var filter shortcutFilter
	if body.Filter != nil {
		filter = *body.Filter
	}
	if err := checkShortcut(&body.Name, &filter, &body.Position); err != nil {
		return err
	}
	existing, err := h.store.ListShortcuts(r.Context(), userID)
	if err != nil {
		return err
	}
	if len(existing) >= maxShortcuts {
		return api.BadRequest("too_many_shortcuts", "a user may keep at most %d shortcuts", maxShortcuts)
	}
	raw, err := storedFilter(filter)
	if err != nil {
		return err
	}
	sc := catalog.Shortcut{UserID: userID, Name: body.Name, Filter: raw, Pinned: body.Pinned, Position: body.Position}
	if err := h.store.CreateShortcut(r.Context(), &sc); err != nil {
		return err
	}
	item, err := toShortcutJSON(sc)
	if err != nil {
		return err
	}
	api.WriteJSON(w, http.StatusCreated, item)
	return nil
}

func (h *Handler) patchShortcut(w http.ResponseWriter, r *http.Request) error {
	userID, err := signedInUser(r)
	if err != nil {
		return err
	}
	id := r.PathValue("id")
	var body shortcutPatch
	if err := api.DecodeJSON(w, r, &body); err != nil {
		return err
	}
	if body.ID != nil && *body.ID != id {
		return api.BadRequest("invalid_id", "the id in the body must match the path")
	}
	if err := checkShortcut(body.Name, body.Filter, body.Position); err != nil {
		return err
	}
	sc, err := h.store.GetShortcut(r.Context(), userID, id)
	if errors.Is(err, catalog.ErrNotFound) {
		return api.NotFound("shortcut not found")
	}
	if err != nil {
		return err
	}
	if body.Name != nil {
		sc.Name = *body.Name
	}
	if body.Filter != nil {
		if sc.Filter, err = storedFilter(*body.Filter); err != nil {
			return err
		}
	}
	if body.Pinned != nil {
		sc.Pinned = *body.Pinned
	}
	if body.Position != nil {
		sc.Position = *body.Position
	}
	if err := h.store.SaveShortcut(r.Context(), &sc); errors.Is(err, catalog.ErrNotFound) {
		return api.NotFound("shortcut not found")
	} else if err != nil {
		return err
	}
	item, err := toShortcutJSON(sc)
	if err != nil {
		return err
	}
	api.WriteJSON(w, http.StatusOK, item)
	return nil
}

func (h *Handler) deleteShortcut(w http.ResponseWriter, r *http.Request) error {
	userID, err := signedInUser(r)
	if err != nil {
		return err
	}
	err = h.store.DeleteShortcut(r.Context(), userID, r.PathValue("id"))
	if errors.Is(err, catalog.ErrNotFound) {
		return api.NotFound("shortcut not found")
	}
	if err != nil {
		return err
	}
	w.WriteHeader(http.StatusNoContent)
	return nil
}
