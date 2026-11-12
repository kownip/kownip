package progress

import (
	"context"
	"errors"
	"log/slog"
	"net/http"
	"net/url"
	"strconv"
	"time"

	"github.com/kownip/moss/internal/catalog"
	"github.com/kownip/moss/internal/platform/api"
	"github.com/kownip/moss/internal/platform/identity"
	"github.com/kownip/moss/internal/playback"
)

const (
	defaultLimit = 20
	maxLimit     = 100
	// maxContinueScan bounds how many entries continue-watching reads while
	// skipping those in libraries the user cannot see.
	maxContinueScan = 500
)

// Handler serves the watch-progress and continue-watching endpoints.
type Handler struct {
	store *Store
	items Items
	log   *slog.Logger

	access identity.Access
	owners OwnerLibraries
	// thresholds decide what counts as watched and what resumes. Nil means
	// the built-in thresholds.
	thresholds *Thresholds
}

// WithThresholds sets the resume and watched percentages. A heartbeat at or
// above the watched percentage marks the item watched unless the client says
// otherwise; continue-watching leaves out positions below the resume minimum.
func (h *Handler) WithThresholds(t *Thresholds) *Handler {
	h.thresholds = t
	return h
}

// OwnerLibraries maps an item to the library that holds it. *catalog.Store
// implements it.
type OwnerLibraries interface {
	OwnerLibraryID(ctx context.Context, ownerKind, ownerID string) (string, error)
}

// WithAccess hides the progress of items in libraries the user may not see:
// those routes answer 404 as for a missing item, and continue-watching leaves
// such items out.
func (h *Handler) WithAccess(a identity.Access, owners OwnerLibraries) *Handler {
	h.access, h.owners = a, owners
	return h
}

// canSeeItem reports whether the user may see the item of the given kind.
func (h *Handler) canSeeItem(ctx context.Context, visible func(string) bool, kind, id string) (bool, error) {
	libraryID, err := h.owners.OwnerLibraryID(ctx, kind, id)
	if errors.Is(err, catalog.ErrNotFound) {
		return false, nil
	}
	if err != nil {
		return false, err
	}
	return visible(libraryID), nil
}

// guardItem answers the not-found error of a missing item when the user may
// not see it.
func (h *Handler) guardItem(ctx context.Context, kind, id string) error {
	if h.access == nil {
		return nil
	}
	visible, err := identity.Visible(ctx, h.access)
	if err != nil {
		return err
	}
	ok, err := h.canSeeItem(ctx, visible, kind, id)
	if err != nil {
		return err
	}
	if !ok {
		return api.NotFound("item %q not found", id)
	}
	return nil
}

// New builds a progress handler. log may be nil, which suppresses logging.
func New(store *Store, items Items, log *slog.Logger) *Handler {
	return &Handler{store: store, items: items, log: log}
}

func (h *Handler) Routes(r api.Router) {
	r.Handle("PUT /api/v1/items/{id}/progress", api.Handle(h.put, h.log))
	r.Handle("DELETE /api/v1/items/{id}/progress", api.Handle(h.delete, h.log))
	r.Handle("GET /api/v1/items/{id}/progress", api.Handle(h.get, h.log))
	r.Handle("GET /api/v1/continue-watching", api.Handle(h.continueWatching, h.log))
	r.Handle("GET /api/v1/series/{id}/progress", api.Handle(h.seriesProgress, h.log))
}

type putBody struct {
	PositionMS *int64 `json:"position_ms"`
	DurationMS *int64 `json:"duration_ms"`
	FileID     string `json:"file_id"`
	Watched    *bool  `json:"watched"`
}

type stateResponse struct {
	ItemID     string    `json:"item_id"`
	PositionMS int64     `json:"position_ms"`
	DurationMS int64     `json:"duration_ms"`
	Watched    bool      `json:"watched"`
	UpdatedAt  time.Time `json:"updated_at"`
}

func stateFrom(e Entry) stateResponse {
	return stateResponse{
		ItemID:     e.OwnerID,
		PositionMS: e.PositionMS,
		DurationMS: e.DurationMS,
		Watched:    e.Watched,
		UpdatedAt:  e.UpdatedAt,
	}
}

func (h *Handler) put(w http.ResponseWriter, r *http.Request) error {
	id := r.PathValue("id")
	var body putBody
	if err := api.DecodeJSON(w, r, &body); err != nil {
		return err
	}
	if body.PositionMS == nil || body.DurationMS == nil {
		return api.BadRequest("invalid_position", "position_ms and duration_ms are required")
	}
	position, duration := *body.PositionMS, *body.DurationMS
	if position < 0 || duration <= 0 || position > duration {
		return api.BadRequest("invalid_position", "duration_ms must be positive and position_ms must be between 0 and duration_ms")
	}

	ctx := r.Context()
	kind, exists, err := h.items.ItemKind(ctx, id)
	if err != nil {
		return err
	}
	if !exists {
		return api.NotFound("item %q not found", id)
	}
	if err := h.guardItem(ctx, kind, id); err != nil {
		return err
	}
	if body.FileID != "" {
		ok, err := h.items.FileExists(ctx, kind, id, body.FileID)
		if err != nil {
			return err
		}
		if !ok {
			return api.Errorf(http.StatusNotFound, "file_not_found", "file %q not found for item %q", body.FileID, id)
		}
	}

	// A heartbeat is idempotent: reaching the watched percentage marks the
	// item watched unless the client says otherwise.
	watched := thresholdsOrDefault(h.thresholds).watched(position, duration)
	if body.Watched != nil {
		watched = *body.Watched
	}

	entry := Entry{
		UserID:      playback.UserID(ctx),
		OwnerKind:   kind,
		OwnerID:     id,
		VideoFileID: body.FileID,
		PositionMS:  position,
		DurationMS:  duration,
		Watched:     watched,
	}
	if err := h.store.Upsert(ctx, entry); err != nil {
		return err
	}
	stored, err := h.store.Get(ctx, entry.UserID, entry.OwnerKind, entry.OwnerID)
	if err != nil {
		return err
	}
	api.WriteJSON(w, http.StatusOK, stateFrom(stored))
	return nil
}

func (h *Handler) delete(w http.ResponseWriter, r *http.Request) error {
	id := r.PathValue("id")
	ctx := r.Context()
	kind, exists, err := h.items.ItemKind(ctx, id)
	if err != nil {
		return err
	}
	if !exists {
		return api.NotFound("item %q not found", id)
	}
	if err := h.guardItem(ctx, kind, id); err != nil {
		return err
	}
	if err := h.store.Delete(ctx, playback.UserID(ctx), kind, id); err != nil {
		return err
	}
	w.WriteHeader(http.StatusNoContent)
	return nil
}

func (h *Handler) get(w http.ResponseWriter, r *http.Request) error {
	id := r.PathValue("id")
	ctx := r.Context()
	kind, exists, err := h.items.ItemKind(ctx, id)
	if err != nil {
		return err
	}
	if !exists {
		return api.NotFound("item %q not found", id)
	}
	if err := h.guardItem(ctx, kind, id); err != nil {
		return err
	}
	stored, err := h.store.Get(ctx, playback.UserID(ctx), kind, id)
	if errors.Is(err, ErrNotFound) {
		return api.Errorf(http.StatusNotFound, "no_progress", "no progress stored for item %q", id)
	}
	if err != nil {
		return err
	}
	return api.WriteConditionalJSON(w, r, stateFrom(stored))
}

type continueItem struct {
	ItemID     string    `json:"item_id"`
	Title      string    `json:"title"`
	Year       int       `json:"year"`
	PositionMS int64     `json:"position_ms"`
	DurationMS int64     `json:"duration_ms"`
	UpdatedAt  time.Time `json:"updated_at"`
	// NextEpisode is null for movies and for the last episode, matching the
	// playback response's next_episode.
	NextEpisode *playback.NextEpisode `json:"next_episode"`
}

type continueResponse struct {
	Items []continueItem `json:"items"`
}

func (h *Handler) continueWatching(w http.ResponseWriter, r *http.Request) error {
	// r.URL.Query() silently drops a malformed query string; parse it
	// ourselves so a bad request does not turn into the default list.
	query, err := url.ParseQuery(r.URL.RawQuery)
	if err != nil {
		return api.BadRequest("invalid_query_string", "the query string is malformed")
	}
	limit, err := parseLimit(query.Get("limit"))
	if err != nil {
		return err
	}

	ctx := r.Context()
	// Entries can be filtered or grouped by series after the query, so read
	// further than limit and stop once limit distinct items are kept.
	fetch := maxContinueScan
	visible, err := identity.Visible(ctx, h.access)
	if err != nil {
		return err
	}
	entries, err := h.store.ListContinue(ctx, playback.UserID(ctx), fetch)
	if err != nil {
		return err
	}
	items := make([]continueItem, 0, limit)
	seenSeries := make(map[string]bool)
	for _, e := range entries {
		if len(items) == limit {
			break
		}
		if e.OwnerKind != KindMovie && e.OwnerKind != KindEpisode {
			continue
		}
		if !thresholdsOrDefault(h.thresholds).resumable(e.PositionMS, e.DurationMS) {
			continue
		}
		if h.access != nil {
			ok, err := h.canSeeItem(ctx, visible, e.OwnerKind, e.OwnerID)
			if err != nil {
				return err
			}
			if !ok {
				continue
			}
		}
		summary, err := h.items.Summary(ctx, e.OwnerKind, e.OwnerID)
		if errors.Is(err, catalog.ErrNotFound) {
			continue
		}
		if err != nil {
			h.warn("progress: continue-watching: load item", "item_id", e.OwnerID, "owner_kind", e.OwnerKind, "error", err)
			continue
		}
		if e.OwnerKind == KindEpisode && summary.SeriesID != "" {
			if seenSeries[summary.SeriesID] {
				continue
			}
			seenSeries[summary.SeriesID] = true
		}
		item := continueItem{
			ItemID:     e.OwnerID,
			Title:      summary.Title,
			Year:       summary.Year,
			PositionMS: e.PositionMS,
			DurationMS: e.DurationMS,
			UpdatedAt:  e.UpdatedAt,
		}
		if e.OwnerKind == KindEpisode {
			next, ok, err := h.items.NextEpisode(ctx, e.OwnerID)
			if err != nil {
				// A failed next-episode lookup must not hide the episode the
				// user is already watching; keep it with no continuation.
				h.warn("progress: continue-watching: next episode", "item_id", e.OwnerID, "error", err)
			} else if ok {
				item.NextEpisode = &next
			}
		}
		items = append(items, item)
	}
	return api.WriteConditionalJSON(w, r, continueResponse{Items: items})
}

func (h *Handler) warn(msg string, args ...any) {
	if h.log != nil {
		h.log.Warn(msg, args...)
	}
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
