package server

import (
	"context"
	"fmt"
	"net/http"
	"net/url"
	"strconv"
	"strings"

	userprefs "github.com/kownip/moss/internal/accounts/preferences"
	"github.com/kownip/moss/internal/admin/adminsearch"
	"github.com/kownip/moss/internal/catalog/metadata/tmdb/tmdbstub"
	"github.com/kownip/moss/internal/platform/api"
	"github.com/kownip/moss/internal/platform/config"
	"github.com/kownip/moss/internal/platform/registry"
)

// Online search, stored title metadata, the user settings registry and the
// admin search, mocked well enough to drive their screens (decision Q25).
// Online search answers from the tmdb-stub catalogue; it has no cache, rate
// limit or permission.

func discoveryID(t tmdbstub.Title) string { return fmt.Sprintf("disc-%s-%d", t.Kind, t.ID) }

func mockKind(t tmdbstub.Title) string {
	if t.Kind == "tv" {
		return "series"
	}
	return "movie"
}

func (t mockTitle) year() int {
	if len(t.Date) < 4 {
		return 0
	}
	y, _ := strconv.Atoi(t.Date[:4])
	return y
}

type mockTitle struct{ tmdbstub.Title }

func (s *Server) searchOnline(w http.ResponseWriter, r *http.Request) error {
	values, err := url.ParseQuery(r.URL.RawQuery)
	if err != nil {
		return api.BadRequest("invalid_query_string", "the query string is malformed")
	}
	q := strings.Fields(mockFold(values.Get("q")))
	if len(q) == 0 {
		return api.BadRequest("invalid_query", "q is required")
	}
	kinds := map[string]bool{"movie": true, "series": true}
	if raw, ok := values["kind"]; ok {
		kinds = map[string]bool{}
		for _, v := range raw {
			for _, k := range strings.Split(v, ",") {
				k = strings.TrimSpace(k)
				if k != "movie" && k != "series" {
					return api.BadRequest("invalid_kind", "kind must be movie or series")
				}
				kinds[k] = true
			}
		}
	}
	items := []searchHit{}
	for _, raw := range tmdbstub.Default() {
		t := mockTitle{raw}
		if !kinds[mockKind(raw)] || !wordsMatch(t.Title.Title+" "+t.OriginalTitle, q) {
			continue
		}
		items = append(items, searchHit{Kind: mockKind(raw), ID: discoveryID(raw), Title: t.Title.Title, Year: t.year(),
			Subtitle: joinParts(yearString(t.year()), "Not in your libraries"), Tier: "other", Matched: "title"})
		items[len(items)-1].Discovery = true
		items[len(items)-1].Provider, items[len(items)-1].ProviderID = "tmdb", strconv.Itoa(raw.ID)
	}
	api.WriteJSON(w, http.StatusOK, map[string]any{"items": items,
		"providers": []map[string]any{{"name": "tmdb", "ok": true, "cached": false, "results": len(items)}}})
	return nil
}

func (s *Server) getTitleMetadata(w http.ResponseWriter, r *http.Request) error {
	if _, ok := s.viewer(r); !ok {
		return api.Errorf(http.StatusUnauthorized, "unauthenticated", "sign in required")
	}
	id := r.PathValue("id")
	s.mu.RLock()
	defer s.mu.RUnlock()
	for _, m := range s.state.Movies {
		if mockMetadataID("movie", m.ID) == id && s.canSeeLocked(r, m.LibraryID) {
			api.WriteJSON(w, http.StatusOK, map[string]any{
				"id": id, "kind": "movie", "provider": "tmdb", "provider_id": m.ExternalIDs["tmdb"],
				"title": m.Title, "genres": nonNil(m.Genres), "keywords": nonNil(m.Keywords),
				"production_companies": nonNil(m.ProductionCompanies), "networks": []string{},
				"detailed": true, "fetched_at": m.MetadataUpdatedAt, "aliases": []any{},
				"library_items": []any{map[string]any{"kind": "movie", "id": m.ID, "library_id": m.LibraryID}},
			})
			return nil
		}
	}
	for _, ser := range s.state.Series {
		if mockMetadataID("series", ser.ID) == id && s.canSeeLocked(r, ser.LibraryID) {
			api.WriteJSON(w, http.StatusOK, map[string]any{
				"id": id, "kind": "series", "provider": "tmdb", "provider_id": ser.ExternalIDs["tmdb"],
				"title": ser.Title, "genres": nonNil(ser.Genres), "keywords": nonNil(ser.Keywords),
				"production_companies": nonNil(ser.ProductionCompanies), "networks": nonNil(ser.Networks),
				"detailed": true, "fetched_at": ser.MetadataUpdatedAt, "aliases": []any{},
				"library_items": []any{map[string]any{"kind": "series", "id": ser.ID, "library_id": ser.LibraryID}},
			})
			return nil
		}
	}
	for _, raw := range tmdbstub.Default() {
		if discoveryID(raw) != id {
			continue
		}
		t := mockTitle{raw}
		aliases := []map[string]any{}
		for _, a := range raw.Aliases {
			aliases = append(aliases, map[string]any{"country": a.Country, "text": a.Title})
		}
		api.WriteJSON(w, http.StatusOK, map[string]any{
			"id": id, "kind": mockKind(raw), "provider": "tmdb", "provider_id": strconv.Itoa(raw.ID),
			"title": raw.Title, "original_title": raw.OriginalTitle, "original_language": raw.Language,
			"year": t.year(), "date": raw.Date, "overview": raw.Overview, "genres": nonNil(raw.Genres),
			"keywords": nonNil(raw.Keywords), "production_companies": nonNil(raw.Companies),
			"networks": nonNil(raw.Networks), "detailed": true, "fetched_at": "2026-11-02T00:00:00Z",
			"aliases": aliases, "library_items": []any{},
		})
		return nil
	}
	return api.NotFound("title not found")
}

func (s *Server) listUserSettings(w http.ResponseWriter, _ *http.Request) error {
	items := make([]map[string]any, 0, len(userprefs.Registry))
	s.prefMu.Lock()
	for _, st := range userprefs.Registry {
		_, set := s.prefs[st.Key]
		items = append(items, map[string]any{"name": st.Name, "key": st.Key, "label": st.Label,
			"description": st.Description, "page": st.Page, "set": set})
	}
	s.prefMu.Unlock()
	api.WriteJSON(w, http.StatusOK, map[string]any{"items": items})
	return nil
}

// adminSearch reuses moss's own admin search over the fixtures.
func (s *Server) adminSearch() http.Handler {
	var settings []registry.Entry
	for _, st := range config.Settings() {
		settings = append(settings, registry.Entry{Kind: "setting", Name: st.Name, Label: st.Label, Description: st.Description, Page: st.Page})
	}
	src := adminsearch.Sources{
		Settings: settings,
		Pages:    adminsearch.Pages,
		Files: func(_ context.Context, q string, limit int) ([]adminsearch.File, error) {
			s.mu.RLock()
			defer s.mu.RUnlock()
			terms := strings.Fields(strings.ToLower(q))
			var out []adminsearch.File
			for _, m := range s.state.Movies {
				p := fmt.Sprintf("%s (%d)/%s (%d).mkv", m.Title, m.Year, m.Title, m.Year)
				ok := true
				for _, t := range terms {
					ok = ok && strings.Contains(strings.ToLower(p), t)
				}
				if ok && len(out) < limit {
					lib := ""
					if l := s.state.LibraryByID[m.LibraryID]; l != nil {
						lib = l.Name
					}
					out = append(out, adminsearch.File{ID: "file-" + m.ID, LibraryID: m.LibraryID, LibraryName: lib,
						Path: p, OwnerKind: "movie", OwnerID: m.ID})
				}
			}
			return out, nil
		},
		Users: func(context.Context) ([]adminsearch.User, error) {
			s.mu.RLock()
			defer s.mu.RUnlock()
			var out []adminsearch.User
			for _, u := range s.state.Users {
				out = append(out, adminsearch.User{ID: u.ID, Username: u.Username, DisplayName: u.DisplayName, IsAdmin: u.IsAdmin, Disabled: u.Disabled})
			}
			return out, nil
		},
		Roles: func(context.Context) ([]adminsearch.Role, error) {
			s.mu.RLock()
			defer s.mu.RUnlock()
			var out []adminsearch.Role
			for _, ro := range s.state.Roles {
				out = append(out, adminsearch.Role{ID: ro.ID, Name: ro.Name})
			}
			return out, nil
		},
		LibraryName: func(_ context.Context, id string) string {
			s.mu.RLock()
			defer s.mu.RUnlock()
			if l := s.state.LibraryByID[id]; l != nil {
				return l.Name
			}
			return ""
		},
	}
	mux := api.NewMux()
	adminsearch.New(src, s.log).Routes(mux)
	return mux
}
