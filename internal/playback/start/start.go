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
	"path"
	"strconv"
	"strings"
	"time"
	"unicode/utf8"

	"github.com/kownip/moss/internal/catalog"
	"github.com/kownip/moss/internal/platform/api"
	"github.com/kownip/moss/internal/platform/identity"
	"github.com/kownip/moss/internal/playback"
	"github.com/kownip/moss/internal/playback/selection"
	"github.com/kownip/moss/internal/vodengine"
)

// ItemFiles is an item id resolved to the kind of owner it names and that
// owner's live files.
type ItemFiles struct {
	OwnerKind string // catalog.OwnerMovie or catalog.OwnerEpisode
	SeriesID  string // set for episodes
	Files     []catalog.VideoFile
	// Info is what the playback sessions show about the item. Only the
	// catalog adapter fills it; a zero value leaves those fields empty.
	Info ItemInfo
}

// ItemInfo is the display data of a movie or an episode. For an episode, Year
// is the series' year.
type ItemInfo struct {
	Title       string
	SeriesTitle string
	Season      int
	Episode     int
	Year        int
}

// Items supplies the live files of a movie or an episode and, for episodes,
// the next episode. ItemFiles returns catalog.ErrNotFound for an id that names
// neither.
type Items interface {
	ItemFiles(ctx context.Context, itemID string) (ItemFiles, error)
	NextEpisode(ctx context.Context, episodeID string) (playback.NextEpisode, bool, error)
}

// Engine is the subset of vodengine.Engine the start endpoint needs.
type Engine interface {
	Capabilities() vodengine.Capabilities
	CanServe(info *vodengine.MediaInfo, t vodengine.Target) (vodengine.Verdict, error)
	Location(id string, t vodengine.Target) (string, error)
}

// Prober probes a file right away and returns the saved row. The start uses it
// for a file the scan has not probed yet. *scan.Scanner implements it. A
// returned file with no probe result means the file changed or went away
// meanwhile.
type Prober interface {
	ProbeNow(ctx context.Context, fileID string) (catalog.VideoFile, error)
}

// DefaultProbeTimeout is how long a start waits for an on-demand probe.
const DefaultProbeTimeout = 30 * time.Second

// Signer issues one signed URL path segment per playback.
type Signer interface {
	IssueSession(fileID, sessionID string, ttl time.Duration, now time.Time) string
}

// Sessions records each playback the start answers, so the streams can list
// it while the signed link is in use. Open returns the id the link carries.
type Sessions interface {
	Open(s OpenedSession, now time.Time) (string, error)
}

// OpenedSession describes a playback the start has answered. The facts after
// ExpiresAt are what the sessions list shows; a nil or zero one is unknown.
type OpenedSession struct {
	UserID          string
	Kind            string // "movie" or "episode"
	ItemID          string
	Item            ItemInfo
	FileID          string
	Mode            string // "remux" or "transcode"
	TranscodeReason string // set for transcodes only
	ExpiresAt       time.Time
	Protocol        string // "hls" or "dash"
	Packager        string // "mpegts", "fmp4" or "webm"
	DurationMS      int64
	ClientName      string       // empty when the client sent none
	Video           *VideoFacts  // the source video track
	Audio           *AudioFacts  // the chosen audio track
	Output          *OutputFacts // transcodes only
}

// VideoFacts describes a video track of the source.
type VideoFacts struct {
	Codec  string
	Width  int
	Height int
}

// AudioFacts describes the chosen audio track.
type AudioFacts struct {
	Codec    string
	Channels int
	Language string
}

// OutputFacts describes what a transcode produces.
type OutputFacts struct {
	VideoCodec string
	MaxHeight  int
	BitrateBPS int64
}

// Progress is optional saved-position lookup. A nil Progress leaves
// resume_position_ms null; the progress package provides the store-backed
// implementation.
type Progress interface {
	ResumePosition(ctx context.Context, ownerKind, itemID string) (ms int64, ok bool)
}

// Admission bounds concurrent transcode viewers. A nil Admission admits every
// request, which is the behaviour when neither cap is configured.
type Admission interface {
	// Admit reserves one viewer slot. It returns false when a cap is reached;
	// retryAfter is the client hint for when to try again.
	Admit(id string, spec *vodengine.TranscodeSpec) (retryAfter time.Duration, ok bool)
}

// Handler serves POST /api/v1/items/{id}/playback.
type Handler struct {
	items     Items
	engine    Engine
	signer    Signer
	ttl       time.Duration
	log       *slog.Logger
	progress  Progress
	admission Admission
	sessions  Sessions
	prober    Prober

	probeTimeout time.Duration
	access       identity.Access
	owners       OwnerLibraries
	ttlFn        func() time.Duration
	now          func() time.Time
	defaults     *selection.DefaultsHolder
	prefs        UserPreferences
}

// Option configures optional Handler collaborators.
type Option func(*Handler)

// WithProgress adds saved-position lookup.
func WithProgress(p Progress) Option {
	return func(h *Handler) { h.progress = p }
}

// WithDefaults applies the server-wide track defaults to requests that leave
// their preferences open. Nil means the built-in behaviour.
func WithDefaults(d *selection.DefaultsHolder) Option {
	return func(h *Handler) { h.defaults = d }
}

// WithUserPreferences lets the signed-in user's saved track choices stand
// between the request and the server defaults. Nil means the server defaults
// alone.
func WithUserPreferences(p UserPreferences) Option {
	return func(h *Handler) { h.prefs = p }
}

// WithProber lets a start probe an un-probed file on demand instead of
// answering 409 not_probed. Every start of such a file probes again, so a
// file whose probe failed gets a fresh attempt each time. A timeout of zero or
// less means DefaultProbeTimeout. A nil Prober keeps the 409.
func WithProber(p Prober, timeout time.Duration) Option {
	return func(h *Handler) {
		h.prober = p
		if timeout > 0 {
			h.probeTimeout = timeout
		}
	}
}

// OwnerLibraries maps an item to the library that holds it. *catalog.Store
// implements it.
type OwnerLibraries interface {
	OwnerLibraryID(ctx context.Context, ownerKind, ownerID string) (string, error)
}

// WithAccess makes the endpoint answer 404 for an item in a library the user
// may not see, before any link is issued.
func WithAccess(a identity.Access, owners OwnerLibraries) Option {
	return func(h *Handler) { h.access, h.owners = a, owners }
}

// WithAdmission adds the transcode admission limiter. It applies only to
// transcode answers; a remux is never refused.
func WithAdmission(a Admission) Option {
	return func(h *Handler) { h.admission = a }
}

// WithSessions adds the playback session registry. A nil Sessions opens no
// session, and the link then carries an empty session claim.
func WithSessions(s Sessions) Option {
	return func(h *Handler) { h.sessions = s }
}

// WithTTLProvider makes the link lifetime read at issue time, so a change
// applies to links issued afterwards without a restart. A nil fn is ignored.
func WithTTLProvider(fn func() time.Duration) Option {
	return func(h *Handler) {
		if fn != nil {
			h.ttlFn = fn
		}
	}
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

		probeTimeout: DefaultProbeTimeout,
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

// CatalogItems adapts a catalog.Store to Items. The store's file listing alone
// does not distinguish an unknown id from an item with no files, so the item
// lookup runs first to surface catalog.ErrNotFound. A movie wins when an id
// somehow names both, because ids are opaque and movie resolution is the
// historical case.
func CatalogItems(store *catalog.Store) Items {
	return catalogItems{store: store}
}

type catalogItems struct {
	store *catalog.Store
}

func (c catalogItems) ItemFiles(ctx context.Context, itemID string) (ItemFiles, error) {
	if movie, err := c.store.GetMovie(ctx, itemID); err == nil {
		files, err := c.store.ListMovieFiles(ctx, itemID)
		if err != nil {
			return ItemFiles{}, err
		}
		info := ItemInfo{Title: movie.Title, Year: movie.Year}
		return ItemFiles{OwnerKind: catalog.OwnerMovie, Files: files, Info: info}, nil
	} else if !errors.Is(err, catalog.ErrNotFound) {
		return ItemFiles{}, err
	}

	ep, err := c.store.GetEpisode(ctx, itemID)
	if err != nil {
		return ItemFiles{}, err
	}
	season, err := c.store.GetSeason(ctx, ep.SeasonID)
	if err != nil {
		return ItemFiles{}, fmt.Errorf("start: season of episode %s: %w", itemID, err)
	}
	series, err := c.store.GetSeries(ctx, ep.SeriesID)
	if err != nil {
		return ItemFiles{}, fmt.Errorf("start: series of episode %s: %w", itemID, err)
	}
	files, err := c.store.ListEpisodeFiles(ctx, itemID)
	if err != nil {
		return ItemFiles{}, err
	}
	info := ItemInfo{
		Title:       ep.Title,
		SeriesTitle: series.Title,
		Season:      season.Number,
		Episode:     ep.Number,
		Year:        series.Year,
	}
	return ItemFiles{OwnerKind: catalog.OwnerEpisode, SeriesID: ep.SeriesID, Files: files, Info: info}, nil
}

func (c catalogItems) NextEpisode(ctx context.Context, episodeID string) (playback.NextEpisode, bool, error) {
	return playback.FindNextEpisode(ctx, c.store, episodeID)
}

type startRequest struct {
	Profile     *selection.ClientProfile `json:"profile"`
	Preferences selection.Preferences    `json:"preferences"`
	FileID      string                   `json:"file_id"`
	Quality     string                   `json:"quality"`
	// BurnSubtitle is the subtitle track number drawn into the picture; nil
	// leaves the stream unburned.
	BurnSubtitle  *int `json:"burn_subtitle"`
	SubtitleTrack *int `json:"subtitle_track"`
	// ClientName labels the session in the streams list. Blank means none.
	ClientName string `json:"client_name"`
}

// maxClientName is the longest client name, in runes, after trimming.
const maxClientName = 64

type trackProcessing struct {
	Video vodengine.Mode `json:"video,omitempty"`
	Audio vodengine.Mode `json:"audio,omitempty"`
}

type trackSelection struct {
	Video    int `json:"video"`
	Audio    int `json:"audio"`
	Subtitle int `json:"subtitle"`
}

// subtitleRef names a complete source subtitle document for the client to render.
type subtitleRef struct {
	Number   int    `json:"number"`
	Format   string `json:"format"`
	Codec    string `json:"codec"`
	Language string `json:"language,omitempty"`
	URL      string `json:"url"`
}

type startResponse struct {
	URL              string                       `json:"url"`
	ExpiresAt        string                       `json:"expires_at"`
	FileID           string                       `json:"file_id"`
	Protocol         vodengine.Protocol           `json:"protocol"`
	Packager         vodengine.Packager           `json:"packager"`
	Mode             vodengine.Mode               `json:"mode"`
	TranscodeReason  selection.TranscodeReason    `json:"transcode_reason,omitempty"`
	Tracks           trackSelection               `json:"tracks"`
	Processing       trackProcessing              `json:"processing"`
	Subtitle         *subtitleRef                 `json:"subtitle"`
	Unavailable      []selection.UnavailableTrack `json:"unavailable"`
	ResumePositionMS *int64                       `json:"resume_position_ms"`
	// NextEpisode is null for movies, for the last episode and when no next
	// episode could be resolved.
	NextEpisode *playback.NextEpisode `json:"next_episode"`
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
	quality, err := selection.ParseQuality(req.Quality)
	if err != nil {
		return api.BadRequest("invalid_quality", "%v", err)
	}
	burn := 0
	if req.BurnSubtitle != nil {
		burn = *req.BurnSubtitle
		if burn < 1 {
			return api.BadRequest("invalid_subtitle", "burn_subtitle must be a subtitle track number")
		}
	}
	if req.SubtitleTrack != nil {
		if *req.SubtitleTrack < 1 || req.BurnSubtitle != nil {
			return api.BadRequest("invalid_subtitle", "subtitle_track must be a subtitle track number and cannot be combined with burn_subtitle")
		}
		req.Preferences.SubtitleTrack = *req.SubtitleTrack
	}

	clientName := strings.TrimSpace(req.ClientName)
	if utf8.RuneCountInString(clientName) > maxClientName {
		return api.BadRequest("invalid_client_name", "client_name must be at most %d characters", maxClientName)
	}

	itemID := r.PathValue("id")
	item, err := h.items.ItemFiles(r.Context(), itemID)
	if err != nil {
		if errors.Is(err, catalog.ErrNotFound) {
			return api.NotFound("item not found")
		}
		return fmt.Errorf("start: resolve item %s: %w", itemID, err)
	}
	if h.access != nil {
		libraryID, err := h.owners.OwnerLibraryID(r.Context(), item.OwnerKind, itemID)
		if err != nil && !errors.Is(err, catalog.ErrNotFound) {
			return fmt.Errorf("start: library of item %s: %w", itemID, err)
		}
		ok := false
		if err == nil {
			if ok, err = identity.CanSee(r.Context(), h.access, libraryID); err != nil {
				return err
			}
		}
		if !ok {
			return api.NotFound("item not found")
		}
	}
	if len(item.Files) == 0 {
		return api.Conflict("no_playable_file", "%s has no files", kindName(item.OwnerKind))
	}

	file, err := chooseFile(item.Files, req.FileID, h.prober != nil)
	if err != nil {
		return err
	}
	if !probed(file) {
		if file, err = h.probeNow(r.Context(), file); err != nil {
			return err
		}
	}

	var info vodengine.MediaInfo
	if err := json.Unmarshal(file.MediaInfo, &info); err != nil {
		// Deliberately do not include the stored payload: it can be large and
		// is not useful in a log line.
		return fmt.Errorf("start: decode media info for file %s: %w", file.ID, err)
	}

	var defaults selection.Defaults
	if h.defaults != nil {
		defaults = h.defaults.Get()
	}
	// The user's choices sit between the server defaults and the request:
	// the request's own preferences still win inside SelectWithDefaults.
	defaults = h.userChoices(r.Context()).overlay(defaults, &info)
	defaults = h.seriesChoices(r.Context(), item.SeriesID).overlay(defaults, &info)
	sel, err := selection.SelectWithDefaults(&info, h.engine.Capabilities(), *req.Profile, req.Preferences, quality, burn, h.engine.CanServe, defaults)
	if err != nil {
		if errors.Is(err, selection.ErrInvalidSubtitle) {
			return api.BadRequest("invalid_subtitle", "%v", err)
		}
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
	ttl := h.ttl
	if h.ttlFn != nil {
		ttl = h.ttlFn()
	}
	expires := now.Add(ttl)
	unavailable := sel.Unavailable
	if unavailable == nil {
		unavailable = []selection.UnavailableTrack{}
	}
	var resumeMS *int64
	if h.progress != nil {
		if ms, ok := h.progress.ResumePosition(r.Context(), item.OwnerKind, itemID); ok {
			resumeMS = &ms
		}
	}
	var next *playback.NextEpisode
	if item.OwnerKind == catalog.OwnerEpisode {
		n, ok, err := h.items.NextEpisode(r.Context(), itemID)
		if err != nil {
			return fmt.Errorf("start: next episode after %s: %w", itemID, err)
		}
		if ok {
			next = &n
		}
	}
	// Admission runs last, once every other answer is ready, so a refusal
	// leaves no slot behind. A remux is never refused, and neither is an
	// audio-only conversion: the video is not re-encoded, so it is not the load
	// the caps bound.
	if sel.Mode == vodengine.ModeTranscode && sel.Target.Transcode != nil && h.admission != nil {
		if retryAfter, ok := h.admission.Admit(file.ID, sel.Target.Transcode); !ok {
			return transcodeBusy(w, retryAfter)
		}
	}
	// The session opens only now, for the same reason: a refused start must
	// not leave a session behind. Its id is the claim the link carries.
	var sessionID string
	if h.sessions != nil {
		video := videoFacts(&info, sel.Video)
		sessionID, err = h.sessions.Open(OpenedSession{
			UserID:          playback.UserID(r.Context()),
			Kind:            kindName(item.OwnerKind),
			ItemID:          itemID,
			Item:            item.Info,
			FileID:          file.ID,
			Mode:            string(sel.Mode),
			TranscodeReason: string(sel.TranscodeReason),
			ExpiresAt:       expires,
			Protocol:        string(sel.Target.Protocol),
			Packager:        string(sel.Target.Packager),
			DurationMS:      int64(info.DurationMS),
			ClientName:      clientName,
			Video:           video,
			Audio:           audioFacts(&info, sel.Audio),
			Output:          outputFacts(sel.Target.Transcode, video),
		}, now)
		if err != nil {
			return fmt.Errorf("start: open session for file %s: %w", file.ID, err)
		}
	}
	// One token serves both URLs, so the signed-link middleware accepts either
	// and they share the single expires_at.
	token := h.signer.IssueSession(file.ID, sessionID, ttl, now)
	rel := strings.TrimPrefix(location, "/")
	// A burned-in track is part of the picture, so there is no .ass document
	// for it. The .ass route is keyed by the item and track, not by the
	// manifest, so a transcoded stream with a selected text track still has one.
	var subtitle *subtitleRef
	if sel.Target.Transcode == nil || sel.Target.Transcode.BurnSubtitle == 0 {
		subtitle = subtitleFile(&info, sel.Subtitle, rel, token, file.ID)
	}
	processing := trackProcessing{}
	if sel.Video != 0 {
		processing.Video = vodengine.ModeRemux
		if sel.Target.Transcode != nil {
			processing.Video = vodengine.ModeTranscode
		}
	}
	if sel.Audio != 0 {
		processing.Audio = vodengine.ModeRemux
		if sel.Target.Transcode != nil || sel.Target.AudioTranscode != nil {
			processing.Audio = vodengine.ModeTranscode
		}
	}
	resp := startResponse{
		URL:              "/video/" + token + "/" + rel,
		ExpiresAt:        expires.UTC().Format(time.RFC3339),
		FileID:           file.ID,
		Protocol:         sel.Target.Protocol,
		Packager:         sel.Target.Packager,
		Mode:             sel.Mode,
		TranscodeReason:  sel.TranscodeReason,
		Tracks:           trackSelection{Video: sel.Video, Audio: sel.Audio, Subtitle: sel.Subtitle},
		Processing:       processing,
		Subtitle:         subtitle,
		Unavailable:      unavailable,
		ResumePositionMS: resumeMS,
		NextEpisode:      next,
	}
	api.WriteJSON(w, http.StatusOK, resp)
	return nil
}

// kindName is the noun used in client-facing messages.
func kindName(kind string) string {
	switch kind {
	case catalog.OwnerMovie:
		return "movie"
	case catalog.OwnerEpisode:
		return "episode"
	default:
		return "item"
	}
}

// chooseFile returns the requested file, or picks one deterministically:
// only probed files are eligible, an empty edition wins over a labeled one,
// and ties go to the lowest rel_path. The Store already returns the list in
// rel_path order, so the first probed empty-edition file wins; if every
// eligible file has an edition, the first probed file wins.
func chooseFile(files []catalog.VideoFile, fileID string, probeable bool) (catalog.VideoFile, error) {
	if fileID != "" {
		for _, f := range files {
			if f.ID != fileID {
				continue
			}
			if !probed(f) && !probeable {
				return catalog.VideoFile{}, api.Conflict("not_probed", "file %s has not been probed", f.ID)
			}
			return f, nil
		}
		return catalog.VideoFile{}, api.Errorf(http.StatusNotFound, "file_not_found", "file %s not found", fileID)
	}

	var first, firstUnprobed, plainUnprobed catalog.VideoFile
	for _, f := range files {
		if !probed(f) {
			if firstUnprobed.ID == "" {
				firstUnprobed = f
			}
			if plainUnprobed.ID == "" && f.Edition == "" {
				plainUnprobed = f
			}
			continue
		}
		if first.ID == "" {
			first = f
		}
		if f.Edition == "" {
			return f, nil
		}
	}
	if first.ID != "" {
		return first, nil
	}
	if !probeable {
		return catalog.VideoFile{}, api.Conflict("not_probed", "no file has been probed")
	}
	if plainUnprobed.ID != "" {
		return plainUnprobed, nil
	}
	return firstUnprobed, nil
}

// probeNow probes f and returns the saved row. It waits at most the probe
// timeout. A failure is reported as 422 probe_failed and a timeout as 503
// probe_timeout; the cause goes to the log, not to the client.
func (h *Handler) probeNow(ctx context.Context, f catalog.VideoFile) (catalog.VideoFile, error) {
	pctx, cancel := context.WithTimeout(ctx, h.probeTimeout)
	defer cancel()
	got, err := h.prober.ProbeNow(pctx, f.ID)
	if err == nil && probed(got) {
		return got, nil
	}
	if ctx.Err() != nil {
		return catalog.VideoFile{}, ctx.Err()
	}
	if h.log != nil {
		h.log.Warn("start: probe failed", "file", f.ID, "err", err)
	}
	if errors.Is(err, context.DeadlineExceeded) || errors.Is(pctx.Err(), context.DeadlineExceeded) {
		return catalog.VideoFile{}, api.Errorf(http.StatusServiceUnavailable, "probe_timeout",
			"probing file %s took too long; try again", f.ID)
	}
	return catalog.VideoFile{}, api.Errorf(http.StatusUnprocessableEntity, "probe_failed",
		"failed to probe file %s", f.ID)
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

// subtitleFile returns a source subtitle document independent of whether video is transcoded.
// VTT uses vod's full-document DASH route, which shares the playback session's token.
func subtitleFile(info *vodengine.MediaInfo, number int, rel, token, fileID string) *subtitleRef {
	if number == 0 || (info.Container != "matroska" && info.Container != "webm") {
		return nil
	}
	for i := range info.Tracks {
		t := &info.Tracks[i]
		if t.Type != vodengine.TrackSubtitle || t.Number != number {
			continue
		}
		format, ext := "ass", "ass"
		if selection.IsRawPGS(*t) {
			format, ext = "pgs", "sup"
		} else if t.SubtitleFormat == "srt" || t.SubtitleFormat == "webvtt" {
			format, ext = "vtt", "vtt"
			rel = path.Join("dash", fileID, "manifest.mpd")
		} else if t.SubtitleFormat != "ass" && t.SubtitleFormat != "ssa" {
			return nil
		}
		name := fmt.Sprintf("sub-t%d.%s", t.Number, ext)
		return &subtitleRef{
			Number:   t.Number,
			Format:   format,
			Codec:    t.SubtitleFormat,
			Language: t.Language,
			URL:      "/video/" + token + "/" + path.Join(path.Dir(rel), name),
		}
	}
	return nil
}

// cannotPlay turns a selection or location refusal into a final 422. There is
// no retry hint because another request with the same profile cannot succeed.
func cannotPlay(err error) error {
	reasons := []selection.UnavailableTrack{}
	var cp *selection.CannotPlayError
	if errors.As(err, &cp) && cp.Reasons != nil {
		reasons = cp.Reasons
	}
	message := "no supported playback target"
	if cp != nil && cp.Message != "" {
		message = cp.Message
	}
	return api.Errorf(http.StatusUnprocessableEntity, "cannot_play", "%s", message).
		WithDetails(map[string]any{"reasons": reasons})
}

// transcodeBusy is the 503 for a start over an admission cap. Retry-After and
// details.retry_after_s carry the same whole-second hint; a sub-second wait is
// rounded up to 1 because Retry-After has no smaller unit.
func transcodeBusy(w http.ResponseWriter, retryAfter time.Duration) error {
	seconds := int((retryAfter + time.Second - 1) / time.Second)
	if seconds < 1 {
		seconds = 1
	}
	w.Header().Set("Retry-After", strconv.Itoa(seconds))
	return api.Errorf(http.StatusServiceUnavailable, "transcode_busy", "transcoding is at capacity").
		WithDetails(map[string]any{"retry_after_s": seconds})
}
