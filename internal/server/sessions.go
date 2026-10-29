package server

import (
	"context"
	"errors"
	"log/slog"
	"net/http"
	"time"

	"github.com/kownip/moss/internal/admin/streams"
	"github.com/kownip/moss/internal/playback/mediabytes"
	"github.com/kownip/moss/internal/playback/progress"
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
		// The registry keeps the id; sessionViews looks the name up when listing.
		User: sessions.User{ID: o.UserID},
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
		Protocol:        o.Protocol,
		Packager:        o.Packager,
		DurationMS:      o.DurationMS,
		ClientName:      o.ClientName,
		Video:           sessionVideo(o.Video),
		Audio:           sessionAudio(o.Audio),
		Output:          sessionOutput(o.Output),
	}, now)
}

func sessionVideo(f *start.VideoFacts) *sessions.Video {
	if f == nil {
		return nil
	}
	return &sessions.Video{Codec: f.Codec, Width: f.Width, Height: f.Height}
}

func sessionAudio(f *start.AudioFacts) *sessions.Audio {
	if f == nil {
		return nil
	}
	return &sessions.Audio{Codec: f.Codec, Channels: f.Channels, Language: f.Language}
}

func sessionOutput(f *start.OutputFacts) *sessions.Output {
	if f == nil {
		return nil
	}
	return &sessions.Output{VideoCodec: f.VideoCodec, MaxHeight: f.MaxHeight, BitrateBPS: f.BitrateBPS}
}

// sessionViews lists the registry's sessions for the streams section. A user
// that no longer exists shows its id as the name.
type sessionViews struct {
	reg *sessions.Registry
	// names returns the display name of a user id.
	names func(id string) (string, bool)
}

func (v sessionViews) Sessions(now time.Time) []streams.Session {
	views := v.reg.Snapshot(now)
	out := make([]streams.Session, 0, len(views))
	for _, view := range views {
		session := streamSession(view)
		session.User.Name = session.User.ID
		if name, ok := v.names(session.User.ID); ok {
			session.User.Name = name
		}
		out = append(out, session)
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
	var client *streams.Client
	if v.ClientName != "" {
		client = &streams.Client{Name: v.ClientName}
	}
	return streams.Session{
		ID:              v.ID,
		User:            streams.User{ID: v.User.ID},
		Client:          client,
		Item:            item,
		StartedAt:       v.StartedAt,
		LastSeenAt:      v.LastSeenAt,
		Idle:            v.Idle,
		Mode:            v.Mode,
		TranscodeReason: v.TranscodeReason,
		Protocol:        v.Protocol,
		Packager:        v.Packager,
		DurationMS:      v.DurationMS,
		Video:           streamVideo(v.Video),
		Audio:           streamAudio(v.Audio),
		Output:          streamOutput(v.Output),
		BitrateBPS:      v.BitrateBPS,
	}
}

func streamVideo(v *sessions.Video) *streams.Video {
	if v == nil {
		return nil
	}
	return &streams.Video{Codec: v.Codec, Width: v.Width, Height: v.Height}
}

func streamAudio(a *sessions.Audio) *streams.Audio {
	if a == nil {
		return nil
	}
	return &streams.Audio{Codec: a.Codec, Channels: a.Channels, Language: a.Language}
}

func streamOutput(o *sessions.Output) *streams.Output {
	if o == nil {
		return nil
	}
	return &streams.Output{VideoCodec: o.VideoCodec, MaxHeight: o.MaxHeight, BitrateBPS: o.BitrateBPS}
}

// progressPositions answers the streams' saved-position lookup from the
// progress store. A failed read is logged and reported as no saved position.
type progressPositions struct {
	store *progress.Store
	log   *slog.Logger
}

func (p progressPositions) Position(userID, kind, itemID string) (int64, time.Time, bool) {
	e, err := p.store.Get(context.Background(), userID, kind, itemID)
	if err != nil {
		if !errors.Is(err, progress.ErrNotFound) && p.log != nil {
			p.log.Warn("progress: position for streams", "item_id", itemID, "owner_kind", kind, "error", err)
		}
		return 0, time.Time{}, false
	}
	return e.PositionMS, e.UpdatedAt, true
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
		ctx := mediabytes.WithSink(r.Context(), func(n uint64) { reg.AddBytes(id, n, time.Now()) })
		next.ServeHTTP(w, r.WithContext(ctx))
	})
}
