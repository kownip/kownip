package server

import (
	"net/http"
	"time"

	"github.com/kownip/moss/internal/admin/streams"
	"github.com/kownip/moss/internal/playback/mediabytes"
	"github.com/kownip/moss/internal/playback/sessions"
	"github.com/kownip/moss/internal/playback/signedlink"
	"github.com/kownip/moss/internal/playback/start"
)

// startSessions opens a playback session for each answer of the start endpoint.
type startSessions struct {
	reg *sessions.Registry
}

func (s startSessions) Open(o start.OpenedSession, now time.Time) (string, error) {
	return s.reg.Start(sessions.Session{
		// Until accounts exist the name is the id, so KOW shows "local".
		User: sessions.User{ID: o.UserID, Name: o.UserID},
		Item: sessions.Item{
			ID:          o.ItemID,
			Kind:        o.Kind,
			Title:       o.Item.Title,
			SeriesTitle: o.Item.SeriesTitle,
			Season:      o.Item.Season,
			Episode:     o.Item.Episode,
			Year:        o.Item.Year,
		},
		FileID:          o.FileID,
		Mode:            o.Mode,
		TranscodeReason: o.TranscodeReason,
		ExpiresAt:       o.ExpiresAt,
	}, now)
}

// sessionViews lists the registry's sessions for the streams section.
type sessionViews struct {
	reg *sessions.Registry
}

func (v sessionViews) Sessions(now time.Time) []streams.Session {
	views := v.reg.Snapshot(now)
	out := make([]streams.Session, 0, len(views))
	for _, view := range views {
		out = append(out, streamSession(view))
	}
	return out
}

// streamSession converts one registry view to its wire shape. Season and
// episode numbers are sent for episodes even when zero, since season 0 is
// specials; year is sent only when known.
func streamSession(v sessions.View) streams.Session {
	item := streams.Item{
		ID:          v.Item.ID,
		Kind:        v.Item.Kind,
		Title:       v.Item.Title,
		SeriesTitle: v.Item.SeriesTitle,
	}
	if v.Item.Kind == "episode" {
		season, episode := v.Item.Season, v.Item.Episode
		item.Season, item.Episode = &season, &episode
	}
	if v.Item.Year > 0 {
		year := v.Item.Year
		item.Year = &year
	}
	return streams.Session{
		ID:              v.ID,
		User:            streams.User{ID: v.User.ID, Name: v.User.Name},
		Item:            item,
		StartedAt:       v.StartedAt,
		LastSeenAt:      v.LastSeenAt,
		Idle:            v.Idle,
		Mode:            v.Mode,
		TranscodeReason: v.TranscodeReason,
	}
}

// trackSessions credits a verified /video request to its playback session. It
// refreshes the session's last-seen time and adds the bytes the request writes.
// A request without a session claim, or for a session the registry does not
// know, is served unchanged.
func trackSessions(reg *sessions.Registry, next http.Handler) http.Handler {
	return http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		id := signedlink.SessionID(r.Context())
		if id == "" {
			next.ServeHTTP(w, r)
			return
		}
		reg.Touch(id, time.Now())
		ctx := mediabytes.WithSink(r.Context(), func(n uint64) { reg.AddBytes(id, n) })
		next.ServeHTTP(w, r.WithContext(ctx))
	})
}
