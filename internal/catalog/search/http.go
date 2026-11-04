package search

import (
	"context"
	"encoding/base64"
	"encoding/json"
	"errors"
	"fmt"
	"log/slog"
	"net/http"
	"net/url"
	"strconv"
	"strings"
	"time"
	"unicode/utf8"

	"github.com/kownip/moss/internal/catalog"
	"github.com/kownip/moss/internal/platform/api"
	"github.com/kownip/moss/internal/platform/identity"
	"github.com/kownip/moss/internal/platform/jobs"
	"github.com/kownip/moss/internal/platform/registry"
)

const (
	defaultLimit = 20
	maxLimit     = 50
	maxQueryLen  = 200

	// JobKind is the jobs.Runner kind of an index rebuild; JobKey its only key.
	JobKind = "reindex"
	JobKey  = "search"
)

// Handler serves the search endpoints.
type Handler struct {
	index  *Index
	access identity.Access
	runner *jobs.Runner
	titles Titles
	online *Online
	// settings is the user settings registry, returned as kind "setting".
	settings []registry.Entry
	log      *slog.Logger
}

// Titles reads titles_metadata rows, for GET /api/v1/metadata/{id}.
type Titles interface {
	GetTitleMetadata(ctx context.Context, id string) (catalog.TitleMetadata, error)
	TitleLinks(ctx context.Context, id string) ([]catalog.TitleLink, error)
}

// WithTitles serves GET /api/v1/metadata/{id} from t.
func (h *Handler) WithTitles(t Titles) *Handler {
	h.titles = t
	return h
}

func NewHandler(index *Index, log *slog.Logger) *Handler {
	return &Handler{index: index, log: log}
}

// WithAccess limits hits to the libraries a shows the signed-in user. A nil a
// shows everything.
func (h *Handler) WithAccess(a identity.Access) *Handler {
	h.access = a
	return h
}

// WithJobs lets the handler start index rebuilds on runner.
func (h *Handler) WithJobs(runner *jobs.Runner) *Handler {
	h.runner = runner
	return h
}

func (h *Handler) Routes(r api.Router) {
	r.Handle("GET /api/v1/search", api.Handle(h.search, h.log))
	if h.titles != nil {
		r.Handle("GET /api/v1/metadata/{id}", api.Handle(h.getTitle, h.log))
	}
	if h.online != nil {
		r.Handle("GET /api/v1/search/online", api.Handle(h.searchOnline, h.log))
	}
	if h.runner != nil {
		r.Handle("POST /api/v1/admin/search/reindex", api.Handle(h.reindex, h.log))
	}
}

// --- GET /api/v1/search --------------------------------------------------------

type parentJSON struct {
	ID    string `json:"id"`
	Title string `json:"title"`
}

type hitJSON struct {
	Kind          string      `json:"kind"`
	ID            string      `json:"id"`
	Title         string      `json:"title"`
	Subtitle      string      `json:"subtitle"`
	Year          int         `json:"year,omitempty"`
	SeasonNumber  int         `json:"season_number,omitempty"`
	EpisodeNumber int         `json:"episode_number,omitempty"`
	LibraryID     string      `json:"library_id,omitempty"`
	LibraryName   string      `json:"library_name,omitempty"`
	Parent        *parentJSON `json:"parent,omitempty"`
	PosterURL     string      `json:"poster_url,omitempty"`
	Discovery     bool        `json:"discovery,omitempty"`
	Provider      string      `json:"provider,omitempty"`
	ProviderID    string      `json:"provider_id,omitempty"`
	Tier          string      `json:"tier"`
	Matched       string      `json:"matched"`
	Snippet       []Segment   `json:"snippet,omitempty"`
}

type searchResponse struct {
	Items      []hitJSON `json:"items"`
	NextCursor *string   `json:"next_cursor"`
}

var tierNames = [...]string{"exact", "title_prefix", "word_prefix", "other"}

func (h *Handler) search(w http.ResponseWriter, r *http.Request) error {
	values, err := url.ParseQuery(r.URL.RawQuery)
	if err != nil {
		return api.BadRequest("invalid_query_string", "the query string is malformed")
	}
	text := values.Get("q")
	if strings.TrimSpace(text) == "" {
		return api.BadRequest("invalid_query", "q is required")
	}
	if utf8.RuneCountInString(text) > maxQueryLen {
		return api.BadRequest("invalid_query", "q must be at most %d characters", maxQueryLen)
	}
	limit := defaultLimit
	if raw := values.Get("limit"); raw != "" {
		n, err := strconv.Atoi(raw)
		if err != nil || n < 1 || n > maxLimit {
			return api.BadRequest("invalid_limit", "limit must be between 1 and %d", maxLimit)
		}
		limit = n
	}
	q := Query{Text: text, Limit: limit, LibraryID: values.Get("library_id")}
	if raw, ok := values["kind"]; ok {
		q.Kinds = []string{} // named but possibly all unknown: match nothing rather than everything
		for _, v := range raw {
			for _, k := range strings.Split(v, ",") {
				if k = strings.TrimSpace(k); k != "" {
					q.Kinds = append(q.Kinds, k)
				}
			}
		}
	}
	if raw := values.Get("cursor"); raw != "" {
		c, err := decodeCursor(raw)
		if err != nil {
			return api.BadRequest("invalid_cursor", "cursor is malformed")
		}
		q.After = &c
	}
	all, ids, err := identity.VisibleLibraries(r.Context(), h.access)
	if err != nil {
		return err
	}
	q.Scope = Scope{All: all, Libraries: ids}

	out := searchResponse{Items: []hitJSON{}}
	var next *Cursor
	inSettings := q.After != nil && q.After.Group == settingsGroup
	if !inSettings {
		page, err := h.index.Search(r.Context(), q)
		if err != nil {
			return err
		}
		for _, hit := range page.Hits {
			out.Items = append(out.Items, toHitJSON(hit))
		}
		next = page.Next
	}
	// User settings come after every title and library (decision Q20).
	if next == nil && h.wantsSettings(q) {
		var after string
		if inSettings {
			after = q.After.RefID
		}
		hits, more := h.settingHits(text, after, q.Limit-len(out.Items))
		out.Items = append(out.Items, hits...)
		switch {
		case more && len(hits) > 0:
			next = &Cursor{Group: settingsGroup, Kind: KindSetting, RefID: hits[len(hits)-1].ID}
		case more:
			// The titles filled the page: the next page starts the settings.
			next = &Cursor{Group: settingsGroup, Kind: KindSetting, RefID: "-"}
		}
	}
	if next != nil {
		s := encodeCursor(*next)
		out.NextCursor = &s
	}
	api.WriteJSON(w, http.StatusOK, out)
	return nil
}

// KindSetting is the kind of a user setting hit; settingsGroup orders them
// after every title and library.
const (
	KindSetting   = "setting"
	settingsGroup = 2
)

// WithSettings makes the in-app search return entries of the user settings
// registry as kind "setting".
func (h *Handler) WithSettings(entries []registry.Entry) *Handler {
	h.settings = entries
	return h
}

func (h *Handler) wantsSettings(q Query) bool {
	if len(h.settings) == 0 || q.LibraryID != "" || parseQuery(q.Text).HasSxE {
		return false
	}
	return q.Kinds == nil || containsKind(q.Kinds, KindSetting)
}

// settingHits matches the settings registry (name and label, then
// description, typos tolerated) and returns up to limit hits after the one
// named after, and whether more follow.
func (h *Handler) settingHits(text, after string, limit int) ([]hitJSON, bool) {
	matches := registry.Search(h.settings, text)
	if after != "" {
		for i, m := range matches {
			if m.Name == after {
				matches = matches[i+1:]
				break
			}
		}
	}
	if limit <= 0 {
		return nil, len(matches) > 0
	}
	more := len(matches) > limit
	if more {
		matches = matches[:limit]
	}
	out := make([]hitJSON, 0, len(matches))
	for _, m := range matches {
		hit := hitJSON{Kind: KindSetting, ID: m.Name, Title: m.Label, Subtitle: joinNonEmpty(" · ", "Settings", titleCase(m.Page)),
			Tier: "other", Matched: m.Matched}
		if !m.Typo && m.Matched != registry.FieldDescription {
			hit.Tier = "word_prefix"
		}
		if m.Matched == registry.FieldDescription {
			hit.Snippet = snippet(m.Description, words(fold(text)))
		}
		out = append(out, hit)
	}
	return out, more
}

func titleCase(s string) string {
	if s == "" {
		return s
	}
	return strings.ToUpper(s[:1]) + s[1:]
}

func toHitJSON(h Hit) hitJSON {
	out := hitJSON{
		Kind:        h.Kind,
		ID:          h.ID,
		Title:       h.Title,
		Year:        h.Year,
		LibraryID:   h.LibraryID,
		LibraryName: h.LibraryName,
		Tier:        tierNames[h.Tier],
		Matched:     h.Matched,
		Snippet:     h.Snippet,
	}
	if h.Discovery {
		// No library holds it that the caller can see: say nothing about the
		// server, only what the provider says.
		out.Discovery, out.Provider, out.ProviderID = true, h.Provider, h.ProviderID
		out.PosterURL = h.PosterURL
		out.Subtitle = joinNonEmpty(" · ", yearText(h.Year), "Not in your libraries")
		return out
	}
	switch h.Kind {
	case KindMovie:
		out.Subtitle = joinNonEmpty(" · ", yearText(h.Year), h.LibraryName)
		if h.Poster {
			out.PosterURL = "/images/movies/" + h.ID + "/poster"
		}
	case KindSeries:
		out.Subtitle = joinNonEmpty(" · ", yearText(h.Year), h.LibraryName)
		if h.Poster {
			out.PosterURL = "/images/series/" + h.ID + "/poster"
		}
	case KindEpisode:
		out.SeasonNumber, out.EpisodeNumber = h.Season, h.Episode
		if out.Title == "" {
			// A scanned episode may not have a title until its metadata lands.
			out.Title = fmt.Sprintf("Episode %d", h.Episode)
		}
		out.Parent = &parentJSON{ID: h.ParentID, Title: h.ParentTitle}
		out.Subtitle = joinNonEmpty(" · ", h.ParentTitle, fmt.Sprintf("S%02dE%02d", h.Season, h.Episode))
		switch {
		case h.Poster:
			out.PosterURL = "/images/episodes/" + h.ID + "/thumb"
		case h.ParentArt:
			out.PosterURL = "/images/series/" + h.ParentID + "/poster"
		}
	case KindLibrary:
		out.Subtitle = "Library"
	}
	return out
}

func joinNonEmpty(sep string, parts ...string) string {
	var keep []string
	for _, p := range parts {
		if p != "" {
			keep = append(keep, p)
		}
	}
	return strings.Join(keep, sep)
}

func encodeCursor(c Cursor) string {
	raw, _ := json.Marshal(c) // plain fields; cannot fail
	return base64.RawURLEncoding.EncodeToString(raw)
}

func decodeCursor(raw string) (Cursor, error) {
	var c Cursor
	decoded, err := base64.RawURLEncoding.DecodeString(raw)
	if err != nil {
		return c, err
	}
	if err := json.Unmarshal(decoded, &c); err != nil {
		return c, err
	}
	if c.Kind == "" || c.RefID == "" || c.Tier < 0 || c.Tier >= len(tierNames) {
		return c, errors.New("incomplete cursor")
	}
	return c, nil
}

// --- POST /api/v1/admin/search/reindex -------------------------------------------

// Progress is the progress of a rebuild job: index entries written of total.
type Progress struct {
	Done  int `json:"done"`
	Total int `json:"total"`
}

func (h *Handler) reindex(w http.ResponseWriter, r *http.Request) error {
	job, err := h.runner.Start(JobKind, JobKey, func(ctx context.Context, report func(any)) (any, error) {
		var last Progress
		err := h.index.Rebuild(ctx, func(done, total int) {
			last = Progress{Done: done, Total: total}
			report(last)
		})
		return last, err
	})
	switch {
	case errors.Is(err, jobs.ErrAlreadyRunning):
		return api.Conflict("already_running", "a search index rebuild is already queued, running or paused").WithDetails(job)
	case errors.Is(err, jobs.ErrClosed):
		return api.Errorf(http.StatusServiceUnavailable, "shutting_down", "the server is shutting down")
	case err != nil:
		return err
	}
	w.Header().Set("Location", "/api/v1/jobs/"+job.ID)
	api.WriteJSON(w, http.StatusAccepted, job)
	return nil
}

// --- GET /api/v1/metadata/{id} ----------------------------------------------------

type aliasJSON struct {
	Language string `json:"language,omitempty"`
	Country  string `json:"country,omitempty"`
	Type     string `json:"type,omitempty"`
	Text     string `json:"text"`
}

type linkJSON struct {
	Kind      string `json:"kind"`
	ID        string `json:"id"`
	LibraryID string `json:"library_id"`
}

type titleJSON struct {
	ID                  string      `json:"id"`
	Kind                string      `json:"kind"`
	Provider            string      `json:"provider"`
	ProviderID          string      `json:"provider_id"`
	ParentID            string      `json:"parent_id,omitempty"`
	Title               string      `json:"title"`
	OriginalTitle       string      `json:"original_title,omitempty"`
	OriginalLanguage    string      `json:"original_language,omitempty"`
	Year                int         `json:"year,omitempty"`
	Date                string      `json:"date,omitempty"`
	RuntimeS            int         `json:"runtime_s,omitempty"`
	Status              string      `json:"status,omitempty"`
	Overview            string      `json:"overview,omitempty"`
	Tagline             string      `json:"tagline,omitempty"`
	ContentRating       string      `json:"content_rating,omitempty"`
	Genres              []string    `json:"genres"`
	Keywords            []string    `json:"keywords"`
	ProductionCompanies []string    `json:"production_companies"`
	Networks            []string    `json:"networks"`
	CollectionName      string      `json:"collection_name,omitempty"`
	SeasonNumber        int         `json:"season_number,omitempty"`
	EpisodeNumber       int         `json:"episode_number,omitempty"`
	PosterURL           string      `json:"poster_url,omitempty"`
	Detailed            bool        `json:"detailed"`
	FetchedAt           time.Time   `json:"fetched_at"`
	Aliases             []aliasJSON `json:"aliases"`
	LibraryItems        []linkJSON  `json:"library_items"`
}

func nonNilStrings(l []string) []string {
	if l == nil {
		return []string{}
	}
	return l
}

// getTitle answers one titles_metadata row. Any signed-in user may open it
// (decision Q1a). library_items lists only items in libraries the caller can
// see, so the answer claims nothing about hidden libraries.
func (h *Handler) getTitle(w http.ResponseWriter, r *http.Request) error {
	ctx := r.Context()
	t, err := h.titles.GetTitleMetadata(ctx, r.PathValue("id"))
	if errors.Is(err, catalog.ErrNotFound) {
		return api.NotFound("title not found")
	}
	if err != nil {
		return err
	}
	links, err := h.titles.TitleLinks(ctx, t.ID)
	if err != nil {
		return err
	}
	all, ids, err := identity.VisibleLibraries(ctx, h.access)
	if err != nil {
		return err
	}
	visible := map[string]bool{}
	for _, id := range ids {
		visible[id] = true
	}
	out := titleJSON{
		ID: t.ID, Kind: t.Kind, Provider: t.Provider, ProviderID: t.ProviderID, ParentID: t.ParentID,
		Title: t.Title, OriginalTitle: t.OriginalTitle, OriginalLanguage: t.OriginalLanguage, Year: t.Year,
		Date: t.Date, RuntimeS: t.RuntimeS, Status: t.Status, Overview: t.Overview, Tagline: t.Tagline,
		ContentRating: t.ContentRating, Genres: nonNilStrings(t.Genres), Keywords: nonNilStrings(t.Keywords),
		ProductionCompanies: nonNilStrings(t.ProductionCompanies), Networks: nonNilStrings(t.Networks),
		CollectionName: t.CollectionName, SeasonNumber: t.SeasonNumber, EpisodeNumber: t.EpisodeNumber,
		PosterURL: t.PosterURL, Detailed: t.Detailed, FetchedAt: t.FetchedAt.UTC(),
		Aliases: []aliasJSON{}, LibraryItems: []linkJSON{},
	}
	for _, a := range t.Aliases {
		out.Aliases = append(out.Aliases, aliasJSON{Language: a.Language, Country: a.Country, Type: a.Type, Text: a.Text})
	}
	for _, l := range links {
		if all || visible[l.LibraryID] {
			out.LibraryItems = append(out.LibraryItems, linkJSON{Kind: l.OwnerKind, ID: l.OwnerID, LibraryID: l.LibraryID})
		}
	}
	api.WriteJSON(w, http.StatusOK, out)
	return nil
}
