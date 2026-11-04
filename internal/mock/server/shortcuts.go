package server

import (
	"fmt"
	"net/http"
	"strings"
	"sync"
	"unicode/utf8"

	"github.com/kownip/moss/internal/platform/api"
)

// mockShortcut is one saved filter of a user, as the mock keeps it.
type mockShortcut struct {
	ID       string
	Name     string
	Filter   mockShortcutFilter
	Pinned   bool
	Position int
}

// mockShortcutFilter mirrors moss's shortcut filter.
type mockShortcutFilter struct {
	Kind         string   `json:"kind"`
	LibraryIDs   []string `json:"library_id"`
	Tag          string   `json:"tag"`
	Genre        string   `json:"genre"`
	Year         int      `json:"year"`
	CollectionID string   `json:"collection_id"`
}

// shortcutStore holds the shortcuts of every user, by user id.
type shortcutStore struct {
	mu   sync.Mutex
	seq  int
	byID map[string][]mockShortcut
}

// shortcutWire is a shortcut on the wire.
type shortcutWire struct {
	ID       string             `json:"id"`
	Name     string             `json:"name"`
	Filter   mockShortcutFilter `json:"filter"`
	Pinned   bool               `json:"pinned"`
	Position int                `json:"position"`
}

func (sc mockShortcut) wire() shortcutWire {
	f := sc.Filter
	if f.LibraryIDs == nil {
		f.LibraryIDs = []string{}
	}
	return shortcutWire{ID: sc.ID, Name: sc.Name, Filter: f, Pinned: sc.Pinned, Position: sc.Position}
}

// shortcutOwner returns the id of the signed-in user, or 401.
func (s *Server) shortcutOwner(r *http.Request) (string, error) {
	s.mu.RLock()
	defer s.mu.RUnlock()
	if token := mockRequestToken(r); token != "" {
		for _, u := range s.state.Users {
			if mockTokenFor(u) == token && !u.Disabled {
				return u.ID, nil
			}
		}
	}
	return "", api.Errorf(http.StatusUnauthorized, "unauthenticated", "sign in required")
}

// checkMockShortcut applies the same rules moss applies to a shortcut's name,
// filter and position. A nil argument is not set by the request.
func checkMockShortcut(name *string, filter *mockShortcutFilter, position *int) error {
	if name != nil {
		trimmed := strings.TrimSpace(*name)
		if n := utf8.RuneCountInString(trimmed); n == 0 || n > 100 {
			return api.BadRequest("invalid_name", "name must be 1 to 100 characters")
		}
		*name = trimmed
	}
	if filter != nil {
		switch filter.Kind {
		case "", "movie", "series":
		default:
			return api.BadRequest("invalid_kind", "kind must be movie or series")
		}
		if len(filter.LibraryIDs) > 50 {
			return api.BadRequest("invalid_library_id", "at most 50 library_id values")
		}
		for _, id := range filter.LibraryIDs {
			if id == "" {
				return api.BadRequest("invalid_library_id", "library_id must not be empty")
			}
		}
		if utf8.RuneCountInString(filter.Tag) > 200 || utf8.RuneCountInString(filter.Genre) > 200 {
			return api.BadRequest("invalid_query", "tag and genre must be at most 200 characters")
		}
		if filter.Year < 0 || filter.Year > 9999 {
			return api.BadRequest("invalid_year", "year must be a four-digit year")
		}
	}
	if position != nil && (*position < 0 || *position > 10000) {
		return api.BadRequest("invalid_position", "position must be between 0 and 10000")
	}
	return nil
}

// sortedLocked orders a user's shortcuts by position, then id.
func sortedLocked(list []mockShortcut) []mockShortcut {
	out := append([]mockShortcut(nil), list...)
	for i := 1; i < len(out); i++ {
		for j := i; j > 0 && (out[j].Position < out[j-1].Position ||
			out[j].Position == out[j-1].Position && out[j].ID < out[j-1].ID); j-- {
			out[j], out[j-1] = out[j-1], out[j]
		}
	}
	return out
}

func (s *Server) listShortcuts(w http.ResponseWriter, r *http.Request) error {
	user, err := s.shortcutOwner(r)
	if err != nil {
		return err
	}
	s.shortcuts.mu.Lock()
	defer s.shortcuts.mu.Unlock()
	items := []shortcutWire{}
	for _, sc := range sortedLocked(s.shortcuts.byID[user]) {
		items = append(items, sc.wire())
	}
	api.WriteJSON(w, http.StatusOK, map[string]any{"items": items})
	return nil
}

func (s *Server) createShortcut(w http.ResponseWriter, r *http.Request) error {
	user, err := s.shortcutOwner(r)
	if err != nil {
		return err
	}
	var body struct {
		Name     string              `json:"name"`
		Filter   *mockShortcutFilter `json:"filter"`
		Pinned   bool                `json:"pinned"`
		Position int                 `json:"position"`
	}
	if err := api.DecodeJSON(w, r, &body); err != nil {
		return err
	}
	var filter mockShortcutFilter
	if body.Filter != nil {
		filter = *body.Filter
	}
	if err := checkMockShortcut(&body.Name, &filter, &body.Position); err != nil {
		return err
	}
	s.shortcuts.mu.Lock()
	defer s.shortcuts.mu.Unlock()
	if len(s.shortcuts.byID[user]) >= 50 {
		return api.BadRequest("too_many_shortcuts", "a user may keep at most 50 shortcuts")
	}
	s.shortcuts.seq++
	sc := mockShortcut{ID: fmt.Sprintf("shortcut-%d", s.shortcuts.seq), Name: body.Name,
		Filter: filter, Pinned: body.Pinned, Position: body.Position}
	if s.shortcuts.byID == nil {
		s.shortcuts.byID = map[string][]mockShortcut{}
	}
	s.shortcuts.byID[user] = append(s.shortcuts.byID[user], sc)
	api.WriteJSON(w, http.StatusCreated, sc.wire())
	return nil
}

// shortcutIndex returns the position of id in the user's list, or -1.
func (s *Server) shortcutIndex(user, id string) int {
	for i, sc := range s.shortcuts.byID[user] {
		if sc.ID == id {
			return i
		}
	}
	return -1
}

func (s *Server) patchShortcut(w http.ResponseWriter, r *http.Request) error {
	user, err := s.shortcutOwner(r)
	if err != nil {
		return err
	}
	id := r.PathValue("id")
	var body struct {
		ID       *string             `json:"id"`
		Name     *string             `json:"name"`
		Filter   *mockShortcutFilter `json:"filter"`
		Pinned   *bool               `json:"pinned"`
		Position *int                `json:"position"`
	}
	if err := api.DecodeJSON(w, r, &body); err != nil {
		return err
	}
	if body.ID != nil && *body.ID != id {
		return api.BadRequest("invalid_id", "the id in the body must match the path")
	}
	if err := checkMockShortcut(body.Name, body.Filter, body.Position); err != nil {
		return err
	}
	s.shortcuts.mu.Lock()
	defer s.shortcuts.mu.Unlock()
	i := s.shortcutIndex(user, id)
	if i < 0 {
		return api.NotFound("shortcut not found")
	}
	sc := &s.shortcuts.byID[user][i]
	if body.Name != nil {
		sc.Name = *body.Name
	}
	if body.Filter != nil {
		sc.Filter = *body.Filter
	}
	if body.Pinned != nil {
		sc.Pinned = *body.Pinned
	}
	if body.Position != nil {
		sc.Position = *body.Position
	}
	api.WriteJSON(w, http.StatusOK, sc.wire())
	return nil
}

func (s *Server) deleteShortcut(w http.ResponseWriter, r *http.Request) error {
	user, err := s.shortcutOwner(r)
	if err != nil {
		return err
	}
	s.shortcuts.mu.Lock()
	defer s.shortcuts.mu.Unlock()
	i := s.shortcutIndex(user, r.PathValue("id"))
	if i < 0 {
		return api.NotFound("shortcut not found")
	}
	s.shortcuts.byID[user] = append(s.shortcuts.byID[user][:i], s.shortcuts.byID[user][i+1:]...)
	w.WriteHeader(http.StatusNoContent)
	return nil
}
