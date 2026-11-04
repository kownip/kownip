package server

import (
	"encoding/base64"
	"net/http"
	"net/url"
	"sort"
	"strconv"
	"strings"

	"github.com/kownip/moss/internal/mock/fixtures"
	"github.com/kownip/moss/internal/platform/api"
)

// mockCollection is a collection as the mock derives it: the movies of one
// library that share a collection id.
type mockCollection struct {
	ID, LibraryID, Name string
	Movies              []fixtures.Movie
}

// collectionsLocked groups the library's movies by collection id. Callers hold
// s.mu.
func (s *Server) collectionsLocked(libraryID string) map[string]*mockCollection {
	out := map[string]*mockCollection{}
	for _, m := range s.state.Movies {
		if m.LibraryID != libraryID || m.CollectionID == nil {
			continue
		}
		c := out[*m.CollectionID]
		if c == nil {
			c = &mockCollection{ID: *m.CollectionID, LibraryID: libraryID, Name: m.CollectionName}
			out[c.ID] = c
		}
		c.Movies = append(c.Movies, m)
	}
	return out
}

func collectionBodyOf(c *mockCollection) map[string]any {
	return map[string]any{
		"id": c.ID, "library_id": c.LibraryID, "source": "provider", "name": c.Name,
		"overview": nil, "poster_url": nil, "backdrop_url": nil, "item_count": len(c.Movies),
	}
}

// listLibraryCollections mirrors GET /api/v1/libraries/{id}/collections: the
// collections with at least min_items movies, by name then id, one page at a time.
func (s *Server) listLibraryCollections(w http.ResponseWriter, r *http.Request) error {
	query, err := url.ParseQuery(r.URL.RawQuery)
	if err != nil {
		return api.BadRequest("invalid_query_string", "the query string is malformed")
	}
	limit, minItems := 50, 2
	if raw := query.Get("limit"); raw != "" {
		n, err := strconv.Atoi(raw)
		if err != nil || n < 1 || n > 200 {
			return api.BadRequest("invalid_limit", "limit must be between 1 and 200")
		}
		limit = n
	}
	if raw := query.Get("min_items"); raw != "" {
		n, err := strconv.Atoi(raw)
		if err != nil || n < 1 || n > 1000 {
			return api.BadRequest("invalid_min_items", "min_items must be between 1 and 1000")
		}
		minItems = n
	}
	afterName, afterID := "", ""
	if raw := query.Get("cursor"); raw != "" {
		decoded, err := base64.RawURLEncoding.DecodeString(raw)
		if err != nil {
			return api.BadRequest("invalid_cursor", "cursor is malformed")
		}
		var ok bool
		if afterName, afterID, ok = strings.Cut(string(decoded), "\x00"); !ok {
			return api.BadRequest("invalid_cursor", "cursor is malformed")
		}
	}

	libraryID := r.PathValue("id")
	s.mu.RLock()
	defer s.mu.RUnlock()
	if !s.canSeeLocked(r, libraryID) {
		return api.NotFound("no such library")
	}
	var list []*mockCollection
	for _, c := range s.collectionsLocked(libraryID) {
		if len(c.Movies) >= minItems && (c.Name > afterName || (c.Name == afterName && c.ID > afterID)) {
			list = append(list, c)
		}
	}
	sort.Slice(list, func(i, j int) bool {
		if list[i].Name != list[j].Name {
			return list[i].Name < list[j].Name
		}
		return list[i].ID < list[j].ID
	})
	var next *string
	if len(list) > limit {
		list = list[:limit]
		c := base64.RawURLEncoding.EncodeToString([]byte(list[limit-1].Name + "\x00" + list[limit-1].ID))
		next = &c
	}
	items := make([]map[string]any, 0, len(list))
	for _, c := range list {
		items = append(items, collectionBodyOf(c))
	}
	api.WriteJSON(w, http.StatusOK, map[string]any{"items": items, "next_cursor": next})
	return nil
}

// getCollection mirrors GET /api/v1/collections/{id}: the collection with its
// movies, oldest release first.
func (s *Server) getCollection(w http.ResponseWriter, r *http.Request) error {
	id := r.PathValue("id")
	s.mu.RLock()
	defer s.mu.RUnlock()
	for _, m := range s.state.Movies {
		if m.CollectionID == nil || *m.CollectionID != id {
			continue
		}
		if !s.canSeeLocked(r, m.LibraryID) {
			break
		}
		c := &mockCollection{ID: id, LibraryID: m.LibraryID, Name: m.CollectionName}
		for _, member := range s.state.Movies {
			if member.CollectionID != nil && *member.CollectionID == id {
				c.Movies = append(c.Movies, member)
			}
		}
		sort.SliceStable(c.Movies, func(i, j int) bool {
			a, b := c.Movies[i], c.Movies[j]
			if (a.ReleaseDate == "") != (b.ReleaseDate == "") {
				return b.ReleaseDate == ""
			}
			if a.ReleaseDate != b.ReleaseDate {
				return a.ReleaseDate < b.ReleaseDate
			}
			return a.ID < b.ID
		})
		items := make([]map[string]any, 0, len(c.Movies))
		for _, member := range c.Movies {
			item := map[string]any{"id": member.ID, "title": member.Title, "year": member.Year, "release_date": nil}
			if member.ReleaseDate != "" {
				item["release_date"] = member.ReleaseDate
			}
			items = append(items, item)
		}
		body := collectionBodyOf(c)
		body["items"] = items
		api.WriteJSON(w, http.StatusOK, body)
		return nil
	}
	return api.NotFound("no such collection")
}
