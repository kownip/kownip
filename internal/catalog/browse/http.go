// Package browse serves the read-only movie endpoints and movie images. All
// reads of a movie go through this one handler, so an access check can be
// added in one place later.
package browse

import (
	"context"
	"encoding/base64"
	"encoding/json"
	"errors"
	"fmt"
	"log/slog"
	"net/http"
	"net/url"
	"os"
	"path"
	"path/filepath"
	"strconv"
	"strings"
	"time"
	"unicode/utf8"

	"github.com/kownip/moss/internal/catalog"
	"github.com/kownip/moss/internal/platform/api"
	"github.com/kownip/moss/internal/platform/identity"
)

const (
	defaultLimit = 50
	maxLimit     = 200
	maxQueryLen  = 200
)

type Handler struct {
	store   *catalog.Store
	dataDir string
	log     *slog.Logger
	access  identity.Access
}

// WithAccess limits what the handler shows to the libraries a is willing to
// show the signed-in user. Everything outside them answers as if it did not
// exist. A nil a shows everything.
func (h *Handler) WithAccess(a identity.Access) *Handler {
	h.access = a
	return h
}

// guardLibrary answers 404 with msg when the user may not see libraryID.
func (h *Handler) guardLibrary(ctx context.Context, libraryID, msg string) error {
	ok, err := identity.CanSee(ctx, h.access, libraryID)
	if err != nil {
		return err
	}
	if !ok {
		return api.NotFound("%s", msg)
	}
	return nil
}

// guardOwner is guardLibrary for the library that holds an item. The message
// is the one a missing item gets, so the two cases look alike.
func (h *Handler) guardOwner(ctx context.Context, ownerKind, ownerID, msg string) error {
	if h.access == nil {
		return nil
	}
	libraryID, err := h.store.OwnerLibraryID(ctx, ownerKind, ownerID)
	if errors.Is(err, catalog.ErrNotFound) {
		return api.NotFound("%s", msg)
	}
	if err != nil {
		return err
	}
	return h.guardLibrary(ctx, libraryID, msg)
}

func New(store *catalog.Store, dataDir string, log *slog.Logger) *Handler {
	return &Handler{store: store, dataDir: dataDir, log: log}
}

func (h *Handler) Routes(r api.Router) {
	r.Handle("GET /api/v1/titles", api.Handle(h.listAllTitles, h.log))
	r.Handle("GET /api/v1/rows", api.Handle(h.listRows, h.log))
	r.Handle("GET /api/v1/rows/{id}", api.Handle(h.getRow, h.log))
	h.routeShortcuts(r)
	r.Handle("GET /api/v1/libraries/{id}/titles", api.Handle(h.listTitles, h.log))
	r.Handle("GET /api/v1/movies/{id}", api.Handle(h.getMovie, h.log))
	r.Handle("GET /api/v1/series/{id}", api.Handle(h.getSeries, h.log))
	r.Handle("GET /api/v1/series/{id}/languages", api.Handle(h.seriesLanguages, h.log))
	r.Handle("GET /api/v1/seasons/{id}/episodes", api.Handle(h.listEpisodes, h.log))
	r.Handle("GET /api/v1/episodes/{id}", api.Handle(h.getEpisode, h.log))
	r.Handle("GET /images/movies/{id}/poster", api.Handle(h.serveImage(catalog.OwnerMovie, catalog.ImagePoster), h.log))
	r.Handle("GET /images/movies/{id}/backdrop", api.Handle(h.serveImage(catalog.OwnerMovie, catalog.ImageBackdrop), h.log))
	r.Handle("GET /images/movies/{id}/logo", api.Handle(h.serveImage(catalog.OwnerMovie, catalog.ImageLogo), h.log))
	r.Handle("GET /images/series/{id}/poster", api.Handle(h.serveImage(catalog.OwnerSeries, catalog.ImagePoster), h.log))
	r.Handle("GET /images/series/{id}/backdrop", api.Handle(h.serveImage(catalog.OwnerSeries, catalog.ImageBackdrop), h.log))
	r.Handle("GET /images/series/{id}/logo", api.Handle(h.serveImage(catalog.OwnerSeries, catalog.ImageLogo), h.log))
	r.Handle("GET /images/seasons/{id}/poster", api.Handle(h.serveImage(catalog.OwnerSeason, catalog.ImagePoster), h.log))
	r.Handle("GET /images/episodes/{id}/thumb", api.Handle(h.serveImage(catalog.OwnerEpisode, catalog.ImageThumb), h.log))
}

// --- list --------------------------------------------------------------

type listItem struct {
	Kind          string    `json:"kind"`
	ID            string    `json:"id"`
	MetadataID    *string   `json:"metadata_id"`
	LibraryID     string    `json:"library_id"`
	Title         string    `json:"title"`
	Year          int       `json:"year,omitempty"`
	RuntimeS      int       `json:"runtime_s,omitempty"`
	ContentRating string    `json:"content_rating,omitempty"`
	Genres        []string  `json:"genres"`
	PosterURL     string    `json:"poster_url,omitempty"`
	Playable      bool      `json:"playable"`
	AddedAt       time.Time `json:"added_at"`
}

type titleListResponse struct {
	Items      any     `json:"items"`
	HasMore    bool    `json:"has_more"`
	NextCursor *string `json:"next_cursor"`
}

// cursor is the opaque payload of next_cursor: the sort it was made for, the
// sort key of the last row on the page, and that row's id.
type cursor struct {
	Sort string `json:"sort"`
	Key  string `json:"key"`
	ID   string `json:"id"`
}

// maxLibraryFilter bounds the library_id parameters of one title list: each
// library is a query.
const maxLibraryFilter = 50

// listQuery is what every title list request shares: the page size, the sort,
// the cursor and the title search.
type listQuery struct {
	limit  int
	sort   catalog.TitleSort
	after  *catalog.TitleCursor
	search string
	query  url.Values
}

// parseListQuery reads a list request. defaultSort applies when sort is not
// given. The raw query string is parsed here because r.URL.Query() silently
// drops a malformed one, which would turn a bad request into the first page.
func parseListQuery(raw string, defaultSort catalog.TitleSort) (listQuery, error) {
	query, err := url.ParseQuery(raw)
	if err != nil {
		return listQuery{}, api.BadRequest("invalid_query_string", "the query string is malformed")
	}
	limit, err := parseLimit(query.Get("limit"))
	if err != nil {
		return listQuery{}, err
	}
	sort := defaultSort
	if s := query.Get("sort"); s != "" {
		var ok bool
		if sort, ok = catalog.ParseTitleSort(s); !ok {
			return listQuery{}, api.BadRequest("invalid_sort",
				"sort must be added_desc, release_desc, rating_desc or title")
		}
	}
	var after *catalog.TitleCursor
	if raw := query.Get("cursor"); raw != "" {
		after, err = decodeCursor(raw)
		if err != nil || after.Sort != sort || after.Valid() != nil {
			return listQuery{}, api.BadRequest("invalid_cursor", "cursor is malformed")
		}
	}
	search := query.Get("q")
	if utf8.RuneCountInString(search) > maxQueryLen {
		return listQuery{}, api.BadRequest("invalid_query", "q must be at most %d characters", maxQueryLen)
	}
	return listQuery{limit: limit, sort: sort, after: after, search: search, query: query}, nil
}

// titleScope is the libraries the signed-in user may see, as a query scope.
func (h *Handler) titleScope(ctx context.Context) (catalog.TitleScope, error) {
	all, ids, err := identity.VisibleLibraries(ctx, h.access)
	return catalog.TitleScope{All: all, Libraries: ids}, err
}

// titlePage is one page of a title list: up to limit rows, whether more follow,
// and the cursor that continues after the last row.
type titlePage struct {
	rows    []catalog.TitleListing
	hasMore bool
	next    *string
}

func (h *Handler) titlePage(ctx context.Context, q catalog.TitleQuery, limit int) (titlePage, error) {
	// One extra row tells us whether another page exists.
	q.Limit = limit + 1
	rows, err := h.store.ListTitles(ctx, q)
	if errors.Is(err, catalog.ErrBadCursor) {
		return titlePage{}, api.BadRequest("invalid_cursor", "cursor is malformed")
	}
	if err != nil {
		return titlePage{}, err
	}
	page := titlePage{rows: rows}
	if page.hasMore = len(rows) > limit; page.hasMore {
		page.rows = rows[:limit]
		last := page.rows[len(page.rows)-1]
		encoded := encodeCursor(q.Sort, last.Key, last.ID())
		page.next = &encoded
	}
	return page, nil
}

// titleItems converts listings to the list-item shapes: listItem for a movie,
// seriesListItem for a series.
func titleItems(rows []catalog.TitleListing) []any {
	out := make([]any, 0, len(rows))
	for _, l := range rows {
		if l.Kind == catalog.TitleSeries {
			out = append(out, toSeriesListItem(l.Series))
		} else {
			out = append(out, toListItem(l.Movie))
		}
	}
	return out
}

// listTitles pages through a library's top-level entries: movies for a movies
// library, series for a shows library. The library's kind decides which, so
// the response never mixes the two.
func (h *Handler) listTitles(w http.ResponseWriter, r *http.Request) error {
	libraryID := r.PathValue("id")
	lq, err := parseListQuery(r.URL.RawQuery, catalog.SortTitle)
	if err != nil {
		return err
	}
	lib, err := h.store.GetLibrary(r.Context(), libraryID)
	if err != nil {
		if errors.Is(err, catalog.ErrNotFound) {
			return api.NotFound("library not found")
		}
		return err
	}
	if err := h.guardLibrary(r.Context(), libraryID, "library not found"); err != nil {
		return err
	}
	var kind string
	switch lib.Kind {
	case catalog.KindMovies:
		kind = catalog.TitleMovie
	case catalog.KindShows:
		kind = catalog.TitleSeries
	default:
		return fmt.Errorf("library %q has unknown kind %q", lib.ID, lib.Kind)
	}
	// The guard above admitted the user to this library, so its stamp alone
	// says whether the page is current.
	scope := catalog.TitleScope{Libraries: []string{libraryID}}
	if done, err := h.revalidate(w, r, scope); done || err != nil {
		return err
	}
	page, err := h.titlePage(r.Context(), catalog.TitleQuery{
		Scope:  scope,
		Filter: catalog.TitleFilter{Kind: kind, LibraryIDs: []string{libraryID}},
		Sort:   lq.sort,
		Search: lq.search,
		After:  lq.after,
	}, lq.limit)
	if err != nil {
		return err
	}
	api.WriteJSON(w, http.StatusOK, titleListResponse{Items: titleItems(page.rows), HasMore: page.hasMore, NextCursor: page.next})
	return nil
}

// listAllTitles pages through the movies and series of every library the user
// may see, narrowed by the title filters. Added first by default.
func (h *Handler) listAllTitles(w http.ResponseWriter, r *http.Request) error {
	lq, err := parseListQuery(r.URL.RawQuery, catalog.SortAddedDesc)
	if err != nil {
		return err
	}
	filter, err := parseTitleFilter(lq.query)
	if err != nil {
		return err
	}
	scope, err := h.titleScope(r.Context())
	if err != nil {
		return err
	}
	if done, err := h.revalidate(w, r, scope); done || err != nil {
		return err
	}
	page, err := h.titlePage(r.Context(), catalog.TitleQuery{
		Scope:  scope,
		Filter: filter,
		Sort:   lq.sort,
		After:  lq.after,
	}, lq.limit)
	if err != nil {
		return err
	}
	api.WriteJSON(w, http.StatusOK, titleListResponse{Items: titleItems(page.rows), HasMore: page.hasMore, NextCursor: page.next})
	return nil
}

// parseTitleFilter reads the filter parameters of a cross-library title list.
// Each one is a flat AND; a library_id the user may not see matches nothing.
func parseTitleFilter(query url.Values) (catalog.TitleFilter, error) {
	var f catalog.TitleFilter
	if query.Has("q") {
		return f, api.BadRequest("invalid_query", "q is only accepted on a library's titles")
	}
	switch kind := query.Get("kind"); kind {
	case "", catalog.TitleMovie, catalog.TitleSeries:
		f.Kind = kind
	default:
		return f, api.BadRequest("invalid_kind", "kind must be movie or series")
	}
	libs := query["library_id"]
	if len(libs) > maxLibraryFilter {
		return f, api.BadRequest("invalid_library_id", "at most %d library_id values", maxLibraryFilter)
	}
	for _, id := range libs {
		if id == "" {
			return f, api.BadRequest("invalid_library_id", "library_id must not be empty")
		}
	}
	if len(libs) > 0 {
		f.LibraryIDs = libs
	}
	if raw := query.Get("year"); raw != "" {
		year, err := strconv.Atoi(raw)
		if err != nil || year < 1 || year > 9999 {
			return f, api.BadRequest("invalid_year", "year must be a four-digit year")
		}
		f.Year = year
	}
	for _, p := range []struct {
		name string
		dst  *string
	}{{"tag", &f.Tag}, {"genre", &f.Genre}, {"collection_id", &f.CollectionID}} {
		*p.dst = query.Get(p.name)
		if utf8.RuneCountInString(*p.dst) > maxQueryLen {
			return f, api.BadRequest("invalid_"+p.name, "%s must be at most %d characters", p.name, maxQueryLen)
		}
	}
	return f, nil
}

func parseLimit(raw string) (int, error) {
	if raw == "" {
		return defaultLimit, nil
	}
	n, err := strconv.Atoi(raw)
	if err != nil || n < 1 || n > maxLimit {
		return 0, api.BadRequest("invalid_limit", "limit must be between 1 and %d", maxLimit)
	}
	return n, nil
}

func encodeCursor(sort catalog.TitleSort, key, id string) string {
	raw, _ := json.Marshal(cursor{Sort: string(sort), Key: key, ID: id}) // three strings cannot fail
	return base64.RawURLEncoding.EncodeToString(raw)
}

func decodeCursor(raw string) (*catalog.TitleCursor, error) {
	decoded, err := base64.RawURLEncoding.DecodeString(raw)
	if err != nil {
		return nil, err
	}
	var c cursor
	if err := json.Unmarshal(decoded, &c); err != nil {
		return nil, err
	}
	sort, ok := catalog.ParseTitleSort(c.Sort)
	if !ok {
		return nil, fmt.Errorf("browse: cursor sort %q", c.Sort)
	}
	return &catalog.TitleCursor{Sort: sort, Key: c.Key, ID: c.ID}, nil
}

func toListItem(l catalog.MovieListing) listItem {
	item := listItem{
		Kind:          "movie",
		ID:            l.ID,
		LibraryID:     l.LibraryID,
		Title:         l.Title,
		Year:          l.Year,
		RuntimeS:      l.RuntimeS,
		ContentRating: l.ContentRating,
		Genres:        nonNil(l.Genres),
		Playable:      l.Playable,
		AddedAt:       l.AddedAt,
	}
	if l.MetadataID != "" {
		item.MetadataID = &l.MetadataID
	}
	if l.HasPoster {
		item.PosterURL = posterURL(l.ID)
	}
	return item
}

// --- detail ------------------------------------------------------------

type ratingJSON struct {
	Source string  `json:"source"`
	Value  float64 `json:"value"`
	Votes  int     `json:"votes"`
}

type trackJSON struct {
	Type      string `json:"type"`
	Number    int    `json:"number"`
	Codec     string `json:"codec,omitempty"`
	Language  string `json:"language,omitempty"`
	Title     string `json:"title,omitempty"`
	Default   bool   `json:"default"`
	Forced    bool   `json:"forced"`
	Channels  int    `json:"channels,omitempty"`
	Width     int    `json:"width,omitempty"`
	Height    int    `json:"height,omitempty"`
	HDRFormat string `json:"hdr_format,omitempty"`
	Profile   string `json:"profile,omitempty"`
}

type fileJSON struct {
	ID         string      `json:"id"`
	Edition    string      `json:"edition,omitempty"`
	Container  string      `json:"container,omitempty"`
	DurationMS int64       `json:"duration_ms,omitempty"`
	Size       int64       `json:"size,omitempty"`
	Playable   bool        `json:"playable"`
	Tracks     []trackJSON `json:"tracks"`
}

type movieJSON struct {
	Cast                []creditJSON      `json:"cast"`
	Crew                []creditJSON      `json:"crew"`
	ID                  string            `json:"id"`
	LibraryID           string            `json:"library_id"`
	Title               string            `json:"title"`
	OriginalTitle       string            `json:"original_title"`
	OriginalLanguage    string            `json:"original_language"`
	Year                int               `json:"year"`
	ReleaseDate         string            `json:"release_date"`
	RuntimeS            int               `json:"runtime_s"`
	Status              string            `json:"status"`
	Overview            string            `json:"overview"`
	Tagline             string            `json:"tagline"`
	Homepage            string            `json:"homepage"`
	ContentRating       string            `json:"content_rating"`
	Adult               bool              `json:"adult"`
	Ratings             []ratingJSON      `json:"ratings"`
	Genres              []string          `json:"genres"`
	Keywords            []string          `json:"keywords"`
	ProductionCompanies []string          `json:"production_companies"`
	ProductionCountries []string          `json:"production_countries"`
	SpokenLanguages     []string          `json:"spoken_languages"`
	CollectionName      string            `json:"collection_name"`
	CollectionID        *string           `json:"collection_id"`
	MatchStatus         string            `json:"match_status"`
	ExternalIDs         map[string]string `json:"external_ids"`
	PosterURL           string            `json:"poster_url,omitempty"`
	BackdropURL         string            `json:"backdrop_url,omitempty"`
	LogoURL             string            `json:"logo_url,omitempty"`
	AddedAt             time.Time         `json:"added_at"`
	MetadataUpdatedAt   time.Time         `json:"metadata_updated_at,omitzero"`
	Files               []fileJSON        `json:"files"`
}

func (h *Handler) getMovie(w http.ResponseWriter, r *http.Request) error {
	ctx := r.Context()
	id := r.PathValue("id")
	m, err := h.store.GetMovie(ctx, id)
	if errors.Is(err, catalog.ErrNotFound) {
		return api.NotFound("movie not found")
	}
	if err != nil {
		return err
	}
	if err := h.guardLibrary(ctx, m.LibraryID, "movie not found"); err != nil {
		return err
	}
	ratings, err := decodeRatings(m.Ratings)
	if err != nil {
		return err
	}
	externalIDs, err := h.store.ExternalIDs(ctx, catalog.OwnerMovie, id)
	if err != nil {
		return err
	}
	poster, backdrop, logo, err := h.imageURLs(ctx, id)
	if err != nil {
		return err
	}
	files, err := h.movieFiles(ctx, id)
	if err != nil {
		return err
	}
	cast, crew, err := h.credits(ctx, catalog.OwnerMovie, id)
	if err != nil {
		return err
	}
	return api.WriteConditionalJSON(w, r, movieJSON{
		Cast: cast, Crew: crew,
		ID:                  m.ID,
		LibraryID:           m.LibraryID,
		Title:               m.Title,
		OriginalTitle:       m.OriginalTitle,
		OriginalLanguage:    m.OriginalLanguage,
		Year:                m.Year,
		ReleaseDate:         m.ReleaseDate,
		RuntimeS:            m.RuntimeS,
		Status:              m.Status,
		Overview:            m.Overview,
		Tagline:             m.Tagline,
		Homepage:            m.Homepage,
		ContentRating:       m.ContentRating,
		Adult:               m.Adult,
		Ratings:             ratings,
		Genres:              nonNil(m.Genres),
		Keywords:            nonNil(m.Keywords),
		ProductionCompanies: nonNil(m.ProductionCompanies),
		ProductionCountries: nonNil(m.ProductionCountries),
		SpokenLanguages:     nonNil(m.SpokenLanguages),
		CollectionName:      m.CollectionName,
		CollectionID:        optionalString(m.CollectionID),
		MatchStatus:         m.MatchStatus,
		ExternalIDs:         externalIDs,
		PosterURL:           poster,
		BackdropURL:         backdrop,
		LogoURL:             logo,
		AddedAt:             m.AddedAt,
		MetadataUpdatedAt:   m.MetadataUpdatedAt,
		Files:               files,
	})
}

func decodeRatings(raw json.RawMessage) ([]ratingJSON, error) {
	out := []ratingJSON{}
	if len(raw) == 0 {
		return out, nil
	}
	var ratings []ratingJSON
	if err := json.Unmarshal(raw, &ratings); err != nil {
		return nil, fmt.Errorf("browse: decode ratings: %w", err)
	}
	if ratings != nil {
		out = ratings
	}
	return out, nil
}

func (h *Handler) imageURLs(ctx context.Context, movieID string) (poster, backdrop, logo string, err error) {
	images, err := h.store.ListImages(ctx, catalog.OwnerMovie, movieID)
	if err != nil {
		return "", "", "", err
	}
	for _, img := range images {
		switch img.Kind {
		case catalog.ImagePoster:
			if poster == "" {
				poster = posterURL(movieID)
			}
		case catalog.ImageBackdrop:
			if backdrop == "" {
				backdrop = backdropURL(movieID)
			}
		case catalog.ImageLogo:
			if logo == "" {
				logo = logoURL(movieID)
			}
		}
	}
	return poster, backdrop, logo, nil
}

func (h *Handler) movieFiles(ctx context.Context, movieID string) ([]fileJSON, error) {
	files, err := h.store.ListMovieFiles(ctx, movieID)
	if err != nil {
		return nil, err
	}
	return h.filesFrom(ctx, files)
}

func (h *Handler) filesFrom(ctx context.Context, files []catalog.VideoFile) ([]fileJSON, error) {
	out := make([]fileJSON, 0, len(files))
	for _, f := range files {
		tracks, err := h.store.ListTracks(ctx, f.ID)
		if err != nil {
			return nil, err
		}
		out = append(out, fileFrom(f, tracks))
	}
	return out, nil
}

func fileFrom(f catalog.VideoFile, tracks []catalog.Track) fileJSON {
	ts := make([]trackJSON, 0, len(tracks))
	for _, t := range tracks {
		ts = append(ts, trackJSON{
			Type:      t.Type,
			Number:    t.Number,
			Codec:     t.Codec,
			Language:  t.Language,
			Title:     t.Title,
			Default:   t.Default,
			Forced:    t.Forced,
			Channels:  t.Channels,
			Width:     t.Width,
			Height:    t.Height,
			HDRFormat: t.HDRFormat,
			Profile:   t.Profile,
		})
	}
	return fileJSON{
		ID:         f.ID,
		Edition:    f.Edition,
		Container:  f.Container,
		DurationMS: f.DurationMS,
		Size:       f.Size,
		Playable:   !f.ProbedAt.IsZero(),
		Tracks:     ts,
	}
}

// --- images ------------------------------------------------------------

var imageTypes = map[string]string{
	".jpg":  "image/jpeg",
	".jpeg": "image/jpeg",
	".png":  "image/png",
	".webp": "image/webp",
}

func (h *Handler) serveImage(ownerKind, kind string) api.HandlerFunc {
	return func(w http.ResponseWriter, r *http.Request) error {
		id := r.PathValue("id")
		if err := h.guardOwner(r.Context(), ownerKind, id, "image not found"); err != nil {
			return err
		}
		images, err := h.store.ListImages(r.Context(), ownerKind, id)
		if err != nil {
			return err
		}
		var img *catalog.Image
		for i := range images {
			if images[i].Kind == kind {
				img = &images[i]
				break
			}
		}
		if img == nil {
			return api.NotFound("image not found")
		}
		// Never follow a stored path out of the data directory.
		rel := filepath.FromSlash(img.FilePath)
		if !filepath.IsLocal(rel) {
			return api.NotFound("image not found")
		}
		contentType := imageTypes[strings.ToLower(path.Ext(img.FilePath))]
		if contentType == "" {
			return api.NotFound("image not found")
		}
		f, err := os.Open(filepath.Join(h.dataDir, rel))
		if err != nil {
			return api.NotFound("image not found")
		}
		defer f.Close()
		st, err := f.Stat()
		if err != nil || !st.Mode().IsRegular() {
			return api.NotFound("image not found")
		}
		w.Header().Set("Content-Type", contentType)
		w.Header().Set("ETag", `"`+img.ID+`"`)
		w.Header().Set("Cache-Control", "private, no-cache")
		http.ServeContent(w, r, st.Name(), st.ModTime(), f)
		return nil
	}
}

func posterURL(id string) string   { return "/images/movies/" + id + "/poster" }
func backdropURL(id string) string { return "/images/movies/" + id + "/backdrop" }
func logoURL(id string) string     { return "/images/movies/" + id + "/logo" }

func nonNil(l []string) []string {
	if l == nil {
		return []string{}
	}
	return l
}

// optionalString is nil for "", so the JSON carries null rather than "".
func optionalString(s string) *string {
	if s == "" {
		return nil
	}
	return &s
}
