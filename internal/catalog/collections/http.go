// Package collections serves the provider collections of movies: one
// collection with its members, and the collections of a library.
package collections

import (
	"context"
	"encoding/base64"
	"errors"
	"log/slog"
	"net/http"
	"net/url"
	"strconv"
	"strings"

	"github.com/kownip/moss/internal/catalog"
	"github.com/kownip/moss/internal/platform/api"
	"github.com/kownip/moss/internal/platform/identity"
)

const (
	defaultLimit    = 50
	maxLimit        = 200
	defaultMinItems = 2
	maxMinItems     = 1000
)

// Handler serves /api/v1/collections and /api/v1/libraries/{id}/collections.
type Handler struct {
	store  *catalog.Store
	log    *slog.Logger
	access identity.Access
}

// New returns a Handler over store. log may be nil.
func New(store *catalog.Store, log *slog.Logger) *Handler {
	return &Handler{store: store, log: log}
}

// WithAccess hides collections in libraries the user may not see: those routes
// answer 404 as for a missing one.
func (h *Handler) WithAccess(a identity.Access) *Handler {
	h.access = a
	return h
}

// Routes registers the endpoints on r.
func (h *Handler) Routes(r api.Router) {
	r.Handle("GET /api/v1/collections/{id}", api.Handle(h.get, h.log))
	r.Handle("GET /api/v1/libraries/{id}/collections", api.Handle(h.list, h.log))
	r.Handle("GET /api/v1/collections", api.Handle(h.listAll, h.log))
}

// collectionBody is the wire shape of a collection. Artwork and overview are
// null until a provider supplies them.
type collectionBody struct {
	ID          string  `json:"id"`
	LibraryID   string  `json:"library_id"`
	Source      string  `json:"source"`
	Name        string  `json:"name"`
	Overview    *string `json:"overview"`
	PosterURL   *string `json:"poster_url"`
	BackdropURL *string `json:"backdrop_url"`
	ItemCount   int     `json:"item_count"`
}

// memberBody is one movie of a collection, in release-date order.
type memberBody struct {
	ID          string  `json:"id"`
	Title       string  `json:"title"`
	Year        *int    `json:"year"`
	ReleaseDate *string `json:"release_date"`
}

type detailBody struct {
	collectionBody
	Items []memberBody `json:"items"`
}

func optional(s string) *string {
	if s == "" {
		return nil
	}
	return &s
}

func toBody(c catalog.Collection) collectionBody {
	return collectionBody{
		ID: c.ID, LibraryID: c.LibraryID, Source: "provider", Name: c.Name,
		Overview: optional(c.Overview), PosterURL: optional(c.PosterURL), BackdropURL: optional(c.BackdropURL),
		ItemCount: c.ItemCount,
	}
}

// get answers one collection with its members.
func (h *Handler) get(w http.ResponseWriter, r *http.Request) error {
	ctx := r.Context()
	c, err := h.store.CollectionByID(ctx, r.PathValue("id"))
	if errors.Is(err, catalog.ErrNotFound) {
		return api.NotFound("no such collection")
	}
	if err != nil {
		return err
	}
	if err := h.guardLibrary(ctx, c.LibraryID); err != nil {
		return err
	}
	members, err := h.store.CollectionMembers(ctx, c.ID)
	if err != nil {
		return err
	}
	items := make([]memberBody, 0, len(members))
	for _, m := range members {
		b := memberBody{ID: m.ID, Title: m.Title, ReleaseDate: optional(m.ReleaseDate)}
		if m.Year != 0 {
			year := m.Year
			b.Year = &year
		}
		items = append(items, b)
	}
	api.WriteJSON(w, http.StatusOK, detailBody{collectionBody: toBody(c), Items: items})
	return nil
}

// list answers the collections of one library that hold at least min_items
// movies, a page at a time.
func (h *Handler) list(w http.ResponseWriter, r *http.Request) error {
	ctx := r.Context()
	libraryID := r.PathValue("id")
	if err := h.guardLibrary(ctx, libraryID); err != nil {
		return err
	}
	p, err := parsePage(r)
	if err != nil {
		return err
	}
	page, err := h.store.CollectionsPage(ctx, libraryID, p.minItems, p.afterName, p.afterID, p.limit+1)
	if err != nil {
		return err
	}
	writePage(w, page, p.limit)
	return nil
}

// listAll answers GET /api/v1/collections: the collections of every library the
// user may see, in one name-ordered list. The library filter is applied in SQL.
func (h *Handler) listAll(w http.ResponseWriter, r *http.Request) error {
	ctx := r.Context()
	p, err := parsePage(r)
	if err != nil {
		return err
	}
	all, ids, err := identity.VisibleLibraries(ctx, h.access)
	if err != nil {
		return err
	}
	page, err := h.store.CollectionsAcross(ctx, ids, all, p.minItems, p.afterName, p.afterID, p.limit+1)
	if err != nil {
		return err
	}
	writePage(w, page, p.limit)
	return nil
}

// pageParams are the query parameters every collection list takes.
type pageParams struct {
	limit, minItems int
	afterName       string
	afterID         string
}

func parsePage(r *http.Request) (pageParams, error) {
	query, err := url.ParseQuery(r.URL.RawQuery)
	if err != nil {
		return pageParams{}, api.BadRequest("invalid_query_string", "the query string is malformed")
	}
	p := pageParams{limit: defaultLimit, minItems: defaultMinItems}
	if raw := query.Get("limit"); raw != "" {
		n, err := strconv.Atoi(raw)
		if err != nil || n < 1 || n > maxLimit {
			return pageParams{}, api.BadRequest("invalid_limit", "limit must be between 1 and %d", maxLimit)
		}
		p.limit = n
	}
	if raw := query.Get("min_items"); raw != "" {
		n, err := strconv.Atoi(raw)
		if err != nil || n < 1 || n > maxMinItems {
			return pageParams{}, api.BadRequest("invalid_min_items", "min_items must be between 1 and %d", maxMinItems)
		}
		p.minItems = n
	}
	p.afterName, p.afterID, err = decodeCursor(query.Get("cursor"))
	return p, err
}

// writePage answers one page. page holds up to limit+1 collections; the extra
// one only tells whether there is a next page.
func writePage(w http.ResponseWriter, page []catalog.Collection, limit int) {
	resp := struct {
		Items      []collectionBody `json:"items"`
		NextCursor *string          `json:"next_cursor"`
	}{Items: []collectionBody{}}
	if len(page) > limit {
		page = page[:limit]
		next := encodeCursor(page[limit-1])
		resp.NextCursor = &next
	}
	for _, c := range page {
		resp.Items = append(resp.Items, toBody(c))
	}
	api.WriteJSON(w, http.StatusOK, resp)
}

// guardLibrary answers 404 when the user may not see the library.
func (h *Handler) guardLibrary(ctx context.Context, libraryID string) error {
	ok, err := identity.CanSee(ctx, h.access, libraryID)
	if err != nil {
		return err
	}
	if !ok {
		return api.NotFound("no such library")
	}
	return nil
}

// encodeCursor names the last collection of a page. The name sorts first, so
// the next page starts after it; the id breaks ties.
func encodeCursor(c catalog.Collection) string {
	return base64.RawURLEncoding.EncodeToString([]byte(c.Name + "\x00" + c.ID))
}

func decodeCursor(raw string) (name, id string, err error) {
	if raw == "" {
		return "", "", nil
	}
	decoded, err := base64.RawURLEncoding.DecodeString(raw)
	if err != nil {
		return "", "", api.BadRequest("invalid_cursor", "cursor is malformed")
	}
	name, id, ok := strings.Cut(string(decoded), "\x00")
	if !ok {
		return "", "", api.BadRequest("invalid_cursor", "cursor is malformed")
	}
	return name, id, nil
}
