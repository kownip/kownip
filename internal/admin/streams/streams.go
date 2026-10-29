// Package streams serves the playback streams: the open sessions, who is
// watching what, and whether each one is a direct play or a transcode. The
// endpoint and the dashboard's streams section both use Body, so they cannot
// drift apart. The sessions come from a small interface defined here; the
// server wires the playback registry in.
package streams

import (
	"log/slog"
	"net/http"
	"time"

	"github.com/kownip/moss/internal/platform/api"
)

// maxItems caps the sessions listed. Active and Transcodes still count them all.
const maxItems = 50

// modeTranscode is the Session.Mode of a transcoded stream.
const modeTranscode = "transcode"

// Source lists the open playback sessions at now, newest first. Idle sessions
// are included; they are told apart by Session.Idle.
type Source interface {
	Sessions(now time.Time) []Session
}

// Body is the streams section: the counts and the newest sessions.
type Body struct {
	// Active is the number of open sessions, idle ones included.
	Active int `json:"active"`
	// Transcodes is how many of the open sessions transcode.
	Transcodes int `json:"transcodes"`
	// Items is at most 50 sessions, newest first; [] when there are none.
	Items []Session `json:"items"`
}

// Session is one open playback session.
type Session struct {
	ID         string    `json:"id"`
	User       User      `json:"user"`
	Item       Item      `json:"item"`
	StartedAt  time.Time `json:"started_at"`
	LastSeenAt time.Time `json:"last_seen_at"`
	// Idle is true once no segment has been requested for the idle gap.
	Idle bool   `json:"idle"`
	Mode string `json:"mode"`
	// TranscodeReason is set for transcodes only.
	TranscodeReason string `json:"transcode_reason,omitempty"`
}

// User is the account a session belongs to. Name is the id until accounts exist.
type User struct {
	ID   string `json:"id"`
	Name string `json:"name"`
}

// Item is the media a session plays. Season and Episode are set for episodes
// only, Year when it is known; a nil pointer is omitted from the JSON.
type Item struct {
	ID          string `json:"id"`
	Kind        string `json:"kind"`
	Title       string `json:"title"`
	SeriesTitle string `json:"series_title,omitempty"`
	Season      *int   `json:"season,omitempty"`
	Episode     *int   `json:"episode,omitempty"`
	Year        *int   `json:"year,omitempty"`
}

// Handler serves GET /api/v1/admin/streams.
type Handler struct {
	src Source
	log *slog.Logger
	now func() time.Time
}

// New builds the handler. log may be nil.
func New(src Source, log *slog.Logger) *Handler {
	return &Handler{src: src, log: log, now: time.Now}
}

// Routes registers the endpoint on r.
func (h *Handler) Routes(r api.Router) {
	r.Handle("GET /api/v1/admin/streams", api.Handle(h.get, h.log))
}

// Body builds the section at now. It is the same body the endpoint returns.
func (h *Handler) Body(now time.Time) Body {
	all := h.src.Sessions(now)
	body := Body{Active: len(all)}
	for _, s := range all {
		if s.Mode == modeTranscode {
			body.Transcodes++
		}
	}
	if len(all) > maxItems {
		all = all[:maxItems]
	}
	body.Items = append([]Session{}, all...)
	return body
}

func (h *Handler) get(w http.ResponseWriter, r *http.Request) error {
	api.WriteJSON(w, http.StatusOK, h.Body(h.now()))
	return nil
}
