package server

import (
	"net/http"
	"net/url"
	"sort"
	"strconv"
	"strings"
	"time"
	"unicode/utf8"

	"github.com/kownip/moss/internal/mock/fixtures"
	"github.com/kownip/moss/internal/platform/api"
)

type clientProfile struct {
	Protocols       []string `json:"protocols"`
	Packagers       []string `json:"packagers"`
	VideoCodecs     []string `json:"video_codecs"`
	AudioCodecs     []string `json:"audio_codecs"`
	MaxWidth        int      `json:"max_width"`
	MaxHeight       int      `json:"max_height"`
	SubtitleFormats []string `json:"subtitle_formats"`
}

type preferences struct {
	AudioLanguages    []string `json:"audio_languages"`
	SubtitleLanguages []string `json:"subtitle_languages"`
	SubtitleMode      string   `json:"subtitle_mode"`
}

type playbackRequest struct {
	Profile       *clientProfile `json:"profile"`
	Preferences   preferences    `json:"preferences"`
	FileID        string         `json:"file_id"`
	Quality       string         `json:"quality"`
	BurnSubtitle  *int           `json:"burn_subtitle"`
	SubtitleTrack *int           `json:"subtitle_track"`
	ClientName    string         `json:"client_name"`
}

// maxClientName matches the server: 64 runes after trimming.
const maxClientName = 64

type playbackTracks struct {
	Video    int `json:"video"`
	Audio    int `json:"audio"`
	Subtitle int `json:"subtitle"`
}

type subtitleRef struct {
	Number   int    `json:"number"`
	Codec    string `json:"codec"`
	Language string `json:"language,omitempty"`
	URL      string `json:"url"`
}

type unavailableTrack struct {
	Type   string `json:"type"`
	Number int    `json:"number"`
	Reason string `json:"reason"`
}

type trackProcessing struct {
	Video string `json:"video,omitempty"`
	Audio string `json:"audio,omitempty"`
}

type playbackResponse struct {
	Mode             string                `json:"mode"`
	TranscodeReason  string                `json:"transcode_reason,omitempty"`
	URL              string                `json:"url"`
	ExpiresAt        time.Time             `json:"expires_at"`
	FileID           string                `json:"file_id"`
	Protocol         string                `json:"protocol"`
	Packager         string                `json:"packager"`
	Tracks           playbackTracks        `json:"tracks"`
	Processing       trackProcessing       `json:"processing"`
	Subtitle         *subtitleRef          `json:"subtitle"`
	Unavailable      []unavailableTrack    `json:"unavailable"`
	ResumePositionMS *int64                `json:"resume_position_ms"`
	NextEpisode      *fixtures.NextEpisode `json:"next_episode"`
}

func (s *Server) startPlayback(w http.ResponseWriter, r *http.Request) error {
	var req playbackRequest
	if err := api.DecodeJSON(w, r, &req); err != nil {
		return err
	}
	if req.Profile == nil || len(req.Profile.Protocols) == 0 {
		return api.BadRequest("invalid_profile", "profile.protocols is required and must not be empty")
	}
	if utf8.RuneCountInString(strings.TrimSpace(req.ClientName)) > maxClientName {
		return api.BadRequest("invalid_client_name", "client_name must be at most %d characters", maxClientName)
	}
	quality := req.Quality
	if quality == "" {
		quality = "original"
	}
	switch quality {
	case "original", "1080p", "720p", "480p":
	default:
		return api.BadRequest("invalid_quality", "quality must be original, 1080p, 720p or 480p")
	}

	itemID := r.PathValue("id")
	s.mu.RLock()
	defer s.mu.RUnlock()
	movie := s.state.MovieByID[itemID]
	episode := s.state.EpisodeByID[itemID]
	if (movie == nil && episode == nil) || s.hiddenLocked(r, itemID) {
		return api.NotFound("item %q not found", itemID)
	}
	var file *fixtures.VideoFile
	if req.FileID != "" {
		file = fileOf(movie, episode, req.FileID)
		if file == nil {
			return api.Errorf(http.StatusNotFound, "file_not_found", "file %q not found for item %q", req.FileID, itemID)
		}
	} else {
		file, _ = s.state.FirstPlayableFile(itemID)
	}
	if file == nil {
		return api.Conflict("no_playable_file", "item %q has no files", itemID)
	}
	if !file.Playable {
		// The real server probes on demand; the mock's un-probed files stand
		// for ones the probe fails on.
		return api.Errorf(http.StatusUnprocessableEntity, "probe_failed", "failed to probe file %s", file.ID)
	}

	mode, reason := "remux", ""
	var subtitle *subtitleRef
	selectedSubtitle := 0
	if req.SubtitleTrack != nil {
		if *req.SubtitleTrack < 1 || req.BurnSubtitle != nil || subtitleTrack(file, *req.SubtitleTrack) == nil {
			return api.BadRequest("invalid_subtitle", "invalid subtitle track selection")
		}
		selectedSubtitle = *req.SubtitleTrack
	}
	if req.BurnSubtitle != nil {
		track := subtitleTrack(file, *req.BurnSubtitle)
		if track == nil {
			return api.BadRequest("invalid_subtitle", "subtitle track %d does not exist on this file", *req.BurnSubtitle)
		}
		mode, reason = "transcode", "burn_subtitle"
	} else if quality != "original" {
		mode, reason = "transcode", "quality"
	}

	now := time.Now().UTC()
	resp := playbackResponse{
		Mode:            mode,
		TranscodeReason: reason,
		URL:             "/video/mock-" + file.ID + "/index.m3u8",
		ExpiresAt:       now.Add(4 * time.Hour),
		FileID:          file.ID,
		Protocol:        "hls",
		Packager:        "fmp4",
		Tracks:          playbackTracks{Video: 1, Audio: 1, Subtitle: selectedSubtitle},
		Processing:      trackProcessing{Video: mode, Audio: mode},
		Subtitle:        subtitle,
		Unavailable:     []unavailableTrack{},
	}
	if progress, ok := s.state.Progress[itemID]; ok {
		position := progress.PositionMS
		resp.ResumePositionMS = &position
	}
	if episode != nil {
		resp.NextEpisode = s.state.NextEpisodeOf(episode)
	}
	api.WriteJSON(w, http.StatusOK, resp)
	return nil
}

func fileOf(movie *fixtures.Movie, episode *fixtures.Episode, id string) *fixtures.VideoFile {
	if movie != nil {
		for i := range movie.Files {
			if movie.Files[i].ID == id {
				return &movie.Files[i]
			}
		}
	}
	if episode != nil {
		for i := range episode.Files {
			if episode.Files[i].ID == id {
				return &episode.Files[i]
			}
		}
	}
	return nil
}

func subtitleTrack(file *fixtures.VideoFile, number int) *fixtures.Track {
	for i := range file.Tracks {
		if file.Tracks[i].Type == "subtitle" && file.Tracks[i].Number == number {
			return &file.Tracks[i]
		}
	}
	return nil
}

// --- progress ----------------------------------------------------------

func (s *Server) getProgress(w http.ResponseWriter, r *http.Request) error {
	id := r.PathValue("id")
	s.mu.RLock()
	defer s.mu.RUnlock()
	if !s.itemVisibleLocked(r, id) {
		return api.NotFound("item %q not found", id)
	}
	progress, ok := s.state.Progress[id]
	if !ok {
		return api.Errorf(http.StatusNotFound, "no_progress", "no progress stored for item %q", id)
	}
	api.WriteJSON(w, http.StatusOK, progress)
	return nil
}

type progressUpdate struct {
	PositionMS *int64 `json:"position_ms"`
	DurationMS *int64 `json:"duration_ms"`
	FileID     string `json:"file_id"`
	Watched    *bool  `json:"watched"`
}

func (s *Server) putProgress(w http.ResponseWriter, r *http.Request) error {
	var body progressUpdate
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
	id := r.PathValue("id")
	s.mu.Lock()
	defer s.mu.Unlock()
	if !s.itemVisibleLocked(r, id) {
		return api.NotFound("item %q not found", id)
	}
	if body.FileID != "" {
		movie, episode := s.state.MovieByID[id], s.state.EpisodeByID[id]
		if fileOf(movie, episode, body.FileID) == nil {
			return api.Errorf(http.StatusNotFound, "file_not_found", "file %q not found for item %q", body.FileID, id)
		}
	}
	watched := position*10 >= duration*9
	if body.Watched != nil {
		watched = *body.Watched
	}
	progress := fixtures.Progress{
		ItemID:     id,
		PositionMS: position,
		DurationMS: duration,
		Watched:    watched,
		UpdatedAt:  time.Now().UTC(),
	}
	s.state.Progress[id] = progress
	api.WriteJSON(w, http.StatusOK, progress)
	return nil
}

func (s *Server) deleteProgress(w http.ResponseWriter, r *http.Request) error {
	id := r.PathValue("id")
	s.mu.Lock()
	defer s.mu.Unlock()
	if !s.itemVisibleLocked(r, id) {
		return api.NotFound("item %q not found", id)
	}
	delete(s.state.Progress, id)
	w.WriteHeader(http.StatusNoContent)
	return nil
}

func (s *Server) listContinueWatching(w http.ResponseWriter, r *http.Request) error {
	query, err := parseContinueLimit(r)
	if err != nil {
		return err
	}
	s.mu.RLock()
	defer s.mu.RUnlock()
	entries := make([]fixtures.Progress, 0, len(s.state.Progress))
	for _, progress := range s.state.Progress {
		if progress.Watched {
			continue
		}
		entries = append(entries, progress)
	}
	sort.Slice(entries, func(i, j int) bool { return entries[i].UpdatedAt.After(entries[j].UpdatedAt) })
	if len(entries) > query {
		entries = entries[:query]
	}
	items := make([]fixtures.ContinueItem, 0, len(entries))
	for _, progress := range entries {
		title, year, ok := s.state.ItemTitle(progress.ItemID)
		if !ok || s.hiddenLocked(r, progress.ItemID) {
			continue
		}
		item := fixtures.ContinueItem{
			ItemID:     progress.ItemID,
			Title:      title,
			Year:       year,
			PositionMS: progress.PositionMS,
			DurationMS: progress.DurationMS,
			UpdatedAt:  progress.UpdatedAt,
		}
		if ep := s.state.EpisodeByID[progress.ItemID]; ep != nil {
			item.NextEpisode = s.state.NextEpisodeOf(ep)
		}
		items = append(items, item)
	}
	api.WriteJSON(w, http.StatusOK, map[string]any{"items": items})
	return nil
}

// itemVisibleLocked reports whether the item exists and the request may see
// its library.
func (s *Server) itemVisibleLocked(r *http.Request, id string) bool {
	exists := s.state.MovieByID[id] != nil || s.state.EpisodeByID[id] != nil
	return exists && !s.hiddenLocked(r, id)
}

// parseContinueLimit reads the continue-watching limit: 1 to 100, default 20.
func parseContinueLimit(r *http.Request) (int, error) {
	query, err := url.ParseQuery(r.URL.RawQuery)
	if err != nil {
		return 0, api.BadRequest("invalid_query_string", "the query string is malformed")
	}
	raw := query.Get("limit")
	if raw == "" {
		return 20, nil
	}
	n, convErr := strconv.Atoi(raw)
	if convErr != nil || n < 1 || n > 100 {
		return 0, api.BadRequest("invalid_limit", "limit must be between 1 and 100")
	}
	return n, nil
}
