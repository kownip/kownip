// Package streams serves the playback streams: the open sessions, who is
// watching what, and whether each one is a direct play or a transcode. The
// endpoint and the dashboard's streams section both use Body, so they cannot
// drift apart. The sessions and the saved positions come from small interfaces
// defined here; the server wires the playback registry and the progress store
// in.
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

// Positions is the saved progress of an item for a user. ok is false when none
// is saved; updatedAt is when it was saved.
type Positions interface {
	Position(userID, kind, itemID string) (positionMS int64, updatedAt time.Time, ok bool)
}

// Option configures optional Handler collaborators.
type Option func(*Handler)

// WithPositions adds the saved-position lookup behind Session.PositionMS. A nil
// Positions leaves every position unset.
func WithPositions(p Positions) Option {
	return func(h *Handler) { h.positions = p }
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
	Client     *Client   `json:"client,omitempty"`
	Item       Item      `json:"item"`
	StartedAt  time.Time `json:"started_at"`
	LastSeenAt time.Time `json:"last_seen_at"`
	// Idle is true once no segment has been requested for the idle gap.
	Idle bool   `json:"idle"`
	Mode string `json:"mode"`
	// TranscodeReason is set for transcodes only.
	TranscodeReason string `json:"transcode_reason,omitempty"`
	// Protocol is "hls" or "dash"; Packager is "mpegts", "fmp4" or "webm".
	Protocol string `json:"protocol,omitempty"`
	Packager string `json:"packager,omitempty"`
	// DurationMS is the item's duration; omitted when unknown.
	DurationMS int64   `json:"duration_ms,omitempty"`
	Video      *Video  `json:"video,omitempty"`
	Audio      *Audio  `json:"audio,omitempty"`
	Output     *Output `json:"output,omitempty"`
	// PositionMS is the item's saved position, but only when it was saved after
	// the session started. Otherwise it is omitted, and started_at stands in.
	PositionMS *int64 `json:"position_ms,omitempty"`
	// BitrateBPS is the bits per second delivered over the last 10 seconds. It
	// is omitted while the session is idle.
	BitrateBPS *int64 `json:"bitrate_bps,omitempty"`
}

// Video is the source video stream; zero fields are unknown and omitted.
type Video struct {
	Codec  string `json:"codec,omitempty"`
	Width  int    `json:"width,omitempty"`
	Height int    `json:"height,omitempty"`
}

// Audio is the chosen audio stream; zero fields are unknown and omitted.
type Audio struct {
	Codec    string `json:"codec,omitempty"`
	Channels int    `json:"channels,omitempty"`
	Language string `json:"language,omitempty"`
}

// Output is what a transcode produces; zero fields are unknown and omitted.
type Output struct {
	VideoCodec string `json:"video_codec,omitempty"`
	MaxHeight  int    `json:"max_height,omitempty"`
	BitrateBPS int64  `json:"bitrate_bps,omitempty"`
}

// User is the account a session belongs to. Name is the id until accounts exist.
type User struct {
	ID   string `json:"id"`
	Name string `json:"name"`
}

// Client is the name the playback request gave for its client. It is the only
// client fact; the address waits for accounts and auth.
type Client struct {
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
	src       Source
	log       *slog.Logger
	now       func() time.Time
	positions Positions
}

// New builds the handler. log may be nil.
func New(src Source, log *slog.Logger, opts ...Option) *Handler {
	h := &Handler{src: src, log: log, now: time.Now}
	for _, opt := range opts {
		opt(h)
	}
	return h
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
	if h.positions != nil {
		for i := range body.Items {
			s := &body.Items[i]
			if ms, updated, ok := h.positions.Position(s.User.ID, s.Item.Kind, s.Item.ID); ok && updated.After(s.StartedAt) {
				s.PositionMS = &ms
			}
		}
	}
	return body
}

func (h *Handler) get(w http.ResponseWriter, r *http.Request) error {
	api.WriteJSON(w, http.StatusOK, h.Body(h.now()))
	return nil
}
