// Package start serves the playback start endpoint: it picks a file for a
// movie, asks the selection package for a target, and returns a signed URL the
// player can open. Everything it needs from storage, the vod engine and the
// signer is a small consumer-defined interface so the HTTP rules can be tested
// without a real engine.
package start

import (
	"bytes"
	"context"
	"encoding/json"
	"errors"
	"fmt"
	"log/slog"
	"net/http"
	"strings"
	"time"

	"github.com/kownip/moss/internal/catalog"
	"github.com/kownip/moss/internal/platform/api"
	"github.com/kownip/moss/internal/playback/selection"
	"github.com/kownip/moss/internal/vodengine"
)

// Items supplies the live files of a movie. MovieFiles returns
// catalog.ErrNotFound for a movie that does not exist.
type Items interface {
	MovieFiles(ctx context.Context, movieID string) ([]catalog.VideoFile, error)
}

// Engine is the subset of vodengine.Engine the start endpoint needs.
type Engine interface {
	Capabilities() vodengine.Capabilities
	CanServe(info *vodengine.MediaInfo, t vodengine.Target) (vodengine.Verdict, error)
	Location(id string, t vodengine.Target) (string, error)
}

// Signer issues one signed URL path segment per playback.
type Signer interface {
	Issue(fileID string, ttl time.Duration, now time.Time) string
}

// Progress is optional saved-position lookup. A nil Progress leaves
// resume_position_ms null; phase 2 will provide a store-backed implementation.
type Progress interface {
	ResumePosition(ctx context.Context, itemID string) (ms int64, ok bool)
}

// Handler serves POST /api/v1/items/{id}/playback.
type Handler struct {
	items    Items
	engine   Engine
	signer   Signer
	ttl      time.Duration
	log      *slog.Logger
	progress Progress
	now      func() time.Time
}

// Option configures optional Handler collaborators.
type Option func(*Handler)

// WithProgress adds saved-position lookup.
func WithProgress(p Progress) Option {
	return func(h *Handler) { h.progress = p }
}

// WithClock overrides the time source, so tests can pin expires_at.
func WithClock(now func() time.Time) Option {
	return func(h *Handler) {
		if now != nil {
			h.now = now
		}
	}
}

// New builds a playback start handler. ttl is how long the issued URL stays
// valid; log may be nil, which suppresses internal-error logging.
func New(items Items, engine Engine, signer Signer, ttl time.Duration, log *slog.Logger, opts ...Option) *Handler {
	h := &Handler{
		items:  items,
		engine: engine,
		signer: signer,
		ttl:    ttl,
		log:    log,
		now:    time.Now,
	}
	for _, opt := range opts {
		opt(h)
	}
	return h
}

// Routes registers the endpoint on r.
func (h *Handler) Routes(r api.Router) {
	r.Handle("POST /api/v1/items/{id}/playback", api.Handle(h.start, h.log))
}

// CatalogItems adapts a catalog.Store to Items. ListMovieFiles alone does not
// distinguish an unknown movie from a movie with no files, so GetMovie runs
// first to surface catalog.ErrNotFound.
func CatalogItems(store *catalog.Store) Items {
	return catalogItems{store: store}
}

type catalogItems struct {
	store *catalog.Store
}

func (c catalogItems) MovieFiles(ctx context.Context, movieID string) ([]catalog.VideoFile, error) {
	if _, err := c.store.GetMovie(ctx, movieID); err != nil {
		return nil, err
	}
	return c.store.ListMovieFiles(ctx, movieID)
}

type startRequest struct {
	Profile     *selection.ClientProfile `json:"profile"`
	Preferences selection.Preferences    `json:"preferences"`
	FileID      string                   `json:"file_id"`
}

type trackSelection struct {
	Video    int `json:"video"`
	Audio    int `json:"audio"`
	Subtitle int `json:"subtitle"`
}

type startResponse struct {
	URL              string                       `json:"url"`
	ExpiresAt        string                       `json:"expires_at"`
	FileID           string                       `json:"file_id"`
	Protocol         vodengine.Protocol           `json:"protocol"`
	Packager         vodengine.Packager           `json:"packager"`
	Tracks           trackSelection               `json:"tracks"`
	Unavailable      []selection.UnavailableTrack `json:"unavailable"`
	ResumePositionMS *int64                       `json:"resume_position_ms"`
}

func (h *Handler) start(w http.ResponseWriter, r *http.Request) error {
	var req startRequest
	if err := api.DecodeJSON(w, r, &req); err != nil {
		return err
	}
	if req.Profile == nil {
		return api.BadRequest("invalid_profile", "profile is required")
	}
	if err := req.Profile.Validate(); err != nil {
		return api.BadRequest("invalid_profile", "%v", err)
	}
	if err := req.Preferences.Validate(); err != nil {
		return api.BadRequest("invalid_preferences", "%v", err)
	}

	movieID := r.PathValue("id")
	files, err := h.items.MovieFiles(r.Context(), movieID)
	if err != nil {
		if errors.Is(err, catalog.ErrNotFound) {
			return api.NotFound("movie not found")
		}
		return fmt.Errorf("start: list files for movie %s: %w", movieID, err)
	}
	if len(files) == 0 {
		return api.Conflict("no_playable_file", "movie has no files")
	}

	file, err := chooseFile(files, req.FileID)
	if err != nil {
		return err
	}

	var info vodengine.MediaInfo
	if err := json.Unmarshal(file.MediaInfo, &info); err != nil {
		// Deliberately do not include the stored payload: it can be large and
		// is not useful in a log line.
		return fmt.Errorf("start: decode media info for file %s: %w", file.ID, err)
	}

	sel, err := selection.Select(&info, h.engine.Capabilities(), *req.Profile, req.Preferences, h.engine.CanServe)
	if err != nil {
		if errors.Is(err, selection.ErrCannotPlay) {
			return cannotPlay(err)
		}
		// Profile and preference validation already happened above, so this is
		// an engine or programming failure and not the client's fault.
		return fmt.Errorf("start: select target for file %s: %w", file.ID, err)
	}

	location, err := h.engine.Location(file.ID, sel.Target)
	if err != nil {
		switch {
		case errors.Is(err, vodengine.ErrNotFound):
			return api.NotFound("file not found")
		case errors.Is(err, vodengine.ErrUnsupportedFormat), errors.Is(err, vodengine.ErrUnsupportedCodec):
			return cannotPlay(err)
		default:
			return fmt.Errorf("start: location for file %s: %w", file.ID, err)
		}
	}

	now := h.now()
	expires := now.Add(h.ttl)
	unavailable := sel.Unavailable
	if unavailable == nil {
		unavailable = []selection.UnavailableTrack{}
	}
	resp := startResponse{
		URL:         "/video/" + h.signer.Issue(file.ID, h.ttl, now) + "/" + strings.TrimPrefix(location, "/"),
		ExpiresAt:   expires.UTC().Format(time.RFC3339),
		FileID:      file.ID,
		Protocol:    sel.Target.Protocol,
		Packager:    sel.Target.Packager,
		Tracks:      trackSelection{Video: sel.Video, Audio: sel.Audio, Subtitle: sel.Subtitle},
		Unavailable: unavailable,
	}
	if h.progress != nil {
		if ms, ok := h.progress.ResumePosition(r.Context(), file.ID); ok {
			resp.ResumePositionMS = &ms
		}
	}
	api.WriteJSON(w, http.StatusOK, resp)
	return nil
}

// chooseFile returns the requested file, or picks one deterministically:
// only probed files are eligible, an empty edition wins over a labeled one,
// and ties go to the lowest rel_path. The Store already returns the list in
// rel_path order, so the first probed empty-edition file wins; if every
// eligible file has an edition, the first probed file wins.
func chooseFile(files []catalog.VideoFile, fileID string) (catalog.VideoFile, error) {
	if fileID != "" {
		for _, f := range files {
			if f.ID != fileID {
				continue
			}
			if !probed(f) {
				return catalog.VideoFile{}, api.Conflict("not_probed", "file %s has not been probed", f.ID)
			}
			return f, nil
		}
		return catalog.VideoFile{}, api.Errorf(http.StatusNotFound, "file_not_found", "file %s not found", fileID)
	}

	var first catalog.VideoFile
	for _, f := range files {
		if !probed(f) {
			continue
		}
		if first.ID == "" {
			first = f
		}
		if f.Edition == "" {
			return f, nil
		}
	}
	if first.ID == "" {
		return catalog.VideoFile{}, api.Conflict("not_probed", "no file has been probed")
	}
	return first, nil
}

// probed reports whether the file has usable probe data. MediaInfo is stored
// as JSON, so a JSON null and a zero ProbedAt both mean "not probed".
func probed(f catalog.VideoFile) bool {
	if f.ProbedAt.IsZero() {
		return false
	}
	raw := bytes.TrimSpace(f.MediaInfo)
	return len(raw) > 0 && !bytes.Equal(raw, []byte("null"))
}

// cannotPlay turns a selection or location refusal into a final 422. There is
// no retry hint because another request with the same profile cannot succeed.
func cannotPlay(err error) error {
	reasons := []selection.UnavailableTrack{}
	var cp *selection.CannotPlayError
	if errors.As(err, &cp) && cp.Reasons != nil {
		reasons = cp.Reasons
	}
	return api.Errorf(http.StatusUnprocessableEntity, "cannot_play", "no supported playback target").
		WithDetails(map[string]any{"reasons": reasons})
}
